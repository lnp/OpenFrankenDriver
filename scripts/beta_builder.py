"""v2 native Rust build helpers for OpenFrankenDriver.

Coordinates build_profile loading, cache resolution, package version/contract extraction,
offline-capable NVPI bundling, Showcase/package_meta.json generation, and re-exports split
submodules (`audit_guards`, `nvcpl_pkg`, `prune`, `physx_pkg`, `signing`, `rust_build`, `smoke_check`).
"""

import hashlib
import json
import os
import re
import shutil
import tempfile
import time
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

import audit_guards  # noqa: F401
from audit_guards import (  # noqa: F401
    check_container_plugins_guard,
    check_nvi_phases_guard,
    find_mutant_oem_collisions,
    parse_msvcrt_metadata,
    run_driver_audit,
)
import inf_utils
import nvcpl_pkg  # noqa: F401
from nvcpl_pkg import (  # noqa: F401
    extract_nvcpl_files,
    read_pe_imports,
    select_nvcpl_appx,
    verify_nvcpl_pe_imports,
)
import physx_pkg
from physx_pkg import generate_physx_manifest  # noqa: F401
import prune
from prune import (  # noqa: F401
    _discover_dangling_copy_infs,
    apply_beta_trim,
    prune_display_driver,
)
import rust_build
from rust_build import (  # noqa: F401
    build_and_install_rust_setup,
    build_rust_sfx_stub,
    compute_engine_source_hash,
    resolve_rust_binary,
)
import signing
from signing import sign_with_timestamp  # noqa: F401
import smoke_check
from smoke_check import (  # noqa: F401
    _find_source_or_compressed,
    _verify_inf_source_files_exist,
)


def load_build_profile(repo_dir):
    """Load data/build_profile.json containing phases, prune lists, NVPI, and runtime defaults."""
    path = os.path.join(repo_dir, "data", "build_profile.json")
    if not os.path.isfile(path):
        raise FileNotFoundError(f"Missing build profile: {path}")
    with open(path, "r", encoding="utf-8") as f:
        return json.load(f)


def resolve_cache_dir(repo_dir, cache_dir=None):
    """Resolve persistent cache dir (default: <repo>/build_cache), seeding from legacy %TEMP% cache if present."""
    chosen = os.path.abspath(cache_dir) if cache_dir else os.path.join(repo_dir, "build_cache")
    os.makedirs(chosen, exist_ok=True)
    legacy_root = os.path.join(tempfile.gettempdir(), "OpenFrankenDriver_cache")
    if os.path.isdir(legacy_root) and os.path.abspath(legacy_root) != chosen:
        for root, _, files in os.walk(legacy_root):
            rel_dir = os.path.relpath(root, legacy_root)
            dst_dir = chosen if rel_dir == "." else os.path.join(chosen, rel_dir)
            os.makedirs(dst_dir, exist_ok=True)
            for fn in files:
                src_f = os.path.join(root, fn)
                dst_f = os.path.join(dst_dir, fn)
                if not os.path.exists(dst_f):
                    try:
                        shutil.copy2(src_f, dst_f)
                    except OSError:
                        pass
    return chosen


def _file_sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest().lower()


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


def _dir_exact_mb(path, fallback_mb):
    if not os.path.isdir(path):
        return int(fallback_mb)
    total = 0
    for root, _, files in os.walk(path):
        for fn in files:
            try:
                total += os.path.getsize(os.path.join(root, fn))
            except OSError:
                pass
    if total <= 0:
        return int(fallback_mb)
    return max(1, round(total / (1024 * 1024)))


def measure_component_sizes_mb(unpack_dir, profile):
    """Measure real MiB sizes of extracted components, falling back to profile defaults when missing."""
    defaults = profile.get("component_sizes_mb", {})
    return {
        "physx": _dir_exact_mb(os.path.join(unpack_dir, "PhysX"), defaults.get("physx", 140)),
        "hdaudio": _dir_exact_mb(os.path.join(unpack_dir, "HDAudio"), defaults.get("hdaudio", 20)),
        "nvcpl": _dir_exact_mb(os.path.join(unpack_dir, "Display.NVCPL"), defaults.get("nvcpl", 25)),
        "vcpp": _dir_exact_mb(os.path.join(unpack_dir, "MSVCRT"), defaults.get("vcpp", 40)),
        "nvpi": _dir_exact_mb(os.path.join(unpack_dir, "NVProfileInspector"), defaults.get("nvpi", 2)),
    }


def _discover_component_infs(unpack_dir):
    hda_dir = os.path.join(unpack_dir, "HDAudio")
    hda_infs = []
    if os.path.isdir(hda_dir):
        hda_infs = sorted(
            (fn for fn in os.listdir(hda_dir) if fn.lower().endswith(".inf")),
            key=lambda fn: (0 if fn.lower() == "nvhda.inf" else 1, fn.lower()),
        )
    if not hda_infs:
        hda_infs = ["nvhda.inf"]

    ppc_dir = os.path.join(unpack_dir, "PPC")
    ppc_infs = []
    if os.path.isdir(ppc_dir):
        ppc_infs = sorted(
            (fn for fn in os.listdir(ppc_dir) if fn.lower().endswith(".inf")),
            key=lambda fn: (0 if fn.lower() == "nvppc.inf" else 1, fn.lower()),
        )
    if not ppc_infs:
        ppc_infs = ["nvppc.inf"]
    return hda_infs, ppc_infs


def _discover_display_inf_contracts(unpack_dir, profile):
    """Derive actual Display INF filename, CatalogFile, and System32 (DirId 11) verification files."""
    disp_dir = os.path.join(unpack_dir, "Display.Driver")
    display_inf = "nv_dispi.inf"
    catalog_file = "nv_disp.cat"
    preferred_verify = list(profile.get("display_verify_files", ["nvinfo.pb", "nvapi64.dll"]))

    if not os.path.isdir(disp_dir):
        return display_inf, catalog_file, preferred_verify

    infs = sorted(
        (fn for fn in os.listdir(disp_dir) if fn.lower().endswith(".inf")),
        key=lambda fn: (0 if fn.lower() == "nv_dispi.inf" else 1, fn.lower()),
    )
    if infs:
        display_inf = infs[0]
    inf_path = os.path.join(disp_dir, display_inf)
    if not os.path.isfile(inf_path):
        return display_inf, catalog_file, preferred_verify

    lines, _ = inf_utils.read_inf_lines_auto(inf_path)
    secs = inf_utils.parse_inf_sections(lines)

    for row in secs.get("version", []):
        if "=" not in row:
            continue
        k, v = row.split("=", 1)
        if k.strip().lower().startswith("catalogfile"):
            cat = v.strip().strip('"')
            if cat:
                catalog_file = cat
                break

    if "display_verify_files" in profile and len(profile["display_verify_files"]) == 0:
        return display_inf, catalog_file, []

    dir11_secs = set()
    default_dir_is_11 = False
    for row in secs.get("destinationdirs", []):
        if "=" not in row:
            continue
        k, v = row.split("=", 1)
        kl = k.strip().lower()
        dirid = v.split(",", 1)[0].strip()
        if kl == "defaultdestdir":
            default_dir_is_11 = (dirid == "11")
        elif dirid == "11":
            dir11_secs.add(kl)

    if default_dir_is_11:
        for sec_lines in secs.values():
            for row in sec_lines:
                if "=" in row:
                    k, v = row.split("=", 1)
                    if k.strip().lower() == "copyfiles":
                        for tok in v.split(","):
                            t = tok.strip().strip('"').lower()
                            if t and not t.startswith("@"):
                                dir11_secs.add(t)

    dir11_files = []
    seen = set()
    for sec_name in sorted(dir11_secs):
        for row in secs.get(sec_name, []):
            fn = row.split(",", 1)[0].strip().strip('"')
            if fn and fn.lower() not in seen:
                seen.add(fn.lower())
                dir11_files.append(fn)

    if not dir11_files:
        return display_inf, catalog_file, preferred_verify

    matched = [pf for pf in preferred_verify if pf.lower() in seen]
    if matched:
        return display_inf, catalog_file, matched

    auto_picked = [fn for fn in dir11_files if fn.lower().endswith((".dll", ".pb"))][:2]
    return display_inf, catalog_file, (auto_picked or dir11_files[:2])


def extract_package_versions(unpack_dir, orig_exe, profile, nvcpl_files=None, mutant_hwids=None):
    """Extract Display, PhysX, HDAudio, VC++, and profile contracts for Showcase/package_meta.json."""
    ver_match = re.search(r"(\d{3}\.\d{2})", os.path.basename(orig_exe or ""))
    drv_fallback = ver_match.group(1) if ver_match else ""
    disp_ver = _read_nvi_string(os.path.join(unpack_dir, "Display.Driver", "DisplayDriver.nvi"), "version", drv_fallback)
    if not disp_ver:
        raise RuntimeError("Unable to extract NVIDIA driver_version from DisplayDriver.nvi or installer filename")
    physx_ver = _read_nvi_string(os.path.join(unpack_dir, "PhysX", "PhysX.nvi"), "version", "9.26.0904")
    hda_ver = _read_nvi_string(os.path.join(unpack_dir, "HDAudio", "HDAudio.nvi"), "version", "1.4.6.6")
    vcpp_ver, vcpp_min_build, vcpp_x64_exe, vcpp_x86_exe = parse_msvcrt_metadata(unpack_dir, profile)
    hda_infs, ppc_infs = _discover_component_infs(unpack_dir)
    display_inf, catalog_file, display_verify_files = _discover_display_inf_contracts(unpack_dir, profile)

    nvpi = profile.get("nvpi", {})
    nvcpl_cfg = profile.get("nvcpl", {})
    return {
        "driver_version": disp_ver,
        "physx_version": physx_ver,
        "hdaudio_version": hda_ver,
        "nvpi_version": nvpi.get("version", "3.0.2.1"),
        "vcpp_version": vcpp_ver,
        "vcpp_min_build": vcpp_min_build,
        "vcpp_x64_exe": vcpp_x64_exe,
        "vcpp_x86_exe": vcpp_x86_exe,
        "display_inf": display_inf,
        "catalog_file": catalog_file,
        "nvcpl_files": list(nvcpl_files or nvcpl_cfg.get("files", [])),
        "nvcpl_required_files": list(nvcpl_cfg.get("required_files", ["nvcplui.exe", "nvcpluir.dll"])),
        "nvcpl_store_pfn": nvcpl_cfg.get("store_pfn", "NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj"),
        "nvcpl_reg_startup_flags": list(
            nvcpl_cfg.get(
                "reg_startup_flags",
                [
                    "RemoveControlPanelClient",
                    "RemoveControlPanelClientr",
                    "ShowStoreNvcplNotification",
                    "ShowStoreNvcplUpgradeNotification",
                ],
            )
        ),
        "hdaudio_infs": hda_infs,
        "ppc_inf": ppc_infs[0],
        "ppc_infs": ppc_infs,
        "official_arp_prefix": profile.get("official_arp_prefix", "{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}_"),
        "official_arp_conflict_suffixes": list(
            profile.get(
                "official_arp_conflict_suffixes",
                [
                    "Display.Driver",
                    "HDAudio.Driver",
                    "Display.PhysX",
                    "Display.ControlPanel",
                    "Display.Optimus",
                    "Display.Update",
                ],
            )
        ),
        "nvpi_files": list(nvpi.get("files", [])),
        "disable_load_services": list(profile.get("disable_load_services", [])),
        "display_verify_files": display_verify_files,
        "ppc_device_ids": list(profile.get("ppc_device_ids", [])),
        "component_sizes_mb": measure_component_sizes_mb(unpack_dir, profile),
        "mutant_hwids": sorted({h.strip() for h in (mutant_hwids or []) if h.strip()}),
    }


def _dir_size_mb(path):
    total = 0
    for root, _, files in os.walk(path):
        for fn in files:
            try:
                total += os.path.getsize(os.path.join(root, fn))
            except OSError:
                pass
    return max(500, round(total / (1024 * 1024)))


def prepare_beta_nvpi(unpack_dir, profile, cache_dir, offline=False):
    """Fetch (or reuse offline cache), SHA256-verify, and unpack NVIDIA Profile Inspector."""
    nvpi_cfg = profile.get("nvpi", {})
    nvpi_ver = nvpi_cfg["version"]
    nvpi_url = nvpi_cfg["url"]
    nvpi_sha256 = nvpi_cfg["sha256"].lower()
    wanted = set(nvpi_cfg.get("files", []))

    os.makedirs(cache_dir, exist_ok=True)
    zip_path = os.path.join(cache_dir, f"nvidiaProfileInspector_v{nvpi_ver}.zip")

    if not os.path.isfile(zip_path) or _file_sha256(zip_path) != nvpi_sha256:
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
                got_hash = hashlib.sha256(data).hexdigest().lower()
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


def prepare_beta_showcase_and_meta(unpack_dir, repo_dir, meta, cache_dir=None, offline=False):
    """Write Showcase/package_meta.json without Pillow or external cover downloads (V12+ UI is baked into setup.exe)."""
    showcase_dir = os.path.join(unpack_dir, "Showcase")
    os.makedirs(showcase_dir, exist_ok=True)

    meta_out = dict(meta)
    meta_out["estimated_mb"] = _dir_size_mb(unpack_dir)
    if "component_sizes_mb" in meta_out:
        profile = load_build_profile(repo_dir)
        meta_out["component_sizes_mb"] = measure_component_sizes_mb(unpack_dir, profile)
    with open(os.path.join(showcase_dir, "package_meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta_out, f, indent=2)
    print(f"[+] Showcase package_meta.json ready (baked V12+ UI, estimated size ~{meta_out['estimated_mb']} MiB).")


def run_beta_smoke_check(unpack_dir, signtool, profile, infverif=None):
    """Validate Beta payload via split smoke_check module."""
    return smoke_check.run_beta_smoke_check(unpack_dir, signtool, profile, _discover_component_infs, infverif=infverif)
