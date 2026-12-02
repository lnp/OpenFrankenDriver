"""Offline synthetic fixture unit tests for scripts/ (inf_utils, inject, build, smoke_check, release)."""

import argparse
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
TOOLS_DIR = os.path.join(REPO_ROOT, "tools")
for _d in (SCRIPTS_DIR, TOOLS_DIR):
    if _d not in sys.path:
        sys.path.insert(0, _d)

import audit_guards
import build
import inf_utils
import inject
import nvcpl_pkg
import pack_showcase_v12
import physx_pkg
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

            dd_dir = os.path.join(td, "Display.Driver")
            os.makedirs(dd_dir, exist_ok=True)
            with open(os.path.join(dd_dir, "sibling.inf"), "w", encoding="latin1") as sf:
                sf.write("[Version]\nSignature=$WINDOWS NT$\n")
            inf_ok = os.path.join(dd_dir, "nv_dispi.inf")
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
                    "HKR,,RM1457588,%REG_DWORD%,0\n"
                    "[nv_miscBase_addreg__02]\n"
                    "HKR,,B,%REG_DWORD%,0\n"
                )
            rep = inject.inject(inf_ok, db_path=db_path, dry_run=False)
            self.assertEqual(rep["rm_sections"], ["nv_miscbase_addreg__01", "nv_miscbase_addreg__02"])
            out_injected = "".join(inf_utils.read_inf_lines_auto(inf_ok)[0])
            self.assertEqual(out_injected.count("HKR,,RM1457588,%REG_DWORD%,1"), 2)
            self.assertNotIn("RM1457588,%REG_DWORD%,0", out_injected)

            # CopyINF removal now runs in single-pass prune_display_driver
            prof = build.load_build_profile(REPO_ROOT)
            prune.prune_display_driver(td, prof, strip_wsl=True, strip_oem_infs=False, display_inf="nv_dispi.inf")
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
                    b"[nv_miscBase_addreg__01]\r\n"
                    b"HKR,,A,%REG_DWORD%,0\r\n"
                )
            with self.assertRaises(RuntimeError):
                inject.inject(inf_mfg, db_path=db_path, dry_run=True)


class TestBetaBuilderAndBuild(unittest.TestCase):
    def setUp(self):
        self.profile = build.load_build_profile(REPO_ROOT)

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

            prune.prune_display_driver(td, self.profile, strip_wsl=True, strip_oem_infs=False)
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
            smoke_check._verify_inf_source_files_exist(td, good_inf)

            bad_inf = os.path.join(td, "bad.inf")
            with open(bad_inf, "w", encoding="latin1") as f:
                f.write("[DefaultInstall]\nCopyFiles = @missing.dll\n[SourceDisksFiles]\n")
            with self.assertRaises(RuntimeError):
                smoke_check._verify_inf_source_files_exist(td, bad_inf)

            missing_sec_inf = os.path.join(td, "missing_sec.inf")
            with open(missing_sec_inf, "w", encoding="latin1") as f:
                f.write("[DefaultInstall]\nCopyFiles = NonExistentCopySection\n[SourceDisksFiles]\n")
            with self.assertRaises(RuntimeError):
                smoke_check._verify_inf_source_files_exist(td, missing_sec_inf)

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
            ver, bld, x64, x86 = audit_guards.parse_msvcrt_metadata(td, self.profile)
            self.assertEqual((ver, bld, x64, x86), ("14.44", 35100, "vcr64.exe", "vcr86.exe"))

            with open(os.path.join(ph_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><strings><string name="version" value="9.30.0001"/></strings>'
                    '<phases><custom phase="uninstallOldMSI"/>'
                    '<standard phase="copyFiles"><copyFile source="a.dll" target="${{InstallLocation}}\\Common\\a.dll"/></standard>'
                    '<standard phase="addRegistries64"><addRegistry keyName="${{NvidiaSoftwareKey}}\\K" valueName="V" type="REG_SZ" value="1"/></standard>'
                    '<standard phase="AddEnvSettings"><addPath target="${{InstallLocation}}\\Common"/></standard></phases></nvi>'
                )
            physx_pkg.generate_physx_manifest(td, self.profile)
            with open(os.path.join(ph_dir, "physx_manifest.json"), "r", encoding="utf-8") as f:
                pm = json.load(f)
            self.assertEqual(pm["version"], "9.30.0001")
            self.assertEqual(pm["copy_files"][0]["target"], "Common\\a.dll")
            self.assertEqual(pm["registries"][0]["view"], "x64")

            # Unknown active PhysX.nvi phases trigger Phase Guard and fail parse_physx_nvi, while deleted DisplayDriver.nvi is skipped
            with open(os.path.join(dd_dir, "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="NewFutureTelemetryPhase" action="spy"/></phases></nvi>')
            with open(os.path.join(ph_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="NewFuturePhysxPhase"/></phases></nvi>')
            unknown = audit_guards.check_nvi_phases_guard(td, self.profile)
            self.assertEqual(sorted(unknown), [("PhysX/PhysX.nvi", ["NewFuturePhysxPhase"])])
            with self.assertRaises(RuntimeError) as ctx_phx_custom:
                physx_pkg.parse_physx_nvi(os.path.join(ph_dir, "PhysX.nvi"), profile=self.profile)
            self.assertIn("NewFuturePhysxPhase", str(ctx_phx_custom.exception))
            with open(os.path.join(ph_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><standard phase="unsupportedPhysxAction"/></phases></nvi>')
            with self.assertRaises(RuntimeError) as ctx_phx_std:
                physx_pkg.parse_physx_nvi(os.path.join(ph_dir, "PhysX.nvi"), profile=self.profile)
            self.assertIn("unsupportedPhysxAction", str(ctx_phx_std.exception))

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
            cols = audit_guards.find_mutant_oem_collisions(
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
            self.assertIn("<!--OFD:OTHER_GPUS-->and 4 other<!--/OFD:OTHER_GPUS-->", rd_en)
            self.assertIn("~610–640 MiB", rd_en)

            # Marker sync works even when surrounding prose (e.g., chip list) changes
            with open(os.path.join(td, "README_EN.md"), "w", encoding="utf-8") as f:
                f.write(rd_en.replace("GB20x/AD106/GA104/GA106/TU106", "GB30x/GB20x/AD106"))
            ch_prose, _ = sync_release_docs.sync_all(repo_dir=td, version="625.10", size_bytes=850 * 1024 * 1024, check=True)
            self.assertNotIn("README_EN.md", ch_prose)

            again, _ = sync_release_docs.sync_all(
                repo_dir=td,
                version="625.10",
                size_bytes=850 * 1024 * 1024,
                check=True,
            )
            self.assertEqual(again, [])

            # Without built EXE on disk, load_ssot keeps README sizes instead of falling back to stale constants
            clean_check, clean_ssot = sync_release_docs.sync_all(repo_dir=td, check=True)
            self.assertEqual(clean_check, [])
            self.assertEqual(clean_ssot["size_mib"], 850)

    def test_load_ssot_ignores_external_release_json_and_updates_v2_download_url(self):
        with tempfile.TemporaryDirectory() as outer:
            repo_dir = os.path.join(outer, "repo")
            for d in ("data", "docs", "assets"):
                os.makedirs(os.path.join(repo_dir, d), exist_ok=True)
            shutil.copy2(os.path.join(REPO_ROOT, "data", "devices.json"), os.path.join(repo_dir, "data", "devices.json"))
            shutil.copy2(os.path.join(REPO_ROOT, "data", "games_showcase.json"), os.path.join(repo_dir, "data", "games_showcase.json"))
            shutil.copy2(os.path.join(REPO_ROOT, "data", "build_profile.json"), os.path.join(repo_dir, "data", "build_profile.json"))
            shutil.copy2(os.path.join(REPO_ROOT, "README.md"), os.path.join(repo_dir, "README.md"))
            shutil.copy2(os.path.join(REPO_ROOT, "README_EN.md"), os.path.join(repo_dir, "README_EN.md"))

            with open(os.path.join(outer, "OpenFrankenDriver_v2_Beta_699.99.exe.release.json"), "w", encoding="utf-8") as f:
                json.dump({"version": "699.99", "size_bytes": 999_000_000}, f)
            ssot = sync_release_docs.load_ssot(repo_dir=repo_dir)
            self.assertNotEqual(ssot["version"], "699.99")

            sync_release_docs.sync_all(
                repo_dir=repo_dir,
                version="625.10",
                size_bytes=820 * 1024 * 1024,
                download_url="https://disk.yandex.ru/d/NEWV2LINK123",
                check=False,
            )
            with open(os.path.join(repo_dir, "README.md"), encoding="utf-8") as f:
                ru_txt = f.read()
            self.assertEqual(ru_txt.count("https://disk.yandex.ru/d/NEWV2LINK123"), 2)
            self.assertIn("https://disk.yandex.ru/d/Tr1OtMxW69En1Q", ru_txt)

            sync_release_docs.sync_all(
                repo_dir=repo_dir,
                version="625.10",
                size_bytes=820 * 1024 * 1024,
                v1_driver_ver="625.14",
                v1_ver="v1.1.2",
                v1_mib=830,
                v1_url="https://disk.yandex.ru/d/NEWV1LINK456",
                check=False,
            )
            with open(os.path.join(repo_dir, "README.md"), encoding="utf-8") as f:
                ru_v1_txt = f.read()
            with open(os.path.join(repo_dir, "assets", "btn_download_v1_ru.svg"), encoding="utf-8") as f:
                v1_svg = f.read()
            self.assertEqual(ru_v1_txt.count("https://disk.yandex.ru/d/NEWV2LINK123"), 2)
            self.assertIn("https://disk.yandex.ru/d/NEWV1LINK456", ru_v1_txt)
            self.assertIn("625.14 WHQL (v1.1.2 Stable)", ru_v1_txt)
            self.assertIn("СКАЧАТЬ 625.14 v1.1.2", v1_svg)
            self.assertIn("[v1 STABLE • 830 МиБ]", v1_svg)


def _create_minimal_smoke_pkg(
    td,
    profile,
    display_inf="nv_dispi.inf",
    catalog_file="nv_disp.cat",
    rm_value="1",
    include_msvcrt=False,
    extra_meta=None,
    physx_copy_files=None,
):
    """Seed minimal synthetic unpacked driver package structure for smoke_check/prune unit tests."""
    dirs = ["Display.Driver", "Display.NVCPL", "PhysX", "HDAudio", "NVProfileInspector", "FrankenDriver", "Showcase"]
    if include_msvcrt:
        dirs.append("MSVCRT")
    for d in dirs:
        os.makedirs(os.path.join(td, d), exist_ok=True)
    with open(os.path.join(td, "Display.Driver", display_inf), "w", encoding="utf-8") as f:
        f.write(
            f"[Version]\nCatalogFile = {catalog_file}\n"
            f"[Sec_AddReg]\nHKR,,RM1457588,%REG_DWORD%,{rm_value}\n; OpenFrankenDriver\n"
        )
    with open(os.path.join(td, "Display.Driver", catalog_file), "wb") as f:
        f.write(b"CAT")
    with open(os.path.join(td, "setup.exe"), "wb") as f:
        f.write(b"MZ")
    with open(os.path.join(td, "FrankenDriver", "FrankenDriver.cer"), "wb") as f:
        f.write(b"CER")
    with open(os.path.join(td, "HDAudio", "nvhda.inf"), "w", encoding="utf-8") as f:
        f.write("[Version]\n")
    with open(os.path.join(td, "PhysX", "physx_manifest.json"), "w", encoding="utf-8") as f:
        json.dump(
            {"version": "10.0", "registries": [{"view": "x64"}], "copy_files": list(physx_copy_files or [])},
            f,
        )
    meta_doc = {"driver_version": "650.00"}
    if extra_meta:
        meta_doc.update(extra_meta)
    with open(os.path.join(td, "Showcase", "package_meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta_doc, f)
    good_pe = _make_synthetic_pe(["KERNEL32.dll"])
    for nf in profile["nvcpl"]["files"]:
        with open(os.path.join(td, "Display.NVCPL", nf), "wb") as f:
            f.write(good_pe if nf.endswith((".exe", ".dll")) else b"txt")
    for npf in profile["nvpi"]["files"]:
        with open(os.path.join(td, "NVProfileInspector", npf), "wb") as f:
            f.write(b"nvpi")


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
    struct.pack_into("<H", buf, pe_off + 4, 0x8664)  # Machine: AMD64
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
            for d in ("Display.Driver", "MSVCRT", "PPC", "PhysX"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "MSVCRT", "MSVCRuntime_2019.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installMSVCRuntime_X64"/><custom phase="newWeirdPhase"/></phases></nvi>')
            with open(os.path.join(td, "PPC", "USBC.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installUSBCDriver"/></phases></nvi>')
            with open(os.path.join(td, "PhysX", "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><standard phase="copyFiles"/><custom phase="newPhysxPhase"/></phases></nvi>')
            # Ignored bloat folder NVI must NOT trigger phase guard
            os.makedirs(os.path.join(td, "NvApp"), exist_ok=True)
            with open(os.path.join(td, "NvApp", "App.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="ignoredBloatPhase"/></phases></nvi>')

            # DisplayDriver.nvi unknown phases and unlisted .nvi manifests both trigger Phase Guard
            os.makedirs(os.path.join(td, "Display.Driver"), exist_ok=True)
            os.makedirs(os.path.join(td, "HDAudio"), exist_ok=True)
            with open(os.path.join(td, "Display.Driver", "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="futureCosmeticPhase"/></phases></nvi>')
            with open(os.path.join(td, "HDAudio", "NewSpy.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><exe phase="installAudioDriver"/></phases></nvi>')

            profile = build.load_build_profile(REPO_ROOT)
            bad_phases = audit_guards.check_nvi_phases_guard(td, profile)
            self.assertEqual(
                sorted(bad_phases),
                sorted([
                    ("HDAudio/NewSpy.nvi", ["installAudioDriver"]),
                    ("MSVCRT/MSVCRuntime_2019.nvi", ["newWeirdPhase"]),
                    ("PhysX/PhysX.nvi", ["newPhysxPhase"]),
                ]),
            )

            plug_dir = os.path.join(td, "Display.Driver", "Display.NvContainer", "plugins", "LocalSystem")
            os.makedirs(plug_dir, exist_ok=True)
            with open(os.path.join(plug_dir, "NvXDCore.dll"), "wb") as f:
                f.write(b"ok")
            with open(os.path.join(plug_dir, "_nvtopps.dll"), "wb") as f:
                f.write(b"strip")
            with open(os.path.join(plug_dir, "MysteryNewPlugin.dll"), "wb") as f:
                f.write(b"new")
            kept_plugs = audit_guards.check_container_plugins_guard(td, profile)
            self.assertEqual(kept_plugs, ["LocalSystem/MysteryNewPlugin.dll", "LocalSystem/NvXDCore.dll"])
            self.assertEqual(audit_guards.find_unknown_container_plugins(kept_plugs, profile), ["LocalSystem/MysteryNewPlugin.dll"])
            os.makedirs(os.path.join(td, "NvFutureAI"), exist_ok=True)
            stripped_top, unknown_top = audit_guards.find_unknown_top_dirs(td, profile)
            self.assertEqual(unknown_top, ["NvFutureAI"])
            self.assertIn("NvFutureAI", stripped_top)
            self.assertNotIn("keep_container_plugins", profile.get("prune", {}))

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
            profile = build.load_build_profile(REPO_ROOT)
            with self.assertRaises(RuntimeError):
                physx_pkg.generate_physx_manifest(td, profile)

            with open(os.path.join(physx_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><standard phase="copyFiles"><exe name="evil.exe"/></standard></phases></nvi>')
            with self.assertRaises(RuntimeError) as ctx_tag:
                physx_pkg.generate_physx_manifest(td, profile)
            self.assertIn("Unsupported element <exe>", str(ctx_tag.exception))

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

            extracted = nvcpl_pkg.extract_nvcpl_files(td, nvcpl_dst, profile)
            self.assertIn("nvcplui.exe", extracted)
            self.assertTrue(os.path.isfile(os.path.join(nvcpl_dst, "nvcplui.exe")))

            missing_imp = nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": bad_pe, "nvcpluir.dll": b"stub"})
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

            profile = build.load_build_profile(REPO_ROOT)
            meta = build.extract_package_versions(td, "635.12-desktop.exe", profile, nvcpl_files=["nvcplui.exe"])
            self.assertEqual(meta["driver_version"], "635.12")
            self.assertEqual(meta["hdaudio_infs"], ["nvhda.inf", "nvhda_ext.inf"])
            self.assertEqual(meta["ppc_infs"], ["nvppc.inf"])
            self.assertNotIn("ppc_inf", meta)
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
            build.prepare_nvpi(unpack_dir, prof, cache_dir, offline=True)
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
        self.assertEqual(nvcpl_pkg.read_pe_imports(bytes(trunc_pe)), [])

        # 4. HDAudio/NewSpy.nvi must NOT inherit HDAudio whitelist by folder name
        with tempfile.TemporaryDirectory() as td:
            os.makedirs(os.path.join(td, "HDAudio"), exist_ok=True)
            with open(os.path.join(td, "HDAudio", "NewSpy.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installAudioDriver"/></phases></nvi>')
            prof = build.load_build_profile(REPO_ROOT)
            bad = audit_guards.check_nvi_phases_guard(td, prof)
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
            self.assertNotIn("RM1457588,%REG_DWORD%,0", txt)
            self.assertEqual(txt.count("HKR,,RM1457588,%REG_DWORD%,1"), 1)
            self.assertIn("[nv_miscBase_addreg__01]\r\nHKR,,RM1457588,%REG_DWORD%,1\r\n", txt)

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
                    "HKR,,Dummy,%REG_DWORD%,0"  # EOF without trailing newline
                )
            inject.inject(inf_p, db_path=db_p)
            with open(inf_p, "r", encoding="latin1", newline="") as f:
                txt2 = f.read()
            self.assertIn("HKR,,Dummy,%REG_DWORD%,0\r\nHKR,,RM1457588,%REG_DWORD%,1\r\n", txt2)

        # 6. prepare_beta_showcase_and_meta refreshes component_sizes_mb without NameError
        with tempfile.TemporaryDirectory() as td:
            fake_repo = os.path.join(td, "repo")
            fake_unpack = os.path.join(td, "unpack")
            os.makedirs(os.path.join(fake_repo, "data"), exist_ok=True)
            os.makedirs(os.path.join(fake_unpack, "NVProfileInspector"), exist_ok=True)
            shutil.copy2(os.path.join(REPO_ROOT, "data", "build_profile.json"), os.path.join(fake_repo, "data", "build_profile.json"))
            with open(os.path.join(fake_repo, "data", "games_showcase.json"), "w", encoding="utf-8") as f:
                json.dump([], f)
            with open(os.path.join(fake_unpack, "NVProfileInspector", "blob.bin"), "wb") as f:
                f.write(b"x" * (3 * 1024 * 1024))
            build.prepare_showcase_and_meta(
                fake_unpack,
                fake_repo,
                {"driver_version": "621.40", "component_sizes_mb": {"nvpi": 1}},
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
            prof = build.load_build_profile(REPO_ROOT)
            meta = build.extract_package_versions(td, "640.00.exe", prof)
            self.assertEqual(meta["display_inf"], "nv_dispi.inf")
            self.assertEqual(meta["catalog_file"], "nv_future.cat")
            self.assertEqual(meta["display_verify_files"], ["nv_new_runtime.dll", "nvfuture.pb"])
            for k in (
                "clean_processes",
                "clean_services",
                "ngx_model_subdirs",
                "dangling_root_devices",
                "inf_markers_display",
                "inf_markers_all",
            ):
                self.assertIn(k, meta)
                self.assertTrue(meta[k], f"Expected non-empty {k} in package_meta")

            physx_pkg.generate_physx_manifest(td, prof)
            with open(os.path.join(physx, "physx_manifest.json"), encoding="utf-8") as mf:
                pm = json.load(mf)
            self.assertEqual(pm["confirm_files"], ["Bin64\\PhysX64.dll"])

        # Dynamic non-nv_dispi.inf / non-nv_disp.cat flow works across discover + prune + smoke_check
        with tempfile.TemporaryDirectory() as td:
            prof = build.load_build_profile(REPO_ROOT)
            _create_minimal_smoke_pkg(td, prof, display_inf="nv_alt.inf", catalog_file="nv_alt.cat")
            disp = os.path.join(td, "Display.Driver")
            with open(os.path.join(disp, "oem_lap.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\n")

            d_inf, d_cat, _ = build.discover_display_inf_contracts(td, prof)
            self.assertEqual((d_inf, d_cat), ("nv_alt.inf", "nv_alt.cat"))
            prune.prune_display_driver(td, prof, strip_oem_infs=True, display_inf=d_inf)
            self.assertTrue(os.path.isfile(os.path.join(disp, "nv_alt.inf")))
            self.assertFalse(os.path.isfile(os.path.join(disp, "oem_lap.inf")))
            with mock.patch("smoke_check.subprocess.run") as rmock:
                rmock.return_value = mock.Mock(returncode=0, stdout="", stderr="")
                smoke_check.run_beta_smoke_check(td, "signtool.exe", prof, display_inf=d_inf, catalog_file=d_cat)
                verified_paths = [c[0][0][-1] for c in rmock.call_args_list]
                self.assertIn(os.path.join(disp, "nv_alt.cat"), verified_paths)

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
        # 1. Guest batch generator produces unattended live install -> verify-installed -> uninstall script
        live_cmd = vhd_verify.build_guest_verify_cmd("OFD.exe", uninstall_after=True)
        self.assertIn("--silent --lang=en --clean", live_cmd)
        self.assertIn("vhd_verify_report.txt", live_cmd)
        self.assertIn("--verify-installed --lang=en", live_cmd)
        self.assertIn("VERIFY_INSTALLED_EXIT=!VRC!", live_cmd)
        self.assertIn("enabledelayedexpansion", live_cmd)
        self.assertIn("UNINSTALL_EXIT=!URC!", live_cmd)
        self.assertIn('if not "!URC!"=="0" if not "!URC!"=="3010" set "RC=!URC!"', live_cmd)
        self.assertLess(live_cmd.index("--verify-installed"), live_cmd.index("--uninstall"))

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
            info = rust_build.verify_sfx_overlay_structure(fake_sfx)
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

    def test_stage3_5_infverif_nvcpl_delay_and_locale_priority(self):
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

        # Same-priority differing basename collision must fail loudly
        col_buf = io.BytesIO()
        with zipfile.ZipFile(col_buf, "w") as zf:
            zf.writestr("subA/nvcpluir.dll", b"A")
            zf.writestr("subB/nvcpluir.dll", b"B")
        col_buf.seek(0)
        with zipfile.ZipFile(col_buf, "r") as zf:
            with self.assertRaises(RuntimeError) as ctx_col:
                nvcpl_pkg._collect_zip_members(zf)
            self.assertIn("basename collision", str(ctx_col.exception))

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

        # 4. NVCPL extracts transitive DLL dependencies automatically without listing them in build_profile.json
        with tempfile.TemporaryDirectory() as td:
            nvcpl_src = os.path.join(td, "Display.Driver", "NVCPL")
            dst_nvcpl = os.path.join(td, "Display.NVCPL")
            os.makedirs(nvcpl_src, exist_ok=True)
            appx_p = os.path.join(nvcpl_src, "NVCPL_x64.msix")
            with zipfile.ZipFile(appx_p, "w") as zf:
                zf.writestr("nvcplui.exe", _make_synthetic_pe(["KERNEL32.dll", "NvSplitHelper.dll"]))
                zf.writestr("nvcpluir.dll", _make_synthetic_pe([]))
                zf.writestr("en-US/NvSplitHelper.dll", _make_synthetic_pe(["USER32.dll"]))
                zf.writestr("Assets/subA/Icon.png", b"A")
                zf.writestr("Assets/subB/Icon.png", b"B")
            prof = build.load_build_profile(REPO_ROOT)
            extracted = nvcpl_pkg.extract_nvcpl_files(td, dst_nvcpl, prof)
            self.assertIn("nvsplithelper.dll", extracted)
            self.assertTrue(os.path.isfile(os.path.join(dst_nvcpl, "nvsplithelper.dll")))
            self.assertEqual(
                nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["nv_host_leak.dll"])}),
                [("nvcplui.exe", "nv_host_leak.dll")],
            )

    def test_stage4_split_tables_nvcpl_filter_x64_and_showcase_parity(self):
        # 1. Split [Manufacturer] tables (GeForce vs Workstation) resolve templates cleanly across tables
        with tempfile.TemporaryDirectory() as td:
            db_path = os.path.join(td, "devices.json")
            with open(db_path, "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {
                            "ada": {"donor": "PCI\\VEN_10DE&DEV_2684"},
                            "turing": {"donor": "PCI\\VEN_10DE&DEV_1F08"},
                        },
                        "devices": [
                            {"key": "MUT_ADA", "template": "ada", "hwid": "PCI\\VEN_10DE&DEV_2820", "name": "Mutant Ada"},
                            {"key": "MUT_TUR", "template": "turing", "hwid": "PCI\\VEN_10DE&DEV_1F11", "name": "Mutant Turing"},
                        ],
                    },
                    f,
                )
            inf_p = os.path.join(td, "nv_dispi.inf")
            with open(inf_p, "w", encoding="utf-8") as f:
                f.write(
                    "[Manufacturer]\n"
                    "%NV% = TableA, NTamd64.10.0...17134\n"
                    "%NV% = TableB, NTamd64.10.0...17134\n"
                    "[TableA.NTamd64.10.0...17134]\n"
                    "%D1% = AdaSec, PCI\\VEN_10DE&DEV_2684\n"
                    "[TableB.NTamd64.10.0...17134]\n"
                    "%D2% = TurSec, PCI\\VEN_10DE&DEV_1F08\n"
                    "[AdaSec]\nAddReg = nv_miscBase_addreg__01\n"
                    "[TurSec]\nAddReg = nv_miscBase_addreg__02\n"
                    "[nv_miscBase_addreg__01]\nHKR,,A,%REG_DWORD%,0\n"
                    "[nv_miscBase_addreg__02]\nHKR,,B,%REG_DWORD%,0\n"
                )
            rep = inject.inject(inf_p, db_path=db_path, dry_run=False)
            self.assertEqual(rep["injected_tables"]["tablea.ntamd64.10.0...17134"], 1)
            self.assertEqual(rep["injected_tables"]["tableb.ntamd64.10.0...17134"], 1)

        # 2. _collect_zip_members with wanted_basenames ignores unrelated asset collisions, and non-x64 nvcplui.exe is rejected
        zbuf = io.BytesIO()
        with zipfile.ZipFile(zbuf, "w") as zf:
            zf.writestr("Assets/subA/Logo.png", b"A")
            zf.writestr("Assets/subB/Logo.png", b"B")
            zf.writestr("nvcplui.exe", b"EXE")
        zbuf.seek(0)
        with zipfile.ZipFile(zbuf, "r") as zf:
            fmap = nvcpl_pkg._collect_zip_members(zf, wanted_basenames={"nvcplui.exe"})
        self.assertEqual(list(fmap.keys()), ["nvcplui.exe"])

        x86_pe = bytearray(0x200)
        x86_pe[0:2] = b"MZ"
        struct.pack_into("<I", x86_pe, 0x3C, 0x80)
        x86_pe[0x80:0x84] = b"PE\x00\x00"
        struct.pack_into("<H", x86_pe, 0x80 + 4, 0x014C)  # x86, not AMD64 (0x8664)
        self.assertTrue(
            any("non-x64" in err for _, err in nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": bytes(x86_pe)}))
        )

        # 3. Prebuilt signed sfx_stub.exe must be rejected before appending overlay
        signed_pe = bytearray(0x200)
        signed_pe[0:2] = b"MZ"
        struct.pack_into("<I", signed_pe, 0x3C, 0x80)
        signed_pe[0x80:0x84] = b"PE\x00\x00"
        struct.pack_into("<H", signed_pe, 0x80 + 20, 0xF0)
        opt = 0x80 + 24
        struct.pack_into("<H", signed_pe, opt, 0x20B)
        struct.pack_into("<II", signed_pe, opt + 112 + 4 * 8, 0x200, 128)  # SECURITY DataDirectory
        self.assertTrue(rust_build._pe_has_authenticode_sig(bytes(signed_pe)))

        # 4. showcase_v12.bin packed items stay synchronized with games_showcase.json IDs
        with open(os.path.join(REPO_ROOT, "data", "games_showcase.json"), "r", encoding="utf-8") as f:
            gs_ids = {item["id"] for item in json.load(f)}
        with open(os.path.join(REPO_ROOT, "data", "showcase_v12.bin"), "rb") as f:
            bin_data = f.read()
        self.assertEqual(bin_data[:8], pack_showcase_v12.MAGIC)
        cnt = struct.unpack_from("<H", bin_data, 8)[0]
        self.assertEqual(cnt, len(gs_ids))

    def test_stage5_future_release_hardening_contracts(self):
        # 1. Pure DirId 13 DCH DestinationDirs yields empty display_verify_files (not stale nvinfo.pb defaults)
        with tempfile.TemporaryDirectory() as td:
            disp = os.path.join(td, "Display.Driver")
            os.makedirs(disp, exist_ok=True)
            with open(os.path.join(disp, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\nCatalogFile = nv_disp.cat\n[DestinationDirs]\nDefaultDestDir = 13\n")
            prof = build.load_build_profile(REPO_ROOT)
            _, _, verify_files = build.discover_display_inf_contracts(td, prof)
            self.assertEqual(verify_files, [])

        # 2. Multi-build partial OS override (28000 only Ada) + stock collision Error 43 RM1457588 enforcement
        with tempfile.TemporaryDirectory() as td:
            db_path = os.path.join(td, "devices.json")
            with open(db_path, "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {
                            "ada": {"donor": "PCI\\VEN_10DE&DEV_2684"},
                            "turing": {"donor": "PCI\\VEN_10DE&DEV_1F08"},
                        },
                        "devices": [
                            {"key": "MUT_ADA", "template": "ada", "hwid": "PCI\\VEN_10DE&DEV_2820", "name": "Mutant Ada"},
                            {"key": "MUT_TUR", "template": "turing", "hwid": "PCI\\VEN_10DE&DEV_1F11", "name": "Mutant Turing"},
                        ],
                    },
                    f,
                )
            inf_p = os.path.join(td, "nv_dispi.inf")
            with open(inf_p, "w", encoding="utf-8") as f:
                f.write(
                    "[Manufacturer]\n"
                    "%NV% = NVIDIA_Devices, NTamd64.10.0...17134, NTamd64.10.0...28000\n"
                    "[NVIDIA_Devices.NTamd64.10.0...17134]\n"
                    "%D1% = AdaSec, PCI\\VEN_10DE&DEV_2684\n"
                    "%D2% = TurSec, PCI\\VEN_10DE&DEV_1F08\n"
                    "%S1% = StockMutSec, PCI\\VEN_10DE&DEV_1F11\n"
                    "[NVIDIA_Devices.NTamd64.10.0...28000]\n"
                    "%D1% = AdaSec, PCI\\VEN_10DE&DEV_2684\n"
                    "[AdaSec]\nAddReg = nv_miscBase_addreg__01\n"
                    "[TurSec]\nAddReg = nv_miscBase_addreg__02\n"
                    "[StockMutSec]\nAddReg = nv_miscBase_addreg__09\n"
                    "[nv_miscBase_addreg__01]\nHKR,,A,%REG_DWORD%,0\n"
                    "[nv_miscBase_addreg__02]\nHKR,,B,%REG_DWORD%,0\n"
                    "[nv_miscBase_addreg__09]\nHKR,,C,%REG_DWORD%,0\n"
                )
            rep = inject.inject(inf_p, db_path=db_path, dry_run=False)
            self.assertEqual(rep["injected_tables"]["nvidia_devices.ntamd64.10.0...17134"], 1)
            self.assertEqual(rep["injected_tables"]["nvidia_devices.ntamd64.10.0...28000"], 1)
            self.assertIn("nv_miscbase_addreg__09", rep["rm_sections"])
            out_txt = "".join(inf_utils.read_inf_lines_auto(inf_p)[0])
            self.assertIn("StockMutSec", out_txt)
            self.assertEqual(out_txt.count("HKR,,RM1457588,%REG_DWORD%,1"), 2)

        # 3. prune_display_driver preserves active CopyINF sibling even when strip_oem_infs=True and strips .s_
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv, exist_ok=True)
            with open(os.path.join(drv, "nv_dispi.inf"), "w", encoding="latin1") as f:
                f.write("[Version]\nCopyINF = needed_ext.inf, nvpcf.inf\n")
            with open(os.path.join(drv, "needed_ext.inf"), "w", encoding="latin1") as f:
                f.write("[Version]\nCatalogFile = nv_disp.cat\n")
            with open(os.path.join(drv, "unused_oem.inf"), "w", encoding="latin1") as f:
                f.write("[Version]\n")
            with open(os.path.join(drv, "libcuda.s_"), "wb") as f:
                f.write(b"cab_so")
            prof = build.load_build_profile(REPO_ROOT)
            prune.prune_display_driver(td, prof, strip_wsl=True, strip_oem_infs=True, display_inf="nv_dispi.inf")
            self.assertTrue(os.path.isfile(os.path.join(drv, "needed_ext.inf")))
            self.assertFalse(os.path.isfile(os.path.join(drv, "unused_oem.inf")))
            self.assertFalse(os.path.isfile(os.path.join(drv, "libcuda.s_")))

        # 4. NVCPL PE allows d3d12.dll (modern Win system DLL) while still rejecting missing nv_private.dll
        ok_pe = _make_synthetic_pe(["D3D12.dll", "KERNEL32.dll"])
        bad_nv_pe = _make_synthetic_pe(["nv_private_sidecar.dll"])
        self.assertEqual(nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": ok_pe}), [])
        self.assertEqual(
            nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": bad_nv_pe}),
            [("nvcplui.exe", "nv_private_sidecar.dll")],
        )

        # 5. generate_security_catalog hashes expanded foo.dll without duplicate foo.dl_
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv, exist_ok=True)
            with open(os.path.join(drv, "nv_dispi.inf"), "w", encoding="latin1") as f:
                f.write("[Version]\nSignature=$WINDOWS NT$\n")
            with open(os.path.join(drv, "foo.dl_"), "wb") as f:
                f.write(b"comp")
            cdf_captured = {}

            def fake_run(cmd, **kwargs):
                exe = os.path.basename(cmd[0]).lower()
                if "expand" in exe:
                    with open(cmd[2], "wb") as out:
                        out.write(b"expanded")
                elif "makecat" in exe:
                    with open(os.path.join(drv, "nv_disp.cdf"), "r", encoding="utf-8") as cf:
                        cdf_captured["text"] = cf.read()
                return mock.Mock(returncode=0, stdout="", stderr="")

            with mock.patch("build.subprocess.run", side_effect=fake_run), mock.patch("signing.sign_with_timestamp"):
                build.generate_security_catalog(td, "makecat.exe", "signtool.exe", "a.pfx", "1234", offline=True)
            self.assertIn("<HASH>foo.dll=foo.dll", cdf_captured["text"])
            self.assertNotIn("foo.dl_", cdf_captured["text"])

        # 6. Smoke check validates MSVCRT referenced vc_redist files exist on disk
        with tempfile.TemporaryDirectory() as td:
            prof = build.load_build_profile(REPO_ROOT)
            _create_minimal_smoke_pkg(td, prof, include_msvcrt=True)
            with open(os.path.join(td, "MSVCRT", "MSVCRuntime.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><exe phase="install_x64" name="vc_redist.x64.exe"/><exe phase="install_x86" name="vc_redist.x86.exe"/></phases></nvi>')
            with mock.patch("smoke_check.subprocess.run") as rmock:
                rmock.return_value = mock.Mock(returncode=0, stdout="", stderr="")
                with self.assertRaises(RuntimeError) as ctx_vc:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("vc_redist.x64.exe", str(ctx_vc.exception))

    def test_stage2_625_contracts_and_smoke_hardening(self):
        prof = build.load_build_profile(REPO_ROOT)
        # 1. discover_display_inf_contracts ignores 11,<subdir> and VGPU sections
        with tempfile.TemporaryDirectory() as td:
            disp = os.path.join(td, "Display.Driver")
            os.makedirs(disp, exist_ok=True)
            with open(os.path.join(disp, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\nCatalogFile = nv_disp.cat\n"
                    "[DestinationDirs]\nDefaultDestDir = 13\n"
                    "nv_libcuda_copyfiles = 11,lxss\\lib\n"
                    "nv_system32_VGPU_copyfiles = 11\n"
                    "[nv_Inst]\nCopyFiles = nv_libcuda_copyfiles\n"
                    "[nv_libcuda_copyfiles]\nlibcuda.so\n"
                    "[nv_system32_VGPU_copyfiles]\nnvvgpu.dll\n"
                )
            _, _, verify_files = build.discover_display_inf_contracts(td, prof)
            self.assertEqual(verify_files, [])

        # 2. verify_nvcpl_pe_imports rejects non-x64 IAT-imported/code DLLs while allowing x86 datafile DLLs (e.g. nvImage.dll)
        x86_dll = bytearray(_make_synthetic_pe(["KERNEL32.dll"]))
        pe_off = struct.unpack_from("<I", x86_dll, 0x3C)[0]
        struct.pack_into("<H", x86_dll, pe_off + 4, 0x014C)
        imp_bad = nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["helper.dll"]), "helper.dll": bytes(x86_dll)})
        self.assertTrue(any(f == "helper.dll" and "non-x64" in err for f, err in imp_bad), imp_bad)
        self.assertEqual(
            nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["KERNEL32.dll"]), "nvImage.dll": bytes(x86_dll)}),
            [],
        )

        # 3. smoke_check reads custom VC++ exe name from package_meta.json (post-trim when .nvi is gone) and rejects missing PhysX files or RM=0
        with tempfile.TemporaryDirectory() as td:
            _create_minimal_smoke_pkg(
                td,
                prof,
                rm_value="0",
                include_msvcrt=True,
                extra_meta={"vcpp_x64_exe": "VC_redist_650.x64.exe", "vcpp_x86_exe": "VC_redist_650.x86.exe"},
                physx_copy_files=[{"source": "PhysXCore.dll", "target": "PhysXCore.dll"}],
            )
            with mock.patch("smoke_check.subprocess.run") as rmock:
                rmock.return_value = mock.Mock(returncode=0, stdout="", stderr="")
                with self.assertRaises(RuntimeError) as ctx_rm:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("RM1457588=1", str(ctx_rm.exception))

                with open(os.path.join(td, "Display.Driver", "nv_dispi.inf"), "w", encoding="utf-8") as f:
                    f.write("[Version]\nCatalogFile = nv_disp.cat\n[Sec]\nHKR,,RM1457588,%REG_DWORD%,1\n; OpenFrankenDriver\n")
                with self.assertRaises(RuntimeError) as ctx_vcpp:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("VC_redist_650.x64.exe", str(ctx_vcpp.exception))

                for vc in ("VC_redist_650.x64.exe", "VC_redist_650.x86.exe"):
                    with open(os.path.join(td, "MSVCRT", vc), "wb") as f:
                        f.write(b"MZ")
                with self.assertRaises(RuntimeError) as ctx_phx:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("PhysXCore.dll", str(ctx_phx.exception))

        # 4. signing.resolve_signing_certs rejects mismatched sibling .cer
        with tempfile.TemporaryDirectory() as td:
            pfx = os.path.join(td, "custom.pfx")
            cer = os.path.join(td, "custom.cer")
            with open(pfx, "wb") as f:
                f.write(b"pfx")
            with open(cer, "wb") as f:
                f.write(b"cer")
            with mock.patch("signing.subprocess.run") as srmock:
                srmock.return_value = mock.Mock(returncode=1, stdout="", stderr="Certificate thumbprint mismatch")
                with self.assertRaises(RuntimeError):
                    signing.resolve_signing_certs(td, pfx_arg=pfx, pfx_pass="1234")

    def test_stage1_inprocess_release_and_625_radar(self):
        prof = build.load_build_profile(REPO_ROOT)
        # 1. 625.xx+ radar: HDAudio/MSVCRT/PPC phases + container plugins + unknown stripped top dirs
        with tempfile.TemporaryDirectory() as td:
            plug_sub = os.path.join(td, "Display.Driver", "Display.NvContainer", "plugins", "LocalSystem")
            os.makedirs(plug_sub, exist_ok=True)
            for d in ("HDAudio", "MSVCRT", "PPC", "NewTelemetryRoot"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "HDAudio", "HDAudio.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><standard phase="unexpectedHdAudioPhase"/></phases></nvi>')
            with open(os.path.join(plug_sub, "NvNewFuturePlugin.dll"), "wb") as f:
                f.write(b"MZ")
            with open(os.path.join(plug_sub, "_DisplayDriverRAS.dll"), "wb") as f:
                f.write(b"MZ")

            unk_phases = audit_guards.check_nvi_phases_guard(td, prof)
            self.assertEqual(unk_phases, [("HDAudio/HDAudio.nvi", ["unexpectedHdAudioPhase"])])
            kept_plugs = audit_guards.check_container_plugins_guard(td, prof)
            self.assertEqual(kept_plugs, ["LocalSystem/NvNewFuturePlugin.dll"])
            self.assertEqual(
                audit_guards.find_unknown_container_plugins(kept_plugs, prof),
                ["LocalSystem/NvNewFuturePlugin.dll"],
            )
            stripped_tops, unk_tops = audit_guards.find_unknown_top_dirs(td, prof)
            self.assertIn("NewTelemetryRoot", stripped_tops)
            self.assertEqual(unk_tops, ["NewTelemetryRoot"])

        # 2. release.run_release invokes build.run_build in-process and runs headless smoke + docs check by default
        with tempfile.TemporaryDirectory() as td:
            nvidia_exe = os.path.join(td, "621.40-stock.exe")
            with open(nvidia_exe, "wb") as f:
                f.write(b"MZ")
            out_exe = os.path.join(td, "OpenFrankenDriver_v2_Beta_621.40.exe")
            with open(out_exe, "wb") as f:
                f.write(b"MZ" + b"\x00" * 100)
            pkg_meta = {
                "driver_version": "621.40",
                "display_inf": "nv_dispi.inf",
                "catalog_file": "nv_disp.cat",
                "nvcpl_required_files": ["nvcplui.exe"],
            }
            fake_7z_list = (
                "Path = setup.exe\n"
                "Path = Showcase\\package_meta.json\n"
                "Path = Display.Driver\\nv_dispi.inf\n"
                "Path = Display.Driver\\nv_disp.cat\n"
                "Path = FrankenDriver\\FrankenDriver.cer\n"
                "Path = Display.NVCPL\\nvcplui.exe\n"
                "Path = PhysX\\physx_manifest.json\n"
            )
            with mock.patch("release.inf_utils.find_seven_zip", return_value="7z.exe"), \
                 mock.patch("release.rust_build.is_engine_cached", return_value=False), \
                 mock.patch("release.build_mod.run_build", return_value={
                     "output_exe": out_exe, "driver_version": "621.40", "pkg_meta": pkg_meta, "cer_path": None
                 }) as m_build, \
                 mock.patch("release._run_step") as m_step, \
                 mock.patch("release.verify_sfx_overlay_structure", return_value={"archive_offset": 100}) if hasattr(release, "verify_sfx_overlay_structure") else mock.patch("release.rust_build.verify_sfx_overlay_structure", return_value={"archive_offset": 100}), \
                 mock.patch("release.subprocess.run", return_value=mock.Mock(returncode=0, stdout=fake_7z_list, stderr="")), \
                 mock.patch("release.smoke_check.run_local_headless") as m_headless, \
                 mock.patch("release.sync_release_docs.sync_all", return_value=([], 0)) as m_sync, \
                 mock.patch("release.sync_release_docs.load_ssot", return_value={"version": "621.40", "gpu_count": 72}):
                args = argparse.Namespace(
                    nvidia_exe=nvidia_exe, output=out_exe, work_dir=None, offline=True,
                    keep_wsl=False, keep_oem_infs=False, sync_docs=False, check_docs=False,
                    ignore_phase_guard=False, pfx=None, pfx_pass=None, seven_zip="7z.exe",
                    cache_dir=None, prebuilt_engine=None, rebuild_engine=False, infverif=None,
                    no_headless_smoke=False, full_verify=False,
                    full_extract_test=False, skip_tests=False, keep_work=False,
                )
                manifest_path, payload = release.run_release(args, repo_dir=REPO_ROOT)
                m_build.assert_called_once()
                m_headless.assert_called_once_with(built_sfx_exe=out_exe, seven_zip="7z.exe")
                m_sync.assert_called_once_with(repo_dir=REPO_ROOT, version="621.40", exe_path=out_exe, check=True)
                self.assertTrue(os.path.isfile(manifest_path))
                self.assertEqual(payload["driver_version"] if "driver_version" in payload else payload["version"], "621.40")
                self.assertEqual(m_step.call_count, 2)

                # Default release builds do NOT fail when docs/SVGs still point to the previous public release
                m_sync.return_value = (["README.md"], 1)
                args.no_headless_smoke = True
                args.skip_tests = True
                m_headless.reset_mock()
                release.run_release(args, repo_dir=REPO_ROOT)
                m_headless.assert_not_called()

                # Passing --check-docs strictly enforces doc sync
                args.check_docs = True
                with self.assertRaises(RuntimeError) as ctx:
                    release.run_release(args, repo_dir=REPO_ROOT)
                self.assertIn("out of sync", str(ctx.exception))

    def test_stage1_dir11_contracts_exclude_explicit_overrides(self):
        with tempfile.TemporaryDirectory() as td:
            disp_dir = os.path.join(td, "Display.Driver")
            os.makedirs(disp_dir, exist_ok=True)
            inf_path = os.path.join(disp_dir, "nv_dispi.inf")
            with open(inf_path, "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\n"
                    "CatalogFile = nv_disp.cat\n"
                    "[DestinationDirs]\n"
                    "DefaultDestDir = 11\n"
                    "nv_sys32_copy = 11\n"
                    "nv_ds_copy = 13\n"
                    "nv_lx_copy = 11,lxss\\lib\n"
                    "nv_vgpu_copy = 11\n"
                    "[nv_Inst.NTamd64]\n"
                    "CopyFiles = nv_sys32_copy, nv_implicit_copy, nv_ds_copy, nv_lx_copy, nv_vgpu_copy\n"
                    "[nv_sys32_copy]\n"
                    "nvcuda64.dll,,,0x100\n"
                    "[nv_implicit_copy]\n"
                    "nvopencl64.dll\n"
                    "[nv_ds_copy]\n"
                    "nvlddmkm.sys\n"
                    "[nv_lx_copy]\n"
                    "libcuda.so.1.1\n"
                    "[nv_vgpu_copy]\n"
                    "nvvgpu.dll\n"
                )
            test_prof = {
                "display_verify_files": [
                    "nvcuda64.dll",
                    "nvopencl64.dll",
                    "nvlddmkm.sys",
                    "libcuda.so.1.1",
                    "nvvgpu.dll",
                ]
            }
            disp_inf, cat_file, vfiles = build.discover_display_inf_contracts(td, test_prof)
            self.assertEqual(disp_inf, "nv_dispi.inf")
            self.assertEqual(cat_file, "nv_disp.cat")
            self.assertIn("nvcuda64.dll", vfiles)
            self.assertIn("nvopencl64.dll", vfiles)
            self.assertNotIn("nvlddmkm.sys", vfiles)
            self.assertNotIn("libcuda.so.1.1", vfiles)
            self.assertNotIn("nvvgpu.dll", vfiles)

    def test_stage2_future_branch_and_cleanup_contracts(self):
        # 1. inject.py ranks exact donor match over earlier prefix match within same OS build
        with tempfile.TemporaryDirectory() as td:
            inf_p = os.path.join(td, "split.inf")
            db_p = os.path.join(td, "devices.json")
            with open(db_p, "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {
                            "ampere": {"donor": r"PCI\VEN_10DE&DEV_2484&SUBSYS_999910DE", "fallbacks": []},
                        },
                        "devices": [
                            {
                                "key": "NV_AMP_TEST",
                                "template": "ampere",
                                "hwid": r"PCI\VEN_10DE&DEV_2484&SUBSYS_000110DE",
                                "name": "Test Ampere",
                            }
                        ],
                    },
                    f,
                )
            with open(inf_p, "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\nSignature=$WINDOWS NT$\n"
                    "[Manufacturer]\n"
                    "%NVIDIA_A% = Work,NTamd64.10.0...26200\n"
                    "%NVIDIA_A% = GeForce,NTamd64.10.0...26200\n"
                    "[Work.NTamd64.10.0...26200]\n"
                    "%D1% = WorkSec, PCI\\VEN_10DE&DEV_2484\n"
                    "[GeForce.NTamd64.10.0...26200]\n"
                    "%D2% = GeForceSec, PCI\\VEN_10DE&DEV_2484&SUBSYS_999910DE\n"
                    "[WorkSec]\nAddReg=nv_miscBase_addreg__01\n"
                    "[GeForceSec]\nAddReg=nv_miscBase_addreg__01\n"
                    "[nv_miscBase_addreg__01]\n"
                    "[Strings]\n"
                )
            inject.inject(inf_p, db_path=db_p)
            with open(inf_p, "r", encoding="utf-8") as f:
                txt = f.read()
            self.assertIn("%NV_AMP_TEST% = GeForceSec, PCI\\VEN_10DE&DEV_2484&SUBSYS_000110DE", txt)

        # 2. MSVCRT 64-bit-only NVI does not synthesize missing vc_redist.x86.exe
        with tempfile.TemporaryDirectory() as td:
            ms_dir = os.path.join(td, "MSVCRT")
            os.makedirs(ms_dir, exist_ok=True)
            with open(os.path.join(ms_dir, "MSVCRuntime_2025.nvi"), "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><properties><string name="MSVCRTVersion" value="14.50.36000.0"/></properties>'
                    '<phases><exe phase="installMSVCRuntime_X64" name="vc_redist.x64.exe"/></phases></nvi>'
                )
            prof = build.load_build_profile(REPO_ROOT)
            ver, bld, x64, x86 = audit_guards.parse_msvcrt_metadata(td, prof)
            self.assertEqual((ver, bld, x64, x86), ("14.50", 36000, "vc_redist.x64.exe", ""))

        # 3. PhysX.nvi <if> container elements are unwrapped cleanly
        with tempfile.TemporaryDirectory() as td:
            nvi_p = os.path.join(td, "PhysX.nvi")
            with open(nvi_p, "w", encoding="utf-8") as f:
                f.write(
                    '<nvi><strings><string name="version" value="9.31"/></strings>'
                    '<phases><if filter="ok"><standard phase="copyFiles">'
                    '<copyFile source="a.dll" target="${{InstallLocation}}\\a.dll"/>'
                    '</standard></if></phases></nvi>'
                )
            pm = physx_pkg.parse_physx_nvi(nvi_p)
            self.assertEqual(pm["copy_files"], [{"source": "a.dll", "target": "a.dll"}])

        # 4. NVCPL .msixbundle skips unnamed x86 inner package and allows new MSVC runtime DLLs
        def _min_pe(mach):
            b = bytearray(0xC0)
            b[0:2] = b"MZ"
            struct.pack_into("<I", b, 0x3C, 0x80)
            b[0x80:0x84] = b"PE\x00\x00"
            struct.pack_into("<H", b, 0x84, mach)
            return bytes(b)

        with tempfile.TemporaryDirectory() as td:
            nvcpl_src = os.path.join(td, "Display.Driver", "NVCPL")
            dst_nvcpl = os.path.join(td, "Display.NVCPL")
            os.makedirs(nvcpl_src, exist_ok=True)
            buf_x86 = io.BytesIO()
            with zipfile.ZipFile(buf_x86, "w") as z86:
                z86.writestr("nvcplui.exe", _min_pe(0x014C))
                z86.writestr("nvcpluir.dll", _min_pe(0x014C))
            buf_x64 = io.BytesIO()
            with zipfile.ZipFile(buf_x64, "w") as z64:
                z64.writestr("nvcplui.exe", _min_pe(0x8664))
                z64.writestr("nvcpluir.dll", _min_pe(0x8664))
            bundle_p = os.path.join(nvcpl_src, "NVCPL.msixbundle")
            with zipfile.ZipFile(bundle_p, "w") as zb:
                zb.writestr("01_alpha.msix", buf_x86.getvalue())
                zb.writestr("02_beta.msix", buf_x64.getvalue())
            prof = build.load_build_profile(REPO_ROOT)
            nvcpl_pkg.extract_nvcpl_files(td, dst_nvcpl, prof)
            with open(os.path.join(dst_nvcpl, "nvcplui.exe"), "rb") as nf:
                self.assertEqual(nvcpl_pkg._pe_machine(nf.read()), 0x8664)
            self.assertEqual(
                nvcpl_pkg.verify_nvcpl_pe_imports(
                    {"nvcplui.exe": _make_synthetic_pe(["msvcp140_2.dll", "vcruntime140_threads.dll"])}
                ),
                [],
            )

        # 5. signing omits /p when pfx_pass is empty; vhd_verify accepts 3010 before --verify-installed
        with mock.patch("signing.subprocess.run") as run_mock:
            run_mock.return_value = mock.Mock(returncode=0, stdout="", stderr="")
            signing.sign_with_timestamp("signtool.exe", "cert.pfx", "", "target.exe", offline=True)
            cmd = run_mock.call_args[0][0]
            self.assertNotIn("/p", cmd)
        cmd_bat = vhd_verify.build_guest_verify_cmd(uninstall_after=True)
        self.assertIn('if "%RC%"=="3010" set "INST_OK=1"', cmd_bat)
        self.assertIn('if not "!URC!"=="3010"', cmd_bat)

        # 6. Dynamic System32 DLL check + non-admin clear guard in smoke_check.run_local_headless
        if os.name == "nt":
            self.assertEqual(
                nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["wininet.dll"])}),
                [],
            )
            with mock.patch("smoke_check.ctypes.windll.shell32.IsUserAnAdmin", return_value=0):
                with self.assertRaises(PermissionError):
                    smoke_check.run_local_headless()


if __name__ == "__main__":
    unittest.main()
