#!/usr/bin/env python3
"""
OpenFrankenDriver v2 Master Build System.

Automates:
1. Official NVIDIA driver extraction
2. Dynamic INF patching (Error 43 bypass + mutant GPU HWIDs)
3. NVI Phase Guard + PhysX manifest & package metadata extraction
4. Integration of project certificate and standalone Win32 Control Panel
5. Recursive security catalog generation (nv_disp.cat) & RFC3161 signing
6. Native Rust setup.exe & sfx_stub.exe compilation, payload trimming, and smoke checks
7. Monolithic SFX assembly and Authenticode signing/verification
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

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)
import beta_builder


TIMESTAMP_URL = "http://timestamp.digicert.com"


def find_tool(name, default_candidates):
    """Locate a required Windows/build tool by candidate paths or PATH."""
    for candidate in default_candidates:
        if os.path.isfile(candidate):
            return candidate
    return shutil.which(name)


def resolve_signing_certs(args, repo_dir):
    """Locate .pfx/.cer signing certificates, auto-generating local cert if omitted."""
    pfx_path = args.pfx
    cer_path = None

    if not pfx_path:
        default_pfx = os.path.join(repo_dir, "certs", "OpenFrankenDriver.pfx")
        parent_pfx = os.path.join(os.path.dirname(repo_dir), "FrankenDriver_Local.pfx")
        if os.path.exists(parent_pfx):
            pfx_path = parent_pfx
            cer_path = os.path.join(os.path.dirname(repo_dir), "FrankenDriver_Local.cer")
        elif os.path.exists(default_pfx):
            pfx_path = default_pfx
            cer_path = os.path.join(repo_dir, "certs", "OpenFrankenDriver.cer")
        else:
            create_script = os.path.join(repo_dir, "scripts", "create_cert.ps1")
            if os.path.isfile(create_script):
                print("[*] No local .pfx found; generating self-signed certificate via create_cert.ps1...")
                subprocess.run(
                    ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", create_script, "-Password", args.pfx_pass],
                    check=True,
                )
                if os.path.isfile(default_pfx):
                    pfx_path = default_pfx
                    cer_path = os.path.join(repo_dir, "certs", "OpenFrankenDriver.cer")

    if not pfx_path or not os.path.isfile(pfx_path):
        sys.exit("[-] Error: Code signing .pfx certificate not found. Pass --pfx.")

    if not cer_path or not os.path.isfile(cer_path):
        cand = os.path.splitext(pfx_path)[0] + ".cer"
        if os.path.isfile(cand):
            cer_path = cand
        elif os.path.isfile(os.path.join(repo_dir, "certs", "OpenFrankenDriver.cer")):
            cer_path = os.path.join(repo_dir, "certs", "OpenFrankenDriver.cer")
        elif os.path.isfile(os.path.join(os.path.dirname(repo_dir), "FrankenDriver_Local.cer")):
            cer_path = os.path.join(os.path.dirname(repo_dir), "FrankenDriver_Local.cer")
        else:
            sys.exit("[-] Error: Matching .cer certificate not found.")

    return pfx_path, cer_path


def generate_security_catalog(unpack_dir, makecat, signtool, pfx_path, pfx_pass):
    """Expand compressed payloads temporarily, build nv_disp.cat, and sign with RFC3161."""
    driver_dir = os.path.join(unpack_dir, "Display.Driver")
    cdf_path = os.path.join(driver_dir, "nv_disp.cdf")
    cat_path = os.path.join(driver_dir, "nv_disp.cat")

    # Temporarily expand .dl_ / .ex_ / .sy_ so makecat hashes uncompressed destination binaries.
    temp_expanded_files = []
    ext_map = {".dl_": ".dll", ".ex_": ".exe", ".sy_": ".sys"}
    for root, _, files in os.walk(driver_dir):
        for fname in files:
            low = fname.lower()
            suffix = os.path.splitext(low)[1]
            if suffix in ext_map:
                comp_path = os.path.join(root, fname)
                decomp_name = os.path.splitext(fname)[0] + ext_map[suffix]
                decomp_path = os.path.join(root, decomp_name)
                if not os.path.exists(decomp_path):
                    print(f"[*] Temporarily expanding for catalog hash: {fname} -> {decomp_name}")
                    subprocess.run(["expand", comp_path, decomp_path], check=True)
                    temp_expanded_files.append(decomp_path)

    raw_files = []
    for root, _, files in os.walk(driver_dir):
        for fname in files:
            if fname.lower() in ("nv_disp.cat", "nv_disp.cdf", "makecat.exe"):
                continue
            rel = os.path.relpath(os.path.join(root, fname), driver_dir)
            raw_files.append((fname, rel))

    name_counts = Counter(fname.lower() for fname, _ in raw_files)
    try:
        with open(cdf_path, "w", encoding="ascii") as f_cdf:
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


def integrate_custom_subpackages(unpack_dir, cer_path):
    """Add project certificate and standalone Win32 Display.NVCPL binaries."""
    franken_pkg_dir = os.path.join(unpack_dir, "FrankenDriver")
    os.makedirs(franken_pkg_dir, exist_ok=True)
    shutil.copy2(cer_path, os.path.join(franken_pkg_dir, "FrankenDriver.cer"))

    nvcpl_pkg_dir = os.path.join(unpack_dir, "Display.NVCPL")
    os.makedirs(nvcpl_pkg_dir, exist_ok=True)

    appx_candidates = sorted(glob.glob(os.path.join(unpack_dir, "Display.Driver", "NVCPL", "*.appx")))
    if not appx_candidates:
        raise RuntimeError("No Control Panel .appx found under Display.Driver/NVCPL/!")

    cpl_files = ["nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"]
    with zipfile.ZipFile(appx_candidates[0], "r") as zf:
        for name in cpl_files:
            zf.extract(name, nvcpl_pkg_dir)
            if not os.path.isfile(os.path.join(nvcpl_pkg_dir, name)):
                raise RuntimeError(f"Failed to extract {name} from {appx_candidates[0]}")

    # Delete redundant Store AppX payload now that Win32 NVCPL files are extracted
    store_nvcpl_dir = os.path.join(unpack_dir, "Display.Driver", "NVCPL")
    if os.path.isdir(store_nvcpl_dir):
        shutil.rmtree(store_nvcpl_dir)
        print("[+] Removed redundant Display.Driver/NVCPL Store AppX folder.")


def main():
    parser = argparse.ArgumentParser(description="OpenFrankenDriver v2 Automated Build System")
    parser.add_argument("--nvidia-exe", help="Path to official NVIDIA driver installer executable")
    parser.add_argument("--output", help="Path for the generated OpenFrankenDriver installer executable")
    parser.add_argument("--work-dir", help="Temporary working directory for build artifacts")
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
    args = parser.parse_args()

    repo_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

    seven_zip = args.seven_zip or find_tool("7z.exe", [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"])
    if not seven_zip:
        sys.exit("[-] Error: 7z.exe not found. Please install 7-Zip or pass --seven-zip.")

    signtool = args.signtool or find_tool("signtool.exe", [
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe",
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64\signtool.exe",
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.19041.0\x64\signtool.exe",
    ])
    if not signtool:
        sys.exit("[-] Error: signtool.exe not found. Install Windows SDK or pass --signtool.")

    makecat = args.makecat or find_tool("makecat.exe", [
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\makecat.exe",
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.22621.0\x64\makecat.exe",
        r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.19041.0\x64\makecat.exe",
    ])
    if not makecat:
        sys.exit("[-] Error: makecat.exe not found. Install Windows SDK or pass --makecat.")

    orig_exe = args.nvidia_exe
    if not orig_exe:
        for d in [repo_dir, os.path.dirname(repo_dir), os.getcwd()]:
            if not os.path.exists(d):
                continue
            for f in os.listdir(d):
                if (f.startswith("ORIGINAL_") or "desktop-win10-win11" in f.lower()) and f.endswith(".exe") and "frankendriver" not in f.lower():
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
    print("[*] Pipeline: Native Rust setup.exe + SFX (zero NVI2 / NvApp / Telemetry)")

    pfx_path, cer_path = resolve_signing_certs(args, repo_dir)

    work_dir = args.work_dir or os.path.join(repo_dir, "build_temp")
    os.makedirs(work_dir, exist_ok=True)
    unpack_dir = os.path.join(work_dir, "driver_unpacked")

    print(f"\n[1/8] Extracting official NVIDIA installer to: {unpack_dir}")
    if os.path.exists(unpack_dir):
        shutil.rmtree(unpack_dir)
    os.makedirs(unpack_dir, exist_ok=True)
    subprocess.run([seven_zip, "x", orig_exe, f"-o{unpack_dir}", "-y"], check=True)

    print("\n[2/8] Patching nv_dispi.inf with Mutant GPUs database & running Phase Guard...")
    target_inf = os.path.join(unpack_dir, "Display.Driver", "nv_dispi.inf")
    inject_script = os.path.join(repo_dir, "scripts", "inject.py")
    subprocess.run([sys.executable, inject_script, target_inf], check=True)

    unknown_phases = beta_builder.check_nvi_phases_guard(unpack_dir)
    if unknown_phases and not args.ignore_phase_guard:
        raise RuntimeError(
            f"Phase Guard stopped build due to unknown NVI phase(s): {unknown_phases}. "
            "Inspect the new phases and update KNOWN_*_PHASES or pass --ignore-phase-guard."
        )
    pkg_meta = beta_builder.extract_package_versions(unpack_dir, orig_exe)
    beta_builder.generate_physx_manifest(unpack_dir)

    print("\n[3/8] Integrating custom subpackages & pruning telemetry + WSL2 libs inside Display.Driver...")
    integrate_custom_subpackages(unpack_dir, cer_path)
    beta_builder.prune_display_driver(unpack_dir, strip_wsl=(not args.keep_wsl), strip_oem_infs=args.desktop_only)

    print("\n[4/8] Generating and signing security catalog (nv_disp.cat, v2/SHA256)...")
    generate_security_catalog(unpack_dir, makecat, signtool, pfx_path, args.pfx_pass)

    ver_match = re.search(r"(\d{3}\.\d{2})", os.path.basename(orig_exe))
    ver_str = ver_match.group(1) if ver_match else "621.xx"

    print("\n[5/8] Building Rust setup.exe, preparing Showcase & trimming payload...")
    beta_builder.build_and_install_rust_setup(repo_dir, unpack_dir, signtool, pfx_path, args.pfx_pass, TIMESTAMP_URL)
    beta_builder.apply_beta_trim(unpack_dir)
    beta_builder.prepare_beta_nvpi(unpack_dir)
    beta_builder.prepare_beta_showcase_and_meta(unpack_dir, repo_dir, pkg_meta)
    beta_builder.run_beta_smoke_check(unpack_dir, signtool)
    clean_stub = beta_builder.build_rust_sfx_stub(repo_dir, ver_str)
    out_filename = f"OpenFrankenDriver_v2_Beta_{ver_str}.exe"

    print("\n[7/8] Building monolithic self-extracting archive (-mx=4, d24)...")
    archive_7z = os.path.join(work_dir, "payload.7z")
    if os.path.exists(archive_7z):
        os.remove(archive_7z)
    subprocess.run(
        [seven_zip, "a", archive_7z, os.path.join(unpack_dir, "*"), "-m0=LZMA2:d24", "-mf=off", "-mx=4", "-ms=on", "-mmt=16"],
        check=True,
    )

    out_exe = args.output or os.path.join(os.path.dirname(repo_dir), out_filename)

    temp_exe = os.path.join(work_dir, "unsigned.exe")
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
    shutil.rmtree(work_dir, ignore_errors=True)

    print("=" * 75)
    print(f"[SUCCESS] Monolithic OpenFrankenDriver v2 ready at:\n--> {out_exe}")
    print("=" * 75)


if __name__ == "__main__":
    main()
