"""Offline synthetic fixture unit tests for scripts/ (inf_utils, inject, beta_builder, build)."""

import json
import os
import shutil
import sys
import tempfile
import unittest
from unittest import mock

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPTS_DIR = os.path.join(REPO_ROOT, "scripts")
if SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, SCRIPTS_DIR)

import beta_builder
import build
import inf_utils
import inject
import sync_release_docs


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
            self.assertEqual(unknown, [("DisplayDriver.nvi", ["NewFutureTelemetryPhase"])])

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
            self.assertEqual(len(changed), 8)
            self.assertIn(os.path.join("data", "build_profile.json"), changed)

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


if __name__ == "__main__":
    unittest.main()
