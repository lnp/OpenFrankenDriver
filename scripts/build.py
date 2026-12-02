"""OpenFrankenDriver v2 Open-Source Build System.

Extracts an official clean NVIDIA WHQL installer, patches nv_dispi.inf with Mutant GPUs +
RM1457588 (Error 43 bypass), removes NVI2/NVIDIA App/Telemetry/WSL2 bloat, builds native Rust
setup.exe & sfx_stub.exe, generates/signs nv_disp.cat, and packs a monolithic SFX executable.
"""

import argparse
from collections import Counter
import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

import audit_guards
import inf_utils
import inject as inf_inject
import nvcpl_pkg
import physx_pkg
import prune
import rust_build
import signing
import smoke_check
import sync_release_docs


TIMESTAMP_URL = "http://timestamp.digicert.com"

load_build_profile = inf_utils.load_build_profile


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
                if low.endswith("_") and "." in lhs and len(lhs.rsplit(".", 1)[1]) >= 3:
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
    return None


def generate_security_catalog(unpack_dir, makecat, signtool, pfx_path, pfx_pass, offline=False, catalog_file="nv_disp.cat"):
    """Expand compressed payloads temporarily, build security catalog, and sign with RFC3161."""
    driver_dir = os.path.join(unpack_dir, "Display.Driver")
    cdf_name = f"{os.path.splitext(catalog_file)[0]}.cdf"
    cdf_path = os.path.join(driver_dir, cdf_name)
    cat_path = os.path.join(driver_dir, catalog_file)

    expand_exe = inf_utils.find_tool("expand.exe", [
        os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "expand.exe")
    ]) or "expand"

    sdf_map = _collect_sdf_decompressed_map(driver_dir)
    temp_expanded_files = []
    shadowed_compressed = set()
    try:
        for root, _, files in os.walk(driver_dir):
            for fname in files:
                decomp_name = _decompressed_name_for(fname, sdf_map)
                if decomp_name:
                    comp_path = os.path.join(root, fname)
                    decomp_path = os.path.join(root, decomp_name)
                    shadowed_compressed.add(os.path.normcase(os.path.abspath(comp_path)))
                    if not os.path.exists(decomp_path):
                        print(f"[*] Temporarily expanding for catalog hash: {fname} -> {decomp_name}")
                        subprocess.run([expand_exe, comp_path, decomp_path], check=True)
                        temp_expanded_files.append(decomp_path)

        skip_names = {catalog_file.lower(), cdf_name.lower(), "makecat.exe"}
        raw_files = []
        for root, _, files in os.walk(driver_dir):
            for fname in files:
                low_f = fname.lower()
                if low_f in skip_names or low_f.endswith((".cat", ".cdf")):
                    continue
                abs_p = os.path.normcase(os.path.abspath(os.path.join(root, fname)))
                if abs_p in shadowed_compressed:
                    continue
                rel = os.path.relpath(os.path.join(root, fname), driver_dir)
                raw_files.append((fname, rel))

        if os.path.isfile(cat_path):
            os.remove(cat_path)

        name_counts = Counter(fname.lower() for fname, _ in raw_files)
        with open(cdf_path, "w", encoding="utf-8") as f_cdf:
            f_cdf.write(f"[CatalogHeader]\nName={catalog_file}\nResultDir=.\nCatalogVersion=2\nHashAlgorithms=SHA256\n\n[CatalogFiles]\n")
            for fname, relpath in sorted(raw_files, key=lambda x: x[1]):
                tag = relpath.replace("\\", "_") if name_counts[fname.lower()] > 1 else fname
                f_cdf.write(f"<HASH>{tag}={relpath}\n")

        subprocess.run([makecat, "-v", cdf_name], cwd=driver_dir, check=True)
    finally:
        if os.path.exists(cdf_path):
            os.remove(cdf_path)
        for tmp_f in temp_expanded_files:
            if os.path.exists(tmp_f):
                os.remove(tmp_f)

    print(f"[*] Signing {catalog_file}...")
    signing.sign_with_timestamp(signtool, pfx_path, pfx_pass, cat_path, TIMESTAMP_URL, offline=offline)


def integrate_custom_subpackages(unpack_dir, cer_path, profile):
    """Add project certificate and standalone Win32 Display.NVCPL binaries; return extracted filenames."""
    franken_pkg_dir = os.path.join(unpack_dir, "FrankenDriver")
    os.makedirs(franken_pkg_dir, exist_ok=True)
    shutil.copy2(cer_path, os.path.join(franken_pkg_dir, "FrankenDriver.cer"))

    nvcpl_pkg_dir = os.path.join(unpack_dir, "Display.NVCPL")
    cpl_files = nvcpl_pkg.extract_nvcpl_files(unpack_dir, nvcpl_pkg_dir, profile)

    store_nvcpl_dir = os.path.join(unpack_dir, "Display.Driver", "NVCPL")
    if os.path.isdir(store_nvcpl_dir):
        shutil.rmtree(store_nvcpl_dir)
        print("[+] Removed redundant Display.Driver/NVCPL Store AppX folder.")
    return cpl_files


def _read_nvi_string(nvi_path, str_name, default):
    if not os.path.isfile(nvi_path):
        return default
    root = ET.parse(nvi_path).getroot()
    for s in root.findall(".//strings//string"):
        if s.attrib.get("name") == str_name and "value" in s.attrib:
            return s.attrib["value"]
    if str_name in root.attrib and root.attrib[str_name].strip():
        return root.attrib[str_name].strip()
    return default


def _dir_size_mb(path, fallback_mb=1, min_mb=1, zero_if_missing=False):
    if not os.path.isdir(path):
        return 0 if zero_if_missing else int(fallback_mb)
    total = 0
    for root, _, files in os.walk(path):
        for fn in files:
            try:
                total += os.path.getsize(os.path.join(root, fn))
            except OSError:
                pass
    if total <= 0:
        return 0 if zero_if_missing else int(fallback_mb)
    return max(min_mb, round(total / (1024 * 1024)))


def measure_component_sizes_mb(unpack_dir):
    """Measure real MiB sizes of extracted components (0 when component folder is absent)."""
    return {
        "physx": _dir_size_mb(os.path.join(unpack_dir, "PhysX"), zero_if_missing=True),
        "hdaudio": _dir_size_mb(os.path.join(unpack_dir, "HDAudio"), zero_if_missing=True),
        "nvcpl": _dir_size_mb(os.path.join(unpack_dir, "Display.NVCPL"), zero_if_missing=True),
        "vcpp": _dir_size_mb(os.path.join(unpack_dir, "MSVCRT"), zero_if_missing=True),
        "nvpi": _dir_size_mb(os.path.join(unpack_dir, "NVProfileInspector"), zero_if_missing=True),
    }


def discover_display_inf_contracts(unpack_dir, profile):
    """Derive actual Display INF filename, CatalogFile, and System32 (DirId 11) verification files."""
    disp_dir = os.path.join(unpack_dir, "Display.Driver")
    display_inf = "nv_dispi.inf"
    catalog_file = "nv_disp.cat"
    preferred_verify = list(profile.get("display_verify_files", ["nvinfo.pb", "nvapi64.dll"]))

    if not os.path.isdir(disp_dir):
        return display_inf, catalog_file, preferred_verify

    infs = sorted(
        (fn for fn in os.listdir(disp_dir) if fn.lower().endswith(".inf")),
        key=lambda fn: (
            0 if fn.lower() == "nv_dispi.inf" else 1 if fn.lower().startswith("nv_disp") else 2,
            -os.path.getsize(os.path.join(disp_dir, fn)),
            fn.lower(),
        ),
    )
    if infs:
        display_inf = infs[0]
    inf_path = os.path.join(disp_dir, display_inf)
    if not os.path.isfile(inf_path):
        return display_inf, catalog_file, preferred_verify

    lines, _ = inf_utils.read_inf_lines_auto(inf_path)
    secs = inf_utils.parse_inf_sections(lines)

    catalog_file = inf_utils.extract_inf_catalog_file(secs, default=catalog_file)

    if "display_verify_files" in profile and len(profile["display_verify_files"]) == 0:
        return display_inf, catalog_file, []

    dir11_secs = set()
    explicit_dest_secs = set()
    default_dir_is_11 = False
    for row in secs.get("destinationdirs", []):
        if "=" not in row:
            continue
        k, v = row.split("=", 1)
        kl = k.strip().lower()
        parts = [pt.strip() for pt in v.split(",", 1)]
        dirid = parts[0]
        subdir = parts[1] if len(parts) > 1 else ""
        if kl == "defaultdestdir":
            default_dir_is_11 = (dirid == "11" and not subdir)
        else:
            explicit_dest_secs.add(kl)
            if dirid == "11" and not subdir:
                dir11_secs.add(kl)

    referenced_copy_secs = inf_utils.collect_copyfiles_sections(secs)

    if default_dir_is_11:
        dir11_secs.update(
            s for s in referenced_copy_secs
            if s not in explicit_dest_secs and "vgpu" not in s
        )
    if referenced_copy_secs:
        dir11_secs = {s for s in dir11_secs if s in referenced_copy_secs and "vgpu" not in s}

    dir11_files = []
    seen = set()
    for sec_name in sorted(dir11_secs):
        for row in secs.get(sec_name, []):
            fn = row.split(",", 1)[0].strip().strip('"')
            if fn and fn.lower() not in seen:
                seen.add(fn.lower())
                dir11_files.append(fn)

    if not dir11_files:
        if secs.get("destinationdirs"):
            return display_inf, catalog_file, []
        return display_inf, catalog_file, preferred_verify

    matched = [pf for pf in preferred_verify if pf.lower() in seen]
    if matched:
        return display_inf, catalog_file, matched

    auto_picked = [fn for fn in dir11_files if fn.lower().endswith((".dll", ".pb"))][:2]
    return display_inf, catalog_file, (auto_picked or dir11_files[:2])


def _infer_version_from_display_inf(inf_path):
    """Parse DriverVer = MM/DD/YYYY,32.0.16.2140 -> 621.40 fallback when DisplayDriver.nvi is absent."""
    if not os.path.isfile(inf_path):
        return ""
    lines, _ = inf_utils.read_inf_lines_auto(inf_path)
    secs = inf_utils.parse_inf_sections(lines)
    for row in secs.get("version", []):
        if "=" not in row:
            continue
        k, v = row.split("=", 1)
        if k.strip().lower() == "driverver":
            m = re.search(r",\s*\d+\.\d+\.(\d+)\.(\d{4})\b", v)
            if m and m.group(1) and m.group(2):
                digits = m.group(1)[-1] + m.group(2)
                if len(digits) == 5:
                    return f"{digits[:3]}.{digits[3:]}"
    return ""


def extract_package_versions(
    unpack_dir,
    orig_exe,
    profile,
    nvcpl_files=None,
    mutant_hwids=None,
    measure_sizes=True,
    display_contracts=None,
):
    """Extract Display, PhysX, HDAudio, VC++, and profile contracts for Showcase/package_meta.json."""
    hda_infs, ppc_infs = inf_utils.discover_component_infs(unpack_dir)
    display_inf, catalog_file, display_verify_files = (
        display_contracts if display_contracts is not None else discover_display_inf_contracts(unpack_dir, profile)
    )
    ver_match = inf_utils.VER_RX.search(os.path.basename(orig_exe or ""))
    drv_fallback = ver_match.group(1) if ver_match else ""
    if not drv_fallback:
        drv_fallback = _infer_version_from_display_inf(os.path.join(unpack_dir, "Display.Driver", display_inf))
    disp_ver = _read_nvi_string(os.path.join(unpack_dir, "Display.Driver", "DisplayDriver.nvi"), "version", drv_fallback)
    if not disp_ver:
        disp_ver = _infer_version_from_display_inf(os.path.join(unpack_dir, "Display.Driver", display_inf))
    if not disp_ver:
        raise RuntimeError("Unable to extract NVIDIA driver_version from DisplayDriver.nvi, DriverVer, or installer filename")
    physx_ver = _read_nvi_string(os.path.join(unpack_dir, "PhysX", "PhysX.nvi"), "version", "")
    hda_ver = _read_nvi_string(os.path.join(unpack_dir, "HDAudio", "HDAudio.nvi"), "version", "")
    vcpp_ver, vcpp_min_build, vcpp_x64_exe, vcpp_x86_exe = audit_guards.parse_msvcrt_metadata(unpack_dir, profile)

    nvpi = profile["nvpi"]
    nvcpl_cfg = profile["nvcpl"]
    cleanup_cfg = profile.get("cleanup", {})
    return {
        "driver_version": disp_ver,
        "physx_version": physx_ver,
        "hdaudio_version": hda_ver,
        "nvpi_version": nvpi["version"],
        "vcpp_version": vcpp_ver,
        "vcpp_min_build": vcpp_min_build,
        "vcpp_x64_exe": vcpp_x64_exe,
        "vcpp_x86_exe": vcpp_x86_exe,
        "display_inf": display_inf,
        "catalog_file": catalog_file,
        "nvcpl_files": list(nvcpl_files or nvcpl_cfg["files"]),
        "nvcpl_required_files": list(nvcpl_cfg["required_files"]),
        "nvcpl_store_pfn": nvcpl_cfg["store_pfn"],
        "nvcpl_reg_startup_flags": list(nvcpl_cfg["reg_startup_flags"]),
        "hdaudio_infs": hda_infs,
        "ppc_infs": ppc_infs,
        "official_arp_prefix": profile["official_arp_prefix"],
        "official_arp_conflict_suffixes": list(profile["official_arp_conflict_suffixes"]),
        "nvpi_files": list(nvpi["files"]),
        "disable_load_services": list(profile["disable_load_services"]),
        "display_verify_files": display_verify_files,
        "ppc_device_ids": list(profile["ppc_device_ids"]),
        "clean_processes": list(cleanup_cfg.get("processes", [])),
        "clean_services": list(cleanup_cfg.get("services", [])),
        "ngx_model_subdirs": list(cleanup_cfg.get("ngx_model_subdirs", [])),
        "dangling_root_devices": list(cleanup_cfg.get("dangling_root_devices", [])),
        "inf_markers_display": list(cleanup_cfg.get("inf_markers_display", [])),
        "inf_markers_all": list(cleanup_cfg.get("inf_markers_all", [])),
        "component_sizes_mb": measure_component_sizes_mb(unpack_dir) if measure_sizes else {},
        "mutant_hwids": sorted({h.strip() for h in (mutant_hwids or []) if h.strip()}),
    }


def prepare_nvpi(unpack_dir, profile, cache_dir, offline=False):
    """Fetch (or reuse offline cache), SHA256-verify, and unpack NVIDIA Profile Inspector."""
    nvpi_cfg = profile.get("nvpi", {})
    nvpi_ver = nvpi_cfg["version"]
    nvpi_url = nvpi_cfg["url"]
    nvpi_sha256 = nvpi_cfg["sha256"].lower()
    wanted = set(nvpi_cfg.get("files", []))

    os.makedirs(cache_dir, exist_ok=True)
    zip_path = os.path.join(cache_dir, f"nvidiaProfileInspector_v{nvpi_ver}.zip")

    if not os.path.isfile(zip_path) or inf_utils.file_sha256(zip_path) != nvpi_sha256:
        if offline:
            raise RuntimeError(f"Offline mode enabled and verified NVPI zip is missing from cache: {zip_path}")
        last_exc = None
        for attempt in range(4):
            if attempt > 0:
                time.sleep(1.5 * attempt)
            try:
                req = urllib.request.Request(nvpi_url, headers={"User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64)"})
                with urllib.request.urlopen(req, timeout=30) as resp:
                    data = resp.read()
                got_hash = __import__("hashlib").sha256(data).hexdigest().lower()
                if got_hash != nvpi_sha256:
                    raise RuntimeError(f"NVPI SHA256 mismatch: expected {nvpi_sha256}, got {got_hash}")
                tmp_zip = f"{zip_path}.{os.getpid()}.tmp"
                with open(tmp_zip, "wb") as f:
                    f.write(data)
                os.replace(tmp_zip, zip_path)
                break
            except Exception as exc:
                last_exc = exc
        else:
            raise RuntimeError(f"Failed to download {nvpi_url} after 4 attempts: {last_exc}")

    nvpi_dir = os.path.join(unpack_dir, "NVProfileInspector")
    os.makedirs(nvpi_dir, exist_ok=True)
    with zipfile.ZipFile(zip_path, "r") as zf:
        for member in zf.infolist():
            base = os.path.basename(member.filename)
            if base in wanted:
                with zf.open(member, "r") as src, open(os.path.join(nvpi_dir, base), "wb") as dst:
                    shutil.copyfileobj(src, dst)
    print(f"[+] Bundled NVIDIA Profile Inspector v{nvpi_ver} (SHA256 verified) -> NVProfileInspector/")


def prepare_showcase_and_meta(unpack_dir, repo_dir, meta):
    """Write Showcase/package_meta.json (V12+ UI slides are baked into setup.exe)."""
    showcase_dir = os.path.join(unpack_dir, "Showcase")
    os.makedirs(showcase_dir, exist_ok=True)

    meta_out = dict(meta)
    meta_out["estimated_mb"] = _dir_size_mb(unpack_dir, fallback_mb=500, min_mb=500)
    if "component_sizes_mb" in meta_out:
        meta_out["component_sizes_mb"] = measure_component_sizes_mb(unpack_dir)
    with open(os.path.join(showcase_dir, "package_meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta_out, f, indent=2)
    print(f"[+] Showcase package_meta.json ready (baked V12+ UI, estimated size ~{meta_out['estimated_mb']} MiB).")
    return meta_out


def build_arg_parser():
    parser = argparse.ArgumentParser(description="OpenFrankenDriver v2 Automated Build System")
    parser.add_argument("--nvidia-exe", help="Path to official NVIDIA driver installer executable")
    parser.add_argument("--unpacked-dir", help="Pre-extracted driver folder (used with --audit-only to skip 7z x)")
    parser.add_argument("--output", help="Path for the generated OpenFrankenDriver installer executable")
    parser.add_argument("--work-dir", help="Temporary working directory for build artifacts")
    parser.add_argument("--cache-dir", help="Persistent cache dir for NVPI + compiled Rust engines (default: ./build_cache)")
    parser.add_argument("--offline", action="store_true", help="Disable network downloads for NVPI; fail if missing in cache")
    parser.add_argument("--audit-only", action="store_true", help="Audit new NVIDIA package against profile & exit without building")
    parser.add_argument("--pfx", help="Path to code signing .pfx file")
    parser.add_argument("--pfx-pass", default="1234", help="Password for the .pfx certificate (default: 1234)")
    parser.add_argument("--seven-zip", help="Path to 7z.exe")
    parser.add_argument("--signtool", help="Path to signtool.exe")
    parser.add_argument("--makecat", help="Path to makecat.exe")
    parser.add_argument("--infverif", help="Optional path to WDK infverif.exe (auto-detected near makecat.exe if present)")
    parser.add_argument(
        "--ignore-phase-guard",
        action="store_true",
        help="Continue build even if new unknown NVI phases, container plugins, or unlisted NVI manifests are detected",
    )
    parser.add_argument(
        "--keep-wsl",
        action="store_true",
        help="Keep ~610 MiB of WSL2 Linux GPU libraries (*.so, nvidia-smi ELF); stripped by default",
    )
    parser.add_argument(
        "--keep-oem-infs",
        action="store_true",
        help="Keep laptop OEM INFs in Display.Driver (~52.7 MiB); stripped by default",
    )
    parser.add_argument(
        "--sync-docs",
        action="store_true",
        help="Synchronize README*.md, docs/SUPPORTED_DEVICES.md, and assets/*.svg from SSOT data after build",
    )
    parser.add_argument(
        "--prebuilt-engine",
        help="Directory containing prebuilt setup.exe (signed/unsigned) & unsigned sfx_stub.exe (skips Cargo compilation)",
    )
    parser.add_argument(
        "--rebuild-engine",
        action="store_true",
        help="Force Cargo recompilation instead of reusing build_cache/engine/<hash>/",
    )
    parser.add_argument(
        "--keep-work",
        action="store_true",
        help="Preserve build_temp temporary directories on failure/completion for debugging",
    )
    return parser


def run_build(args, repo_dir=None):
    """Run audit or full monolithic driver build; returns metadata dict (or None on --audit-only)."""
    repo_dir = repo_dir or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    profile = load_build_profile(repo_dir)
    cache_dir = inf_utils.resolve_cache_dir(repo_dir, args.cache_dir)

    if args.audit_only:
        def _finish_audit(target_dir):
            audit_inf, _, _ = discover_display_inf_contracts(target_dir, profile)
            audit_guards.run_driver_audit(target_dir, repo_dir, args.nvidia_exe or target_dir, profile, display_inf=audit_inf)

        if args.unpacked_dir:
            if not os.path.isdir(args.unpacked_dir):
                sys.exit(f"[-] Error: --unpacked-dir does not exist or is not a directory: {args.unpacked_dir}")
            _finish_audit(args.unpacked_dir)
            return None
        seven_zip = inf_utils.find_seven_zip(args.seven_zip)
        if not seven_zip or not args.nvidia_exe or not os.path.isfile(args.nvidia_exe):
            sys.exit("[-] Error: --audit-only requires --unpacked-dir or both 7z.exe and --nvidia-exe.")
        work_dir = args.work_dir or os.path.join(repo_dir, "build_temp")
        audit_dir = os.path.join(work_dir, "driver_audit")
        if os.path.exists(audit_dir):
            shutil.rmtree(audit_dir)
        os.makedirs(audit_dir, exist_ok=True)
        try:
            subprocess.run([seven_zip, "x", args.nvidia_exe, f"-o{audit_dir}", "-y"], check=True)
            _finish_audit(audit_dir)
        finally:
            if not args.keep_work:
                shutil.rmtree(audit_dir, ignore_errors=True)
                if os.path.isdir(work_dir) and not os.listdir(work_dir):
                    os.rmdir(work_dir)
        return None

    seven_zip = inf_utils.find_seven_zip(args.seven_zip)
    if not seven_zip:
        sys.exit("[-] Error: 7z.exe not found. Please install 7-Zip or pass --seven-zip.")

    signtool = args.signtool or inf_utils.find_tool("signtool.exe", sdk_x64=True)
    if not signtool:
        sys.exit("[-] Error: signtool.exe not found. Install Windows SDK or pass --signtool.")

    makecat = args.makecat or inf_utils.find_tool("makecat.exe", sdk_x64=True)
    if not makecat:
        sys.exit("[-] Error: makecat.exe not found. Install Windows SDK or pass --makecat.")
    infverif = inf_utils.find_infverif(args.infverif, makecat_path=makecat)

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

    pfx_pass = args.pfx_pass if args.pfx_pass is not None else "1234"
    pfx_path, cer_path = signing.resolve_signing_certs(repo_dir, pfx_arg=args.pfx, pfx_pass=pfx_pass)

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

        display_contracts = discover_display_inf_contracts(unpack_dir, profile)
        display_inf, catalog_file, _ = display_contracts
        print(f"\n[2/8] Patching {display_inf} with Mutant GPUs database & running Phase/Container Guards...")
        target_inf = os.path.join(unpack_dir, "Display.Driver", display_inf)
        inf_rep = inf_inject.inject(target_inf)

        unknown_phases = audit_guards.check_nvi_phases_guard(unpack_dir, profile)
        if unknown_phases and not args.ignore_phase_guard:
            raise RuntimeError(
                f"Phase Guard stopped build due to NVI manifest/phase change(s): {unknown_phases}. "
                "Inspect them and update physx_pkg.py / data/build_profile.json or pass --ignore-phase-guard."
            )
        audit_guards.check_container_plugins_guard(unpack_dir, profile, verbose=True)
        physx_pkg.generate_physx_manifest(unpack_dir, profile)

        print("\n[3/8] Integrating custom subpackages & pruning telemetry + WSL2 libs inside Display.Driver...")
        nvcpl_files = integrate_custom_subpackages(unpack_dir, cer_path, profile)
        pkg_meta = extract_package_versions(
            unpack_dir,
            orig_exe,
            profile,
            nvcpl_files=nvcpl_files,
            mutant_hwids=inf_rep["mutant_hwids"],
            measure_sizes=False,
            display_contracts=display_contracts,
        )
        strip_oem_infs = not args.keep_oem_infs
        prune.prune_display_driver(
            unpack_dir,
            profile,
            strip_wsl=(not args.keep_wsl),
            strip_oem_infs=strip_oem_infs,
            display_inf=display_inf,
        )

        print(f"\n[4/8] Generating and signing security catalog ({catalog_file}, v2/SHA256)...")
        generate_security_catalog(unpack_dir, makecat, signtool, pfx_path, pfx_pass, offline=args.offline, catalog_file=catalog_file)

        ver_str = pkg_meta["driver_version"].strip()

        print("\n[5/8] Resolving Rust setup.exe, preparing metadata & trimming payload...")
        rust_build.build_and_install_rust_setup(
            repo_dir,
            unpack_dir,
            signtool,
            pfx_path,
            pfx_pass,
            TIMESTAMP_URL,
            offline=args.offline,
            cache_dir=cache_dir,
            prebuilt_engine_dir=args.prebuilt_engine,
            rebuild_engine=args.rebuild_engine,
        )
        prune.apply_beta_trim(unpack_dir, profile)
        prepare_nvpi(unpack_dir, profile, cache_dir, offline=args.offline)
        pkg_meta_written = prepare_showcase_and_meta(unpack_dir, repo_dir, pkg_meta)
        smoke_check.run_beta_smoke_check(
            unpack_dir,
            signtool,
            profile,
            infverif=infverif,
            display_inf=display_inf,
            catalog_file=catalog_file,
        )

        print("\n[7/8] Building native Rust SFX & monolithic self-extracting archive (-mx=4, d24)...")
        clean_stub = rust_build.build_rust_sfx_stub(
            repo_dir,
            ver_str,
            offline=args.offline,
            cache_dir=cache_dir,
            prebuilt_engine_dir=args.prebuilt_engine,
            rebuild_engine=args.rebuild_engine,
        )
        if os.path.exists(archive_7z):
            os.remove(archive_7z)
        subprocess.run(
            [seven_zip, "a", archive_7z, os.path.join(unpack_dir, "*"), "-m0=LZMA2:d24", "-mf=off", "-mx=4", "-ms=on", "-mmt=16"],
            check=True,
        )

        out_exe = args.output or inf_utils.default_output_exe_path(ver_str, repo_dir)

        with open(temp_exe, "wb") as f_out:
            f_out.write(clean_stub)
            with open(archive_7z, "rb") as f_in:
                while chunk := f_in.read(16 * 1024 * 1024):
                    f_out.write(chunk)

        print("\n[8/8] Signing and verifying final monolithic installer...")
        signing.sign_with_timestamp(signtool, pfx_path, pfx_pass, temp_exe, TIMESTAMP_URL, offline=args.offline)
        smoke_check.verify_signed_with_cer_fallback(
            [signtool, "verify", "/pa", temp_exe],
            "final monolithic installer signature invalid",
            temp_exe,
            cer_path,
        )

        os.makedirs(os.path.dirname(os.path.abspath(out_exe)), exist_ok=True)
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
    return {
        "output_exe": out_exe,
        "driver_version": ver_str,
        "pkg_meta": pkg_meta_written,
        "cer_path": cer_path,
    }


def main(argv=None):
    args = build_arg_parser().parse_args(argv)
    run_build(args)


if __name__ == "__main__":
    main()
