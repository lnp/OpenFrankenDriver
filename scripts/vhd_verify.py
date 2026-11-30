"""Headless VHD staging/rollback/collection and local non-admin headless engine smoke verifier."""

import argparse
import ctypes
import json
import os
import re
import shutil
import string
import struct
import subprocess
import sys
import tempfile

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.dirname(SCRIPT_DIR)
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

VHD_PRESETS = {
    "win11": (r"D:\TestWin.vhd", r"D:\TestWin_Clean.vhd"),
    "win10": (r"D:\TestWin10.vhd", r"D:\TestWin10_Clean.vhd"),
}


def is_admin():
    """Return True when running with Windows Administrator privileges."""
    try:
        return bool(ctypes.windll.shell32.IsUserAnAdmin())
    except Exception:
        return False


def resolve_vhd_paths(target="win11", vhd=None, clean_vhd=None):
    """Resolve delta and clean-parent VHD paths for the given preset target."""
    default_vhd, default_clean = VHD_PRESETS[target]
    return os.path.abspath(vhd or default_vhd), os.path.abspath(clean_vhd or default_clean)


def build_diskpart_rollback_script(vhd_path, clean_vhd_path):
    """Return diskpart commands to recreate a differencing VHD from a clean parent."""
    return f'create vdisk file="{vhd_path}" parent="{clean_vhd_path}"\n'


def build_diskpart_attach_script(vhd_path, drive_letter):
    """Return diskpart commands to attach a VHD and assign a temporary drive letter to the OS partition."""
    return (
        f'select vdisk file="{vhd_path}"\n'
        "attach vdisk\n"
        "select partition 1\n"
        "detail disk\n"
        f"assign letter={drive_letter}\n"
    )


def build_diskpart_assign_partition_script(disk_num, part_num, drive_letter):
    return f"select disk {disk_num}\nselect partition {part_num}\nassign letter={drive_letter}\n"


def build_diskpart_detach_script(vhd_path):
    """Return diskpart commands to detach a mounted VHD cleanly."""
    return f'select vdisk file="{vhd_path}"\ndetach vdisk\n'


def pick_free_drive_letter():
    """Return an unused Windows drive letter preferring Z..M."""
    bitmask = ctypes.windll.kernel32.GetLogicalDrives()
    used = {string.ascii_uppercase[i] for i in range(26) if bitmask & (1 << i)}
    for ch in reversed("MNOPQRSTUVWXYZ"):
        if ch not in used:
            return ch
    raise RuntimeError("No free drive letters available for VHD mount.")


def _run_diskpart(script_text):
    fd, tmp_path = tempfile.mkstemp(prefix="ofd_dp_", suffix=".txt")
    try:
        with os.fdopen(fd, "w", encoding="ascii") as f:
            f.write(script_text)
        res = subprocess.run(["diskpart", "/s", tmp_path], capture_output=True, text=True, check=False)
        if res.returncode != 0:
            raise RuntimeError(
                f"diskpart failed (rc={res.returncode}): {(res.stderr or res.stdout).strip()}"
            )
        return res.stdout
    finally:
        if os.path.isfile(tmp_path):
            os.remove(tmp_path)


def build_guest_verify_cmd(installer_rel="OpenFrankenDriver.exe", mode="dry-run", uninstall_after=False):
    """Generate unattended headless verification batch script for inside a test VHD."""
    flags = "--silent --lang=en"
    if mode == "dry-run":
        flags += " --dry-run"
    else:
        flags += " --clean"
    lines = [
        "@echo off",
        "setlocal enabledelayedexpansion",
        'set "OUT=%~dp0vhd_verify_report.txt"',
        'echo OFD VHD Headless Verification (%DATE% %TIME%) > "%OUT%"',
        f'echo MODE={mode} FLAGS={flags} >> "%OUT%"',
        f'"%~dp0{installer_rel}" {flags}',
        'set "RC=%ERRORLEVEL%"',
        'echo INSTALL_EXIT=%RC% >> "%OUT%"',
    ]
    if uninstall_after and mode == "live":
        lines.extend([
            'if "%RC%"=="0" (',
            r'  "%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --uninstall --silent --lang=en',
            '  set "URC=!ERRORLEVEL!"',
            '  echo UNINSTALL_EXIT=!URC! >> "%OUT%"',
            ")",
        ])
    lines.extend([
        r'if exist "%ProgramData%\OpenFrankenDriver\setup.log" copy /y "%ProgramData%\OpenFrankenDriver\setup.log" "%~dp0setup.log" >nul',
        "exit /b %RC%",
    ])
    return "\r\n".join(lines) + "\r\n"


def _attach_vhd_find_windows_root(vhd_path, drive_letter):
    """Attach VHD, try partition assignment, and locate Windows root drive."""
    _run_diskpart(f'select vdisk file="{vhd_path}"\nattach vdisk\n')
    try:
        out = _run_diskpart(f'select vdisk file="{vhd_path}"\ndetail vdisk\n')
        disk_num = None
        for line in out.splitlines():
            dm = re.search(
                r"(?:Associated disk|Связанный диск)[^0-9\r\n]*(\d+)|(?:Disk|Диск)\s+(\d+)\s+(?:Online|В сети)",
                line,
                re.I,
            )
            if dm:
                disk_num = int(dm.group(1) or dm.group(2))
                break
        if disk_num is None:
            raise RuntimeError(f"Could not determine attached VHD disk number:\n{out}")

        parts_out = _run_diskpart(f"select disk {disk_num}\nlist partition\n")
        part_nums = [int(m.group(1)) for m in re.finditer(r"(?:Partition|Раздел)\s+(\d+)", parts_out, re.I)]
        for pnum in part_nums:
            try:
                _run_diskpart(build_diskpart_assign_partition_script(disk_num, pnum, drive_letter))
            except RuntimeError:
                continue
            win_dir = os.path.join(f"{drive_letter}:\\", "Windows", "System32")
            if os.path.isdir(win_dir):
                return f"{drive_letter}:\\"
            _run_diskpart(f"select disk {disk_num}\nselect partition {pnum}\nremove letter={drive_letter}\n")
        raise RuntimeError(f"Attached VHD {vhd_path} has no Windows\\System32 partition.")
    except Exception:
        try:
            _run_diskpart(build_diskpart_detach_script(vhd_path))
        except Exception:
            pass
        raise


def rollback_vhd(target="win11", vhd=None, clean_vhd=None):
    """Recreate differencing VHD from its read-only clean parent via diskpart."""
    if not is_admin():
        raise PermissionError("Administrator privileges required for VHD rollback (diskpart).")
    vhd_path, clean_path = resolve_vhd_paths(target, vhd, clean_vhd)
    if not os.path.isfile(clean_path):
        raise FileNotFoundError(f"Clean parent VHD not found: {clean_path}")
    if os.path.isfile(vhd_path):
        os.remove(vhd_path)
    _run_diskpart(build_diskpart_rollback_script(vhd_path, clean_path))
    print(f"[+] VHD reset complete: {vhd_path} <- {clean_path}")
    return vhd_path


def stage_vhd(target="win11", installer_path=None, mode="dry-run", uninstall_after=False, vhd=None, clean_vhd=None, register_runonce=False):
    """Mount VHD, stage installer + headless runner to <VHD>:\\OFD_Test, optionally register RunOnce, and detach."""
    if not is_admin():
        raise PermissionError("Administrator privileges required for VHD staging (diskpart).")
    if not installer_path or not os.path.isfile(installer_path):
        raise FileNotFoundError(f"Installer executable not found: {installer_path}")
    vhd_path, _ = resolve_vhd_paths(target, vhd, clean_vhd)
    if not os.path.isfile(vhd_path):
        raise FileNotFoundError(f"Target VHD not found: {vhd_path}")

    letter = pick_free_drive_letter()
    root = _attach_vhd_find_windows_root(vhd_path, letter)
    try:
        stage_dir = os.path.join(root, "OFD_Test")
        os.makedirs(stage_dir, exist_ok=True)
        dst_exe = os.path.join(stage_dir, "OpenFrankenDriver.exe")
        shutil.copy2(installer_path, dst_exe)
        cmd_path = os.path.join(stage_dir, "run_verify.cmd")
        with open(cmd_path, "w", encoding="ascii", newline="") as f:
            f.write(build_guest_verify_cmd("OpenFrankenDriver.exe", mode=mode, uninstall_after=uninstall_after))

        if register_runonce:
            sw_hive = os.path.join(root, "Windows", "System32", "config", "SOFTWARE")
            hive_key = r"HKLM\OFD_VHD_SW"
            subprocess.run(["reg", "load", hive_key, sw_hive], check=True)
            try:
                subprocess.run(
                    [
                        "reg", "add", rf"{hive_key}\Microsoft\Windows\CurrentVersion\RunOnce",
                        "/v", "OFDHeadlessVerify", "/t", "REG_SZ",
                        "/d", r"cmd.exe /c C:\OFD_Test\run_verify.cmd", "/f",
                    ],
                    check=True,
                )
            finally:
                subprocess.run(["reg", "unload", hive_key], check=False)

        print(f"[+] Staged VHD headless verification -> {stage_dir} inside {vhd_path}")
        return stage_dir
    finally:
        _run_diskpart(build_diskpart_detach_script(vhd_path))


def collect_vhd_logs(target="win11", out_dir=None, vhd=None, clean_vhd=None):
    """Mount VHD, extract C:\\OFD_Test logs and ProgramData\\OpenFrankenDriver\\setup.log, and detach."""
    if not is_admin():
        raise PermissionError("Administrator privileges required for VHD log collection (diskpart).")
    vhd_path, _ = resolve_vhd_paths(target, vhd, clean_vhd)
    if not os.path.isfile(vhd_path):
        raise FileNotFoundError(f"Target VHD not found: {vhd_path}")
    out = os.path.abspath(out_dir or os.path.join(REPO_ROOT, "build_temp", f"vhd_logs_{target}"))
    os.makedirs(out, exist_ok=True)

    letter = pick_free_drive_letter()
    root = _attach_vhd_find_windows_root(vhd_path, letter)
    copied = []
    try:
        candidates = [
            os.path.join(root, "OFD_Test", "vhd_verify_report.txt"),
            os.path.join(root, "OFD_Test", "setup.log"),
            os.path.join(root, "ProgramData", "OpenFrankenDriver", "setup.log"),
        ]
        for idx, src in enumerate(candidates):
            if os.path.isfile(src):
                name = os.path.basename(src)
                if idx == 2 and os.path.isfile(os.path.join(out, name)):
                    name = "programdata_setup.log"
                dst = os.path.join(out, name)
                shutil.copy2(src, dst)
                copied.append(dst)
        print(f"[+] Collected {len(copied)} VHD log file(s) -> {out}")
        return copied
    finally:
        _run_diskpart(build_diskpart_detach_script(vhd_path))


def _run_checked_cli(exe_path, args, expected_rc=0, label="CLI"):
    res = subprocess.run([exe_path, *args], capture_output=True, text=True, check=False)
    if res.returncode != expected_rc:
        raise RuntimeError(
            f"{label} failed ({exe_path} {' '.join(args)}): rc={res.returncode} (expected {expected_rc})\n"
            f"stdout={res.stdout.strip()}\nstderr={res.stderr.strip()}"
        )
    return res.stdout


def _find_pe_end(head):
    """Compute byte offset where PE sections end (matching sfx_meta::find_pe_end)."""
    if len(head) < 0x40 or head[:2] != b"MZ":
        raise RuntimeError("Invalid PE MZ header")
    e_lfanew = struct.unpack_from("<I", head, 0x3C)[0]
    if e_lfanew + 24 > len(head) or head[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
        raise RuntimeError("Invalid PE NT header")
    num_sec = struct.unpack_from("<H", head, e_lfanew + 6)[0]
    opt_sz = struct.unpack_from("<H", head, e_lfanew + 20)[0]
    sec_tbl = e_lfanew + 24 + opt_sz
    sec_end = sec_tbl + num_sec * 40
    if sec_end > len(head):
        raise RuntimeError("PE section table exceeds header buffer")
    max_raw = sec_end
    for i in range(num_sec):
        off = sec_tbl + i * 40
        _, _, _, raw_sz, raw_ptr = struct.unpack_from("<8sIIII", head, off)
        if raw_ptr > 0:
            max_raw = max(max_raw, raw_ptr + raw_sz)
    return max_raw


def verify_sfx_overlay_structure(exe_path):
    """Pure-Python PE-overlay structural verification of ;!@OFD@!1 block + 7z header (ignores .rdata)."""
    head_limit = 16 * 1024 * 1024
    with open(exe_path, "rb") as f:
        data = f.read(head_limit)
    pe_end = _find_pe_end(data)
    overlay = data[pe_end:]
    start = overlay.find(b";!@OFD@!1")
    end = overlay.find(b";!@OFD_END@!", max(0, start))
    if start < 0 or end <= start:
        raise RuntimeError(f"Missing ;!@OFD@!1 ... ;!@OFD_END@! overlay block after pe_end={pe_end} in {exe_path}")
    meta_txt = overlay[start:end].decode("utf-8", errors="replace")
    if "version=" not in meta_txt or "install_dir=" not in meta_txt:
        raise RuntimeError(f"Incomplete ;!@OFD@!1 overlay metadata in {exe_path}: {meta_txt!r}")
    seven_rel = overlay.find(b"7z\xbc\xaf'\x1c", end)
    if seven_rel < 0:
        raise RuntimeError(f"Missing 7z signature after ;!@OFD_END@! in {exe_path}")
    return {"meta": meta_txt, "pe_end": pe_end, "archive_offset": pe_end + seven_rel}


def run_local_headless(setup_exe=None, sfx_stub_exe=None, built_sfx_exe=None):
    """Execute non-admin headless verification against compiled setup.exe, sfx_stub.exe, and optional built SFX."""
    release_dir = os.path.join(REPO_ROOT, "src", "target", "release")
    setup_bin = os.path.abspath(setup_exe or os.path.join(release_dir, "setup.exe"))
    sfx_bin = os.path.abspath(sfx_stub_exe or os.path.join(release_dir, "sfx_stub.exe"))

    if not os.path.isfile(setup_bin):
        raise FileNotFoundError(f"setup.exe not found for headless smoke: {setup_bin}")
    if not os.path.isfile(sfx_bin):
        raise FileNotFoundError(f"sfx_stub.exe not found for headless smoke: {sfx_bin}")

    help_out = _run_checked_cli(setup_bin, ["--help"], expected_rc=0, label="setup --help")
    if "OpenFrankenDriver Setup Engine" not in help_out:
        raise RuntimeError(f"Unexpected setup --help output: {help_out!r}")
    ver_out = _run_checked_cli(setup_bin, ["--version"], expected_rc=0, label="setup --version")
    if "open_franken_setup" not in ver_out:
        raise RuntimeError(f"Unexpected setup --version output: {ver_out!r}")
    _run_checked_cli(setup_bin, ["--bogus-invalid-flag"], expected_rc=2, label="setup unknown flag")
    _run_checked_cli(setup_bin, ["--validate-package", "--verify-installed"], expected_rc=2, label="setup conflicting modes")

    with tempfile.TemporaryDirectory(prefix="ofd_headless_pkg_") as td:
        for sub in ("Showcase", "FrankenDriver", "Display.Driver", "Display.NVCPL", "PhysX"):
            os.makedirs(os.path.join(td, sub), exist_ok=True)
        with open(os.path.join(td, "Showcase", "package_meta.json"), "w", encoding="utf-8") as f:
            json.dump(
                {
                    "driver_version": "640.00",
                    "display_inf": "nv_dispi.inf",
                    "display_verify_files": ["nvinfo.pb", "nvapi64.dll"],
                },
                f,
            )
        with open(os.path.join(td, "FrankenDriver", "FrankenDriver.cer"), "wb") as f:
            f.write(b"DUMMY_CER")
        with open(os.path.join(td, "Display.Driver", "nv_disp.cat"), "wb") as f:
            f.write(b"DUMMY_CAT")
        with open(os.path.join(td, "Display.Driver", "nv_dispi.inf"), "w", encoding="utf-8") as f:
            f.write(
                "[Version]\nProvider = %NVIDIA%\n[NVIDIA_Devices.NTamd64]\n"
                "%GPU% = Sec, PCI\\VEN_10DE&DEV_249D\n[Sec_AddReg]\nHKR,,RM1457588,%REG_DWORD%,1\n"
                "[Strings]\nNVIDIA = \"NVIDIA\"\nGPU = \"NVIDIA Mutant\"\n"
            )
        for cpl_fn in ("nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"):
            with open(os.path.join(td, "Display.NVCPL", cpl_fn), "wb") as f:
                f.write(b"MZ")
        with open(os.path.join(td, "PhysX", "physx_manifest.json"), "w", encoding="utf-8") as f:
            json.dump({"version": "9.23.0", "confirm_files": [], "files": [], "registry": []}, f)
        shutil.copy2(setup_bin, os.path.join(td, "setup.exe"))
        staged_setup = os.path.join(td, "setup.exe")
        log_path = os.path.join(td, "custom_setup.log")
        val_rep = os.path.join(td, "validate_report.json")
        dry_rep = os.path.join(td, "dry_report.json")
        _run_checked_cli(
            setup_bin,
            ["--validate-package", "--package-dir", td, "--log-file", log_path, "--report-json", val_rep],
            expected_rc=0,
            label="setup --validate-package",
        )
        with open(val_rep, "r", encoding="utf-8") as rf:
            vp = json.load(rf)
        if not vp.get("ok") or not os.path.isfile(log_path):
            raise RuntimeError(f"--validate-package report/log missing or failed: {vp}")
        _run_checked_cli(
            staged_setup,
            ["--dry-run", "--silent", "--lang=en", "--log-file", log_path, "--report-json", dry_rep],
            expected_rc=0,
            label="setup --dry-run",
        )
        with open(dry_rep, "r", encoding="utf-8") as rf:
            dp = json.load(rf)
        if not dp.get("ok"):
            raise RuntimeError(f"--dry-run JSON report failed: {dp}")
        _run_checked_cli(
            staged_setup,
            ["--uninstall", "--dry-run", "--silent", "--lang=en", "--log-file", log_path],
            expected_rc=0,
            label="setup --uninstall --dry-run",
        )
        ver_inst_rep = os.path.join(td, "verify_installed.json")
        res_vi = subprocess.run(
            [setup_bin, "--verify-installed", "--package-dir", td, "--log-file", log_path, "--report-json", ver_inst_rep],
            capture_output=True,
            text=True,
            check=False,
        )
        if res_vi.returncode not in (0, 1) or not os.path.isfile(ver_inst_rep):
            raise RuntimeError(f"--verify-installed unexpected failure: rc={res_vi.returncode}")

    sfx_help = _run_checked_cli(sfx_bin, ["--help"], expected_rc=0, label="sfx_stub --help")
    if "OpenFrankenDriver Monolithic SFX Launcher" not in sfx_help:
        raise RuntimeError(f"Unexpected sfx_stub --help output: {sfx_help!r}")
    sfx_ver = _run_checked_cli(sfx_bin, ["--version"], expected_rc=0, label="sfx_stub --version")
    if "open_franken_sfx" not in sfx_ver:
        raise RuntimeError(f"Unexpected sfx_stub --version output: {sfx_ver!r}")
    _run_checked_cli(sfx_bin, ["--bogus-invalid-flag"], expected_rc=2, label="sfx_stub unknown flag")

    if built_sfx_exe:
        info = verify_sfx_overlay_structure(built_sfx_exe)
        print(f"[+] Built SFX overlay verified ({built_sfx_exe}): archive_offset={info['archive_offset']}")

    print(f"[+] Local headless CLI + dry-run verification passed: {setup_bin}, {sfx_bin}")
    return True


def main(argv=None):
    parser = argparse.ArgumentParser(description="Headless VHD test runner and local non-admin engine smoke verifier")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_loc = sub.add_parser("local-headless", help="Run non-admin headless CLI + dry-run checks on setup.exe & sfx_stub.exe")
    p_loc.add_argument("--setup-exe", help="Path to setup.exe")
    p_loc.add_argument("--sfx-stub-exe", help="Path to sfx_stub.exe")
    p_loc.add_argument("--sfx-exe", help="Optional built monolithic OpenFrankenDriver*.exe to verify")

    p_rb = sub.add_parser("rollback", help="Recreate differencing VHD from clean parent (requires Admin)")
    p_rb.add_argument("--target", choices=sorted(VHD_PRESETS), default="win11")
    p_rb.add_argument("--vhd", help="Override delta VHD path")
    p_rb.add_argument("--clean-vhd", help="Override clean parent VHD path")

    p_st = sub.add_parser("stage", help="Mount VHD, copy installer + run_verify.cmd, and detach (requires Admin)")
    p_st.add_argument("--target", choices=sorted(VHD_PRESETS), default="win11")
    p_st.add_argument("--installer", required=True, help="Built OpenFrankenDriver*.exe to copy into VHD")
    p_st.add_argument("--mode", choices=["dry-run", "live"], default="dry-run")
    p_st.add_argument("--uninstall-after", action="store_true", help="Run --uninstall --silent after live install succeeds")
    p_st.add_argument("--register-runonce", action="store_true", help="Write RunOnce key into offline VHD SOFTWARE hive")
    p_st.add_argument("--vhd", help="Override delta VHD path")
    p_st.add_argument("--clean-vhd", help="Override clean parent VHD path")

    p_col = sub.add_parser("collect", help="Collect verification logs from VHD and detach (requires Admin)")
    p_col.add_argument("--target", choices=sorted(VHD_PRESETS), default="win11")
    p_col.add_argument("--out", help="Output host folder for collected logs")
    p_col.add_argument("--vhd", help="Override delta VHD path")
    p_col.add_argument("--clean-vhd", help="Override clean parent VHD path")

    args = parser.parse_args(argv)
    if args.cmd == "local-headless":
        run_local_headless(setup_exe=args.setup_exe, sfx_stub_exe=args.sfx_stub_exe, built_sfx_exe=args.sfx_exe)
    elif args.cmd == "rollback":
        rollback_vhd(target=args.target, vhd=args.vhd, clean_vhd=args.clean_vhd)
    elif args.cmd == "stage":
        stage_vhd(
            target=args.target,
            installer_path=args.installer,
            mode=args.mode,
            uninstall_after=args.uninstall_after,
            vhd=args.vhd,
            clean_vhd=args.clean_vhd,
            register_runonce=args.register_runonce,
        )
    elif args.cmd == "collect":
        collect_vhd_logs(target=args.target, out_dir=args.out, vhd=args.vhd, clean_vhd=args.clean_vhd)


if __name__ == "__main__":
    main()
