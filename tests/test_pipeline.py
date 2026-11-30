"""Offline synthetic fixture unit tests for scripts/ (inf_utils, inject, beta_builder, build)."""

import io
import json
import os
import shutil
import struct
import sys
import tempfile
import unittest
from unittest import mock
import zipfile

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPTS_DIR = os.path.join(REPO_ROOT, "scripts")
if SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, SCRIPTS_DIR)

import beta_builder
import build
import diff_driver
import inf_utils
import inject
import nvcpl_pkg
import pack_showcase_v12
import prune
import release
import rust_build
import signing
import smoke_check
import sync_release_docs
import vhd_verify


class TestInfUtils(unittest.TestCase):
    def test_quote_aware_comment_and_continuations(self):
        self.assertEqual(inf_utils.strip_inf_comment('VAL = "Foo;Bar" ; trailing'), 'VAL = "Foo;Bar"')
        raw = [
            "CopyFiles = SecA, \\\n",
            "            SecB ; rest\n",
            'Key = "abc"\n',
        ]
        logical = list(inf_utils.collapse_inf_continuations(raw))
        self.assertEqual(logical, ["CopyFiles = SecA, SecB", 'Key = "abc"'])

    def test_utf16le_no_bom_and_latin1_replacement_roundtrip(self):
        with tempfile.TemporaryDirectory() as td:
            p16 = os.path.join(td, "nobom.inf")
            text = "[Version]\r\nCatalogFile = nv_disp.cat\r\n"
            with open(p16, "wb") as f:
                f.write(text.encode("utf-16-le"))
            lines, enc = inf_utils.read_inf_lines_auto(p16)
            self.assertEqual(enc, "utf-16-le")
            self.assertEqual("".join(lines), text)

            plat = os.path.join(td, "lat.inf")
            inf_utils.write_inf_lines_auto(plat, ["[Strings]\n", 'X = "ok\ufffd"\n'], "latin1")
            with open(plat, "rb") as f:
                data = f.read()
            self.assertIn(b"ok?", data)

            putf = os.path.join(td, "utf8bom.inf")
            utf_txt = '[Version]\r\nCatalogFile = nv_disp.cat\r\n[Strings]\r\nX = "\u041f\u0440\u0438\u0432\u0435\u0442"\r\n'
            with open(putf, "wb") as f:
                f.write(b"\xef\xbb\xbf" + utf_txt.encode("utf-8"))
            u_lines, u_enc = inf_utils.read_inf_lines_auto(putf)
            self.assertEqual(u_enc, "utf-8-sig")
            self.assertEqual(inf_utils.detect_eol(u_lines), "\r\n")
            inf_utils.write_inf_lines_auto(putf, u_lines, u_enc)
            with open(putf, "rb") as f:
                self.assertEqual(f.read(), b"\xef\xbb\xbf" + utf_txt.encode("utf-8"))

    def test_filter_copyinf_tokens_with_quotes(self):
        changed, kept = inf_utils.filter_copyinf_tokens('"nvpcf.inf", "nv_keep.inf", nvppc.inf', {"nvpcf.inf", "nvppc.inf"})
        self.assertTrue(changed)
        self.assertEqual(kept, ['"nv_keep.inf"'])


class TestInjectAndDevicesDb(unittest.TestCase):
    def test_real_devices_json_v2_integrity(self):
        db = inject.load_devices_database(os.path.join(REPO_ROOT, "data", "devices.json"))
        self.assertGreaterEqual(len(db["templates"]), 11)
        self.assertGreaterEqual(len(db["devices"]), 70)
        by_key = {d["key"]: d for d in db["devices"]}
        self.assertEqual(by_key["NVIDIA_DEV.25AD.3AF8.17AA"]["template"], "ampere_ga107")
        self.assertEqual(by_key["NVIDIA_DEV.2C38.0000.10DE"]["template"], "blackwell_gb20x")

    def test_inject_future_os_named_section_needs_indirection_and_dry_run(self):
        with tempfile.TemporaryDirectory() as td:
            db_path = os.path.join(td, "devices.json")
            db_obj = {
                "schema_version": 2,
                "templates": {
                    "ada": {
                        "donor": "PCI\\VEN_10DE&DEV_9999",
                        "fallbacks": ["PCI\\VEN_10DE&DEV_2684"],
                        "fallback_sections": {"17134": "SecFallback"},
                    }
                },
                "devices": [
                    {
                        "key": "MUTANT_A",
                        "template": "ada",
                        "hwid": "PCI\\VEN_10DE&DEV_2820&SUBSYS_000010DE",
                        "name": "NVIDIA Mutant 4070m",
                    },
                    {
                        "key": "STOCK_DUP",
                        "template": "ada",
                        "hwid": "PCI\\VEN_10DE&DEV_2684",
                        "name": "Stock Collision",
                    },
                ],
            }
            with open(db_path, "w", encoding="utf-8") as f:
                json.dump(db_obj, f)

            inf_path = os.path.join(td, "nv_dispi.inf")
            orig_text = (
                "[Version]\r\n"
                'CopyINF = "nvpcf.inf", nvppc.inf, sibling.inf\r\n'
                "[NVIDIA_Devices.NTamd64.10.0...17134]\r\n"
                '%DONOR% = CustomAdaInstall, "PCI\\VEN_10DE&DEV_2684"\r\n'
                "[NVIDIA_Devices.NTamd64.10.0...28000]\r\n"
                '%DONOR% = CustomAdaInstall, "PCI\\VEN_10DE&DEV_2684"\r\n'
                "[CustomAdaInstall]\r\n"
                "Needs = SharedNvSection\r\n"
                "[SharedNvSection]\r\n"
                "AddReg = nv_miscBase_addreg_future\r\n"
                "[nv_miscBase_addreg_future]\r\n"
                "HKR,,Dummy,%REG_DWORD%,0\r\n"
            )
            with open(inf_path, "wb") as f:
                f.write(b"\xff\xfe" + orig_text.encode("utf-16-le"))

            dry_rep = inject.inject(inf_path, db_path=db_path, dry_run=True)
            self.assertEqual(dry_rep["injected_tables"]["nvidia_devices.ntamd64.10.0...28000"], 1)
            self.assertIn("PCI\\VEN_10DE&DEV_2684", dry_rep["stock_collisions"])
            lines_before, _ = inf_utils.read_inf_lines_auto(inf_path)
            self.assertNotIn("MUTANT_A", "".join(lines_before))

            rep = inject.inject(inf_path, db_path=db_path, dry_run=False)
            self.assertEqual(rep["rm_sections"], ["nv_miscbase_addreg_future"])
            lines_after, enc = inf_utils.read_inf_lines_auto(inf_path)
            self.assertEqual(enc, "utf-16-le")
            out_txt = "".join(lines_after)
            self.assertIn("CopyINF = sibling.inf", out_txt)
            self.assertIn("%MUTANT_A% = CustomAdaInstall, PCI\\VEN_10DE&DEV_2820&SUBSYS_000010DE", out_txt)
            self.assertIn("HKR,,RM1457588,%REG_DWORD%,1", out_txt)
            self.assertIn("[Strings]", out_txt)
            self.assertIn('MUTANT_A = "NVIDIA Mutant 4070m"', out_txt)

    def test_inject_multiline_copyinf_and_per_section_rm_enforcement(self):
        with tempfile.TemporaryDirectory() as td:
            db_path = os.path.join(td, "devices.json")
            db_obj = {
                "schema_version": 2,
                "templates": {
                    "ada": {"donor": "PCI\\VEN_10DE&DEV_2684"},
                    "turing": {"donor": "PCI\\VEN_10DE&DEV_1F08"},
                },
                "devices": [
                    {
                        "key": "MUT_ADA",
                        "template": "ada",
                        "hwid": "PCI\\VEN_10DE&DEV_2820&SUBSYS_000110DE",
                        "name": "Mutant Ada",
                    },
                    {
                        "key": "MUT_TUR",
                        "template": "turing",
                        "hwid": "PCI\\VEN_10DE&DEV_1F11&SUBSYS_000210DE",
                        "name": "Mutant Turing",
                    },
                ],
            }
            with open(db_path, "w", encoding="utf-8") as f:
                json.dump(db_obj, f)

            inf_ok = os.path.join(td, "ok.inf")
            with open(inf_ok, "w", encoding="latin1") as f:
                f.write(
                    "[Version]\n"
                    "CopyINF = nvpcf.inf, \\\n"
                    "          nvppc.inf, sibling.inf\n"
                    "[NVIDIA_Devices.NTamd64.10.0...17134]\n"
                    '%D1% = AdaSec, "PCI\\VEN_10DE&DEV_2684"\n'
                    '%D2% = TurSec, "PCI\\VEN_10DE&DEV_1F08"\n'
                    "[AdaSec]\n"
                    "AddReg = nv_miscBase_addreg__01\n"
                    "[TurSec]\n"
                    "AddReg = nv_miscBase_addreg__02\n"
                    "[nv_miscBase_addreg__01]\n"
                    "HKR,,A,%REG_DWORD%,0\n"
                    "[nv_miscBase_addreg__02]\n"
                    "HKR,,B,%REG_DWORD%,0\n"
                )
            rep = inject.inject(inf_ok, db_path=db_path, dry_run=False)
            self.assertEqual(rep["rm_sections"], ["nv_miscbase_addreg__01", "nv_miscbase_addreg__02"])
            out_ok = "".join(inf_utils.read_inf_lines_auto(inf_ok)[0])
            self.assertIn("CopyINF = sibling.inf\r\n", out_ok)
            self.assertNotIn("nvpcf.inf", out_ok)
            self.assertNotIn("nvppc.inf", out_ok)

            # One install section has nv_miscBase_addreg, the other does NOT -> must raise
            inf_bad = os.path.join(td, "bad.inf")
            with open(inf_bad, "w", encoding="latin1") as f:
                f.write(
                    "[NVIDIA_Devices.NTamd64.10.0...17134]\n"
                    '%D1% = AdaSec, "PCI\\VEN_10DE&DEV_2684"\n'
                    '%D2% = TurSecNoRm, "PCI\\VEN_10DE&DEV_1F08"\n'
                    "[AdaSec]\n"
                    "AddReg = nv_miscBase_addreg__01\n"
                    "[TurSecNoRm]\n"
                    "AddReg = some_other_addreg\n"
                    "[nv_miscBase_addreg__01]\n"
                    "HKR,,A,%REG_DWORD%,0\n"
                )
            with self.assertRaises(RuntimeError):
                inject.inject(inf_bad, db_path=db_path, dry_run=False)

            # [Manufacturer]-based discovery with custom table prefix + missing donor guard
            inf_mfg = os.path.join(td, "mfg_strict.inf")
            with open(inf_mfg, "wb") as f:
                f.write(
                    b"[Manufacturer]\r\n"
                    b"%NV% = CustomGpuList,NTamd64.10.0...17134\r\n"
                    b"[CustomGpuList.NTamd64.10.0...17134]\r\n"
                    b'%D1% = AdaSec, "PCI\\VEN_10DE&DEV_2684"\r\n'
                    b"[AdaSec]\r\n"
                    b"AddReg = nv_miscBase_addreg__01\r\n"
                    b"[TurSecFallback]\r\n"
                    b"AddReg = nv_miscBase_addreg__01\r\n"
                    b"[nv_miscBase_addreg__01]\r\n"
                    b"HKR,,A,%REG_DWORD%,0\r\n"
                )
            db_obj["templates"]["turing"]["fallback_sections"] = {"17134": "TurSecFallback"}
            with open(db_path, "w", encoding="utf-8") as f:
                json.dump(db_obj, f)
            with self.assertRaises(RuntimeError):
                inject.inject(inf_mfg, db_path=db_path, dry_run=True, allow_fallback_sections=False)
            rep_fb = inject.inject(inf_mfg, db_path=db_path, dry_run=False, allow_fallback_sections=True)
            self.assertIn("customgpulist.ntamd64.10.0...17134", rep_fb["injected_tables"])
            with open(inf_mfg, "rb") as f:
                raw_mfg = f.read()
            self.assertIn(b"%MUT_TUR% = TurSecFallback, PCI\\VEN_10DE&DEV_1F11&SUBSYS_000210DE\r\n", raw_mfg)


class TestBetaBuilderAndBuild(unittest.TestCase):
    def setUp(self):
        self.profile = beta_builder.load_build_profile(REPO_ROOT)

    def test_prune_preserves_addreg_commas_and_scrubs_copy_and_incsub(self):
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(os.path.join(drv, "Display.NvContainer", "plugins", "LocalSystem"), exist_ok=True)
            for fn in [
                "nvlddmkm.sys",
                "nvtelemetry64.dll",
                "libcuda.so.1.1",
                "DisplayDriverExt.dll",
                "sibling.inf",
            ]:
                with open(os.path.join(drv, fn), "wb") as f:
                    f.write(b"x")
            with open(os.path.join(drv, "Display.NvContainer", "plugins", "LocalSystem", "_nvtopps.dll"), "wb") as f:
                f.write(b"x")

            with open(os.path.join(drv, "sibling.inf"), "w", encoding="latin1") as f:
                f.write("[Version]\nCatalogFile = nv_disp.cat\n")

            inf_p = os.path.join(drv, "nv_dispi.inf")
            with open(inf_p, "w", encoding="latin1") as f:
                f.write(
                    "[Version]\n"
                    "CopyINF = nvpcf.inf, \\\n"
                    "          missing_auto.inf, sibling.inf\n"
                    "[IncludedSubPackages]\n"
                    "Display.Driver = DisplayDriverExt.dll\n"
                    "[DefaultInstall]\n"
                    "CopyFiles = SecFiles, @nvtelemetry64.dll\n"
                    "[SourceDisksFiles]\n"
                    "nvlddmkm.sys = 1\n"
                    "nvtelemetry64.dll = 1\n"
                    "libcuda.so.1.1 = 1\n"
                    "[SecFiles]\n"
                    "nvlddmkm.sys\n"
                    "nvtelemetry64.dll, nvtelemetry64.dll, , 0x100\n"
                    "libcuda.so.1.1\n"
                    "[MyAddReg]\n"
                    "HKR,,_nvtopps.dll,%REG_SZ%,keep_me\n"
                    "[Strings]\n"
                    'Desc = "Keep, _nvtopps.dll, intact"\n'
                )

            beta_builder.prune_display_driver(td, self.profile, strip_wsl=True, strip_oem_infs=False)
            txt = "".join(inf_utils.read_inf_lines_auto(inf_p)[0])
            self.assertIn("CopyINF = sibling.inf", txt)
            self.assertNotIn("nvpcf.inf", txt)
            self.assertNotIn("missing_auto.inf", txt)
            self.assertTrue(os.path.exists(os.path.join(drv, "sibling.inf")))
            self.assertNotIn("DisplayDriverExt.dll", txt)
            self.assertNotIn("@nvtelemetry64.dll", txt)
            self.assertIn("HKR,,_nvtopps.dll,%REG_SZ%,keep_me", txt)
            self.assertIn('Desc = "Keep, _nvtopps.dll, intact"', txt)
            self.assertFalse(os.path.exists(os.path.join(drv, "nvtelemetry64.dll")))
            self.assertFalse(os.path.exists(os.path.join(drv, "libcuda.so.1.1")))

    def test_verify_inf_source_files_supports_generic_compressed_and_fails_dangling(self):
        with tempfile.TemporaryDirectory() as td:
            for fn in ["nv_keep.da_", "nv_main.dl_"]:
                with open(os.path.join(td, fn), "wb") as f:
                    f.write(b"cab")
            good_inf = os.path.join(td, "good.inf")
            with open(good_inf, "w", encoding="latin1") as f:
                f.write(
                    "[DefaultInstall]\nCopyFiles = @nv_keep.dat, Sec1\n"
                    "[SourceDisksFiles]\n"
                    "nv_keep.dat = 1\n"
                    "nv_main.dll = 1\n"
                    "[Sec1]\n"
                    "nv_main.dll\n"
                )
            beta_builder._verify_inf_source_files_exist(td, good_inf)

            bad_inf = os.path.join(td, "bad.inf")
            with open(bad_inf, "w", encoding="latin1") as f:
                f.write("[DefaultInstall]\nCopyFiles = @missing.dll\n[SourceDisksFiles]\n")
            with self.assertRaises(RuntimeError):
                beta_builder._verify_inf_source_files_exist(td, bad_inf)

            missing_sec_inf = os.path.join(td, "missing_sec.inf")
            with open(missing_sec_inf, "w", encoding="latin1") as f:
                f.write("[DefaultInstall]\nCopyFiles = NonExistentCopySection\n[SourceDisksFiles]\n")
            with self.assertRaises(RuntimeError):
                beta_builder._verify_inf_source_files_exist(td, missing_sec_inf)

    def test_parse_msvcrt_and_physx_nvi_and_phase_guard(self):
        with tempfile.TemporaryDirectory() as td:
            ms_dir = os.path.join(td, "MSVCRT")
            ph_dir = os.path.join(td, "PhysX")
            dd_dir = os.path.join(td, "Display.Driver")
            os.makedirs(ms_dir)
            os.makedirs(ph_dir)
            os.makedirs(dd_dir)

            with open(os.path.join(ms_dir, "MSVCRuntime_2025.nvi"), "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><properties><string name="MSVCRTVersion" value="14.44.35100.0"/></properties>'
                    '<phases><exe phase="installMSVCRuntime_X86" name="vcr86.exe"/>'
                    '<exe phase="installMSVCRuntime_X64" name="vcr64.exe"/></phases></nvi>'
                )
            ver, bld, x64, x86 = beta_builder.parse_msvcrt_metadata(td, self.profile)
            self.assertEqual((ver, bld, x64, x86), ("14.44", 35100, "vcr64.exe", "vcr86.exe"))

            with open(os.path.join(ph_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><strings><string name="version" value="9.30.0001"/></strings>'
                    '<phases><custom phase="uninstallOldMSI"/>'
                    '<standard phase="copyFiles"><copyFile source="a.dll" target="${{InstallLocation}}\\Common\\a.dll"/></standard>'
                    '<standard phase="addRegistries64"><addRegistry keyName="${{NvidiaSoftwareKey}}\\K" valueName="V" type="REG_SZ" value="1"/></standard>'
                    '<standard phase="AddEnvSettings"><addPath target="${{InstallLocation}}\\Common"/></standard></phases></nvi>'
                )
            beta_builder.generate_physx_manifest(td, self.profile)
            with open(os.path.join(ph_dir, "physx_manifest.json"), "r", encoding="utf-8") as f:
                pm = json.load(f)
            self.assertEqual(pm["version"], "9.30.0001")
            self.assertEqual(pm["copy_files"][0]["target"], "Common\\a.dll")
            self.assertEqual(pm["registries"][0]["view"], "x64")

            with open(os.path.join(dd_dir, "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="NewFutureTelemetryPhase" action="spy"/></phases></nvi>')
            unknown = beta_builder.check_nvi_phases_guard(td, self.profile)
            self.assertEqual(unknown, [("Display.Driver/DisplayDriver.nvi", ["NewFutureTelemetryPhase"])])

    def test_generate_security_catalog_cleans_up_on_makecat_failure(self):
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv)
            with open(os.path.join(drv, "foo.dl_"), "wb") as f:
                f.write(b"comp")
            with open(os.path.join(drv, "cfg_blob.cf_"), "wb") as f:
                f.write(b"comp_cfg")
            with open(os.path.join(drv, "nv_dispi.inf"), "w", encoding="latin1") as f:
                f.write("[SourceDisksFiles]\ncfg_blob.cfg = 1\n")

            expanded_seen = []

            def fake_run(cmd, **kwargs):
                exe = os.path.basename(cmd[0]).lower()
                if "expand" in exe:
                    expanded_seen.append(os.path.basename(cmd[2]))
                    with open(cmd[2], "wb") as out:
                        out.write(b"expanded")
                    return mock.Mock(returncode=0)
                raise subprocess.CalledProcessError(1, cmd)

            import subprocess
            with mock.patch("build.subprocess.run", side_effect=fake_run):
                with self.assertRaises(subprocess.CalledProcessError):
                    build.generate_security_catalog(td, "makecat.exe", "signtool.exe", "a.pfx", "1234")
            self.assertEqual(sorted(expanded_seen), ["cfg_blob.cfg", "foo.dll"])
            self.assertFalse(os.path.exists(os.path.join(drv, "foo.dll")))
            self.assertFalse(os.path.exists(os.path.join(drv, "cfg_blob.cfg")))
            self.assertFalse(os.path.exists(os.path.join(drv, "nv_disp.cdf")))

    def test_find_mutant_oem_collisions(self):
        with tempfile.TemporaryDirectory() as td:
            with open(os.path.join(td, "nvlti.inf"), "w", encoding="latin1") as f:
                f.write("[Nv]\n%D% = S1, PCI\\VEN_10DE&DEV_25AD&SUBSYS_3AF817AA\n")
            with open(os.path.join(td, "nvdm.inf"), "w", encoding="latin1") as f:
                f.write("; comment PCI\\VEN_10DE&DEV_249D\n[Nv]\n%D% = S1, PCI\\VEN_10DE&DEV_249D&SUBSYS_99991028\n")
            cols = beta_builder.find_mutant_oem_collisions(
                td,
                ["PCI\\VEN_10DE&DEV_25AD&SUBSYS_3AF817AA", "PCI\\VEN_10DE&DEV_249D"],
            )
            self.assertEqual(len(cols), 1)
            self.assertEqual(cols[0][0], "nvlti.inf")


class TestSyncReleaseDocs(unittest.TestCase):
    def test_sync_all_generates_docs_and_passes_check(self):
        with tempfile.TemporaryDirectory() as td:
            for d in ("data", "docs", "assets"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "data", "devices.json"), "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {},
                        "devices": [
                            {"key": f"K{i}", "template": "t", "hwid": f"PCI\\VEN_10DE&DEV_000{i}", "name": f"NVIDIA GPU {i}"}
                            for i in range(1, 11)
                        ],
                    },
                    f,
                )
            with open(os.path.join(td, "data", "games_showcase.json"), "w", encoding="utf-8") as f:
                json.dump([{"id": f"g{i}"} for i in range(17)], f)
            with open(os.path.join(td, "data", "build_profile.json"), "w", encoding="utf-8") as f:
                json.dump({"nvpi": {"version": "3.0.2.1"}}, f)
            shutil.copy2(os.path.join(REPO_ROOT, "README.md"), os.path.join(td, "README.md"))
            shutil.copy2(os.path.join(REPO_ROOT, "README_EN.md"), os.path.join(td, "README_EN.md"))

            changed, ssot = sync_release_docs.sync_all(
                repo_dir=td,
                version="625.10",
                size_bytes=850 * 1024 * 1024,
                check=False,
            )
            self.assertEqual(ssot["version"], "625.10")
            self.assertEqual(ssot["gpu_count"], 10)
            self.assertEqual(ssot["size_mib"], 850)
            self.assertEqual(len(changed), 7)
            self.assertNotIn(os.path.join("data", "build_profile.json"), changed)

            with open(os.path.join(td, "docs", "SUPPORTED_DEVICES.md"), encoding="utf-8") as f:
                sup = f.read()
            self.assertIn("(10 моделей / конфигураций)", sup)
            self.assertIn("| 10 | `PCI\\VEN_10DE&DEV_00010` | **NVIDIA GPU 10** |", sup)

            with open(os.path.join(td, "assets", "btn_download_ru.svg"), encoding="utf-8") as f:
                svg_ru = f.read()
            self.assertIn("625.10 v2 BETA", svg_ru)
            self.assertIn("[850 МиБ]", svg_ru)

            with open(os.path.join(td, "README_EN.md"), encoding="utf-8") as f:
                rd_en = f.read()
            self.assertIn("OpenFrankenDriver_v2_Beta_621.40.exe".replace("621.40", "625.10"), rd_en)
            self.assertIn("10 GPUs (RM1457588=1)", rd_en)
            self.assertIn("and 4 other AD106/GA104/GA106/TU106 configurations", rd_en)
            self.assertIn("~610 MiB", rd_en)

            again, _ = sync_release_docs.sync_all(
                repo_dir=td,
                version="625.10",
                size_bytes=850 * 1024 * 1024,
                check=True,
            )
            self.assertEqual(again, [])

    def test_real_repo_release_docs_are_in_sync(self):
        changed, _ = sync_release_docs.sync_all(repo_dir=REPO_ROOT, check=True)
        self.assertEqual(changed, [], f"Repo release docs/SVGs out of sync: {changed}")


def _make_synthetic_pe(imported_dlls):
    """Build a minimal valid PE32+ image importing `imported_dlls` for unit tests."""
    pe_off = 0x80
    opt_sz = 240
    sec_off = pe_off + 24 + opt_sz
    raw_addr = 0x200
    virt_addr = 0x1000
    # Layout inside .rdata section:
    # descriptors: (len(imported_dlls) + 1) * 20 bytes starting at virt_addr
    desc_area_sz = (len(imported_dlls) + 1) * 20
    str_cursor = desc_area_sz
    sec_buf = bytearray(desc_area_sz)
    for idx, dll in enumerate(imported_dlls):
        name_rva = virt_addr + str_cursor
        raw_name = dll.encode("ascii") + b"\x00"
        sec_buf.extend(raw_name)
        struct.pack_into("<IIIII", sec_buf, idx * 20, 0, 0, 0, name_rva, 1)
        str_cursor += len(raw_name)
    buf = bytearray(raw_addr + len(sec_buf))
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, pe_off)
    buf[pe_off : pe_off + 4] = b"PE\x00\x00"
    struct.pack_into("<H", buf, pe_off + 6, 1)  # NumberOfSections
    struct.pack_into("<H", buf, pe_off + 20, opt_sz)  # SizeOfOptionalHeader
    opt_off = pe_off + 24
    struct.pack_into("<H", buf, opt_off, 0x20B)  # PE32+
    struct.pack_into("<I", buf, opt_off + 108, 16)  # NumberOfRvaAndSizes
    struct.pack_into("<II", buf, opt_off + 112 + 8, virt_addr, desc_area_sz)
    struct.pack_into(
        "<8sIIII",
        buf,
        sec_off,
        b".rdata\x00\x00",
        len(sec_buf),
        virt_addr,
        len(sec_buf),
        raw_addr,
    )
    buf[raw_addr:] = sec_buf
    return bytes(buf)


class TestStage2ReleaseAndGuards(unittest.TestCase):
    def test_nvi_phase_guard_scans_all_kept_dirs_and_plugins_guard(self):
        with tempfile.TemporaryDirectory() as td:
            for d in ("Display.Driver", "MSVCRT", "PPC"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "MSVCRT", "MSVCRuntime_2019.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installMSVCRuntime_X64"/><custom phase="newWeirdPhase"/></phases></nvi>')
            with open(os.path.join(td, "PPC", "USBC.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installUSBCDriver"/></phases></nvi>')
            # Ignored bloat folder NVI must NOT trigger phase guard
            os.makedirs(os.path.join(td, "NvApp"), exist_ok=True)
            with open(os.path.join(td, "NvApp", "App.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="ignoredBloatPhase"/></phases></nvi>')

            profile = beta_builder.load_build_profile(REPO_ROOT)
            bad_phases = beta_builder.check_nvi_phases_guard(td, profile)
            self.assertEqual(len(bad_phases), 1)
            self.assertEqual(bad_phases[0][0], "MSVCRT/MSVCRuntime_2019.nvi")
            self.assertEqual(bad_phases[0][1], ["newWeirdPhase"])

            plug_dir = os.path.join(td, "Display.Driver", "Display.NvContainer", "plugins", "LocalSystem")
            os.makedirs(plug_dir, exist_ok=True)
            with open(os.path.join(plug_dir, "NvXDCore.dll"), "wb") as f:
                f.write(b"ok")
            with open(os.path.join(plug_dir, "MysteryNewPlugin.dll"), "wb") as f:
                f.write(b"new")
            unknown_plugs = beta_builder.check_container_plugins_guard(td, profile)
            self.assertEqual(unknown_plugs, ["LocalSystem/MysteryNewPlugin.dll"])

    def test_physx_unexpanded_macro_raises_and_nvcpl_msixbundle_plus_pe_imports(self):
        with tempfile.TemporaryDirectory() as td:
            physx_dir = os.path.join(td, "PhysX")
            os.makedirs(physx_dir, exist_ok=True)
            with open(os.path.join(physx_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><phases><standard phase="copyFiles">'
                    '<copyFile source="a.dll" target="${{UnexpandedMacro}}/a.dll"/>'
                    '</standard></phases></nvi>'
                )
            profile = beta_builder.load_build_profile(REPO_ROOT)
            with self.assertRaises(RuntimeError):
                beta_builder.generate_physx_manifest(td, profile)

            # Nested msixbundle NVCPL extraction + PE import guard
            nvcpl_src = os.path.join(td, "Display.Driver", "NVCPL")
            nvcpl_dst = os.path.join(td, "Display.NVCPL")
            os.makedirs(nvcpl_src, exist_ok=True)

            bad_pe = _make_synthetic_pe(["KERNEL32.dll", "missing_sidecar_rt.dll"])
            good_pe = _make_synthetic_pe(["KERNEL32.dll", "USER32.dll", "nvapi64.dll"])

            # Inner appx inside outer .msixbundle
            with io.BytesIO() as inner_buf:
                with zipfile.ZipFile(inner_buf, "w") as zin:
                    for fn in ("nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"):
                        data = good_pe if fn == "nvcplui.exe" else b"stub"
                        zin.writestr(fn, data)
                inner_bytes = inner_buf.getvalue()
            bundle_path = os.path.join(nvcpl_src, "NVCPL.msixbundle")
            with zipfile.ZipFile(bundle_path, "w") as zb:
                zb.writestr("NVCPL_x64.msix", inner_bytes)

            extracted = beta_builder.extract_nvcpl_files(td, nvcpl_dst, profile)
            self.assertIn("nvcplui.exe", extracted)
            self.assertTrue(os.path.isfile(os.path.join(nvcpl_dst, "nvcplui.exe")))

            missing_imp = beta_builder.verify_nvcpl_pe_imports({"nvcplui.exe": bad_pe, "nvcpluir.dll": b"stub"})
            self.assertEqual(missing_imp, [("nvcplui.exe", "missing_sidecar_rt.dll")])

    def test_extract_package_versions_emits_declarative_contracts_and_dynamic_sizes(self):
        with tempfile.TemporaryDirectory() as td:
            for d in ("Display.Driver", "PhysX", "HDAudio", "MSVCRT", "PPC", "Display.NVCPL", "NVProfileInspector"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "Display.Driver", "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi version="635.12"></nvi>')
            with open(os.path.join(td, "HDAudio", "nvhda.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\n")
            with open(os.path.join(td, "HDAudio", "nvhda_ext.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\n")
            with open(os.path.join(td, "PPC", "nvppc.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\n")
            with open(os.path.join(td, "MSVCRT", "VC_redist.x64.exe"), "wb") as f:
                f.write(b"\x00" * (2 * 1024 * 1024))

            profile = beta_builder.load_build_profile(REPO_ROOT)
            meta = beta_builder.extract_package_versions(td, "635.12-desktop.exe", profile, nvcpl_files=["nvcplui.exe"])
            self.assertEqual(meta["driver_version"], "635.12")
            self.assertEqual(meta["hdaudio_infs"], ["nvhda.inf", "nvhda_ext.inf"])
            self.assertEqual(meta["ppc_inf"], "nvppc.inf")
            self.assertEqual(meta["nvcpl_required_files"], profile["nvcpl"]["required_files"])
            self.assertEqual(meta["nvcpl_store_pfn"], profile["nvcpl"]["store_pfn"])
            self.assertEqual(meta["official_arp_prefix"], profile["official_arp_prefix"])
            self.assertGreaterEqual(meta["component_sizes_mb"]["vcpp"], 2)

    def test_release_manifest_generation(self):
        with tempfile.TemporaryDirectory() as td:
            exe_p = os.path.join(td, "OpenFrankenDriver_v2_Beta_625.00.exe")
            with open(exe_p, "wb") as f:
                f.write(b"MZ_FAKE_SFX_DATA")
            pkg_meta = {
                "driver_version": "625.00",
                "physx_version": "9.26.0904",
                "hdaudio_version": "1.4.6.6",
                "vcpp_version": "14.44",
                "nvpi_version": "3.0.2.1",
                "component_sizes_mb": {"physx": 140, "hdaudio": 14, "nvcpl": 18, "vcpp": 39, "nvpi": 2},
            }
            ssot = {"version": "625.00", "gpu_count": 32, "nvpi_version": "3.0.2.1"}
            manifest_path, payload = release.write_release_manifest(exe_p, pkg_meta, ssot)
            self.assertTrue(os.path.isfile(manifest_path))
            self.assertEqual(payload["version"], "625.00")
            self.assertEqual(payload["size_bytes"], len(b"MZ_FAKE_SFX_DATA"))
            self.assertEqual(len(payload["sha256"]), 64)
            self.assertEqual(payload["mutant_gpu_count"], 32)
            self.assertEqual(payload["component_versions"]["physx"], "9.26.0904")

    def test_prepare_beta_nvpi_offline_extracts_verified_zip(self):
        import hashlib

        with tempfile.TemporaryDirectory() as td:
            unpack_dir = os.path.join(td, "unpack")
            cache_dir = os.path.join(td, "cache")
            os.makedirs(unpack_dir, exist_ok=True)
            os.makedirs(cache_dir, exist_ok=True)
            zip_path = os.path.join(cache_dir, "nvidiaProfileInspector_v3.0.2.1.zip")
            with zipfile.ZipFile(zip_path, "w") as zf:
                zf.writestr("nvidiaProfileInspector.exe", b"MZ_NVPI")
                zf.writestr("nvidiaProfileInspector.exe.config", b"<config/>")
                zf.writestr("Reference.xml", b"<ref/>")
            with open(zip_path, "rb") as f:
                digest = hashlib.sha256(f.read()).hexdigest()
            prof = {
                "nvpi": {
                    "version": "3.0.2.1",
                    "url": "https://example.invalid/nvpi.zip",
                    "sha256": digest,
                    "files": ["nvidiaProfileInspector.exe", "nvidiaProfileInspector.exe.config", "Reference.xml"],
                }
            }
            beta_builder.prepare_beta_nvpi(unpack_dir, prof, cache_dir, offline=True)
            self.assertTrue(os.path.isfile(os.path.join(unpack_dir, "NVProfileInspector", "nvidiaProfileInspector.exe")))

    def test_audit_and_parser_edge_cases_from_bug_hunt(self):
        # 1. VER_RX must not misparse 2026.11 year fragments as driver version
        self.assertIsNone(
            sync_release_docs.re.search(sync_release_docs.VER_RX, "OFD_2026.11.exe")
        )

        # 2. collect_logical_rhs preserves continuation across comment-only lines
        rhs_text, nxt = inf_utils.collect_logical_rhs(
            ["CopyFiles = SecA, \\\n", "; mid-comment\n", "  SecB\n", "[Next]\n"],
            0,
            "SecA, \\\n",
        )
        self.assertEqual(rhs_text, "SecA, SecB")
        self.assertEqual(nxt, 3)

        # 3. Truncated OptionalHeader or .bss RVA in PE import parser must return [] safely
        trunc_pe = bytearray(_make_synthetic_pe(["evil_oob.dll"]))
        pe_off = struct.unpack_from("<I", trunc_pe, 0x3C)[0]
        struct.pack_into("<H", trunc_pe, pe_off + 20, 40)  # SizeOfOptionalHeader smaller than DataDirectory
        self.assertEqual(beta_builder.read_pe_imports(bytes(trunc_pe)), [])

        # 4. HDAudio/NewSpy.nvi must NOT inherit HDAudio whitelist by folder name
        with tempfile.TemporaryDirectory() as td:
            os.makedirs(os.path.join(td, "HDAudio"), exist_ok=True)
            with open(os.path.join(td, "HDAudio", "NewSpy.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installAudioDriver"/></phases></nvi>')
            prof = beta_builder.load_build_profile(REPO_ROOT)
            bad = beta_builder.check_nvi_phases_guard(td, prof)
            self.assertEqual(bad, [("HDAudio/NewSpy.nvi", ["installAudioDriver"])])

        # 5. inject EOF-without-newline + RM1457588=0 must not corrupt or skip RM=1
        with tempfile.TemporaryDirectory() as td:
            db_p = os.path.join(td, "devices.json")
            with open(db_p, "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {
                            "t1": {
                                "donor": "PCI\\VEN_10DE&DEV_249D",
                                "fallbacks": [],
                                "fallback_sections": {"17134": "Section001"},
                            }
                        },
                        "devices": [
                            {
                                "key": "NVIDIA_DEV.9999.0001.10DE",
                                "hwid": "PCI\\VEN_10DE&DEV_9999&SUBSYS_000110DE",
                                "name": "Test Mutant",
                                "template": "t1",
                            }
                        ],
                    },
                    f,
                )
            inf_p = os.path.join(td, "eof.inf")
            with open(inf_p, "w", encoding="latin1", newline="") as f:
                f.write(
                    "[Version]\r\n"
                    "[Manufacturer]\r\n"
                    "%NV% = NVIDIA_Devices,NTamd64.10.0...17134\r\n"
                    "[NVIDIA_Devices.NTamd64.10.0...17134]\r\n"
                    "%D% = Section001, PCI\\VEN_10DE&DEV_249D\r\n"
                    "[Section001]\r\n"
                    "AddReg = nv_miscBase_addreg__01\r\n"
                    "[Strings]\r\n"
                    "D = \"Orig\"\r\n"
                    "[nv_miscBase_addreg__01]\r\n"
                    "HKR,,RM1457588,%REG_DWORD%,0"  # no trailing newline AND value 0!
                )
            inject.inject(inf_p, db_path=db_p)
            with open(inf_p, "r", encoding="latin1", newline="") as f:
                txt = f.read()
            self.assertIn("HKR,,RM1457588,%REG_DWORD%,0\r\nHKR,,RM1457588,%REG_DWORD%,1\r\n", txt)

        # 6. prepare_beta_showcase_and_meta refreshes component_sizes_mb without NameError
        with tempfile.TemporaryDirectory() as td:
            fake_repo = os.path.join(td, "repo")
            fake_unpack = os.path.join(td, "unpack")
            fake_cache = os.path.join(td, "cache")
            os.makedirs(os.path.join(fake_repo, "data"), exist_ok=True)
            os.makedirs(os.path.join(fake_unpack, "NVProfileInspector"), exist_ok=True)
            shutil.copy2(os.path.join(REPO_ROOT, "data", "build_profile.json"), os.path.join(fake_repo, "data", "build_profile.json"))
            with open(os.path.join(fake_repo, "data", "games_showcase.json"), "w", encoding="utf-8") as f:
                json.dump([], f)
            with open(os.path.join(fake_unpack, "NVProfileInspector", "blob.bin"), "wb") as f:
                f.write(b"x" * (3 * 1024 * 1024))
            beta_builder.prepare_beta_showcase_and_meta(
                fake_unpack,
                fake_repo,
                {"driver_version": "621.40", "component_sizes_mb": {"nvpi": 1}},
                fake_cache,
                offline=True,
            )
            with open(os.path.join(fake_unpack, "Showcase", "package_meta.json"), "r", encoding="utf-8") as f:
                pm = json.load(f)
            self.assertGreaterEqual(pm["component_sizes_mb"]["nvpi"], 3)

    def test_stage1_build_contracts_and_6digit_os_sections(self):
        self.assertEqual(inject._os_build_from_section("nvidia_devices.ntamd64.10.0...26100.1"), 26100)
        self.assertEqual(inject._os_build_from_section("nvidia_devices.ntamd64.10.0...28000"), 28000)

        with tempfile.TemporaryDirectory() as td:
            disp = os.path.join(td, "Display.Driver")
            physx = os.path.join(td, "PhysX")
            os.makedirs(disp, exist_ok=True)
            os.makedirs(physx, exist_ok=True)
            with open(os.path.join(disp, "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi version="640.00"></nvi>')
            with open(os.path.join(disp, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\r\nCatalogFile = nv_future.cat\r\n"
                    "[DestinationDirs]\r\nnv_sys32_copy = 11\r\n"
                    "[nv_sys32_copy]\r\nnv_new_runtime.dll\r\nnvfuture.pb\r\n"
                )
            with open(os.path.join(physx, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><strings><string name="version" value="10.0.1"/></strings>'
                    '<phases><standard phase="copyFiles">'
                    '<copyFile source="f\\PhysX64.dll" target="${{InstallLocation}}\\Bin64\\PhysX64.dll"/>'
                    '</standard></phases></nvi>'
                )
            prof = beta_builder.load_build_profile(REPO_ROOT)
            meta = beta_builder.extract_package_versions(td, "640.00.exe", prof)
            self.assertEqual(meta["display_inf"], "nv_dispi.inf")
            self.assertEqual(meta["catalog_file"], "nv_future.cat")
            self.assertEqual(meta["display_verify_files"], ["nv_new_runtime.dll", "nvfuture.pb"])

            beta_builder.generate_physx_manifest(td, prof)
            with open(os.path.join(physx, "physx_manifest.json"), encoding="utf-8") as mf:
                pm = json.load(mf)
            self.assertEqual(pm["confirm_files"], ["Bin64\\PhysX64.dll"])

    def test_stage2_split_modules_engine_cache_and_v12_pack(self):
        # 1. 2-char extensions (.pb/.so) produce both .pb_ and .p_ compressed variants
        pb_vars = prune.compressed_variants("nvinfo.pb")
        self.assertIn("nvinfo.pb_", pb_vars)
        self.assertIn("nvinfo.p_", pb_vars)
        self.assertEqual(prune.compressed_variants("nvapi64.dll"), {"nvapi64.dl_", "nvapi64.dll_"})

        # 2. Honest offline signing skips TSA /tr servers
        with mock.patch("signing.subprocess.run") as run_mock:
            run_mock.return_value = mock.Mock(returncode=0, stdout="", stderr="")
            signing.sign_with_timestamp("signtool.exe", "cert.pfx", "1234", "target.exe", offline=True)
            cmd = run_mock.call_args[0][0]
            self.assertNotIn("/tr", cmd)
            self.assertIn("/fd", cmd)

        # 3. Rust engine content-hash caching & prebuilt override reuse without calling cargo
        with tempfile.TemporaryDirectory() as td:
            cache_dir = os.path.join(td, "cache")
            h = rust_build.compute_engine_source_hash(REPO_ROOT)
            self.assertEqual(len(h), 16)
            cached_bin = os.path.join(cache_dir, "engine", h, "setup.exe")
            os.makedirs(os.path.dirname(cached_bin), exist_ok=True)
            with open(cached_bin, "wb") as f:
                f.write(b"MZ_CACHED_SETUP")
            with mock.patch("rust_build.subprocess.run") as run_mock:
                picked = rust_build.resolve_rust_binary(
                    REPO_ROOT, "open_franken_setup", "setup.exe", "setup_rust", cache_dir=cache_dir
                )
                run_mock.assert_not_called()
            self.assertEqual(picked, cached_bin)

            prebuilt_dir = os.path.join(td, "prebuilt")
            os.makedirs(prebuilt_dir, exist_ok=True)
            pb_exe = os.path.join(prebuilt_dir, "sfx_stub.exe")
            with open(pb_exe, "wb") as f:
                f.write(b"MZ_PREBUILT")
            picked_pb = rust_build.resolve_rust_binary(
                REPO_ROOT, "open_franken_sfx", "sfx_stub.exe", "sfx_rust", prebuilt_engine_dir=prebuilt_dir
            )
            self.assertEqual(picked_pb, pb_exe)

        # 4. V12+ RLE pack exists & encodes empty/non-empty runs cleanly
        v12_path = os.path.join(REPO_ROOT, "data", "showcase_v12.bin")
        self.assertTrue(os.path.isfile(v12_path))
        raw = bytearray([0] * 12 + [120, 80, 40, 200, 10, 0x3F])
        rle = pack_showcase_v12.encode_cells_rle(bytes(raw), 3, 1)
        self.assertEqual(rle[0], 1)  # 2 empty cells -> tag 1
        self.assertEqual(rle[1], 128)  # 1 literal cell -> tag 128

    def test_stage3_vhd_verify_and_cli_helpers(self):
        # 1. Guest batch generator produces unattended --silent --dry-run / --live scripts
        dry_cmd = vhd_verify.build_guest_verify_cmd("OFD.exe", mode="dry-run")
        self.assertIn("--silent --lang=en --dry-run", dry_cmd)
        self.assertIn("vhd_verify_report.txt", dry_cmd)

        live_cmd = vhd_verify.build_guest_verify_cmd("OFD.exe", mode="live", uninstall_after=True)
        self.assertIn("--silent --lang=en --clean", live_cmd)
        self.assertIn("enabledelayedexpansion", live_cmd)
        self.assertIn("UNINSTALL_EXIT=!URC!", live_cmd)

        # 2. Structural SFX overlay parser ignores fake .rdata markers before pe_end and checks overlay after pe_end
        with tempfile.TemporaryDirectory() as td:
            fake_sfx = os.path.join(td, "fake_sfx.exe")
            pe_hdr = bytearray(0x200)
            pe_hdr[0:2] = b"MZ"
            struct.pack_into("<I", pe_hdr, 0x3C, 0x80)
            pe_hdr[0x80:0x84] = b"PE\x00\x00"
            struct.pack_into("<H", pe_hdr, 0x80 + 6, 1)  # 1 section
            struct.pack_into("<H", pe_hdr, 0x80 + 20, 0xF0)  # opt size
            sec_off = 0x80 + 24 + 0xF0
            # .rdata at file offset 0x200, size 0x100 => pe_end = 0x300
            struct.pack_into("<8sIIII", pe_hdr, sec_off, b".rdata\x00\x00", 0x100, 0x1000, 0x100, 0x200)
            rdata = bytearray(0x100)
            fake_in_rdata = b";!@OFD@!1 fake in rdata ;!@OFD_END@!"
            rdata[: len(fake_in_rdata)] = fake_in_rdata
            real_overlay = b";!@OFD@!1\r\nversion=640.00\r\ninstall_dir=%SystemDrive%\\OFD\r\n;!@OFD_END@!\r\n7z\xbc\xaf'\x1cDUMMY"
            with open(fake_sfx, "wb") as f:
                f.write(pe_hdr + rdata + real_overlay)
            info = vhd_verify.verify_sfx_overlay_structure(fake_sfx)
            self.assertEqual(info["pe_end"], 0x300)
            self.assertIn("version=640.00", info["meta"])
            self.assertNotIn("fake in rdata", info["meta"])
            self.assertGreater(info["archive_offset"], 0x300)

        # 3. Admin guard + mocked diskpart rollback recreates delta cleanly
        with mock.patch("vhd_verify.is_admin", return_value=False):
            with self.assertRaises(PermissionError):
                vhd_verify.rollback_vhd("win11")
        with tempfile.TemporaryDirectory() as td:
            clean = os.path.join(td, "Clean.vhd")
            delta = os.path.join(td, "Delta.vhd")
            with open(clean, "wb") as f:
                f.write(b"VHD_PARENT")
            with open(delta, "wb") as f:
                f.write(b"OLD_DELTA")
            with mock.patch("vhd_verify.is_admin", return_value=True), mock.patch("vhd_verify._run_diskpart") as dp:
                res = vhd_verify.rollback_vhd("win11", vhd=delta, clean_vhd=clean)
                self.assertEqual(res, delta)
                self.assertFalse(os.path.exists(delta))
                self.assertIn(f'create vdisk file="{delta}" parent="{clean}"', dp.call_args[0][0])

    def test_stage3_5_diff_driver_infverif_nvcpl_delay_and_locale_priority(self):
        # 1. Locale priority in _collect_zip_members: root > en-US > nested other locale
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w") as zf:
            zf.writestr("de-DE/nvcpluir.dll", b"DE")
            zf.writestr("en-US/nvcpluir.dll", b"EN")
            zf.writestr("es-ES/nvcplui.exe", b"ES")
            zf.writestr("nvcplui.exe", b"ROOT")
        buf.seek(0)
        with zipfile.ZipFile(buf, "r") as zf:
            fmap = nvcpl_pkg._collect_zip_members(zf)
        self.assertEqual(fmap["nvcplui.exe"], b"ROOT")
        self.assertEqual(fmap["nvcpluir.dll"], b"EN")

        # 2. PE DELAY_IMPORT parser extracts delayed DLL import alongside standard imports
        pe_buf = bytearray(0x600)
        pe_buf[0:2] = b"MZ"
        struct.pack_into("<I", pe_buf, 0x3C, 0x80)
        pe_buf[0x80:0x84] = b"PE\x00\x00"
        struct.pack_into("<H", pe_buf, 0x80 + 6, 1)  # 1 section
        struct.pack_into("<H", pe_buf, 0x80 + 20, 0xF0)  # opt header size (PE32+ = 240)
        opt = 0x80 + 24
        struct.pack_into("<H", pe_buf, opt, 0x20B)  # PE32+
        struct.pack_into("<Q", pe_buf, opt + 24, 0x140000000)
        struct.pack_into("<I", pe_buf, opt + 108, 16)
        struct.pack_into("<II", pe_buf, opt + 112 + 13 * 8, 0x1000, 64)  # DELAY_IMPORT @ RVA 0x1000
        sec = opt + 0xF0
        struct.pack_into("<8sIIII", pe_buf, sec, b".rdata\x00\x00", 0x400, 0x1000, 0x400, 0x200)
        # Write 1 ImgDelayDescr (rvaBased=1, dllNameRVA=0x1040) at file offset 0x200
        struct.pack_into("<8I", pe_buf, 0x200, 1, 0x1040, 0, 0, 0, 0, 0, 0)
        pe_buf[0x240:0x240 + 13] = b"CustomDly.dll"
        self.assertIn("customdly.dll", nvcpl_pkg.read_pe_imports(bytes(pe_buf)))

        # 3. Smoke check detects dangling AddReg / RegisterDlls / AddService references
        with tempfile.TemporaryDirectory() as td:
            inf_p = os.path.join(td, "bad.inf")
            with open(inf_p, "w", encoding="utf-8") as f:
                f.write("[Version]\nSignature=$WINDOWS NT$\n[Sec]\nAddReg=MissingRegSec\n")
            with self.assertRaises(RuntimeError) as ctx:
                smoke_check._verify_inf_source_files_exist(td, inf_p)
            self.assertIn("AddReg=missingregsec", str(ctx.exception))

            inf_svc = os.path.join(td, "bad_svc.inf")
            with open(inf_svc, "w", encoding="utf-8") as f:
                f.write("[Version]\nSignature=$WINDOWS NT$\n[Sec.Services]\nAddService=nvsvc,2,MissingSvcSec\n")
            with self.assertRaises(RuntimeError) as ctx2:
                smoke_check._verify_inf_source_files_exist(td, inf_svc)
            self.assertIn("AddService -> [missingsvcsec]", str(ctx2.exception))

            with open(os.path.join(td, "good.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\nSignature=$WINDOWS NT$\n")
            with mock.patch("smoke_check.subprocess.run") as rmock:
                rmock.return_value = mock.Mock(returncode=0, stdout="", stderr="")
                checked = smoke_check.run_infverif_check(td, "C:\\WDK\\infverif.exe")
                self.assertEqual(checked, 3)

        # 4. diff_driver structural snapshot & fail-closed breaking diff
        with tempfile.TemporaryDirectory() as td:
            disp = os.path.join(td, "Display.Driver")
            physx = os.path.join(td, "PhysX")
            os.makedirs(disp, exist_ok=True)
            os.makedirs(physx, exist_ok=True)
            with open(os.path.join(disp, "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><strings><string name="version" value="621.40"/></strings><phases><custom phase="install"/></phases></nvi>')
            with open(os.path.join(disp, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write("[Manufacturer]\n%NVIDIA% = NVIDIA_Devices,NTamd64.10.0...17134\n[DestinationDirs]\nDefaultDestDir=11\n")
            with open(os.path.join(physx, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><standard phase="copyFiles"><copyFile source="a\\b.dll" target="${{InstallLocation}}\\b.dll"/></standard></phases></nvi>')

            prof = beta_builder.load_build_profile(REPO_ROOT)
            snap1 = diff_driver.capture_driver_snapshot(td, prof)
            self.assertEqual(snap1["driver_version"], "621.40")
            self.assertEqual(snap1["physx"]["confirm_targets"], ["b.dll"])
            self.assertEqual(diff_driver.diff_driver_snapshots(snap1, snap1)["breaking"], [])

            with open(os.path.join(disp, "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><strings><string name="version" value="640.00"/></strings><phases><custom phase="install"/><custom phase="newTelemetrySpy"/></phases></nvi>')
            snap2 = diff_driver.capture_driver_snapshot(td, prof)
            rep = diff_driver.diff_driver_snapshots(snap1, snap2)
            self.assertTrue(any("newTelemetrySpy" in b for b in rep["breaking"]))


if __name__ == "__main__":
    unittest.main()
