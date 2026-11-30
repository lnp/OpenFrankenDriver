"""OpenFrankenDriver v2 Open-Source Build System.

Extracts an official clean NVIDIA WHQL installer, patches nv_dispi.inf with Mutant GPUs +
RM1457588 (Error 43 bypass), removes NVI2/NVIDIA App/Telemetry/WSL2 bloat, builds native Rust
setup.exe & sfx_stub.exe, generates/signs nv_disp.cat, and packs a monolithic SFX executable.
"""

import argparse
from collections import Counter
import glob
import os
import re
import shutil
import subprocess
import sys
import zipfile

import beta_builder
import inf_utils
import inject as inf_inject
import sync_release_docs


TIMESTAMP_URL = "http://timestamp.digicert.com"


def _sdk_version_key(path):
    m = re.search(r"\\(\d+)\.(\d+)\.(\d+)\.(\d+)\\", path)
    if m:
        return tuple(int(g) for g in m.groups())
    return (0, 0, 0, 0)


def find_tool(name, fallback_paths=None, sdk_x64=False):
    found = shutil.which(name)
    if found:
        return found
    if sdk_x64:
        kits_root = os.path.join(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"), "Windows Kits", "10", "bin")
        candidates = glob.glob(os.path.join(kits_root, "*", "x64", name))
        candidates.sort(key=_sdk_version_key, reverse=True)
        for c in candidates:
            if os.path.isfile(c):
                return c
    for p in (fallback_paths or []):
        if os.path.exists(p):
            return p
    return None


def resolve_signing_certs(args, repo_dir):
    """Resolve PFX/CER or automatically create certs/OpenFrankenDriver.{pfx,cer} via create_cert.ps1."""
    if args.pfx and os.path.isfile(args.pfx):
        pfx_path = args.pfx
    else:
        default_pfx = os.path.join(repo_dir, "certs", "OpenFrankenDriver.pfx")
        legacy_pfx = os.path.join(os.path.dirname(repo_dir), "FrankenDriver_Local.pfx")
        if os.path.isfile(default_pfx):
            pfx_path = default_pfx
        elif os.path.isfile(legacy_pfx):
            pfx_path = legacy_pfx
        else:
            cert_script = os.path.join(repo_dir, "scripts", "create_cert.ps1")
            if not os.path.isfile(cert_script):
                sys.exit("[-] Error: Signing PFX not found and scripts/create_cert.ps1 is missing.")
            print("[*] Signing certificate not found. Generating local code-signing certificate...")
            subprocess.run(
                [
                    "powershell",
                    "-NoProfile",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-File",
                    cert_script,
                    "-OutputDir",
                    os.path.join(repo_dir, "certs"),
                    "-Password",
                    args.pfx_pass,
                ],
                check=True,
            )
            pfx_path = default_pfx

    pfx_dir = os.path.dirname(pfx_path)
    cer_path = os.path.join(pfx_dir, "FrankenDriver.cer")
    if not os.path.isfile(cer_path):
        cer_path = os.path.splitext(pfx_path)[0] + ".cer"
        if not os.path.isfile(cer_path):
            sys.exit("[-] Error: Matching .cer certificate not found.")

    return pfx_path, cer_path


def _collect_sdf_decompressed_map(driver_dir):
    """Collect SourceDisksFiles target names (and compressed aliases) for arbitrary .??_ catalog expansion."""
    direct_out = {}
    by_stem = {}
    if not os.path.isdir(driver_dir):
        return direct_out, by_stem
    for fn in sorted(os.listdir(driver_dir)):
        if not fn.lower().endswith(".inf"):
            continue
        try:
            lines, _ = inf_utils.read_inf_lines_auto(os.path.join(driver_dir, fn))
        except OSError:
            continue
        sections = inf_utils.parse_inf_sections(lines)
        for sec_name, rows in sections.items():
            if not sec_name.startswith("sourcedisksfiles"):
                continue
            for row in rows:
                if "=" not in row:
                    continue
                lhs = row.split("=", 1)[0].strip().strip('"')
                if not lhs:
                    continue
                low = lhs.lower()
                if low.endswith("_") and len(lhs) > 2:
                    direct_out.setdefault(low, lhs[:-1])
                tgt_stem, _ = os.path.splitext(low)
                if tgt_stem:
                    cands = by_stem.setdefault(tgt_stem, [])
                    if lhs not in cands:
                        cands.append(lhs)
    return direct_out, by_stem


def _decompressed_name_for(fname, sdf_map=None):
    low = fname.lower()
    suffix_map = {
        ".dl_": ".dll",
        ".ex_": ".exe",
        ".sy_": ".sys",
        ".da_": ".dat",
        ".bi_": ".bin",
        ".tx_": ".txt",
        ".xm_": ".xml",
        ".pb_": ".pb",
        ".cu_": ".cubin",
    }
    stem, ext = os.path.splitext(fname)
    low_ext = ext.lower()
    if low_ext in suffix_map:
        return stem + suffix_map[low_ext]
    if not (low_ext.endswith("_") and len(low_ext) >= 2):
        return None
    if isinstance(sdf_map, tuple) and len(sdf_map) == 2:
        direct_out, by_stem = sdf_map
        ext_prefix = low_ext[:-1]
        for tgt in by_stem.get(stem.lower(), []):
            tgt_low = tgt.lower()
            tgt_ext = os.path.splitext(tgt_low)[1]
            if tgt_low != low and tgt_ext.startswith(ext_prefix):
                return stem + os.path.splitext(tgt)[1]
        return direct_out.get(low)
    if sdf_map and low in sdf_map:
        return sdf_map[low]
    return None


def generate_security_catalog(unpack_dir, makecat, signtool, pfx_path, pfx_pass):
    """Expand compressed payloads temporarily, build nv_disp.cat, and sign with RFC3161."""
    driver_dir = os.path.join(unpack_dir, "Display.Driver")
    cdf_path = os.path.join(driver_dir, "nv_disp.cdf")
    cat_path = os.path.join(driver_dir, "nv_disp.cat")

    expand_exe = find_tool("expand.exe", [
        os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "expand.exe")
    ]) or "expand"

    sdf_map = _collect_sdf_decompressed_map(driver_dir)
    temp_expanded_files = []
    try:
        for root, _, files in os.walk(driver_dir):
            for fname in files:
                decomp_name = _decompressed_name_for(fname, sdf_map)
                if decomp_name:
                    comp_path = os.path.join(root, fname)
                    decomp_path = os.path.join(root, decomp_name)
                    if not os.path.exists(decomp_path):
                        print(f"[*] Temporarily expanding for catalog hash: {fname} -> {decomp_name}")
                        subprocess.run([expand_exe, comp_path, decomp_path], check=True)
                        temp_expanded_files.append(decomp_path)

        raw_files = []
        for root, _, files in os.walk(driver_dir):
            for fname in files:
                if fname.lower() in ("nv_disp.cat", "nv_disp.cdf", "makecat.exe"):
                    continue
                rel = os.path.relpath(os.path.join(root, fname), driver_dir)
                raw_files.append((fname, rel))

        if os.path.isfile(cat_path):
            os.remove(cat_path)

        name_counts = Counter(fname.lower() for fname, _ in raw_files)
        with open(cdf_path, "w", encoding="utf-8") as f_cdf:
            f_cdf.write("[CatalogHeader]\nName=nv_disp.cat\nResultDir=.\nCatalogVersion=2\nHashAlgorithms=SHA256\n\n[CatalogFiles]\n")
            for fname, relpath in sorted(raw_files, key=lambda x: x[1]):
                tag = relpath.replace("\\", "_") if name_counts[fname.lower()] > 1 else fname
                f_cdf.write(f"<HASH>{tag}={relpath}\n")

        subprocess.run([makecat, "-v", "nv_disp.cdf"], cwd=driver_dir, check=True)
    finally:
        if os.path.exists(cdf_path):
            os.remove(cdf_path)
        for tmp_f in temp_expanded_files:
            if os.path.exists(tmp_f):
                os.remove(tmp_f)

    print("[*] Signing nv_disp.cat with RFC3161 timestamp...")
    beta_builder.sign_with_timestamp(signtool, pfx_path, pfx_pass, cat_path, TIMESTAMP_URL)


def integrate_custom_subpackages(unpack_dir, cer_path, profile):
    """Add project certificate and standalone Win32 Display.NVCPL binaries; return extracted filenames."""
    franken_pkg_dir = os.path.join(unpack_dir, "FrankenDriver")
    os.makedirs(franken_pkg_dir, exist_ok=True)
    shutil.copy2(cer_path, os.path.join(franken_pkg_dir, "FrankenDriver.cer"))

    nvcpl_cfg = profile.get("nvcpl", {})
    nvcpl_pkg_dir = os.path.join(unpack_dir, "Display.NVCPL")
    os.makedirs(nvcpl_pkg_dir, exist_ok=True)

    appx_path, _ = beta_builder.select_nvcpl_appx(unpack_dir, profile)
    if not appx_path:
        raise RuntimeError("No Control Panel .appx/.msix found under Display.Driver/NVCPL/!")

    cpl_files = list(nvcpl_cfg.get("files", ["nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"]))
    with zipfile.ZipFile(appx_path, "r") as zf:
        by_low = {os.path.basename(info.filename).lower(): info for info in zf.infolist() if not info.is_dir()}
        for name in cpl_files:
            info = by_low.get(name.lower())
            if info is None:
                raise RuntimeError(f"Missing {name} inside {appx_path}")
            dst = os.path.join(nvcpl_pkg_dir, name)
            with zf.open(info, "r") as src_f, open(dst, "wb") as dst_f:
                shutil.copyfileobj(src_f, dst_f)

    store_nvcpl_dir = os.path.join(unpack_dir, "Display.Driver", "NVCPL")
    if os.path.isdir(store_nvcpl_dir):
        shutil.rmtree(store_nvcpl_dir)
        print("[+] Removed redundant Display.Driver/NVCPL Store AppX folder.")
    return cpl_files


def main():
    parser = argparse.ArgumentParser(description="OpenFrankenDriver v2 Automated Build System")
    parser.add_argument("--nvidia-exe", help="Path to official NVIDIA driver installer executable")
    parser.add_argument("--unpacked-dir", help="Pre-extracted driver folder (used with --audit-only to skip 7z x)")
    parser.add_argument("--output", help="Path for the generated OpenFrankenDriver installer executable")
    parser.add_argument("--work-dir", help="Temporary working directory for build artifacts")
    parser.add_argument("--cache-dir", help="Persistent cache dir for NVPI + showcase covers (default: ./build_cache)")
    parser.add_argument("--offline", action="store_true", help="Disable network downloads for NVPI/covers; fail if missing in cache")
    parser.add_argument("--audit-only", action="store_true", help="Audit new NVIDIA package against profile & exit without building")
    parser.add_argument("--pfx", help="Path to code signing .pfx file")
    parser.add_argument("--pfx-pass", default="1234", help="Password for the .pfx certificate (default: 1234)")
    parser.add_argument("--seven-zip", help="Path to 7z.exe")
    parser.add_argument("--signtool", help="Path to signtool.exe")
    parser.add_argument("--makecat", help="Path to makecat.exe")
    parser.add_argument(
        "--ignore-phase-guard",
        action="store_true",
        help="Continue build even if new unknown NVI phases are detected",
    )
    parser.add_argument(
        "--keep-wsl",
        action="store_true",
        help="Keep ~610 MiB of WSL2 Linux GPU libraries (*.so, nvidia-smi ELF); stripped by default",
    )
    parser.add_argument(
        "--desktop-only",
        action="store_true",
        help="Remove 42 laptop OEM INFs (~52.7 MiB), keeping only universal nv_dispi.inf",
    )
    parser.add_argument(
        "--sync-docs",
        action="store_true",
        help="Synchronize README*.md, docs/SUPPORTED_DEVICES.md, and assets/*.svg from SSOT data after build",
    )
    parser.add_argument(
        "--keep-work",
        action="store_true",
        help="Preserve build_temp temporary directories on failure/completion for debugging",
    )
    args = parser.parse_args()

    repo_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    profile = beta_builder.load_build_profile(repo_dir)
    cache_dir = beta_builder.resolve_cache_dir(repo_dir, args.cache_dir)

    if args.audit_only:
        if args.unpacked_dir:
            if not os.path.isdir(args.unpacked_dir):
                sys.exit(f"[-] Error: --unpacked-dir does not exist or is not a directory: {args.unpacked_dir}")
            beta_builder.run_driver_audit(args.unpacked_dir, repo_dir, args.nvidia_exe or args.unpacked_dir, profile)
            return
        seven_zip = args.seven_zip or find_tool("7z.exe", [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"])
        if not seven_zip or not args.nvidia_exe or not os.path.isfile(args.nvidia_exe):
            sys.exit("[-] Error: --audit-only requires --unpacked-dir or both 7z.exe and --nvidia-exe.")
        work_dir = args.work_dir or os.path.join(repo_dir, "build_temp")
        audit_dir = os.path.join(work_dir, "driver_audit")
        if os.path.exists(audit_dir):
            shutil.rmtree(audit_dir)
        os.makedirs(audit_dir, exist_ok=True)
        try:
            subprocess.run([seven_zip, "x", args.nvidia_exe, f"-o{audit_dir}", "-y"], check=True)
            beta_builder.run_driver_audit(audit_dir, repo_dir, args.nvidia_exe, profile)
        finally:
            if not args.keep_work:
                shutil.rmtree(audit_dir, ignore_errors=True)
                if os.path.isdir(work_dir) and not os.listdir(work_dir):
                    os.rmdir(work_dir)
        return

    try:
        from PIL import Image  # noqa: F401
    except ImportError:
        sys.exit("[-] Error: Pillow (PIL) is required to prepare Showcase artwork. Run: pip install Pillow")

    seven_zip = args.seven_zip or find_tool("7z.exe", [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"])
    if not seven_zip:
        sys.exit("[-] Error: 7z.exe not found. Please install 7-Zip or pass --seven-zip.")

    signtool = args.signtool or find_tool("signtool.exe", sdk_x64=True)
    if not signtool:
        sys.exit("[-] Error: signtool.exe not found. Install Windows SDK or pass --signtool.")

    makecat = args.makecat or find_tool("makecat.exe", sdk_x64=True)
    if not makecat:
        sys.exit("[-] Error: makecat.exe not found. Install Windows SDK or pass --makecat.")

    orig_exe = args.nvidia_exe
    if not orig_exe:
        for d in [repo_dir, os.path.dirname(repo_dir), os.getcwd()]:
            if not os.path.exists(d):
                continue
            for f in sorted(os.listdir(d)):
                low = f.lower()
                if (f.startswith("ORIGINAL_") or "desktop-win10-win11" in low or "notebook-win10-win11" in low) and low.endswith(".exe") and "frankendriver" not in low:
                    orig_exe = os.path.join(d, f)
                    break
            if orig_exe:
                break

    if not orig_exe or not os.path.isfile(orig_exe):
        sys.exit("[-] Error: Official NVIDIA installer .exe not found. Pass --nvidia-exe.")

    print("=" * 75)
    print(" OpenFrankenDriver v2 - Open-Source Native Rust Driver Builder")
    print("=" * 75)
    print(f"[*] Original NVIDIA Installer: {orig_exe}")
    print(f"[*] Persistent Cache: {cache_dir} (offline={args.offline})")

    pfx_path, cer_path = resolve_signing_certs(args, repo_dir)

    work_dir = args.work_dir or os.path.join(repo_dir, "build_temp")
    os.makedirs(work_dir, exist_ok=True)
    unpack_dir = os.path.join(work_dir, "driver_unpacked")
    archive_7z = os.path.join(work_dir, "payload.7z")
    temp_exe = os.path.join(work_dir, "unsigned.exe")

    try:
        print(f"\n[1/8] Extracting official NVIDIA installer to: {unpack_dir}")
        if os.path.exists(unpack_dir):
            shutil.rmtree(unpack_dir)
        os.makedirs(unpack_dir, exist_ok=True)
        subprocess.run([seven_zip, "x", orig_exe, f"-o{unpack_dir}", "-y"], check=True)

        print("\n[2/8] Patching nv_dispi.inf with Mutant GPUs database & running Phase Guard...")
        target_inf = os.path.join(unpack_dir, "Display.Driver", "nv_dispi.inf")
        inf_rep = inf_inject.inject(target_inf, allow_fallback_sections=args.ignore_phase_guard)

        unknown_phases = beta_builder.check_nvi_phases_guard(unpack_dir, profile)
        if unknown_phases and not args.ignore_phase_guard:
            raise RuntimeError(
                f"Phase Guard stopped build due to unknown NVI phase(s): {unknown_phases}. "
                "Inspect the new phases and update data/build_profile.json or pass --ignore-phase-guard."
            )
        beta_builder.generate_physx_manifest(unpack_dir, profile)

        print("\n[3/8] Integrating custom subpackages & pruning telemetry + WSL2 libs inside Display.Driver...")
        nvcpl_files = integrate_custom_subpackages(unpack_dir, cer_path, profile)
        pkg_meta = beta_builder.extract_package_versions(
            unpack_dir,
            orig_exe,
            profile,
            nvcpl_files=nvcpl_files,
            mutant_hwids=inf_rep["mutant_hwids"],
        )
        beta_builder.prune_display_driver(unpack_dir, profile, strip_wsl=(not args.keep_wsl), strip_oem_infs=args.desktop_only)

        print("\n[4/8] Generating and signing security catalog (nv_disp.cat, v2/SHA256)...")
        generate_security_catalog(unpack_dir, makecat, signtool, pfx_path, args.pfx_pass)

        ver_str = pkg_meta.get("driver_version", "").strip()
        if not ver_str:
            ver_match = re.search(r"(\d{3}\.\d{2})", os.path.basename(orig_exe))
            ver_str = ver_match.group(1) if ver_match else "621.xx"

        print("\n[5/8] Building Rust setup.exe, preparing Showcase & trimming payload...")
        beta_builder.build_and_install_rust_setup(repo_dir, unpack_dir, signtool, pfx_path, args.pfx_pass, TIMESTAMP_URL, offline=args.offline)
        beta_builder.apply_beta_trim(unpack_dir, profile)
        beta_builder.prepare_beta_nvpi(unpack_dir, profile, cache_dir, offline=args.offline)
        beta_builder.prepare_beta_showcase_and_meta(unpack_dir, repo_dir, pkg_meta, cache_dir, offline=args.offline)
        beta_builder.run_beta_smoke_check(unpack_dir, signtool, profile)

        print("\n[7/8] Building native Rust SFX & monolithic self-extracting archive (-mx=4, d24)...")
        clean_stub = beta_builder.build_rust_sfx_stub(repo_dir, ver_str, offline=args.offline)
        out_filename = f"OpenFrankenDriver_v2_Beta_{ver_str}.exe"
        if os.path.exists(archive_7z):
            os.remove(archive_7z)
        subprocess.run(
            [seven_zip, "a", archive_7z, os.path.join(unpack_dir, "*"), "-m0=LZMA2:d24", "-mf=off", "-mx=4", "-ms=on", "-mmt=16"],
            check=True,
        )

        out_exe = args.output or os.path.join(os.path.dirname(repo_dir), out_filename)

        with open(temp_exe, "wb") as f_out:
            f_out.write(clean_stub)
            with open(archive_7z, "rb") as f_in:
                while chunk := f_in.read(16 * 1024 * 1024):
                    f_out.write(chunk)

        print("\n[8/8] Signing and verifying final monolithic installer...")
        beta_builder.sign_with_timestamp(signtool, pfx_path, args.pfx_pass, temp_exe, TIMESTAMP_URL)
        subprocess.run([signtool, "verify", "/pa", temp_exe], check=True)

        if os.path.exists(out_exe):
            os.remove(out_exe)
        shutil.move(temp_exe, out_exe)
    finally:
        if not args.keep_work:
            shutil.rmtree(unpack_dir, ignore_errors=True)
            for p_tmp in (archive_7z, temp_exe):
                if os.path.exists(p_tmp):
                    try:
                        os.remove(p_tmp)
                    except OSError:
                        pass
            if os.path.isdir(work_dir) and not os.listdir(work_dir):
                os.rmdir(work_dir)

    if args.sync_docs:
        changed_docs, _ = sync_release_docs.sync_all(repo_dir=repo_dir, version=ver_str, exe_path=out_exe)
        print(f"[+] Release docs & SVGs synced ({len(changed_docs)} file(s) updated).")

    print("=" * 75)
    print(f"[SUCCESS] Monolithic OpenFrankenDriver v2 ready at:\n--> {out_exe}")
    print("=" * 75)


if __name__ == "__main__":
    main()
