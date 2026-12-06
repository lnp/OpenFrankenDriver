"""End-to-end build, release pipeline, smoke verification, and VHD headless bench tests."""

import argparse
import contextlib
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
    _create_minimal_smoke_pkg,
    _make_synthetic_pe,
    audit_guards,
    build,
    inf_utils,
    inject,
    nvcpl_pkg,
    physx_pkg,
    prune,
    release,
    rust_build,
    signing,
    smoke_check,
    sync_release_docs,
    vhd_verify,
)


def _min_pe_machine(mach):
    buf = bytearray(0xC0)
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, 0x80)
    buf[0x80:0x84] = b"PE\x00\x00"
    struct.pack_into("<H", buf, 0x84, mach)
    return bytes(buf)


def _write_file(path, data, binary=False):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    mode = "wb" if binary else "w"
    kwargs = {} if binary else {"encoding": "utf-8"}
    with open(path, mode, **kwargs) as f:
        f.write(data)


class TestBuildAndRelease(unittest.TestCase):
    def test_release_manifest_generation(self):
        with tempfile.TemporaryDirectory() as td:
            exe_p = os.path.join(td, "OpenFrankenDriver_v2_Beta_625.00.exe")
            _write_file(exe_p, b"MZ_FAKE_SFX_DATA", binary=True)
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

    def test_extract_package_versions_emits_cleanup_and_6digit_os_contracts(self):
        self.assertEqual(inject._os_build_from_section("nvidia_devices.ntamd64.10.0...26100.1"), 26100)
        self.assertEqual(inject._os_build_from_section("nvidia_devices.ntamd64.10.0...28000"), 28000)

        with tempfile.TemporaryDirectory() as td:
            _write_file(os.path.join(td, "Display.Driver", "DisplayDriver.nvi"), '<nvi version="640.00"></nvi>')
            _write_file(
                os.path.join(td, "Display.Driver", "nv_dispi.inf"),
                "[Version]\r\nCatalogFile = nv_future.cat\r\n"
                "[DestinationDirs]\r\nnv_sys32_copy = 11\r\n"
                "[nv_sys32_copy]\r\nnv_new_runtime.dll\r\nnvfuture.pb\r\n",
            )
            _write_file(
                os.path.join(td, "PhysX", "PhysX.nvi"),
                '<nvi><strings><string name="version" value="10.0.1"/></strings>'
                '<phases><standard phase="copyFiles">'
                '<copyFile source="f\\PhysX64.dll" target="${{InstallLocation}}\\Bin64\\PhysX64.dll"/>'
                "</standard></phases></nvi>",
            )
            prof = build.load_build_profile(REPO_ROOT)
            meta = build.extract_package_versions(td, "640.00.exe", prof)
            self.assertEqual(meta["display_inf"], "nv_dispi.inf")
            self.assertEqual(meta["catalog_file"], "nv_future.cat")
            self.assertEqual(meta["display_verify_files"], ["nv_new_runtime.dll", "nvfuture.pb"])
            for k in (
                "clean_processes",
                "clean_services",
                "dangling_root_devices",
                "inf_markers_display",
                "inf_markers_all",
                "inf_bypass_markers",
            ):
                self.assertIn(k, meta)
                self.assertTrue(meta[k], f"Expected non-empty {k} in package_meta")
            self.assertIsInstance(meta["ngx_model_subdirs"], list)

            physx_pkg.generate_physx_manifest(td, prof)
            with open(os.path.join(td, "PhysX", "physx_manifest.json"), encoding="utf-8") as mf:
                pm = json.load(mf)
            self.assertEqual(pm["confirm_files"], ["Bin64\\PhysX64.dll"])

    def test_custom_display_inf_and_catalog_flow_end_to_end(self):
        with tempfile.TemporaryDirectory() as td:
            prof = build.load_build_profile(REPO_ROOT)
            _create_minimal_smoke_pkg(td, prof, display_inf="nv_alt.inf", catalog_file="nv_alt.cat")
            disp = os.path.join(td, "Display.Driver")
            _write_file(os.path.join(disp, "oem_lap.inf"), "[Version]\n")

            d_inf, d_cat, _ = build.discover_display_inf_contracts(td, prof)
            self.assertEqual((d_inf, d_cat), ("nv_alt.inf", "nv_alt.cat"))
            prune.prune_display_driver(td, prof, strip_oem_infs=True, display_inf=d_inf)
            self.assertTrue(os.path.isfile(os.path.join(disp, "nv_alt.inf")))
            self.assertFalse(os.path.isfile(os.path.join(disp, "oem_lap.inf")))
            with mock.patch("smoke_check.subprocess.run", return_value=mock.Mock(returncode=0, stdout="", stderr="")) as rmock:
                smoke_check.run_beta_smoke_check(td, "signtool.exe", prof, display_inf=d_inf, catalog_file=d_cat)
                verified_paths = [c[0][0][-1] for c in rmock.call_args_list]
                self.assertIn(os.path.join(disp, "nv_alt.cat"), verified_paths)

    def test_discover_display_inf_contracts_skips_dir13_dir11_subdir_and_vgpu(self):
        prof = build.load_build_profile(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            inf_p = os.path.join(td, "Display.Driver", "nv_dispi.inf")
            _write_file(inf_p, "[Version]\nCatalogFile = nv_disp.cat\n[DestinationDirs]\nDefaultDestDir = 13\n")
            _, _, verify_files = build.discover_display_inf_contracts(td, prof)
            self.assertEqual(verify_files, [])

            _write_file(
                inf_p,
                "[Version]\nCatalogFile = nv_disp.cat\n"
                "[DestinationDirs]\nDefaultDestDir = 13\n"
                "nv_libcuda_copyfiles = 11,lxss\\lib\n"
                "nv_system32_VGPU_copyfiles = 11\n"
                "[nv_Inst]\nCopyFiles = nv_libcuda_copyfiles\n"
                "[nv_libcuda_copyfiles]\nlibcuda.so\n"
                "[nv_system32_VGPU_copyfiles]\nnvvgpu.dll\n",
            )
            _, _, verify_files = build.discover_display_inf_contracts(td, prof)
            self.assertEqual(verify_files, [])

    def test_inject_partial_os_override_and_stock_collision_rm(self):
        with tempfile.TemporaryDirectory() as td:
            db_path = os.path.join(td, "devices.json")
            _write_file(
                db_path,
                json.dumps({
                    "schema_version": 2,
                    "templates": {
                        "ada": {"donor": "PCI\\VEN_10DE&DEV_2684"},
                        "turing": {"donor": "PCI\\VEN_10DE&DEV_1F08"},
                    },
                    "devices": [
                        {"key": "MUT_ADA", "template": "ada", "hwid": "PCI\\VEN_10DE&DEV_2820", "name": "Mutant Ada"},
                        {"key": "MUT_TUR", "template": "turing", "hwid": "PCI\\VEN_10DE&DEV_1F11", "name": "Mutant Turing"},
                    ],
                }),
            )
            inf_p = os.path.join(td, "nv_dispi.inf")
            _write_file(
                inf_p,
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
                "[nv_miscBase_addreg__09]\nHKR,,C,%REG_DWORD%,0\n",
            )
            rep = inject.inject(inf_p, db_path=db_path, dry_run=False)
            self.assertEqual(rep["injected_tables"]["nvidia_devices.ntamd64.10.0...17134"], 1)
            self.assertEqual(rep["injected_tables"]["nvidia_devices.ntamd64.10.0...28000"], 1)
            self.assertIn("nv_miscbase_addreg__09", rep["rm_sections"])
            out_txt = "".join(inf_utils.read_inf_lines_auto(inf_p)[0])
            self.assertIn("StockMutSec", out_txt)
            self.assertEqual(out_txt.count("HKR,,RM1457588,%REG_DWORD%,1"), 2)

    def test_prune_keeps_active_copyinf_and_strips_compressed_wsl(self):
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            _write_file(os.path.join(drv, "nv_dispi.inf"), "[Version]\nCopyINF = needed_ext.inf, nvpcf.inf\n")
            _write_file(os.path.join(drv, "needed_ext.inf"), "[Version]\nCatalogFile = nv_disp.cat\n")
            _write_file(os.path.join(drv, "unused_oem.inf"), "[Version]\n")
            _write_file(os.path.join(drv, "libcuda.s_"), b"cab_so", binary=True)
            prof = build.load_build_profile(REPO_ROOT)
            prune.prune_display_driver(td, prof, strip_wsl=True, strip_oem_infs=True, display_inf="nv_dispi.inf")
            self.assertTrue(os.path.isfile(os.path.join(drv, "needed_ext.inf")))
            self.assertFalse(os.path.isfile(os.path.join(drv, "unused_oem.inf")))
            self.assertFalse(os.path.isfile(os.path.join(drv, "libcuda.s_")))

    def test_generate_security_catalog_hashes_expanded_dll_only(self):
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            _write_file(os.path.join(drv, "nv_dispi.inf"), "[Version]\nSignature=$WINDOWS NT$\n")
            _write_file(os.path.join(drv, "foo.dl_"), b"comp", binary=True)
            cdf_captured = {}

            def fake_run(cmd, **kwargs):
                exe = os.path.basename(cmd[0]).lower()
                if "expand" in exe:
                    _write_file(cmd[2], b"expanded", binary=True)
                elif "makecat" in exe:
                    with open(os.path.join(drv, "nv_disp.cdf"), "r", encoding="utf-8") as cf:
                        cdf_captured["text"] = cf.read()
                return mock.Mock(returncode=0, stdout="", stderr="")

            with mock.patch("build.subprocess.run", side_effect=fake_run), mock.patch("signing.sign_with_timestamp"):
                build.generate_security_catalog(td, "makecat.exe", "signtool.exe", "a.pfx", "1234", offline=True)
            self.assertIn("<HASH>foo.dll=foo.dll", cdf_captured["text"])
            self.assertNotIn("foo.dl_", cdf_captured["text"])

    def test_nvcpl_pe_imports_system_and_arch_enforcement(self):
        ok_pe = _make_synthetic_pe(["D3D12.dll", "KERNEL32.dll"])
        bad_nv_pe = _make_synthetic_pe(["nv_private_sidecar.dll"])
        self.assertEqual(nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": ok_pe}), [])
        self.assertEqual(
            nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": bad_nv_pe}),
            [("nvcplui.exe", "nv_private_sidecar.dll")],
        )

        x86_dll = bytearray(_make_synthetic_pe(["KERNEL32.dll"]))
        pe_off = struct.unpack_from("<I", x86_dll, 0x3C)[0]
        struct.pack_into("<H", x86_dll, pe_off + 4, 0x014C)
        imp_bad = nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["helper.dll"]), "helper.dll": bytes(x86_dll)})
        self.assertTrue(any(f == "helper.dll" and "non-x64" in err for f, err in imp_bad), imp_bad)
        self.assertEqual(
            nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["KERNEL32.dll"]), "nvImage.dll": bytes(x86_dll)}),
            [],
        )
        if os.name == "nt":
            self.assertEqual(nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["wininet.dll"])}), [])
            self.assertFalse(nvcpl_pkg._is_host_system32_dll("nv_unbundled_helper.dll"))
            self.assertFalse(nvcpl_pkg._is_host_system32_dll("cudart64_12.dll"))

    def test_smoke_check_validates_msvcrt_physx_and_rm1457588(self):
        prof = build.load_build_profile(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            _create_minimal_smoke_pkg(
                td,
                prof,
                rm_value="0",
                include_msvcrt=True,
                extra_meta={"vcpp_x64_exe": "VC_redist_650.x64.exe", "vcpp_x86_exe": "VC_redist_650.x86.exe"},
                physx_copy_files=[{"source": "PhysXCore.dll", "target": "PhysXCore.dll"}],
            )
            with mock.patch("smoke_check.subprocess.run", return_value=mock.Mock(returncode=0, stdout="", stderr="")):
                with self.assertRaises(RuntimeError) as ctx_rm:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("RM1457588=1", str(ctx_rm.exception))

                _write_file(
                    os.path.join(td, "Display.Driver", "nv_dispi.inf"),
                    "[Version]\nCatalogFile = nv_disp.cat\n[Sec]\nHKR,,RM1457588,%REG_DWORD%,1\n; OpenFrankenDriver\n",
                )
                with self.assertRaises(RuntimeError) as ctx_vcpp:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("VC_redist_650.x64.exe", str(ctx_vcpp.exception))

                for vc in ("VC_redist_650.x64.exe", "VC_redist_650.x86.exe"):
                    _write_file(os.path.join(td, "MSVCRT", vc), b"MZ", binary=True)
                with self.assertRaises(RuntimeError) as ctx_phx:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("PhysXCore.dll", str(ctx_phx.exception))

        # Non-trimmed MSVCRT.nvi fallback check
        with tempfile.TemporaryDirectory() as td:
            _create_minimal_smoke_pkg(td, prof, include_msvcrt=True)
            _write_file(
                os.path.join(td, "MSVCRT", "MSVCRuntime.nvi"),
                '<nvi><phases><exe phase="install_x64" name="vc_redist.x64.exe"/><exe phase="install_x86" name="vc_redist.x86.exe"/></phases></nvi>',
            )
            with mock.patch("smoke_check.subprocess.run", return_value=mock.Mock(returncode=0, stdout="", stderr="")):
                with self.assertRaises(RuntimeError) as ctx_vc:
                    smoke_check.run_beta_smoke_check(td, "signtool.exe", prof)
                self.assertIn("vc_redist.x64.exe", str(ctx_vc.exception))

    def test_resolve_signing_certs_rejects_mismatched_sibling_cer(self):
        with tempfile.TemporaryDirectory() as td:
            pfx = os.path.join(td, "custom.pfx")
            cer = os.path.join(td, "custom.cer")
            _write_file(pfx, b"pfx", binary=True)
            _write_file(cer, b"cer", binary=True)
            with mock.patch("signing.subprocess.run", return_value=mock.Mock(returncode=1, stdout="", stderr="Certificate thumbprint mismatch")):
                with self.assertRaises(RuntimeError):
                    signing.resolve_signing_certs(td, pfx_arg=pfx, pfx_pass="1234")

    def test_audit_radar_and_load_ssot_require_explicit_version(self):
        prof = build.load_build_profile(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            plug_sub = os.path.join(td, "Display.Driver", "Display.NvContainer", "plugins", "LocalSystem")
            for d in ("HDAudio", "MSVCRT", "PPC", "NewTelemetryRoot"):
                os.makedirs(os.path.join(td, d), exist_ok=True)
            _write_file(os.path.join(td, "HDAudio", "HDAudio.nvi"), '<nvi><phases><standard phase="unexpectedHdAudioPhase"/></phases></nvi>')
            _write_file(os.path.join(plug_sub, "NvNewFuturePlugin.dll"), b"MZ", binary=True)
            _write_file(os.path.join(plug_sub, "_DisplayDriverRAS.dll"), b"MZ", binary=True)
            self.assertEqual(audit_guards.check_nvi_phases_guard(td, prof), [("HDAudio/HDAudio.nvi", ["unexpectedHdAudioPhase"])])
            self.assertEqual(audit_guards.check_container_plugins_guard(td, prof), ["LocalSystem/NvNewFuturePlugin.dll"])

        with tempfile.TemporaryDirectory() as repo_td:
            os.makedirs(os.path.join(repo_td, "data"), exist_ok=True)
            for fn in ("devices.json", "games_showcase.json", "build_profile.json"):
                shutil.copy2(os.path.join(REPO_ROOT, "data", fn), os.path.join(repo_td, "data", fn))
            with self.assertRaises(RuntimeError):
                sync_release_docs.load_ssot(repo_td)

    def test_smoke_check_avoids_duplicate_inf_parse_when_prevalidated(self):
        prof = build.load_build_profile(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            _create_minimal_smoke_pkg(td, prof, include_msvcrt=True)
            for vc in ("vc_redist.x64.exe", "vc_redist.x86.exe"):
                _write_file(os.path.join(td, "MSVCRT", vc), b"MZ", binary=True)
            val_rep = smoke_check.validate_package_infs(td, prof)
            self.assertEqual(val_rep["checked_infs"], 2)
            with mock.patch("smoke_check.inf_utils.read_inf_lines_auto") as m_read_inf, \
                 mock.patch("smoke_check.verify_signed_with_cer_fallback"), \
                 mock.patch("smoke_check.subprocess.run", return_value=mock.Mock(returncode=0)):
                smoke_check.run_beta_smoke_check(
                    td, "signtool.exe", prof, skip_inf_static=True, prevalidated_inf_report=val_rep
                )
                m_read_inf.assert_not_called()

    def test_inject_missing_templates_and_single_pass_nvcpl_inspect(self):
        prof = build.load_build_profile(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            inf_p = os.path.join(td, "Display.Driver", "nv_dispi.inf")
            _write_file(
                inf_p,
                "[Version]\r\nCatalogFile = nv_disp.cat\r\n"
                "[Manufacturer]\r\n%NVIDIA% = NV, NTamd64.10.0...17134\r\n"
                "[NV.NTamd64.10.0...17134]\r\n%D% = SecA, PCI\\VEN_10DE&DEV_2684\r\n"
                "[SecA]\r\nAddReg = nv_rm\r\n[nv_rm]\r\nHKR,,RM1457588,0x00010001,1\r\n"
                "[Strings]\r\nNVIDIA = \"NVIDIA\"\r\nD = \"OpenFrankenDriver GPU\"\r\n",
            )
            db_multi = os.path.join(td, "devices_multi.json")
            _write_file(
                db_multi,
                json.dumps({
                    "schema_version": 2,
                    "templates": {
                        "tpl_miss_a": {"donor": "PCI\\VEN_10DE&DEV_AAAA", "fallbacks": []},
                        "tpl_miss_b": {"donor": "PCI\\VEN_10DE&DEV_BBBB", "fallbacks": []},
                    },
                    "devices": [],
                }),
            )
            with self.assertRaises(RuntimeError) as ctx_multi:
                inject.inject(inf_p, db_path=db_multi, dry_run=True)
            self.assertIn("tpl_miss_a", str(ctx_multi.exception))
            self.assertIn("tpl_miss_b", str(ctx_multi.exception))

            os.makedirs(os.path.join(td, "Display.Driver", "NVCPL"), exist_ok=True)
            with zipfile.ZipFile(os.path.join(td, "Display.Driver", "NVCPL", "NVCPL_x64.appx"), "w") as zf:
                zf.writestr("nvcplui.exe", _make_synthetic_pe([]))
                zf.writestr("nvcpluir.dll", _make_synthetic_pe([]))
            with mock.patch("nvcpl_pkg._iter_inner_zip_files", wraps=nvcpl_pkg._iter_inner_zip_files) as m_zip:
                self.assertIsNotNone(nvcpl_pkg.inspect_nvcpl_package(td, prof, resolve_imports=True))
                self.assertEqual(m_zip.call_count, 1)

    def test_release_inprocess_build_and_docs_check_flags(self):
        with tempfile.TemporaryDirectory() as td:
            nvidia_exe = os.path.join(td, "621.40-stock.exe")
            out_exe = os.path.join(td, "OpenFrankenDriver_v2_Beta_621.40.exe")
            _write_file(nvidia_exe, b"MZ", binary=True)
            _write_file(out_exe, b"MZ" + b"\x00" * 100, binary=True)
            pkg_meta = {"driver_version": "621.40", "display_inf": "nv_dispi.inf", "catalog_file": "nv_disp.cat", "nvcpl_required_files": ["nvcplui.exe"]}
            fake_toc = {
                "files": [{"path": "uninstaller.exe"}] * 7,
                "chunks": [{}],
                "paths_lower": {
                    "uninstaller.exe",
                    "showcase/package_meta.json",
                    "display.driver/nv_dispi.inf",
                    "display.driver/nv_disp.cat",
                    "frankendriver/frankendriver.cer",
                    "display.nvcpl/nvcplui.exe",
                    "physx/physx_manifest.json",
                },
            }
            with mock.patch("release.inf_utils.find_seven_zip", return_value="7z.exe"), \
                 mock.patch("release.smoke_check.ensure_admin_for_headless"), \
                 mock.patch("release.rust_build.are_engines_cached_and_tested", return_value=False), \
                 mock.patch("release.rust_build.mark_engines_tested"), \
                 mock.patch("release.build_mod.run_build", return_value={"output_exe": out_exe, "driver_version": "621.40", "pkg_meta": pkg_meta, "cer_path": None}) as m_build, \
                 mock.patch("release._run_step") as m_step, \
                 mock.patch("release.rust_build.verify_sfx_overlay_structure", return_value={"archive_offset": 100}), \
                 mock.patch("release.ofb_pack.inspect_ofb", return_value=fake_toc), \
                 mock.patch("release.smoke_check.run_local_headless") as m_headless, \
                 mock.patch("release.sync_release_docs.sync_all", return_value=([], 0)) as m_sync, \
                 mock.patch("release.sync_release_docs.load_ssot", return_value={"version": "621.40", "gpu_count": 72}):
                args = argparse.Namespace(
                    nvidia_exe=nvidia_exe, output=out_exe, work_dir=None, offline=True,
                    keep_wsl=False, keep_oem_infs=False, sync_docs=False, check_docs=False,
                    ignore_phase_guard=False, pfx=None, pfx_pass=None, seven_zip="7z.exe",
                    cache_dir=None, prebuilt_engine=None, rebuild_engine=False, infverif=None,
                    no_headless_smoke=False, full_extract_test=False, skip_tests=False, keep_work=False,
                )
                manifest_path, payload = release.run_release(args, repo_dir=REPO_ROOT)
                m_build.assert_called_once()
                m_headless.assert_called_once_with(built_sfx_exe=out_exe, seven_zip="7z.exe")
                m_sync.assert_called_once_with(repo_dir=REPO_ROOT, version="621.40", exe_path=out_exe, check=True)
                self.assertTrue(os.path.isfile(manifest_path))
                self.assertEqual(payload["version"], "621.40")
                self.assertEqual(m_step.call_count, 2)

                m_sync.return_value = (["README.md"], 1)
                args.no_headless_smoke = True
                args.skip_tests = True
                m_headless.reset_mock()
                release.run_release(args, repo_dir=REPO_ROOT)
                m_headless.assert_not_called()

                args.check_docs = True
                with self.assertRaises(RuntimeError) as ctx:
                    release.run_release(args, repo_dir=REPO_ROOT)
                self.assertIn("out of sync", str(ctx.exception))

    def test_inject_prefers_exact_donor_and_physx_unwraps_if_and_64bit_msvcrt(self):
        with tempfile.TemporaryDirectory() as td:
            inf_p = os.path.join(td, "split.inf")
            db_p = os.path.join(td, "devices.json")
            _write_file(
                db_p,
                json.dumps({
                    "schema_version": 2,
                    "templates": {"ampere": {"donor": r"PCI\VEN_10DE&DEV_2484&SUBSYS_999910DE", "fallbacks": []}},
                    "devices": [{"key": "NV_AMP_TEST", "template": "ampere", "hwid": r"PCI\VEN_10DE&DEV_2484&SUBSYS_000110DE", "name": "Test Ampere"}],
                }),
            )
            _write_file(
                inf_p,
                "[Version]\nSignature=$WINDOWS NT$\n"
                "[Manufacturer]\n%NVIDIA_A% = Work,NTamd64.10.0...26200\n%NVIDIA_A% = GeForce,NTamd64.10.0...26200\n"
                "[Work.NTamd64.10.0...26200]\n%D1% = WorkSec, PCI\\VEN_10DE&DEV_2484\n"
                "[GeForce.NTamd64.10.0...26200]\n%D2% = GeForceSec, PCI\\VEN_10DE&DEV_2484&SUBSYS_999910DE\n"
                "[WorkSec]\nAddReg=nv_miscBase_addreg__01\n[GeForceSec]\nAddReg=nv_miscBase_addreg__01\n"
                "[nv_miscBase_addreg__01]\n[Strings]\n",
            )
            inject.inject(inf_p, db_path=db_p)
            self.assertIn("%NV_AMP_TEST% = GeForceSec, PCI\\VEN_10DE&DEV_2484&SUBSYS_000110DE", open(inf_p, encoding="utf-8").read())

            _write_file(
                os.path.join(td, "MSVCRT", "MSVCRuntime_2025.nvi"),
                '<nvi><properties><string name="MSVCRTVersion" value="14.50.36000.0"/></properties>'
                '<phases><exe phase="installMSVCRuntime_X64" name="vc_redist.x64.exe"/></phases></nvi>',
            )
            prof = build.load_build_profile(REPO_ROOT)
            self.assertEqual(audit_guards.parse_msvcrt_metadata(td, prof), ("14.50", 36000, "vc_redist.x64.exe", ""))

            nvi_p = os.path.join(td, "PhysX.nvi")
            _write_file(
                nvi_p,
                '<nvi><strings><string name="version" value="9.31"/></strings>'
                '<phases><if filter="ok"><standard phase="copyFiles">'
                '<copyFile source="a.dll" target="${{InstallLocation}}\\a.dll"/>'
                "</standard></if></phases></nvi>",
            )
            self.assertEqual(physx_pkg.parse_physx_nvi(nvi_p)["copy_files"], [{"source": "a.dll", "target": "a.dll"}])

    def test_nvcpl_bundle_prefers_x64_and_prune_strips_nvidia_smi_compressed(self):
        prof = build.load_build_profile(REPO_ROOT)
        with tempfile.TemporaryDirectory() as td:
            nvcpl_src = os.path.join(td, "Display.Driver", "NVCPL")
            dst_nvcpl = os.path.join(td, "Display.NVCPL")
            os.makedirs(nvcpl_src, exist_ok=True)
            for name, mach in (("01_alpha.msix", 0x014C), ("02_beta.msix", 0x8664)):
                buf = io.BytesIO()
                with zipfile.ZipFile(buf, "w") as zp:
                    zp.writestr("nvcplui.exe", _min_pe_machine(mach))
                    zp.writestr("nvcpluir.dll", _min_pe_machine(mach))
                _write_file(os.path.join(nvcpl_src, name), buf.getvalue(), binary=True)
            bundle_p = os.path.join(nvcpl_src, "NVCPL.msixbundle")
            with zipfile.ZipFile(bundle_p, "w") as zb:
                zb.write(os.path.join(nvcpl_src, "01_alpha.msix"), "01_alpha.msix")
                zb.write(os.path.join(nvcpl_src, "02_beta.msix"), "02_beta.msix")
            for tmp_msix in ("01_alpha.msix", "02_beta.msix"):
                os.remove(os.path.join(nvcpl_src, tmp_msix))
            nvcpl_pkg.extract_nvcpl_files(td, dst_nvcpl, prof)
            self.assertEqual(nvcpl_pkg._pe_machine(open(os.path.join(dst_nvcpl, "nvcplui.exe"), "rb").read()), 0x8664)
            self.assertEqual(nvcpl_pkg.verify_nvcpl_pe_imports({"nvcplui.exe": _make_synthetic_pe(["msvcp140_2.dll", "vcruntime140_threads.dll"])}), [])

            os.remove(bundle_p)
            for fn, mach in (("pkg_a.appx", 0x014C), ("pkg_b.appx", 0x8664)):
                with zipfile.ZipFile(os.path.join(nvcpl_src, fn), "w") as zf:
                    zf.writestr("nvcplui.exe", _min_pe_machine(mach))
                    zf.writestr("nvcpluir.dll", _min_pe_machine(mach))
            chosen, _ = nvcpl_pkg.select_nvcpl_appx(td, prof)
            self.assertEqual(os.path.basename(chosen), "pkg_b.appx")

        self.assertIn("nvidia-smi_", inf_utils.compressed_variants("nvidia-smi"))
        with tempfile.TemporaryDirectory() as td:
            drv = os.path.join(td, "Display.Driver")
            _write_file(
                os.path.join(drv, "nv_dispi.inf"),
                "[Version]\nCatalogFile=nv_disp.cat\n"
                "[SourceDisksFiles]\nfoo.dl_ = 1\nnvidia-smi_ = 1\nkeep.dl_ = 1\n"
                "[Inst]\nCopyFiles = @foo.dl_, @keep.dl_\n",
            )
            for fn in ("foo.dl_", "nvidia-smi_", "keep.dl_"):
                _write_file(os.path.join(drv, fn), b"x", binary=True)
            prune.prune_display_driver(td, {"prune": {"remove_basenames": ["foo.dll"], "wsl_elf_basenames": ["nvidia-smi"]}}, strip_wsl=True, display_inf="nv_dispi.inf")
            self.assertFalse(os.path.exists(os.path.join(drv, "foo.dl_")))
            self.assertFalse(os.path.exists(os.path.join(drv, "nvidia-smi_")))
            self.assertTrue(os.path.exists(os.path.join(drv, "keep.dl_")))
            self.assertIn("@keep.dl_", open(os.path.join(drv, "nv_dispi.inf"), encoding="utf-8").read())

    def test_signing_empty_pass_and_headless_admin_guard(self):
        with mock.patch("signing.subprocess.run", return_value=mock.Mock(returncode=0, stdout="", stderr="")) as run_mock:
            signing.sign_with_timestamp("signtool.exe", "cert.pfx", "", "target.exe", offline=True)
            self.assertNotIn("/p", run_mock.call_args[0][0])
        if os.name == "nt":
            with mock.patch("smoke_check.ctypes.windll.shell32.IsUserAnAdmin", return_value=0):
                with self.assertRaises(PermissionError):
                    smoke_check.run_local_headless()

    def test_setup_engine_hash_tracks_setup_and_v12_pack(self):
        with tempfile.TemporaryDirectory() as td:
            _write_file(os.path.join(td, "src", "Cargo.toml"), "[workspace]\n")
            _write_file(os.path.join(td, "src", "crates", "ofd_core", "src", "lib.rs"), "pub fn ok() {}\n")
            _write_file(os.path.join(td, "src", "setup_rust", "src", "main.rs"), "fn main() {}\n")
            _write_file(os.path.join(td, "docs", "README.md"), "doc v1\n")
            v12_p = os.path.join(td, "data", "showcase_v12.bin")
            _write_file(v12_p, b"v12_a", binary=True)
            sh_a = rust_build.compute_engine_source_hash(td, "open_franken_setup")
            _write_file(os.path.join(td, "docs", "README.md"), "doc v2\n")
            self.assertEqual(sh_a, rust_build.compute_engine_source_hash(td, "open_franken_setup"))
            _write_file(v12_p, b"v12_b", binary=True)
            sh_b = rust_build.compute_engine_source_hash(td, "open_franken_setup")
            self.assertNotEqual(sh_a, sh_b)

    def test_release_tested_stamp_skips_cargo_test_and_enforces_admin_early(self):
        with tempfile.TemporaryDirectory() as td:
            _write_file(os.path.join(td, "src", "Cargo.toml"), "[workspace]\n")
            _write_file(os.path.join(td, "src", "crates", "ofd_core", "src", "lib.rs"), "pub fn ok() {}\n")
            _write_file(os.path.join(td, "src", "setup_rust", "src", "main.rs"), "fn main() {}\n")
            _write_file(os.path.join(td, "data", "showcase_v12.bin"), b"v12", binary=True)
            sh = rust_build.compute_engine_source_hash(td, "open_franken_setup")
            cache_dir = os.path.join(td, "cache")
            _write_file(os.path.join(cache_dir, "engine", sh, "setup.exe"), b"MZ", binary=True)
            self.assertFalse(rust_build.are_engines_cached_and_tested(td, cache_dir))
            rust_build.mark_engines_tested(td, cache_dir)
            self.assertTrue(rust_build.are_engines_cached_and_tested(td, cache_dir))

            nv_exe = os.path.join(td, "nv.exe")
            out_exe = os.path.join(td, "OpenFrankenDriver_v2_Beta_621.40.exe")
            _write_file(nv_exe, b"MZ", binary=True)
            _write_file(out_exe, b"MZ", binary=True)
            fake_toc = {
                "files": [{"path": "uninstaller.exe"}] * 6,
                "chunks": [{}],
                "paths_lower": {
                    "uninstaller.exe",
                    "showcase/package_meta.json",
                    "display.driver/nv_dispi.inf",
                    "display.driver/nv_disp.cat",
                    "frankendriver/frankendriver.cer",
                    "display.nvcpl/nvcplui.exe",
                },
            }
            with mock.patch("release.inf_utils.find_seven_zip", return_value="7z.exe"), \
                 mock.patch("release.smoke_check.ensure_admin_for_headless"), \
                 mock.patch("release.build_mod.run_build", return_value={"output_exe": out_exe, "driver_version": "621.40", "pkg_meta": {"display_inf": "nv_dispi.inf", "catalog_file": "nv_disp.cat", "nvcpl_required_files": ["nvcplui.exe"]}, "cer_path": None}), \
                 mock.patch("release._run_step") as m_step, \
                 mock.patch("release.rust_build.verify_sfx_overlay_structure", return_value={"archive_offset": 100}), \
                 mock.patch("release.ofb_pack.inspect_ofb", return_value=fake_toc), \
                 mock.patch("release.smoke_check.run_local_headless") as m_headless, \
                 mock.patch("release.sync_release_docs.sync_all", return_value=([], 0)), \
                 mock.patch("release.sync_release_docs.load_ssot", return_value={"version": "621.40", "gpu_count": 70}):
                args = argparse.Namespace(
                    nvidia_exe=nv_exe, unpacked_dir=None, output=out_exe, work_dir=None, offline=True,
                    keep_wsl=False, keep_oem_infs=False, sync_docs=False, check_docs=False,
                    ignore_phase_guard=False, pfx=None, pfx_pass=None, seven_zip="7z.exe",
                    cache_dir=cache_dir, prebuilt_engine=None, rebuild_engine=False, force_rust_tests=False,
                    infverif=None, no_headless_smoke=False, full_extract_test=False, skip_tests=False, keep_work=False,
                )
                release.run_release(args, repo_dir=td)
                self.assertEqual(m_step.call_count, 1)
                m_headless.assert_called_once_with(built_sfx_exe=out_exe, seven_zip="7z.exe", cache_dir=cache_dir, skip_static_cli=True)

                args.force_rust_tests = True
                m_step.reset_mock()
                m_headless.reset_mock()
                release.run_release(args, repo_dir=td)
                self.assertEqual(m_step.call_count, 2)
                m_headless.assert_called_once_with(built_sfx_exe=out_exe, seven_zip="7z.exe", cache_dir=cache_dir)

                with mock.patch("release.smoke_check.ensure_admin_for_headless", side_effect=PermissionError("need admin")):
                    m_step.reset_mock()
                    with self.assertRaises(PermissionError):
                        release.run_release(args, repo_dir=td)
                    m_step.assert_not_called()

    def test_inject_reports_partial_build_skips(self):
        with tempfile.TemporaryDirectory() as td:
            db_p = os.path.join(td, "db.json")
            _write_file(
                db_p,
                json.dumps({
                    "schema_version": 2,
                    "templates": {"ada": {"donor": r"PCI\VEN_10DE&DEV_2684"}, "turing": {"donor": r"PCI\VEN_10DE&DEV_1F08"}},
                    "devices": [{"key": "A", "template": "ada", "hwid": r"PCI\VEN_10DE&DEV_2820", "name": "Ada"}],
                }),
            )
            inf_p = os.path.join(td, "nv_dispi.inf")
            _write_file(
                inf_p,
                "[Manufacturer]\n%NV%=Dev,NTamd64.10.0...17134,NTamd64.10.0...26200\n"
                "[Dev.NTamd64.10.0...17134]\n%D1%=AdaS,PCI\\VEN_10DE&DEV_2684\n%D2%=TurS,PCI\\VEN_10DE&DEV_1F08\n"
                "[Dev.NTamd64.10.0...26200]\n%D1%=AdaS,PCI\\VEN_10DE&DEV_2684\n"
                "[AdaS]\nAddReg=nv_miscBase_addreg__01\n[TurS]\nAddReg=nv_miscBase_addreg__01\n[nv_miscBase_addreg__01]\n[Strings]\n",
            )
            rep = inject.inject(inf_p, db_path=db_p, dry_run=True)
            self.assertEqual(rep["partial_build_skips"], {"26200": ["turing"]})

    def test_sfx_overlay_parser_ignores_rdata_markers(self):
        with tempfile.TemporaryDirectory() as td:
            fake_sfx = os.path.join(td, "fake_sfx.exe")
            pe_hdr = bytearray(0x200)
            pe_hdr[0:2] = b"MZ"
            struct.pack_into("<I", pe_hdr, 0x3C, 0x80)
            pe_hdr[0x80:0x84] = b"PE\x00\x00"
            struct.pack_into("<H", pe_hdr, 0x80 + 6, 1)
            struct.pack_into("<H", pe_hdr, 0x80 + 20, 0xF0)
            sec_off = 0x80 + 24 + 0xF0
            struct.pack_into("<8sIIII", pe_hdr, sec_off, b".rdata\x00\x00", 0x100, 0x1000, 0x100, 0x200)
            rdata = bytearray(0x100)
            fake_in_rdata = b";!@OFD@!1 fake in rdata ;!@OFD_END@!"
            rdata[: len(fake_in_rdata)] = fake_in_rdata
            real_overlay = b";!@OFD@!1\r\nversion=640.00\r\ninstall_dir=%SystemDrive%\\OFD\r\n;!@OFD_END@!\r\nOFB1DUMMY"
            _write_file(fake_sfx, pe_hdr + rdata + real_overlay, binary=True)
            info = rust_build.verify_sfx_overlay_structure(fake_sfx)
            self.assertEqual(info["pe_end"], 0x300)
            self.assertIn("version=640.00", info["meta"])
            self.assertNotIn("fake in rdata", info["meta"])
            self.assertGreater(info["archive_offset"], 0x300)

    def test_run_build_unpacked_dir_runs_real_pipeline_without_7z_extract(self):
        with open(os.path.join(REPO_ROOT, "data", "devices.json"), "r", encoding="utf-8") as df:
            donors = list(dict.fromkeys(v["donor"] for v in json.load(df)["templates"].values()))
        donor_lines = "\r\n".join(f"%D{i}% = AdaSec, {h}" for i, h in enumerate(donors))
        donor_strs = "\r\n".join(f'D{i} = "Donor{i}"' for i in range(len(donors)))
        prof = build.load_build_profile(REPO_ROOT)

        with tempfile.TemporaryDirectory() as td, contextlib.ExitStack() as stack:
            src_unpacked = os.path.join(td, "pre_unpacked")
            work_d = os.path.join(td, "work")
            out_e = os.path.join(td, "OpenFrankenDriver_v2_Beta_625.10.exe")
            prebuilt = os.path.join(td, "prebuilt")
            pfx_p = os.path.join(td, "test.pfx")
            cer_p = os.path.join(td, "test.cer")
            for p in (pfx_p, cer_p, os.path.join(prebuilt, "setup.exe")):
                _write_file(p, b"MZ", binary=True)

            _write_file(os.path.join(src_unpacked, "Display.Driver", "DisplayDriver.nvi"), '<nvi version="625.10"></nvi>')
            _write_file(
                os.path.join(src_unpacked, "Display.Driver", "nv_dispi.inf"),
                "[Version]\r\nCatalogFile = nv_disp.cat\r\n"
                "[Manufacturer]\r\n%NV% = NVIDIA_Devices, NTamd64.10.0...17134\r\n"
                f"[NVIDIA_Devices.NTamd64.10.0...17134]\r\n{donor_lines}\r\n"
                "[AdaSec]\r\nAddReg = nv_miscBase_addreg__01\r\n"
                "[nv_miscBase_addreg__01]\r\nHKR,,Dummy,%REG_DWORD%,0\r\n"
                f"[Strings]\r\nNV = \"NVIDIA\"\r\n{donor_strs}\r\n",
            )
            os.makedirs(os.path.join(src_unpacked, "Display.Driver", "NVCPL"), exist_ok=True)
            with zipfile.ZipFile(os.path.join(src_unpacked, "Display.Driver", "NVCPL", "NVCPL_x64.appx"), "w") as zf:
                for req_fn in prof["nvcpl"]["required_files"]:
                    zf.writestr(req_fn, _make_synthetic_pe(["KERNEL32.dll"]))
            _write_file(
                os.path.join(src_unpacked, "PhysX", "PhysX.nvi"),
                '<nvi><strings><string name="version" value="9.26"/></strings>'
                '<phases><standard phase="addRegistries64">'
                '<addRegistry keyName="SOFTWARE\\AGEIA Technologies" valueName="Ver" type="REG_SZ" value="9.26"/>'
                "</standard></phases></nvi>",
            )
            _write_file(os.path.join(src_unpacked, "HDAudio", "nvhda.inf"), "[Version]\r\nSignature=$WINDOWS NT$\r\n")
            _write_file(os.path.join(src_unpacked, "PPC", "nvppc.inf"), "[Version]\r\nSignature=$WINDOWS NT$\r\n")
            _write_file(os.path.join(src_unpacked, "MSVCRT", "vc_redist.x64.exe"), b"MZ", binary=True)
            _write_file(os.path.join(src_unpacked, "MSVCRT", "vc_redist.x86.exe"), b"MZ", binary=True)

            def _fake_prep_nvpi(unpack_dir, profile, cache_dir, offline=False):
                for fn in profile["nvpi"]["files"]:
                    _write_file(os.path.join(unpack_dir, "NVProfileInspector", fn), b"NVPI", binary=True)

            def _fake_pack_ofb(src_d, out_ofb, **kw):
                _write_file(out_ofb, b"OFB1_FAKE_ARCHIVE", binary=True)
                return {"paths_lower": set()}

            def _fake_sub(cmd, **kw):
                exe_l = os.path.basename(cmd[0]).lower()
                if "makecat" in exe_l:
                    _write_file(os.path.join(work_d, "driver_unpacked", "Display.Driver", "nv_disp.cat"), b"CAT", binary=True)
                return mock.Mock(returncode=0, stdout="", stderr="")

            stack.enter_context(mock.patch("build.inf_utils.find_seven_zip", return_value="7z.exe"))
            stack.enter_context(mock.patch("build.inf_utils.find_tool", return_value="tool.exe"))
            stack.enter_context(mock.patch("build.inf_utils.find_infverif", return_value=None))
            stack.enter_context(mock.patch("build.signing.resolve_signing_certs", return_value=(pfx_p, cer_p)))
            stack.enter_context(mock.patch("build.signing.sign_with_timestamp"))
            stack.enter_context(mock.patch("build.prepare_nvpi", side_effect=_fake_prep_nvpi))
            stack.enter_context(mock.patch("build.ofb_pack.pack_ofb", side_effect=_fake_pack_ofb))
            stack.enter_context(mock.patch("smoke_check.subprocess.run", return_value=mock.Mock(returncode=0, stdout="", stderr="")))
            m_sub = stack.enter_context(mock.patch("build.subprocess.run", side_effect=_fake_sub))

            b_args = argparse.Namespace(
                nvidia_exe=None, unpacked_dir=src_unpacked, output=out_e, work_dir=work_d,
                cache_dir=os.path.join(td, "cache"), offline=True, audit_only=False,
                pfx=pfx_p, pfx_pass="1234", seven_zip="7z.exe", signtool="signtool.exe",
                makecat="makecat.exe", infverif=None, ignore_phase_guard=False,
                keep_wsl=False, keep_oem_infs=False, sync_docs=False,
                prebuilt_engine=prebuilt, rebuild_engine=False, keep_work=False,
            )
            res = build.run_build(b_args, repo_dir=REPO_ROOT)
            self.assertEqual(res["driver_version"], "625.10")
            self.assertTrue(os.path.isfile(out_e))
            # Only makecat (zero 7z x or 7z a calls)!
            cmds = [c.args[0] for c in m_sub.call_args_list]
            self.assertFalse(any(os.path.basename(cmd[0]).lower().startswith("7z") for cmd in cmds))


class TestVhdVerify(unittest.TestCase):
    def test_vhd_guest_cmd_and_rollback(self):
        live_cmd = vhd_verify.build_guest_verify_cmd("OFD.exe", uninstall_after=True)
        self.assertIn("--silent --lang=en --clean", live_cmd)
        self.assertIn("vhd_verify_report.txt", live_cmd)
        self.assertIn("--verify-installed --lang=en", live_cmd)
        self.assertIn("VERIFY_INSTALLED_EXIT=!VRC!", live_cmd)
        self.assertIn("enabledelayedexpansion", live_cmd)
        self.assertIn("UNINSTALL_EXIT=!URC!", live_cmd)
        self.assertIn('if not "!URC!"=="0" if not "!URC!"=="3010" set "RC=!URC!"', live_cmd)
        self.assertLess(live_cmd.index("--verify-installed"), live_cmd.index("--uninstall"))

        with mock.patch("vhd_verify.is_admin", return_value=False):
            with self.assertRaises(PermissionError):
                vhd_verify.rollback_vhd("win11")
        with tempfile.TemporaryDirectory() as td:
            clean = os.path.join(td, "Clean.vhd")
            delta = os.path.join(td, "Delta.vhd")
            _write_file(clean, b"VHD_PARENT", binary=True)
            _write_file(delta, b"OLD_DELTA", binary=True)
            with mock.patch("vhd_verify.is_admin", return_value=True), mock.patch("vhd_verify._run_diskpart") as dp:
                res = vhd_verify.rollback_vhd("win11", vhd=delta, clean_vhd=clean)
                self.assertEqual(res, delta)
                self.assertFalse(os.path.exists(delta))
                self.assertIn(f'create vdisk file="{delta}" parent="{clean}"', dp.call_args[0][0])

        with mock.patch("vhd_verify.subprocess.run", return_value=mock.Mock(returncode=1, stdout=None, stderr=None)) as m_dp:
            with self.assertRaises(RuntimeError):
                vhd_verify._run_diskpart("detail vdisk\n")
            if os.name == "nt":
                self.assertEqual(m_dp.call_args.kwargs.get("encoding"), "oem")
            self.assertEqual(m_dp.call_args.kwargs.get("errors"), "replace")

    def test_vhd_collect_logs_and_release_forwards_cache(self):
        with tempfile.TemporaryDirectory() as td:
            win_root = os.path.join(td, "vhd_root")
            ofd_test = os.path.join(win_root, "OFD_Test")
            pd_dir = os.path.join(win_root, "ProgramData", "OpenFrankenDriver")
            out_dir = os.path.join(td, "collected")
            for p, data in [
                (os.path.join(ofd_test, "vhd_verify_report.txt"), "ok"),
                (os.path.join(ofd_test, "setup_install.log"), "install"),
                (os.path.join(ofd_test, "setup.log"), "uninstall"),
                (os.path.join(pd_dir, "setup.log"), "pd"),
            ]:
                _write_file(p, data)
            with mock.patch("vhd_verify.is_admin", return_value=True), \
                 mock.patch("vhd_verify.resolve_vhd_paths", return_value=(__file__, __file__)), \
                 mock.patch("vhd_verify.pick_free_drive_letter", return_value="Z"), \
                 mock.patch("vhd_verify._attach_vhd_find_windows_root", return_value=win_root), \
                 mock.patch("vhd_verify._run_diskpart"):
                copied = vhd_verify.collect_vhd_logs(out_dir=out_dir)
            self.assertEqual({os.path.basename(p) for p in copied}, {"vhd_verify_report.txt", "setup_install.log", "setup.log", "programdata_setup.log"})

        with tempfile.TemporaryDirectory() as td:
            nvidia_exe = os.path.join(td, "nvidia.exe")
            out_exe = os.path.join(td, "OpenFrankenDriver_v2_Beta_621.40.exe")
            _write_file(nvidia_exe, b"MZ", binary=True)
            _write_file(out_exe, b"MZ", binary=True)
            fake_toc = {
                "files": [{"path": "uninstaller.exe"}] * 6,
                "chunks": [{}],
                "paths_lower": {
                    "uninstaller.exe",
                    "showcase/package_meta.json",
                    "display.driver/nv_dispi.inf",
                    "display.driver/nv_disp.cat",
                    "frankendriver/frankendriver.cer",
                    "display.nvcpl/nvcplui.exe",
                },
            }
            with mock.patch("release.inf_utils.find_seven_zip", return_value="7z.exe"), \
                 mock.patch("release.smoke_check.ensure_admin_for_headless"), \
                 mock.patch("release.rust_build.are_engines_cached_and_tested", return_value=False), \
                 mock.patch("release.rust_build.mark_engines_tested"), \
                 mock.patch("release.build_mod.run_build", return_value={"output_exe": out_exe, "driver_version": "621.40", "pkg_meta": {"display_inf": "nv_dispi.inf", "catalog_file": "nv_disp.cat", "nvcpl_required_files": ["nvcplui.exe"]}, "cer_path": None}), \
                 mock.patch("release.rust_build.verify_sfx_overlay_structure", return_value={"archive_offset": 100}), \
                 mock.patch("release.ofb_pack.inspect_ofb", return_value=fake_toc), \
                 mock.patch("release.smoke_check.run_local_headless") as m_headless, \
                 mock.patch("release.sync_release_docs.sync_all", return_value=([], 0)), \
                 mock.patch("release.sync_release_docs.load_ssot", return_value={"version": "621.40", "gpu_count": 70}):
                args = argparse.Namespace(
                    nvidia_exe=nvidia_exe, output=out_exe, work_dir=None, offline=True,
                    keep_wsl=False, keep_oem_infs=False, sync_docs=False, check_docs=False,
                    ignore_phase_guard=False, pfx=None, pfx_pass=None, seven_zip="7z.exe",
                    cache_dir="rel_cache", prebuilt_engine="rel_prebuilt", rebuild_engine=False,
                    infverif=None, no_headless_smoke=False, full_extract_test=False, skip_tests=True, keep_work=False,
                )
                release.run_release(args, repo_dir=REPO_ROOT)
                m_headless.assert_called_once_with(built_sfx_exe=out_exe, seven_zip="7z.exe", cache_dir="rel_cache", prebuilt_engine_dir="rel_prebuilt")

    def test_vhd_prepare_verdict_and_release_notes_parity(self):
        with open(os.path.join(REPO_ROOT, "data", "games_showcase.json"), "r", encoding="utf-8") as f:
            sc_items = json.load(f)
        with open(os.path.join(REPO_ROOT, "data", "showcase_v12.bin"), "rb") as f:
            hdr = f.read(12)
        self.assertTrue(hdr.startswith(b"OFD_V12\x02"))
        self.assertEqual(struct.unpack_from("<H", hdr, 8)[0], len(sc_items))

        with tempfile.TemporaryDirectory() as td:
            rep_ok = os.path.join(td, "ok", "vhd_verify_report.txt")
            rep_bad = os.path.join(td, "bad", "vhd_verify_report.txt")
            _write_file(rep_ok, "INSTALL_EXIT=3010\nVERIFY_INSTALLED_EXIT=0\nUNINSTALL_EXIT=0\n")
            _write_file(rep_bad, "INSTALL_EXIT=0\nVERIFY_INSTALLED_EXIT=1\n")
            self.assertTrue(vhd_verify.parse_vhd_verify_report(rep_ok)["ok"])
            self.assertFalse(vhd_verify.parse_vhd_verify_report(rep_bad)["ok"])

            inst = os.path.join(td, "OpenFrankenDriver_v2_Beta_625.10.exe")
            _write_file(inst, b"MZ", binary=True)
            with mock.patch("vhd_verify.rollback_vhd") as m_rb, mock.patch("vhd_verify.stage_vhd") as m_st:
                vhd_verify.prepare_vhd(target="all", installer_path=inst, uninstall_after=True)
                self.assertEqual([c.kwargs["target"] for c in m_rb.call_args_list], ["win10", "win11"])
                self.assertEqual([c.kwargs["register_runonce"] for c in m_st.call_args_list], [True, True])
            with mock.patch("vhd_verify.collect_vhd_logs", return_value=[rep_bad]):
                self.assertFalse(vhd_verify.collect_vhd_with_verdict(target="win11"))
            with mock.patch("vhd_verify.collect_vhd_logs", return_value=[rep_ok]):
                self.assertTrue(vhd_verify.collect_vhd_with_verdict(target="win11"))

        readme_en = open(os.path.join(REPO_ROOT, "README_EN.md"), encoding="utf-8").read()
        ssot = {"version": "625.20", "size_mib": 810, "size_mb": 849, "gpu_count": 70, "other_gpu_count": 64, "showcase_count": 17, "nvpi_version": "3.0.2.1"}
        gh_url = "https://github.com/lnp/OpenFrankenDriver/releases/download/v2/test.exe"
        up1 = sync_release_docs.update_readme_text(readme_en, ssot, is_ru=False, download_url=gh_url)
        self.assertIn(gh_url, up1)
        gh_url2 = "https://mirror.example.org/OpenFrankenDriver_625.20.exe"
        up2 = sync_release_docs.update_readme_text(up1, ssot, is_ru=False, download_url=gh_url2)
        self.assertIn(gh_url2, up2)
        self.assertNotIn(gh_url, up2)

        notes = sync_release_docs.render_release_notes_md({
            "version": "625.20",
            "exe_name": "OpenFrankenDriver_v2_Beta_625.20.exe",
            "size_bytes": 849346560,
            "sha256": "deadbeef",
            "mutant_gpu_count": 70,
            "component_versions": {"display": "625.20", "physx": "9.26", "hdaudio": "1.4.6", "vcpp": "14.42", "nvpi": "3.0.2.1"},
        }, download_url=gh_url2)
        self.assertLess(notes.index("Установка, совместимость"), notes.index("UI и графические изменения"))
        self.assertLess(notes.index("Installation, Compatibility"), notes.index("UI & Graphics Changes"))
        self.assertIn("deadbeef", notes)

    def test_vhd_3010_reboot_continuation(self):
        cmd_no_uninst = vhd_verify.build_guest_verify_cmd("OFD.exe", uninstall_after=False)
        cmd_uninst = vhd_verify.build_guest_verify_cmd("OFD.exe", uninstall_after=True)
        for script in (cmd_no_uninst, cmd_uninst):
            self.assertIn('set "FLAG=%~dp0phase2.flag"', script)
            self.assertIn('if exist "%FLAG%" goto :phase2', script)
            self.assertIn('if "%RC%"=="3010" (', script)
            self.assertIn('echo 3010 > "%FLAG%"', script)
            self.assertIn("HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\RunOnce", script)
            self.assertIn("OFDHeadlessVerify", script)
            self.assertIn("REBOOT_SCHEDULED=1", script)
            self.assertIn("shutdown /r /t 2 /f", script)
            self.assertIn("exit /b 3010", script)
            self.assertIn(":phase2", script)
            self.assertIn("PHASE2_POST_REBOOT=1", script)
            self.assertLess(script.index("goto :phase2"), script.index('"%~dp0OFD.exe"'))
            self.assertLess(script.index("shutdown /r /t 2 /f"), script.index("\r\n:phase2\r\n"))
        self.assertNotIn("--uninstall", cmd_no_uninst)
        self.assertIn("--uninstall --silent --lang=en", cmd_uninst)
        self.assertLess(cmd_uninst.index("\r\n:phase2\r\n"), cmd_uninst.index("--verify-installed"))
        self.assertLess(cmd_uninst.index("--verify-installed"), cmd_uninst.index("--uninstall"))

        with tempfile.TemporaryDirectory() as td:
            p1_only = os.path.join(td, "p1_report.txt")
            p2_done = os.path.join(td, "p2_report.txt")
            _write_file(p1_only, "INSTALL_EXIT=3010\nREBOOT_SCHEDULED=1\n")
            _write_file(p2_done, "INSTALL_EXIT=3010\nREBOOT_SCHEDULED=1\nPHASE2_POST_REBOOT=1\nVERIFY_INSTALLED_EXIT=0\nUNINSTALL_EXIT=0\n")
            res1 = vhd_verify.parse_vhd_verify_report(p1_only)
            res2 = vhd_verify.parse_vhd_verify_report(p2_done)
            self.assertFalse(res1["ok"])
            self.assertEqual((res1["install_exit"], res1["verify_exit"]), (3010, None))
            self.assertTrue(res2["ok"])
            self.assertEqual((res2["install_exit"], res2["verify_exit"], res2["uninstall_exit"]), (3010, 0, 0))


if __name__ == "__main__":
    unittest.main()
