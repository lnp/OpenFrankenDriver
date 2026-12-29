"""OpenFrankenDriver v2 Open-Source Build System.

Extracts an official clean NVIDIA WHQL installer, patches nv_dispi.inf with Mutant GPUs +
RM1457588 (Error 43 bypass), removes NVI2/NVIDIA App/Telemetry/WSL2 bloat, builds native Rust
setup.exe (with embedded OFB1 Brotli unpacker + clean uninstaller.exe), generates/signs nv_disp.cat, and packs a unified executable.
"""

import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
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
import ofb_pack
import physx_pkg
import prune
import rust_build
import signing
import smoke_check
import sync_release_docs


TIMESTAMP_URL = "http://timestamp.digicert.com"
EAC_WHQL_CATALOG_NAME = "nv_disp_whql_orig.cat"
EAC_DISPLAY_CATALOG_NAME = "nv_disp_eac.cat"
_PE_CATALOG_EXTS = (".dll", ".sys", ".exe")

load_build_profile = inf_utils.load_build_profile
_collect_sdf_decompressed_map = inf_utils.collect_sdf_decompressed_map
_decompressed_name_for = inf_utils.decompressed_name_for


def preserve_original_whql_catalog(unpack_dir, signtool, catalog_file="nv_disp.cat", out_name=EAC_WHQL_CATALOG_NAME):
    """Preserve untouched official Microsoft WHQL Display catalog into FrankenDriver/<out_name> when present."""
    src_cat = os.path.join(unpack_dir, "Display.Driver", catalog_file)
    if not os.path.isfile(src_cat):
        return None
    res = subprocess.run([signtool, "verify", "/pa", "/v", src_cat], capture_output=True, text=True, check=False)
    detail = f"{res.stdout or ''}\n{res.stderr or ''}"
    if res.returncode != 0 or "Microsoft Windows Hardware Compatibility Publisher" not in detail:
        print(f"[i] Original {catalog_file} is not Microsoft WHQL-signed; skipping EAC WHQL catalog capture.")
        return None
    franken_dir = os.path.join(unpack_dir, "FrankenDriver")
    os.makedirs(franken_dir, exist_ok=True)
    dst_cat = os.path.join(franken_dir, out_name)
    shutil.copy2(src_cat, dst_cat)
    print(f"[+] Preserved original Microsoft WHQL catalog -> FrankenDriver/{out_name} ({os.path.getsize(dst_cat)} bytes)")
    return out_name


def _write_cdf_and_makecat(driver_dir, cdf_path, cdf_name, cat_path, catalog_file, makecat, raw_files):
    if os.path.isfile(cat_path):
        os.remove(cat_path)
    name_counts = Counter(fname.lower() for fname, _ in raw_files)
    with open(cdf_path, "w", encoding="utf-8") as f_cdf:
        f_cdf.write(f"[CatalogHeader]\nName={catalog_file}\nResultDir=.\nCatalogVersion=2\nHashAlgorithms=SHA256\n\n[CatalogFiles]\n")
        for fname, relpath in sorted(raw_files, key=lambda x: x[1]):
            tag = relpath.replace("\\", "_") if name_counts[fname.lower()] > 1 else fname
            f_cdf.write(f"<HASH>{tag}={relpath}\n")
    subprocess.run([makecat, "-v", cdf_name], cwd=driver_dir, check=True)


def generate_security_catalog(
    unpack_dir,
    makecat,
    signtool,
    pfx_path,
    pfx_pass,
    offline=False,
    catalog_file="nv_disp.cat",
    sdf_map=None,
    eac_out_path=None,
):
    """Expand compressed payloads temporarily, build security catalog (and optional non-PE EAC catalog), and sign with RFC3161."""
    driver_dir = os.path.join(unpack_dir, "Display.Driver")
    cdf_name = f"{os.path.splitext(catalog_file)[0]}.cdf"
    cdf_path = os.path.join(driver_dir, cdf_name)
    cat_path = os.path.join(driver_dir, catalog_file)

    expand_exe = inf_utils.find_tool("expand.exe", [
        os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32", "expand.exe")
    ]) or "expand"

    if sdf_map is None:
        sdf_map = _collect_sdf_decompressed_map(driver_dir)
    temp_expanded_files = []
    shadowed_compressed = set()
    expand_jobs = []
    eac_built = False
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
                        temp_expanded_files.append(decomp_path)
                        expand_jobs.append((comp_path, decomp_path))
        if len(expand_jobs) == 1:
            subprocess.run([expand_exe, expand_jobs[0][0], expand_jobs[0][1]], check=True)
        elif len(expand_jobs) > 1:
            with ThreadPoolExecutor(max_workers=min(8, len(expand_jobs))) as ex:
                list(ex.map(lambda job: subprocess.run([expand_exe, job[0], job[1]], check=True), expand_jobs))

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

        if eac_out_path:
            non_pe_files = [(fn, rel) for fn, rel in raw_files if not fn.lower().endswith(_PE_CATALOG_EXTS)]
            if non_pe_files and len(non_pe_files) < len(raw_files):
                _write_cdf_and_makecat(driver_dir, cdf_path, cdf_name, cat_path, catalog_file, makecat, non_pe_files)
                os.makedirs(os.path.dirname(os.path.abspath(eac_out_path)), exist_ok=True)
                shutil.move(cat_path, eac_out_path)
                eac_built = True

        _write_cdf_and_makecat(driver_dir, cdf_path, cdf_name, cat_path, catalog_file, makecat, raw_files)
    finally:
        if os.path.exists(cdf_path):
            os.remove(cdf_path)
        for tmp_f in temp_expanded_files:
            if os.path.exists(tmp_f):
                os.remove(tmp_f)

    if eac_built:
        print(f"[*] Signing EAC non-PE catalog ({os.path.basename(eac_out_path)})...")
        signing.sign_with_timestamp(signtool, pfx_path, pfx_pass, eac_out_path, TIMESTAMP_URL, offline=offline)

    print(f"[*] Signing {catalog_file}...")
    signing.sign_with_timestamp(signtool, pfx_path, pfx_pass, cat_path, TIMESTAMP_URL, offline=offline)
    return eac_built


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


def _discover_display_inf_contracts_with_cache(unpack_dir, profile):
    """Derive Display INF contracts and keep decoded (lines, encoding, sections) for immediate reuse."""
    disp_dir = os.path.join(unpack_dir, "Display.Driver")
    display_inf = "nv_dispi.inf"
    catalog_file = "nv_disp.cat"
    preferred_verify = list(profile.get("display_verify_files", ["nvinfo.pb", "nvapi64.dll"]))

    if not os.path.isdir(disp_dir):
        return (display_inf, catalog_file, preferred_verify), None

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
        extra_disp = [fn for fn in infs[1:] if fn.lower().startswith("nv_disp")]
        if extra_disp:
            print(f"[i] Note: additional nv_disp* INF(s) detected in Display.Driver: {extra_disp}")
    inf_path = os.path.join(disp_dir, display_inf)
    if not os.path.isfile(inf_path):
        return (display_inf, catalog_file, preferred_verify), None

    lines, inf_encoding = inf_utils.read_inf_lines_auto(inf_path)
    secs = inf_utils.parse_inf_sections(lines)
    cached_inf = (lines, inf_encoding, secs)

    catalog_file = inf_utils.extract_inf_catalog_file(secs, default=catalog_file)

    if "display_verify_files" in profile and len(profile["display_verify_files"]) == 0:
        return (display_inf, catalog_file, []), cached_inf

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
            return (display_inf, catalog_file, []), cached_inf
        return (display_inf, catalog_file, preferred_verify), cached_inf

    matched = [pf for pf in preferred_verify if pf.lower() in seen]
    if matched:
        return (display_inf, catalog_file, matched), cached_inf

    auto_picked = [fn for fn in dir11_files if fn.lower().endswith((".dll", ".pb"))][:2]
    return (display_inf, catalog_file, (auto_picked or dir11_files[:2])), cached_inf


def discover_display_inf_contracts(unpack_dir, profile):
    """Derive actual Display INF filename, CatalogFile, and System32 (DirId 11) verification files."""
    contracts, _ = _discover_display_inf_contracts_with_cache(unpack_dir, profile)
    return contracts


def _infer_version_from_sections(secs):
    """Parse DriverVer = MM/DD/YYYY,32.0.16.2140 -> 621.40 from already parsed INF sections."""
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


def _infer_version_from_display_inf(inf_path):
    """Parse DriverVer = MM/DD/YYYY,32.0.16.2140 -> 621.40 fallback when DisplayDriver.nvi is absent."""
    if not os.path.isfile(inf_path):
        return ""
    lines, _ = inf_utils.read_inf_lines_auto(inf_path)
    return _infer_version_from_sections(inf_utils.parse_inf_sections(lines))


def extract_package_versions(
    unpack_dir,
    orig_exe,
    profile,
    nvcpl_files=None,
    mutant_hwids=None,
    measure_sizes=True,
    display_contracts=None,
    cached_driver_ver=None,
):
    """Extract Display, PhysX, HDAudio, VC++, and profile contracts for Showcase/package_meta.json."""
    hda_infs, ppc_infs = inf_utils.discover_component_infs(unpack_dir)
    display_inf, catalog_file, display_verify_files = (
        display_contracts if display_contracts is not None else discover_display_inf_contracts(unpack_dir, profile)
    )
    drv_inf_ver = (
        cached_driver_ver
        if cached_driver_ver is not None
        else _infer_version_from_display_inf(os.path.join(unpack_dir, "Display.Driver", display_inf))
    )
    ver_match = inf_utils.VER_RX.search(os.path.basename(orig_exe or ""))
    exe_ver = ver_match.group(1) if ver_match else ""
    drv_fallback = drv_inf_ver or exe_ver
    disp_ver = _read_nvi_string(os.path.join(unpack_dir, "Display.Driver", "DisplayDriver.nvi"), "version", drv_fallback)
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
        "inf_markers_all": list(dict.fromkeys([
            *cleanup_cfg.get("inf_markers_all", []),
            *((catalog_file.lower(),) if catalog_file else ()),
        ])),
        "inf_bypass_markers": list(profile.get("inf_bypass_markers", ["RM1457588"])),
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


def prepare_showcase_and_meta(unpack_dir, meta):
    """Write Showcase/package_meta.json (V12+ UI slides are baked into setup.exe)."""
    showcase_dir = os.path.join(unpack_dir, "Showcase")
    os.makedirs(showcase_dir, exist_ok=True)

    meta_out = dict(meta)
    meta_out["estimated_mb"] = _dir_size_mb(unpack_dir, fallback_mb=500, min_mb=1)
    if "component_sizes_mb" in meta_out:
        meta_out["component_sizes_mb"] = measure_component_sizes_mb(unpack_dir)
    with open(os.path.join(showcase_dir, "package_meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta_out, f, indent=2)
    print(f"[+] Showcase package_meta.json ready (baked V12+ UI, estimated size ~{meta_out['estimated_mb']} MiB).")
    return meta_out


def build_common_arg_parser(add_help=False):
    """Shared CLI options used by both build.py and release.py without duplication."""
    parser = argparse.ArgumentParser(add_help=add_help)
    parser.add_argument("--nvidia-exe", help="Path to official NVIDIA driver installer executable")
    parser.add_argument("--unpacked-dir", help="Pre-extracted driver folder (skips 7z x in both --audit-only and full builds)")
    parser.add_argument("--output", help="Path for the generated OpenFrankenDriver installer executable")
    parser.add_argument("--work-dir", help="Temporary working directory for build artifacts")
    parser.add_argument("--cache-dir", help="Persistent cache dir for NVPI + compiled Rust engines (default: ./build_cache)")
    parser.add_argument("--offline", action="store_true", help="Disable network downloads for NVPI; fail if missing in cache")
    parser.add_argument("--pfx", help="Path to code signing .pfx file")
    parser.add_argument("--pfx-pass", default="1234", help="Password for the .pfx certificate (default: 1234)")
    parser.add_argument("--seven-zip", help="Path to 7z.exe")
    parser.add_argument("--signtool", help="Path to signtool.exe")
    parser.add_argument("--makecat", help="Path to makecat.exe")
    parser.add_argument("--infverif", help="Optional path to WDK infverif.exe (auto-detected near makecat.exe if present)")
    parser.add_argument(
        "--brotli-quality",
        type=int,
        default=ofb_pack.DEFAULT_BROTLI_QUALITY,
        choices=range(0, 12),
        metavar="0..11",
        help=f"Brotli compression quality 0..11 for OFB1 payload (default: {ofb_pack.DEFAULT_BROTLI_QUALITY}; use 1-3 for fast local test builds)",
    )
    parser.add_argument(
        "--ignore-phase-guard",
        action="store_true",
        help="Continue build even if new unsupported PhysX.nvi phases or elements are detected",
    )
    parser.add_argument(
        "--ignore-plugin-guard",
        action="store_true",
        help="Continue build even if unexpected Display.NvContainer plugins are detected",
    )
    parser.add_argument(
        "--ignore-top-guard",
        action="store_true",
        help="Continue build even if unknown top-level NVIDIA directories appear outside profile lists",
    )
    parser.add_argument(
        "--allow-partial-os-skip",
        action="store_true",
        help="Allow build even when an active mutant GPU template is unmapped in one OS build table",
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
        help="Directory containing prebuilt unsigned setup.exe (skips Cargo compilation)",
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


def build_arg_parser():
    parser = argparse.ArgumentParser(
        description="OpenFrankenDriver v2 Automated Build System",
        parents=[build_common_arg_parser(add_help=False)],
    )
    parser.add_argument("--audit-only", action="store_true", help="Audit new NVIDIA package against profile & exit without building")
    return parser


def run_build(args, repo_dir=None, post_build_hook=None):
    """Run audit or full monolithic driver build; returns metadata dict (or None on --audit-only)."""
    repo_dir = repo_dir or os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    profile = load_build_profile(repo_dir)
    cache_dir = inf_utils.resolve_cache_dir(repo_dir, args.cache_dir)

    if args.audit_only:
        def _finish_audit(target_dir, archive_top_dirs=None):
            audit_inf, _, _ = discover_display_inf_contracts(target_dir, profile)
            audit_rep = audit_guards.run_driver_audit(
                target_dir,
                repo_dir,
                args.nvidia_exe or target_dir,
                profile,
                display_inf=audit_inf,
                archive_top_dirs=archive_top_dirs,
            )
            if audit_rep.get("alerts"):
                sys.exit(f"[-] Driver audit failed: {'; '.join(audit_rep['alerts'])}")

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
            top_dirs = inf_utils.list_archive_top_dirs(seven_zip, args.nvidia_exe)
            keep_dirs = [
                d for d in profile.get("prune", {}).get("keep_top_dirs", [])
                if d.lower() not in {"display.nvcpl", "frankendriver", "nvprofileinspector", "showcase"}
            ]
            nvcpl_globs = [
                f"-i!{g.replace('/', '\\')}"
                for g in profile.get("nvcpl", {}).get(
                    "appx_globs",
                    [
                        "Display.Driver/NVCPL/*.appx",
                        "Display.Driver/NVCPL/*.msix",
                        "Display.Driver/NVCPL/*.msixbundle",
                        "Display.Driver/NVCPL/*.appxbundle",
                    ],
                )
            ]
            audit_globs = [
                "-i!Display.Driver\\*.inf",
                "-i!Display.Driver\\Display.NvContainer\\plugins\\*",
                "-i!Display.Driver\\Display.NvContainer\\plugins\\*\\*",
                *nvcpl_globs,
                "-i!HDAudio\\*.inf",
                "-i!PPC\\*.inf",
                *(f"-i!{d}\\*.nvi" for d in keep_dirs),
                *(f"-i!{d}\\*\\*.nvi" for d in keep_dirs),
            ]
            subprocess.run([seven_zip, "x", args.nvidia_exe, f"-o{audit_dir}", "-y", *audit_globs], check=True)
            _finish_audit(audit_dir, archive_top_dirs=top_dirs)
        finally:
            if not args.keep_work:
                shutil.rmtree(audit_dir, ignore_errors=True)
                if os.path.isdir(work_dir) and not os.listdir(work_dir):
                    os.rmdir(work_dir)
        return None

    unpacked_src = getattr(args, "unpacked_dir", None)
    if unpacked_src and not os.path.isdir(unpacked_src):
        sys.exit(f"[-] Error: --unpacked-dir does not exist or is not a directory: {unpacked_src}")

    seven_zip = inf_utils.find_seven_zip(args.seven_zip)
    if not unpacked_src and not seven_zip:
        sys.exit("[-] Error: 7z.exe not found. Please install 7-Zip or pass --seven-zip.")

    signtool = args.signtool or inf_utils.find_tool("signtool.exe", sdk_x64=True)
    if not signtool:
        sys.exit("[-] Error: signtool.exe not found. Install Windows SDK or pass --signtool.")

    makecat = args.makecat or inf_utils.find_tool("makecat.exe", sdk_x64=True)
    if not makecat:
        sys.exit("[-] Error: makecat.exe not found. Install Windows SDK or pass --makecat.")
    infverif = inf_utils.find_infverif(args.infverif, makecat_path=makecat)

    orig_exe = args.nvidia_exe
    if not orig_exe and not unpacked_src:
        found_installers = []
        for d in [repo_dir, os.path.dirname(repo_dir), os.getcwd()]:
            if not os.path.exists(d):
                continue
            for f in os.listdir(d):
                low = f.lower()
                if (f.startswith("ORIGINAL_") or "desktop-win10-win11" in low or "notebook-win10-win11" in low) and low.endswith(".exe") and "frankendriver" not in low:
                    p_cand = os.path.join(d, f)
                    if os.path.isfile(p_cand):
                        found_installers.append(p_cand)
        if found_installers:
            orig_exe = max(found_installers, key=os.path.getmtime)

    if not unpacked_src and (not orig_exe or not os.path.isfile(orig_exe)):
        sys.exit("[-] Error: Official NVIDIA installer .exe not found. Pass --nvidia-exe or --unpacked-dir.")

    print("=" * 75)
    print(" OpenFrankenDriver v2 - Open-Source Native Rust Driver Builder")
    print("=" * 75)
    print(f"[*] Driver Source: {unpacked_src or orig_exe}")
    print(f"[*] Persistent Cache: {cache_dir} (offline={args.offline})")

    pfx_pass = args.pfx_pass if args.pfx_pass is not None else "1234"
    pfx_path, cer_path = signing.resolve_signing_certs(repo_dir, pfx_arg=args.pfx, pfx_pass=pfx_pass)

    work_dir = args.work_dir or os.path.join(repo_dir, "build_temp")
    os.makedirs(work_dir, exist_ok=True)
    unpack_dir = os.path.join(work_dir, "driver_unpacked")
    temp_exe = os.path.join(work_dir, "unsigned.exe")

    try:
        def _enforce_top_dir_guard(src_top_dirs):
            _, unknown_top = audit_guards.find_unknown_archive_top_dirs(src_top_dirs, profile)
            if unknown_top:
                msg = (
                    f"Unknown top-level NVIDIA folder(s) outside profile lists: {unknown_top}. "
                    "Add to prune.known_nv_bloat_top or prune.keep_top_dirs in data/build_profile.json (or pass --ignore-top-guard)."
                )
                if not bool(getattr(args, "ignore_top_guard", False)):
                    raise RuntimeError(msg)
                print(f"[!] WARNING: {msg}")

        if os.path.exists(unpack_dir):
            shutil.rmtree(unpack_dir)
        if unpacked_src:
            print(f"\n[1/8] Copying pre-unpacked driver (--unpacked-dir, skipping 7z x & stripped bloat dirs) to: {unpack_dir}")
            _enforce_top_dir_guard([
                nm for nm in os.listdir(unpacked_src)
                if os.path.isdir(os.path.join(unpacked_src, nm))
            ])
            keep_top_dirs = {x.lower() for x in profile.get("prune", {}).get("keep_top_dirs", [])}
            src_root_norm = os.path.normcase(os.path.abspath(unpacked_src))

            def _ignore_bloat_top(cur_dir, names):
                if not keep_top_dirs or os.path.normcase(os.path.abspath(cur_dir)) != src_root_norm:
                    return ()
                return [
                    nm for nm in names
                    if nm.lower() not in keep_top_dirs and os.path.isdir(os.path.join(cur_dir, nm))
                ]

            shutil.copytree(unpacked_src, unpack_dir, ignore=_ignore_bloat_top)
        else:
            print(f"\n[1/8] Extracting kept driver components to: {unpack_dir}")
            _enforce_top_dir_guard(inf_utils.list_archive_top_dirs(seven_zip, orig_exe))
            os.makedirs(unpack_dir, exist_ok=True)
            generated_tops = {"display.nvcpl", "frankendriver", "nvprofileinspector", "showcase"}
            keep_dirs = [
                d for d in profile.get("prune", {}).get("keep_top_dirs", [])
                if d.lower() not in generated_tops
            ]
            extract_filters = [f"-i!{d}\\*" for d in keep_dirs]
            if not getattr(args, "keep_wsl", False):
                extract_filters.extend(["-x!Display.Driver\\*.so", "-x!Display.Driver\\*.so.*", "-x!Display.Driver\\*.so_*"])
            subprocess.run([seven_zip, "x", orig_exe, f"-o{unpack_dir}", "-y", *extract_filters], check=True)

        display_contracts, cached_disp = _discover_display_inf_contracts_with_cache(unpack_dir, profile)
        display_inf, catalog_file, _ = display_contracts
        print(f"\n[2/8] Patching {display_inf} with Mutant GPUs database & building PhysX manifest...")
        target_inf = os.path.join(unpack_dir, "Display.Driver", display_inf)
        cached_disp_ver = _infer_version_from_sections(cached_disp[2]) if cached_disp else ""
        inf_rep = inf_inject.inject(
            target_inf,
            preloaded=cached_disp,
            profile=profile,
            allow_partial_os_skip=bool(getattr(args, "allow_partial_os_skip", False)),
        )

        kept_plugins = audit_guards.check_container_plugins_guard(unpack_dir, profile, verbose=True)
        if not audit_guards.list_container_plugins(unpack_dir):
            msg = "Display.NvContainer/plugins directory missing or empty (moved by NVIDIA?)."
            if not bool(getattr(args, "ignore_plugin_guard", False)):
                raise RuntimeError(msg)
            print(f"[!] WARNING: {msg}")
        unexpected_plugins = audit_guards.find_unexpected_container_plugins(kept_plugins, profile)
        if unexpected_plugins:
            msg = (
                f"Unexpected Display.NvContainer plugin(s) kept (not in expected list): {unexpected_plugins}. "
                "Add to prune.strip_container_plugins or prune.expected_container_plugins in data/build_profile.json (or pass --ignore-plugin-guard)."
            )
            if not bool(getattr(args, "ignore_plugin_guard", False)):
                raise RuntimeError(msg)
            print(f"[!] WARNING: {msg}")
        unknown_nvi = audit_guards.check_nvi_phases_guard(unpack_dir, profile, verbose=True)
        if unknown_nvi:
            exec_bad = [u[0] for u in unknown_nvi if u[0].lower() == "physx/physx.nvi"]
            non_exec_bad = [u[0] for u in unknown_nvi if u[0].lower() != "physx/physx.nvi"]
            if non_exec_bad:
                print(
                    "[!] WARNING: Non-executable unexpected .nvi manifest(s) detected "
                    f"(ignored by setup_rust): {non_exec_bad}"
                )
            if exec_bad and not bool(getattr(args, "ignore_phase_guard", False)):
                raise RuntimeError(f"Phase Guard failed on executable .nvi manifest(s): {exec_bad}")
        physx_dir_path = os.path.join(unpack_dir, "PhysX")
        physx_nvi_path = os.path.join(physx_dir_path, "PhysX.nvi")
        if os.path.isfile(physx_nvi_path):
            physx_pkg.generate_physx_manifest(
                unpack_dir,
                profile,
                ignore_unknown=bool(getattr(args, "ignore_phase_guard", False)),
            )
        elif os.path.isdir(physx_dir_path):
            raise RuntimeError("PhysX directory is present without PhysX/PhysX.nvi; aborting before build/pack.")
        else:
            print("[i] PhysX/PhysX.nvi not present; skipping PhysX manifest generation.")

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
            cached_driver_ver=cached_disp_ver,
        )
        strip_oem_infs = not args.keep_oem_infs
        prune.prune_display_driver(
            unpack_dir,
            profile,
            strip_wsl=(not args.keep_wsl),
            strip_oem_infs=strip_oem_infs,
            display_inf=display_inf,
        )
        prune.apply_top_dir_trim(unpack_dir, profile)
        prune.apply_subpkg_trim(unpack_dir)
        # Fast-fail INF directive integrity + optional WDK infverif.exe BEFORE expensive catalog/signing/NVPI work.
        val_inf_report = smoke_check.validate_package_infs(unpack_dir, profile, infverif=infverif, display_inf=display_inf)

        print(f"\n[4/8] Generating and signing security catalog ({catalog_file}, v2/SHA256)...")
        eac_whql_name = preserve_original_whql_catalog(unpack_dir, signtool, catalog_file=catalog_file)
        eac_cat_dst = (
            os.path.join(unpack_dir, "FrankenDriver", EAC_DISPLAY_CATALOG_NAME)
            if eac_whql_name
            else None
        )
        eac_cat_built = generate_security_catalog(
            unpack_dir,
            makecat,
            signtool,
            pfx_path,
            pfx_pass,
            offline=args.offline,
            catalog_file=catalog_file,
            sdf_map=val_inf_report.get("sdf_map"),
            eac_out_path=eac_cat_dst,
        )
        if eac_whql_name and eac_cat_built:
            pkg_meta["eac_whql_catalog_file"] = eac_whql_name
            pkg_meta["eac_display_catalog_file"] = EAC_DISPLAY_CATALOG_NAME
        elif eac_whql_name:
            stale_whql = os.path.join(unpack_dir, "FrankenDriver", eac_whql_name)
            if os.path.isfile(stale_whql):
                os.remove(stale_whql)

        ver_str = pkg_meta["driver_version"].strip()

        print("\n[5/8] Resolving clean signed uninstaller.exe, preparing metadata & trimming payload...")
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
        root_removed = prune.apply_root_file_trim(unpack_dir)
        print(f"[+] Root file trim complete ({root_removed} bloat root files stripped).")
        prepare_nvpi(unpack_dir, profile, cache_dir, offline=args.offline)
        pkg_meta_written = prepare_showcase_and_meta(unpack_dir, pkg_meta)
        print("\n[6/8] Running pre-pack Smoke Check...")
        smoke_check.run_beta_smoke_check(
            unpack_dir,
            signtool,
            profile,
            infverif=infverif,
            display_inf=display_inf,
            catalog_file=catalog_file,
            skip_inf_static=True,
            prevalidated_inf_report=val_inf_report,
        )

        brotli_quality = int(getattr(args, "brotli_quality", ofb_pack.DEFAULT_BROTLI_QUALITY))
        if not (0 <= brotli_quality <= 11):
            raise ValueError(f"--brotli-quality must be between 0 and 11, got {brotli_quality}")
        print(f"\n[7/8] Building unified OFB1 installer (unsigned setup.exe + Brotli q={brotli_quality} payload)...")
        clean_stub = rust_build.build_rust_ofb_stub(
            repo_dir,
            ver_str,
            offline=args.offline,
            cache_dir=cache_dir,
            prebuilt_engine_dir=args.prebuilt_engine,
            rebuild_engine=False,
        )
        if os.path.exists(temp_exe):
            os.remove(temp_exe)
        ofb_pack.pack_ofb(
            unpack_dir,
            temp_exe,
            quality=brotli_quality,
            offline=args.offline,
            prefix_bytes=clean_stub,
        )

        out_exe = args.output or inf_utils.default_output_exe_path(ver_str, repo_dir)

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
        build_result = {
            "output_exe": out_exe,
            "driver_version": ver_str,
            "pkg_meta": pkg_meta_written,
            "cer_path": cer_path,
        }
        if post_build_hook is not None:
            post_build_hook(build_result, unpack_dir)
            build_result["_post_build_ran"] = True
    finally:
        if not args.keep_work:
            shutil.rmtree(unpack_dir, ignore_errors=True)
            for p_tmp in (temp_exe,):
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
    return build_result


def main(argv=None):
    args = build_arg_parser().parse_args(argv)
    run_build(args)


if __name__ == "__main__":
    main()
