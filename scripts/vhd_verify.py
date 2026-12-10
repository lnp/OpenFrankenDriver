"""Headless VHD staging/rollback/collection and local headless engine smoke verifier."""

import argparse
import ctypes
import json
import os
import re
import shutil
import string
import subprocess
import sys
import tempfile
import time

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.dirname(SCRIPT_DIR)
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

import smoke_check  # noqa: E402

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


def _expand_targets(target):
    return sorted(VHD_PRESETS) if target == "all" else [target]


def find_latest_built_installer(repo_root=REPO_ROOT):
    """Return newest `OpenFrankenDriver_v2_*.exe` in parent folder or repo root, or None."""
    cands = []
    for base in (os.path.dirname(repo_root), repo_root):
        if not os.path.isdir(base):
            continue
        for fn in os.listdir(base):
            if fn.lower().startswith("openfrankendriver_v2_") and fn.lower().endswith(".exe"):
                p = os.path.join(base, fn)
                if os.path.isfile(p):
                    cands.append((os.path.getmtime(p), p))
    if not cands:
        return None
    cands.sort(reverse=True)
    return cands[0][1]


def parse_vhd_verify_report(report_path):
    """Parse `vhd_verify_report.txt` exit codes and return `{ok, install_exit, verify_exit, uninstall_exit, reason}`."""
    if not os.path.isfile(report_path):
        return {"ok": False, "install_exit": None, "verify_exit": None, "uninstall_exit": None, "reason": "missing report"}
    with open(report_path, "r", encoding="utf-8", errors="replace") as f:
        txt = f.read()

    def _get_int(key):
        m = re.search(rf"^{re.escape(key)}=(-?\d+)\b", txt, re.M)
        return int(m.group(1)) if m else None

    inst = _get_int("INSTALL_EXIT")
    ver = _get_int("VERIFY_INSTALLED_EXIT")
    uninst = _get_int("UNINSTALL_EXIT")
    expect_uninst = _get_int("EXPECT_UNINSTALL") == 1
    arp_leftover = _get_int("UNINSTALL_ARP_LEFTOVER") == 1
    reasons = []
    if inst not in (0, 3010):
        reasons.append(f"INSTALL_EXIT={inst}")
    if ver != 0:
        reasons.append(f"VERIFY_INSTALLED_EXIT={ver}")
    if expect_uninst:
        if uninst not in (0, 3010):
            reasons.append(f"UNINSTALL_EXIT={uninst}")
        if arp_leftover:
            reasons.append("UNINSTALL_ARP_LEFTOVER=1")
    elif uninst is not None and uninst not in (0, 3010):
        reasons.append(f"UNINSTALL_EXIT={uninst}")
    return {
        "ok": len(reasons) == 0,
        "install_exit": inst,
        "verify_exit": ver,
        "uninstall_exit": uninst,
        "reason": "ok" if not reasons else ", ".join(reasons),
    }


def resolve_vhd_paths(target="win11", vhd=None, clean_vhd=None):
    """Resolve delta and clean-parent VHD paths for the given preset target."""
    default_vhd, default_clean = VHD_PRESETS[target]
    return os.path.abspath(vhd or default_vhd), os.path.abspath(clean_vhd or default_clean)


def build_diskpart_rollback_script(vhd_path, clean_vhd_path):
    """Return diskpart commands to recreate a differencing VHD from a clean parent."""
    return f'create vdisk file="{vhd_path}" parent="{clean_vhd_path}"\n'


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
        res = subprocess.run(
            ["diskpart", "/s", tmp_path],
            capture_output=True,
            encoding="oem" if os.name == "nt" else "utf-8",
            errors="replace",
            check=False,
        )
        out = res.stdout or ""
        err = res.stderr or ""
        if res.returncode != 0:
            raise RuntimeError(f"diskpart failed (rc={res.returncode}): {(err or out).strip()}")
        return out
    finally:
        if os.path.isfile(tmp_path):
            os.remove(tmp_path)


def build_guest_verify_cmd(installer_rel="OpenFrankenDriver.exe", uninstall_after=False, clean=True):
    """Generate unattended live install/verify/uninstall batch script with 3010 reboot continuation."""
    flags = "--silent --lang=en --clean" if clean else "--silent --lang=en --no-clean"
    lines = [
        "@echo off",
        "setlocal enabledelayedexpansion",
        'set "OUT=%~dp0vhd_verify_report.txt"',
        'set "FLAG=%~dp0phase2.flag"',
        'if exist "%FLAG%" goto :phase2',
        'echo OFD VHD Headless Verification (%DATE% %TIME%) > "%OUT%"',
        f'echo MODE=live FLAGS={flags} >> "%OUT%"',
        *(["echo EXPECT_UNINSTALL=1 >> \"%OUT%\""] if uninstall_after else []),
        f'"%~dp0{installer_rel}" {flags} --report-json "%~dp0report_install.json"',
        'set "RC=%ERRORLEVEL%"',
        'echo INSTALL_EXIT=%RC% >> "%OUT%"',
        'if "%RC%"=="3010" (',
        r'  if exist "%ProgramData%\OpenFrankenDriver\setup.log" copy /y "%ProgramData%\OpenFrankenDriver\setup.log" "%~dp0setup_install.log" >nul',
        '  echo 3010 > "%FLAG%"',
        r'  reg add "HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\RunOnce" /v OFDHeadlessVerify /t REG_SZ /d "cmd.exe /c \"%~f0\"" /f >nul',
        '  echo REBOOT_SCHEDULED=1 >> "%OUT%"',
        "  shutdown /r /t 2 /f",
        "  exit /b 3010",
        ")",
        'if not "%RC%"=="0" (',
        r'  if exist "%ProgramData%\OpenFrankenDriver\setup.log" copy /y "%ProgramData%\OpenFrankenDriver\setup.log" "%~dp0setup.log" >nul',
        "  exit /b %RC%",
        ")",
        ":phase2",
        'if exist "%FLAG%" (',
        '  del /q "%FLAG%" >nul 2>&1',
        '  echo PHASE2_POST_REBOOT=1 >> "%OUT%"',
        '  set "RC=0"',
        ")",
        r'"%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --verify-installed --lang=en --report-json "%~dp0report_verify.json"',
        'set "VRC=!ERRORLEVEL!"',
        'echo VERIFY_INSTALLED_EXIT=!VRC! >> "%OUT%"',
        'if not "!VRC!"=="0" set "RC=!VRC!"',
    ]
    if uninstall_after:
        lines.extend([
            r'if not exist "%~dp0setup_install.log" if exist "%ProgramData%\OpenFrankenDriver\setup.log" copy /y "%ProgramData%\OpenFrankenDriver\setup.log" "%~dp0setup_install.log" >nul',
            'set "UNINST_GO=0"',
            'if "%RC%"=="0" set "UNINST_GO=1"',
            'if "%UNINST_GO%"=="1" (',
            r'  "%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --uninstall --silent --lang=en --report-json "%~dp0report_uninstall.json"',
            '  set "URC=!ERRORLEVEL!"',
            '  echo UNINSTALL_EXIT=!URC! >> "%OUT%"',
            '  if not "!URC!"=="0" if not "!URC!"=="3010" set "RC=!URC!"',
            r'  reg query "HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OpenFrankenDriver" >nul 2>&1',
            '  if "!ERRORLEVEL!"=="0" (',
            '    echo UNINSTALL_ARP_LEFTOVER=1 >> "%OUT%"',
            '    if "!RC!"=="0" set "RC=1"',
            '  ) else (',
            '    echo UNINSTALL_ARP_LEFTOVER=0 >> "%OUT%"',
            '  )',
            ")",
        ])
    lines.extend([
        r'if exist "%ProgramData%\OpenFrankenDriver\setup.log" copy /y "%ProgramData%\OpenFrankenDriver\setup.log" "%~dp0setup.log" >nul',
        "exit /b %RC%",
    ])
    return "\r\n".join(lines) + "\r\n"


def _attach_vhd_find_windows_root(vhd_path, drive_letter):
    """Attach VHD, try partition assignment, and locate Windows root drive."""
    try:
        _run_diskpart(build_diskpart_detach_script(vhd_path))
    except RuntimeError:
        pass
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
            try:
                _run_diskpart(f"select disk {disk_num}\nselect partition {pnum}\nremove letter={drive_letter}\n")
            except RuntimeError:
                pass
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
        try:
            _run_diskpart(build_diskpart_detach_script(vhd_path))
        except RuntimeError:
            pass
        os.remove(vhd_path)
    _run_diskpart(build_diskpart_rollback_script(vhd_path, clean_path))
    print(f"[+] VHD reset complete: {vhd_path} <- {clean_path}")
    return vhd_path


def stage_vhd(
    target="win11",
    installer_path=None,
    uninstall_after=False,
    vhd=None,
    clean_vhd=None,
    register_runonce=False,
    clean=True,
):
    """Mount VHD, stage installer + live headless runner to <VHD>:\\OFD_Test, optionally register RunOnce, and detach."""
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
            f.write(build_guest_verify_cmd("OpenFrankenDriver.exe", uninstall_after=uninstall_after, clean=clean))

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
                res_unload = None
                for attempt in range(4):
                    res_unload = subprocess.run(["reg", "unload", hive_key], check=False, capture_output=True, text=True)
                    if res_unload.returncode == 0 or attempt == 3:
                        break
                    time.sleep(0.25)
                if res_unload is not None and res_unload.returncode != 0:
                    detail = (res_unload.stderr or res_unload.stdout or "").strip()
                    raise RuntimeError(f"reg unload failed for {hive_key} (rc={res_unload.returncode}): {detail}")

        print(f"[+] Staged VHD headless verification -> {stage_dir} inside {vhd_path}")
        return stage_dir
    except Exception:
        try:
            _run_diskpart(build_diskpart_detach_script(vhd_path))
        except Exception:
            pass
        raise
    else:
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
        pd_setup_log = os.path.join(root, "ProgramData", "OpenFrankenDriver", "setup.log")
        candidates = [
            os.path.join(root, "OFD_Test", "vhd_verify_report.txt"),
            os.path.join(root, "OFD_Test", "report_install.json"),
            os.path.join(root, "OFD_Test", "report_verify.json"),
            os.path.join(root, "OFD_Test", "report_uninstall.json"),
            os.path.join(root, "OFD_Test", "setup_install.log"),
            os.path.join(root, "OFD_Test", "setup.log"),
            pd_setup_log,
        ]
        for src in candidates:
            if os.path.isfile(src):
                name = os.path.basename(src)
                if src == pd_setup_log and os.path.isfile(os.path.join(out, name)):
                    name = "programdata_setup.log"
                dst = os.path.join(out, name)
                shutil.copy2(src, dst)
                copied.append(dst)
        report_copied = os.path.join(out, "vhd_verify_report.txt")
        if os.path.isfile(report_copied):
            verdict = parse_vhd_verify_report(report_copied)
            tag = "PASS" if verdict["ok"] else "FAIL"
            print(
                f"==> VERDICT [{target}]: {tag} "
                f"(install={verdict['install_exit']}, verify={verdict['verify_exit']}, uninstall={verdict['uninstall_exit']})"
            )
            if not verdict["ok"]:
                print(f"    reason: {verdict['reason']}")
                for jname in ("report_install.json", "report_verify.json", "report_uninstall.json"):
                    jpath = os.path.join(out, jname)
                    if os.path.isfile(jpath):
                        try:
                            with open(jpath, "r", encoding="utf-8") as jf:
                                jerrs = json.load(jf).get("errors") or []
                            if jerrs:
                                print(f"    {jname} errors: {jerrs}")
                        except Exception:
                            pass
        else:
            print(f"==> VERDICT [{target}]: FAIL (missing vhd_verify_report.txt)")
        print(f"[+] Collected {len(copied)} VHD log file(s) -> {out}")
        return copied
    except Exception:
        try:
            _run_diskpart(build_diskpart_detach_script(vhd_path))
        except Exception:
            pass
        raise
    else:
        _run_diskpart(build_diskpart_detach_script(vhd_path))


def prepare_vhd(target="win11", installer_path=None, uninstall_after=True, vhd=None, clean_vhd=None, clean=True):
    """One-command VHD prep: rollback delta VHD from clean parent + stage installer + enable RunOnce."""
    if target == "all" and (vhd or clean_vhd):
        raise ValueError("Cannot pass --vhd or --clean-vhd with --target all; run single targets separately.")
    resolved_inst = installer_path or find_latest_built_installer(REPO_ROOT)
    if not resolved_inst or not os.path.isfile(resolved_inst):
        raise FileNotFoundError(
            "No built OpenFrankenDriver_v2_*.exe found; pass --installer <path>."
        )
    if target != "all" and (vhd or clean_vhd):
        rollback_vhd(target=target, vhd=vhd, clean_vhd=clean_vhd)
        return [stage_vhd(target=target, installer_path=resolved_inst, uninstall_after=uninstall_after, vhd=vhd, clean_vhd=clean_vhd, register_runonce=True, clean=clean)]
    staged = []
    for t in _expand_targets(target):
        rollback_vhd(target=t)
        staged.append(stage_vhd(target=t, installer_path=resolved_inst, uninstall_after=uninstall_after, register_runonce=True, clean=clean))
    return staged


def collect_vhd_with_verdict(target="win11", out_dir=None, vhd=None, clean_vhd=None):
    """Collect logs across target VHD(s) and return True iff every checked VHD passed verification."""
    all_ok = True
    for t in _expand_targets(target):
        per_out = os.path.join(out_dir, t) if (out_dir and target == "all") else out_dir
        copied = collect_vhd_logs(target=t, out_dir=per_out, vhd=vhd if target != "all" else None, clean_vhd=clean_vhd if target != "all" else None)
        rep = next((p for p in copied if os.path.basename(p).lower() == "vhd_verify_report.txt"), None)
        if not rep or not parse_vhd_verify_report(rep)["ok"]:
            all_ok = False
    return all_ok


def main(argv=None):
    parser = argparse.ArgumentParser(description="Headless VHD test runner and local engine smoke verifier (requires Admin)")
    sub = parser.add_subparsers(dest="cmd", required=True)
    target_choices = [*sorted(VHD_PRESETS), "all"]

    p_loc = sub.add_parser("local-headless", help="Run headless CLI + dry-run checks on setup.exe and monolithic OFB1 EXE (requires Admin)")
    p_loc.add_argument("--setup-exe", help="Path to setup.exe")
    p_loc.add_argument("--sfx-exe", help="Optional built monolithic OpenFrankenDriver*.exe to verify")
    p_loc.add_argument("--cache-dir", help="Persistent cache dir containing engine/<hash> builds")
    p_loc.add_argument("--prebuilt-engine", help="Directory containing prebuilt setup.exe")

    p_prep = sub.add_parser("prepare", help="Rollback delta VHD(s), stage installer + RunOnce in one step (requires Admin)")
    p_prep.add_argument("--target", choices=target_choices, default="win11")
    p_prep.add_argument("--installer", help="Built OpenFrankenDriver*.exe (defaults to newest OpenFrankenDriver_v2_*.exe)")
    p_prep.add_argument("--no-uninstall-after", action="store_true", help="Keep driver installed instead of running --uninstall after verify")
    p_prep.add_argument("--upgrade", action="store_true", help="Stage direct upgrade install (--no-clean) instead of clean install (--clean)")
    p_prep.add_argument("--vhd", help="Override delta VHD path")
    p_prep.add_argument("--clean-vhd", help="Override clean parent VHD path")

    p_rb = sub.add_parser("rollback", help="Recreate differencing VHD from clean parent (requires Admin)")
    p_rb.add_argument("--target", choices=target_choices, default="win11")
    p_rb.add_argument("--vhd", help="Override delta VHD path")
    p_rb.add_argument("--clean-vhd", help="Override clean parent VHD path")

    p_st = sub.add_parser("stage", help="Mount VHD, copy installer + live run_verify.cmd, and detach (requires Admin)")
    p_st.add_argument("--target", choices=sorted(VHD_PRESETS), default="win11")
    p_st.add_argument("--installer", required=True, help="Built OpenFrankenDriver*.exe to copy into VHD")
    p_st.add_argument("--uninstall-after", action="store_true", help="Run --uninstall --silent after live install succeeds")
    p_st.add_argument("--upgrade", action="store_true", help="Run direct upgrade install (--no-clean) instead of clean install (--clean)")
    p_st.add_argument("--register-runonce", action="store_true", help="Write RunOnce key into offline VHD SOFTWARE hive")
    p_st.add_argument("--vhd", help="Override delta VHD path")
    p_st.add_argument("--clean-vhd", help="Override clean parent VHD path")

    p_col = sub.add_parser("collect", help="Collect verification logs, print PASS/FAIL verdict, and detach (requires Admin)")
    p_col.add_argument("--target", choices=target_choices, default="win11")
    p_col.add_argument("--out", help="Output host folder for collected logs")
    p_col.add_argument("--vhd", help="Override delta VHD path")
    p_col.add_argument("--clean-vhd", help="Override clean parent VHD path")

    args = parser.parse_args(argv)
    if args.cmd == "local-headless":
        headless_kwargs = {
            "setup_exe": args.setup_exe,
            "built_sfx_exe": args.sfx_exe,
        }
        if args.cache_dir:
            headless_kwargs["cache_dir"] = args.cache_dir
        if args.prebuilt_engine:
            headless_kwargs["prebuilt_engine_dir"] = args.prebuilt_engine
        smoke_check.run_local_headless(**headless_kwargs)
    elif args.cmd == "prepare":
        prepare_vhd(
            target=args.target,
            installer_path=args.installer,
            uninstall_after=not args.no_uninstall_after,
            vhd=args.vhd,
            clean_vhd=args.clean_vhd,
            clean=not args.upgrade,
        )
    elif args.cmd == "rollback":
        for t in _expand_targets(args.target):
            rollback_vhd(target=t, vhd=args.vhd if args.target != "all" else None, clean_vhd=args.clean_vhd if args.target != "all" else None)
    elif args.cmd == "stage":
        stage_vhd(
            target=args.target,
            installer_path=args.installer,
            uninstall_after=args.uninstall_after,
            vhd=args.vhd,
            clean_vhd=args.clean_vhd,
            register_runonce=args.register_runonce,
            clean=not args.upgrade,
        )
    elif args.cmd == "collect":
        ok = collect_vhd_with_verdict(target=args.target, out_dir=args.out, vhd=args.vhd, clean_vhd=args.clean_vhd)
        if not ok:
            sys.exit(1)


if __name__ == "__main__":
    main()
