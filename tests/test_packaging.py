"""Package pruning, PhysX/NVCPL/NVPI extractors, catalog signing, and Cargo engine tests."""

import io
import json
import os
import shutil
import struct
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

_TESTS_DIR = os.path.dirname(os.path.abspath(__file__))
if _TESTS_DIR not in sys.path:
    sys.path.insert(0, _TESTS_DIR)

from pipeline_helpers import (  # noqa: E402
    REPO_ROOT,
    _make_synthetic_pe,
    _min_pe_machine,
    audit_guards,
    build,
    inf_utils,
    inject,
    nvcpl_pkg,
    pack_showcase_v12,
    physx_pkg,
    prune,
    rust_build,
    signing,
    smoke_check,
    sync_release_docs,
    vhd_verify,
)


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
            sess_dir = os.path.join(drv, "Display.NvContainer", "plugins", "Session")
            os.makedirs(sess_dir, exist_ok=True)
            with open(os.path.join(sess_dir, "_NvGSTPlugin.dll"), "wb") as f:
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
            self.assertFalse(os.path.exists(os.path.join(drv, "Display.NvContainer", "plugins", "Session", "_NvGSTPlugin.dll")))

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

            # Unknown non-PhysX phases (HDAudio) trigger audit notice, while deleted DisplayDriver.nvi & PhysX.nvi (validated strictly by physx_pkg) are skipped
            with open(os.path.join(dd_dir, "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="NewFutureTelemetryPhase" action="spy"/></phases></nvi>')
            hd_dir = os.path.join(td, "HDAudio")
            os.makedirs(hd_dir, exist_ok=True)
            with open(os.path.join(hd_dir, "HDAudio.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="NewFutureHdAudioPhase"/></phases></nvi>')
            with open(os.path.join(ph_dir, "PhysX.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="NewFuturePhysxPhase"/></phases></nvi>')
            unknown = audit_guards.check_nvi_phases_guard(td, self.profile)
            self.assertEqual([lbl for lbl, _ in unknown], ["PhysX/PhysX.nvi"])
            self.assertIn("NewFuturePhysxPhase", unknown[0][1][0])
            with self.assertRaises(RuntimeError) as ctx_phx_custom:
                physx_pkg.parse_physx_nvi(os.path.join(ph_dir, "PhysX.nvi"), profile=self.profile)
            self.assertIn("NewFuturePhysxPhase", str(ctx_phx_custom.exception))
            # ignore_unknown=True (--ignore-phase-guard) skips unsupported PhysX phases cleanly
            parsed_ignored = physx_pkg.parse_physx_nvi(
                os.path.join(ph_dir, "PhysX.nvi"),
                profile=self.profile,
                ignore_unknown=True,
            )
            self.assertEqual(parsed_ignored["copy_files"], [])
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



class TestPackagingAndGuards(unittest.TestCase):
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

            # Standard DisplayDriver.nvi is ignored; unlisted .nvi manifests and unsupported PhysX.nvi phases trigger Phase Guard
            os.makedirs(os.path.join(td, "Display.Driver"), exist_ok=True)
            os.makedirs(os.path.join(td, "HDAudio"), exist_ok=True)
            with open(os.path.join(td, "Display.Driver", "DisplayDriver.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="futureCosmeticPhase"/></phases></nvi>')
            with open(os.path.join(td, "HDAudio", "NewSpy.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><exe phase="installAudioDriver"/></phases></nvi>')

            profile = build.load_build_profile(REPO_ROOT)
            bad_phases = audit_guards.check_nvi_phases_guard(td, profile)
            self.assertEqual([lbl for lbl, _ in bad_phases], ["HDAudio/NewSpy.nvi", "PhysX/PhysX.nvi"])
            with self.assertRaises(RuntimeError):
                physx_pkg.generate_physx_manifest(td, profile)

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
            for dead_key in ("keep_container_plugins", "known_container_plugins", "known_stripped_top_dirs"):
                self.assertNotIn(dead_key, profile.get("prune", {}))
            self.assertNotIn("known_phases", profile)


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


    def test_ver_regex_ignores_years_and_logical_rhs_preserves_comments(self):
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

    def test_nvcpl_pe_parser_handles_truncated_optional_header(self):
        trunc_pe = bytearray(_make_synthetic_pe(["evil_oob.dll"]))
        pe_off = struct.unpack_from("<I", trunc_pe, 0x3C)[0]
        struct.pack_into("<H", trunc_pe, pe_off + 20, 40)  # SizeOfOptionalHeader smaller than DataDirectory
        self.assertEqual(nvcpl_pkg.read_pe_imports(bytes(trunc_pe)), [])

    def test_nvi_phase_guard_detects_unexpected_nvi_without_folder_whitelist(self):
        with tempfile.TemporaryDirectory() as td:
            os.makedirs(os.path.join(td, "HDAudio"), exist_ok=True)
            with open(os.path.join(td, "HDAudio", "NewSpy.nvi"), "w", encoding="utf-8") as f:
                f.write('<nvi><phases><custom phase="installAudioDriver"/></phases></nvi>')
            prof = build.load_build_profile(REPO_ROOT)
            bad = audit_guards.check_nvi_phases_guard(td, prof)
            self.assertEqual(bad, [("HDAudio/NewSpy.nvi", ["<unlisted-nvi-manifest>"])])

    def test_inject_handles_eof_without_newline_and_rm_zero(self):
        with tempfile.TemporaryDirectory() as td:
            db_p = os.path.join(td, "devices.json")
            with open(db_p, "w", encoding="utf-8") as f:
                json.dump(
                    {
                        "schema_version": 2,
                        "templates": {"t1": {"donor": "PCI\\VEN_10DE&DEV_249D", "fallbacks": []}},
                        "devices": [{
                            "key": "NVIDIA_DEV.9999.0001.10DE",
                            "hwid": "PCI\\VEN_10DE&DEV_9999&SUBSYS_000110DE",
                            "name": "Test Mutant",
                            "template": "t1",
                        }],
                    },
                    f,
                )
            inf_p = os.path.join(td, "eof.inf")
            base_inf = (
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
            )
            with open(inf_p, "w", encoding="latin1", newline="") as f:
                f.write(base_inf + "HKR,,RM1457588,%REG_DWORD%,0")  # no trailing newline AND value 0!
            inject.inject(inf_p, db_path=db_p)
            with open(inf_p, "r", encoding="latin1", newline="") as f:
                txt = f.read()
            self.assertNotIn("RM1457588,%REG_DWORD%,0", txt)
            self.assertEqual(txt.count("HKR,,RM1457588,%REG_DWORD%,1"), 1)
            self.assertIn("[nv_miscBase_addreg__01]\r\nHKR,,RM1457588,%REG_DWORD%,1\r\n", txt)

            with open(inf_p, "w", encoding="latin1", newline="") as f:
                f.write(base_inf + "HKR,,Dummy,%REG_DWORD%,0")  # EOF without trailing newline
            inject.inject(inf_p, db_path=db_p)
            with open(inf_p, "r", encoding="latin1", newline="") as f:
                txt2 = f.read()
            self.assertIn("HKR,,Dummy,%REG_DWORD%,0\r\nHKR,,RM1457588,%REG_DWORD%,1\r\n", txt2)

    def test_prepare_showcase_refreshes_component_sizes(self):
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
                {"driver_version": "621.40", "component_sizes_mb": {"nvpi": 1}},
            )
            with open(os.path.join(fake_unpack, "Showcase", "package_meta.json"), "r", encoding="utf-8") as f:
                pm = json.load(f)
            self.assertGreaterEqual(pm["component_sizes_mb"]["nvpi"], 3)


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
            pb_exe = os.path.join(prebuilt_dir, "setup.exe")
            with open(pb_exe, "wb") as f:
                f.write(b"MZ_PREBUILT")
            picked_pb = rust_build.resolve_rust_binary(
                REPO_ROOT, "open_franken_setup", "setup.exe", "setup_rust", prebuilt_engine_dir=prebuilt_dir
            )
            self.assertEqual(picked_pb, pb_exe)

        # 4. V12+ RLE pack exists & encodes empty/non-empty runs cleanly
        v12_path = os.path.join(REPO_ROOT, "data", "showcase_v12.bin")
        self.assertTrue(os.path.isfile(v12_path))
        raw = bytearray([0] * 12 + [120, 80, 40, 200, 10, 0x3F])
        rle = pack_showcase_v12.encode_cells_rle(bytes(raw), 3, 1)
        self.assertEqual(rle[0], 1)  # 2 empty cells -> tag 1
        self.assertEqual(rle[1], 128)  # 1 literal cell -> tag 128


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
            self.assertIn("NvSplitHelper.dll", extracted)
            self.assertIn("NvSplitHelper.dll", os.listdir(dst_nvcpl))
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

        # 3. Prebuilt signed setup.exe must be rejected before appending OFB1 overlay
        signed_pe = bytearray(0x200)
        signed_pe[0:2] = b"MZ"
        struct.pack_into("<I", signed_pe, 0x3C, 0x80)
        signed_pe[0x80:0x84] = b"PE\x00\x00"
        struct.pack_into("<H", signed_pe, 0x80 + 20, 0xF0)
        opt = 0x80 + 24
        struct.pack_into("<H", signed_pe, opt, 0x20B)
        struct.pack_into("<II", signed_pe, opt + 112 + 4 * 8, 0x200, 128)  # SECURITY DataDirectory
        self.assertTrue(rust_build._pe_has_authenticode_sig(bytes(signed_pe)))

        # 4. showcase_v12.bin decodes all records (strings, flags, RLE payload) matching games_showcase.json
        with open(os.path.join(REPO_ROOT, "data", "games_showcase.json"), "r", encoding="utf-8") as f:
            gs_items = json.load(f)
        with open(os.path.join(REPO_ROOT, "data", "showcase_v12.bin"), "rb") as f:
            bin_data = f.read()
        self.assertEqual(bin_data[:8], pack_showcase_v12.MAGIC)
        cnt, cols, rows = struct.unpack_from("<HBB", bin_data, 8)
        self.assertEqual(cnt, len(gs_items))
        pos = 12
        for expected in gs_items:
            unpacked_strs = []
            for _ in range(8):
                (slen,) = struct.unpack_from("<H", bin_data, pos)
                pos += 2
                unpacked_strs.append(bin_data[pos : pos + slen].decode("utf-8"))
                pos += slen
            cid, title, title_en, quote, quote_en, author, author_en, kind = unpacked_strs
            (flags,) = struct.unpack_from("<B", bin_data, pos)
            pos += 1
            (rle_len,) = struct.unpack_from("<I", bin_data, pos)
            pos += 4
            rle = bin_data[pos : pos + rle_len]
            pos += rle_len
            self.assertEqual(len(rle), rle_len)
            self.assertEqual(cid, expected["id"])
            self.assertEqual(title, expected.get("title") or "")
            self.assertEqual(title_en, expected.get("title_en") or "")
            self.assertEqual(quote, expected.get("quote") or "")
            self.assertEqual(quote_en, expected.get("quote_en") or "")
            self.assertEqual(author, expected.get("author") or "")
            self.assertEqual(author_en, expected.get("author_en") or "")
            self.assertEqual(kind, expected.get("kind") or "classic")
            self.assertEqual(bool(flags & 1), bool(expected.get("pinned")))
            rpos = 0
            cells = 0
            while rpos < len(rle):
                op = rle[rpos]
                rpos += 1
                run = (op & 0x7F) + 1
                cells += run
                if op & 0x80:
                    rpos += run * 6
            self.assertEqual(rpos, len(rle))
            self.assertEqual(cells, cols * rows)
        self.assertEqual(pos, len(bin_data))


    def test_stage2_nvcpl_completeness_secondary_catalog_sdf_priority_and_ntamd64_inject(self):
        # 1. select_nvcpl_appx picks more complete x64 package over minimal earlier one
        with tempfile.TemporaryDirectory() as td:
            nvcpl_src = os.path.join(td, "Display.Driver", "NVCPL")
            os.makedirs(nvcpl_src, exist_ok=True)
            with zipfile.ZipFile(os.path.join(nvcpl_src, "01_min_x64.appx"), "w") as z1:
                z1.writestr("nvcplui.exe", _min_pe_machine(0x8664))
                z1.writestr("nvcpluir.dll", _min_pe_machine(0x8664))
            with zipfile.ZipFile(os.path.join(nvcpl_src, "02_full_x64.appx"), "w") as z2:
                z2.writestr("nvcplui.exe", _min_pe_machine(0x8664))
                z2.writestr("nvcpluir.dll", _min_pe_machine(0x8664))
                z2.writestr("nvImage.dll", _min_pe_machine(0x8664))
            prof = build.load_build_profile(REPO_ROOT)
            chosen, names = nvcpl_pkg.select_nvcpl_appx(td, prof)
            self.assertEqual(os.path.basename(chosen), "02_full_x64.appx")
            self.assertIn("nvimagedll" if False else "nvimage.dll", names)

        # 2. prune skips modifying secondary INF with separate CatalogFile
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv, exist_ok=True)
            with open(os.path.join(drv, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\nCatalogFile=nv_disp.cat\n[SourceDisksFiles]\nfoo.dll=1\n")
            sec_orig = "[Version]\nCatalogFile=nv_other.cat\n[SourceDisksFiles]\nfoo.dll = 1\n"
            with open(os.path.join(drv, "nv_other.inf"), "w", encoding="utf-8") as f:
                f.write(sec_orig)
            prof = {"prune": {"remove_basenames": ["foo.dll"]}}
            prune.prune_display_driver(td, prof, strip_wsl=False, strip_oem_infs=False, display_inf="nv_dispi.inf")
            with open(os.path.join(drv, "nv_other.inf"), "r", encoding="utf-8") as f:
                self.assertEqual(f.read(), sec_orig)

        # 3. _decompressed_name_for handles extensionless nvidia-smi_ and honors sdf_map over suffix_map
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            os.makedirs(drv, exist_ok=True)
            with open(os.path.join(drv, "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write("[SourceDisksFiles]\nnvidia-smi = 1\nshader.cur = 1\n")
            sdf_map = build._collect_sdf_decompressed_map(drv)
            self.assertEqual(build._decompressed_name_for("nvidia-smi_", sdf_map), "nvidia-smi")
            self.assertEqual(build._decompressed_name_for("shader.cu_", sdf_map), "shader.cur")

        # 4. extract_package_versions prefers INF DriverVer over noisy EXE filename regex
        with tempfile.TemporaryDirectory() as td:
            for d in ("Display.Driver", "PhysX", "HDAudio", "MSVCRT", "PPC", "Display.NVCPL", "NVProfileInspector"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            with open(os.path.join(td, "Display.Driver", "nv_dispi.inf"), "w", encoding="utf-8") as f:
                f.write("[Version]\nDriverVer = 01/15/2026, 32.0.16.2510\nCatalogFile=nv_disp.cat\n")
            prof = build.load_build_profile(REPO_ROOT)
            meta = build.extract_package_versions(td, "win10_190.45_setup.exe", prof, nvcpl_files=[])
            self.assertEqual(meta["driver_version"], "625.10")

        # 5. inject traverses .NTamd64 section decorators & vhd_verify saves setup_install.log pre-uninstall
        secs = {
            "base": ["AddReg = nv_miscBase_addreg__09"],
            "inst.ntamd64": ["Needs = Base"],
            "nv_miscbase_addreg__09": ["HKR,,RM1457588,%REG_DWORD%,0"],
        }
        self.assertEqual(inject._find_sec_rm_addregs("inst", secs), {"nv_miscbase_addreg__09"})
        bat = vhd_verify.build_guest_verify_cmd(uninstall_after=True)
        self.assertIn("setup_install.log", bat)

        # 6. verify_authenticode_thumbprint rejects bad statuses while still allowing UnknownError on untrusted root (0x800b0109)
        with mock.patch.object(
            signing.subprocess,
            "run",
            return_value=mock.Mock(returncode=1, stderr="Invalid signature status: NotTrusted", stdout=""),
        ) as m_run:
            with self.assertRaises(RuntimeError) as ctx:
                signing.verify_authenticode_thumbprint(__file__, __file__)
            self.assertIn("NotTrusted", str(ctx.exception))
            ps_cmd = m_run.call_args[0][0][-1]
            self.assertIn("$untrustedRoot", ps_cmd)
            self.assertIn("$sig.Status -ne 'Valid' -and -not $untrustedRoot", ps_cmd)


if __name__ == "__main__":
    unittest.main()
