"""INF parser, GPU database injection, and DIR11/AddReg/prune contract tests."""

import json
import os
import sys
import tempfile
import unittest

_TESTS_DIR = os.path.dirname(os.path.abspath(__file__))
if _TESTS_DIR not in sys.path:
    sys.path.insert(0, _TESTS_DIR)

from pipeline_helpers import (  # noqa: E402
    REPO_ROOT,
    build,
    inf_utils,
    inject,
    physx_pkg,
    prune,
    smoke_check,
)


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


    def test_stage1_wsl_addreg_prune_secondary_cat_protection_and_sdf_compressed(self):
        # 1. prune strips HKR,,UserModeDriverNameWsl,... AddReg directives and protects separate-catalog INF payloads
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv, exist_ok=True)
            with open(os.path.join(drv, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\nCatalogFile=nv_disp.cat\n"
                    "[SourceDisksFiles]\nlibnvwgf2umx.so = 1\nkeep.dll = 1\nfoo.dl_ = 1\n"
                    "[nv_AddReg]\n"
                    'HKR,,UserModeDriverNameWsl,%REG_MULTI_SZ%,"%13%\\libnvwgf2umx.so"\n'
                    'HKR,,UserModeDriverName,%REG_MULTI_SZ%,"%13%\\keep.dll"\n'
                )
            with open(os.path.join(drv, "nv_other.inf"), "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\nCatalogFile=nv_other.cat\n"
                    "[SourceDisksFiles]\nprotected_telemetry.dll = 1\n"
                )
            for fn in ("libnvwgf2umx.so", "keep.dll", "protected_telemetry.dll"):
                with open(os.path.join(drv, fn), "wb") as df:
                    df.write(b"x")
            prof = {"prune": {"remove_basenames": ["protected_telemetry.dll"]}}
            prune.prune_display_driver(td, prof, strip_wsl=True, strip_oem_infs=False, display_inf="nv_dispi.inf")
            self.assertFalse(os.path.exists(os.path.join(drv, "libnvwgf2umx.so")))
            self.assertTrue(os.path.exists(os.path.join(drv, "protected_telemetry.dll")))
            with open(os.path.join(drv, "nv_dispi.inf"), "r", encoding="utf-8") as f:
                inf_txt = f.read()
            self.assertNotIn("UserModeDriverNameWsl", inf_txt)
            self.assertIn("UserModeDriverName", inf_txt)

            # 2. _collect_sdf_decompressed_map must NOT turn foo.dl_ into foo.dl
            sdf_map = build._collect_sdf_decompressed_map(drv)
            self.assertEqual(build._decompressed_name_for("foo.dl_", sdf_map), "foo.dll")


    def test_stage1_bugfix_physx_arm64_uninstall_prune_comment_cont_and_dup_stock_rm(self):
        import tempfile
        with tempfile.TemporaryDirectory() as td:
            # 1. PhysX.nvi skips <if filter="arm64"> and when="uninstall"
            nvi_p = os.path.join(td, "PhysX.nvi")
            with open(nvi_p, "w", encoding="utf-8") as f:
                f.write("""<nvi version="1.0"><properties><string name="PhysXVersion" value="9.26"/></properties>
<phases>
  <if filter="arm64"><standard phase="copyFiles"><copyFile source="arm64.dll" target="${InstallLocation}\\arm64.dll"/></standard></if>
  <standard phase="copyFiles" when="uninstall"><copyFile source="uninst_only.dll" target="${InstallLocation}\\uninst_only.dll"/></standard>
  <standard phase="copyFiles"><copyFile source="x64.dll" target="${InstallLocation}\\x64.dll"/></standard>
</phases></nvi>""")
            parsed = physx_pkg.parse_physx_nvi(nvi_p, {"physx_default_upgrade_codes": []})
            self.assertEqual([c["source"] for c in parsed["copy_files"]], ["x64.dll"])

            # 2. prune.py preserves skip_continuation across comment lines inside UserModeDriverNameWsl multiline
            dd = os.path.join(td, "Display.Driver")
            os.makedirs(dd)
            with open(os.path.join(dd, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\r\nCatalogFile = nv_disp.cat\r\n"
                    "[nv_AddReg]\r\n"
                    "UserModeDriverNameWsl = \\\r\n; middle comment line\r\n  wsl_tail.so\r\n"
                    "[nv_copy]\r\n"
                    "CopyINF = \\\r\n; comment\r\n  nvppc.inf\r\n"
                    "[SourceDisksFiles]\r\n"
                    "keep.dll = 1\r\n"
                )
            prune.prune_display_driver(td, profile={"prune": {}})
            with open(os.path.join(dd, "nv_dispi.inf"), "r", encoding="utf-8") as f:
                pruned_txt = f.read()
            self.assertNotIn("wsl_tail.so", pruned_txt)
            self.assertNotIn("nvppc.inf", pruned_txt)

            # 3. inject.py patches RM1457588=1 in ALL duplicate stock sections for one HWID in same OS build
            dup_inf = os.path.join(td, "dup.inf")
            devs_json = os.path.join(td, "devices.json")
            with open(dup_inf, "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\r\n[Manufacturer]\r\n%NV% = NV_Dev,NTamd64.10.0...17134\r\n"
                    "[NV_Dev.NTamd64.10.0...17134]\r\n"
                    "%D1% = Sec_Work, PCI\\VEN_10DE&DEV_249D\r\n"
                    "%D1% = Sec_Game, PCI\\VEN_10DE&DEV_249D\r\n"
                    "[Sec_Work]\r\nAddReg = nv_miscBase_addreg__01\r\n"
                    "[Sec_Game]\r\nAddReg = nv_miscBase_addreg__02\r\n"
                    "[nv_miscBase_addreg__01]\r\nHKR,,Dummy,0x10001,1\r\n"
                    "[nv_miscBase_addreg__02]\r\nHKR,,Dummy,0x10001,1\r\n"
                    "[Strings]\r\nD1 = \"Donor\"\r\n"
                )
            with open(devs_json, "w", encoding="utf-8") as f:
                json.dump({
                    "schema_version": 2,
                    "templates": {"t1": {"donor": "PCI\\VEN_10DE&DEV_249D"}},
                    "devices": [{"key": "OFD_T1", "name": "Test Mutant", "hwid": "PCI\\VEN_10DE&DEV_249D", "template": "t1"}],
                }, f)
            inject.inject(dup_inf, db_path=devs_json, dry_run=False)
            with open(dup_inf, "r", encoding="utf-8") as f:
                inj_txt = f.read()
            self.assertEqual(inj_txt.count("RM1457588"), 2)

    def test_stage3_prune_section_cont_sigattr_transitive_copyinf_and_physx_if(self):
        with tempfile.TemporaryDirectory() as td:
            dd = os.path.join(td, "Display.Driver")
            os.makedirs(dd, exist_ok=True)
            with open(os.path.join(dd, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write(
                    "[Version]\r\nCatalogFile = nv_disp.cat\r\n"
                    "[nv_Inst]\r\nCopyINF = mid.inf\r\n"
                    "CopyFiles = @nvtelemetry64.dll\r\n"
                    "UserModeDriverNameWsl = \\\r\n\r\n"
                    "[KeepNextSection]\r\nKeepVal = 1\r\n"
                    "[SignatureAttributes]\r\nnvtelemetry64.dll = SignatureAttributes.DRM\r\nkeep.dll = SignatureAttributes.DRM\r\n"
                    "[SourceDisksFiles]\r\nkeep.dll = 1\r\nnvtelemetry64.dll = 1\r\n"
                )
            with open(os.path.join(dd, "mid.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\r\n[mid_Inst]\r\nCopyINF = leaf.inf\r\n")
            with open(os.path.join(dd, "leaf.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\r\n")
            with open(os.path.join(dd, "unrelated.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\r\n")
            with open(os.path.join(dd, "keep.dll"), "wb") as f:
                f.write(b"MZ")
            with open(os.path.join(dd, "nvtelemetry64.dll"), "wb") as f:
                f.write(b"MZ")

            prune.prune_display_driver(
                td,
                profile={"prune": {"remove_basenames": ["nvtelemetry64.dll"]}},
                strip_oem_infs=True,
                display_inf="nv_dispi.inf",
            )
            self.assertTrue(os.path.isfile(os.path.join(dd, "mid.inf")))
            self.assertTrue(os.path.isfile(os.path.join(dd, "leaf.inf")))
            self.assertFalse(os.path.isfile(os.path.join(dd, "unrelated.inf")))
            with open(os.path.join(dd, "nv_dispi.inf"), "r", encoding="utf-8") as f:
                txt = f.read()
            self.assertIn("[KeepNextSection]", txt)
            self.assertIn("KeepVal = 1", txt)
            self.assertIn("keep.dll = SignatureAttributes.DRM", txt)
            self.assertNotIn("nvtelemetry64.dll = SignatureAttributes.DRM", txt)

            # PhysX.nvi: property macro + root version + nested <if> inside <standard>
            px_nvi = os.path.join(td, "PhysX.nvi")
            with open(px_nvi, "w", encoding="utf-8") as f:
                f.write(
                    '<nvi version="9.27.0100">'
                    '<properties><string name="PropSrc" value="files\\PhysXCore.dll"/></properties>'
                    '<phases><standard phase="copyFiles">'
                    '<if filter="amd64"><copyFile source="${{PropSrc}}" target="${{InstallLocation}}\\PhysXCore.dll"/></if>'
                    '<if filter="arm64"><copyFile source="arm64.dll" target="${{InstallLocation}}\\arm64.dll"/></if>'
                    '</standard></phases></nvi>'
                )
            parsed = physx_pkg.parse_physx_nvi(px_nvi, profile={})
            self.assertEqual(parsed["version"], "9.27.0100")
            self.assertEqual(len(parsed["copy_files"]), 1)
            self.assertEqual(parsed["copy_files"][0]["source"], "files\\PhysXCore.dll")

            # PhysX.nvi: arm64 property macro skipped, x86/uninstall <if> skipped, trailing backslash target resolved
            px_nvi2 = os.path.join(td, "PhysX2.nvi")
            with open(px_nvi2, "w", encoding="utf-8") as f:
                f.write(
                    '<nvi version="9.28.0001">'
                    '<properties>'
                    '<if filter="arm64"><string name="SkipProp" value="${{MissingMacro}}"/></if>'
                    '<string name="CoreSrc" value="x64\\PhysXLoader.dll"/>'
                    '</properties>'
                    '<phases>'
                    '<if when="uninstall"><custom phase="removeOld"/></if>'
                    '<standard phase="copyFiles">'
                    '<if filter="x86"><copyFile source="x86.dll" target="${{InstallLocation}}\\x86.dll"/></if>'
                    '<copyFile source="${{CoreSrc}}" target="${{InstallLocation}}\\Common\\"/>'
                    '</standard></phases></nvi>'
                )
            parsed2 = physx_pkg.parse_physx_nvi(px_nvi2, profile={})
            self.assertEqual(len(parsed2["copy_files"]), 1)
            self.assertEqual(parsed2["copy_files"][0]["target"], "Common\\PhysXLoader.dll")

            # inject._find_sec_rm_addregs traverses OS-decorated sub-sections (.NTamd64.10.0...26200)
            secs = {
                "sec_inst": ["Needs = Base_Inc"],
                "base_inc.ntamd64.10.0...26200": ["AddReg = Custom_RM_Reg"],
                "custom_rm_reg": ["HKR,,RM1457588,0x00010001,1"],
            }
            rm_secs = inject._find_sec_rm_addregs("sec_inst", secs)
            self.assertIn("custom_rm_reg", rm_secs)

    def test_preloaded_inject_and_validate_sdf_map_parity(self):
        with open(os.path.join(REPO_ROOT, "data", "devices.json"), "r", encoding="utf-8") as df:
            donors = list(dict.fromkeys(v["donor"] for v in json.load(df)["templates"].values()))
        donor_lines = "\r\n".join(f"%D{i}% = AdaSec, {h}" for i, h in enumerate(donors))
        donor_strs = "\r\n".join(f'D{i} = "Donor{i}"' for i in range(len(donors)))
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv, exist_ok=True)
            inf_text = (
                "[Version]\r\n"
                "CatalogFile = nv_disp.cat\r\n"
                "DriverVer = 03/01/2026,32.0.16.2147\r\n"
                "[SourceDisksFiles]\r\n"
                "nvapi64.dll = 1\r\n"
                "foo.dl_ = 1\r\n"
                "[Manufacturer]\r\n%NV% = NVIDIA_Devices, NTamd64.10.0...17134\r\n"
                f"[NVIDIA_Devices.NTamd64.10.0...17134]\r\n{donor_lines}\r\n"
                "[AdaSec]\r\nAddReg = nv_miscBase_addreg__01\r\n"
                "[nv_miscBase_addreg__01]\r\nHKR,,Dummy,%REG_DWORD%,0\r\n"
                f"[Strings]\r\nNV = \"NVIDIA\"\r\n{donor_strs}\r\n"
            )
            src_inf = os.path.join(drv, "nv_dispi.inf")
            with open(src_inf, "w", encoding="utf-8") as f:
                f.write(inf_text)
            with open(os.path.join(drv, "nvapi64.dll"), "wb") as f:
                f.write(b"MZ")
            with open(os.path.join(drv, "foo.dl_"), "wb") as f:
                f.write(b"MZ")

            contracts, cached = build._discover_display_inf_contracts_with_cache(td, {})
            self.assertEqual(contracts[0], "nv_dispi.inf")
            self.assertIsNotNone(cached)
            self.assertEqual(build._infer_version_from_sections(cached[2]), "621.47")

            out_plain = os.path.join(drv, "plain.inf")
            out_pre = os.path.join(drv, "pre.inf")
            rep_plain = inject.inject(src_inf, dst_inf=out_plain)
            rep_pre = inject.inject(src_inf, dst_inf=out_pre, preloaded=cached)
            self.assertEqual(rep_plain, rep_pre)
            with open(out_plain, "rb") as f1, open(out_pre, "rb") as f2:
                self.assertEqual(f1.read(), f2.read())

            inject.inject(src_inf, preloaded=cached)
            val_rep = smoke_check.validate_package_infs(td, {}, display_inf="nv_dispi.inf")
            self.assertEqual(val_rep["sdf_map"], inf_utils.collect_sdf_decompressed_map(drv))


if __name__ == "__main__":
    unittest.main()
