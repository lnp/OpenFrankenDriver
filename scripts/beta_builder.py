"""v2 native Rust build helpers for OpenFrankenDriver.

Provides profile loading, Phase Guard (.nvi audit), MSVCRT/PhysX manifest extraction,
offline-capable cover & NVPI caching, INF pruning/verification, Rust compilation/signing,
and OFD SFX stub assembly.
"""

import glob
import hashlib
import io
import json
import os
import re
import shutil
import struct
import subprocess
import tempfile
import time
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

import inf_utils
import inject as inf_inject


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


def download_cover_file(url, dst_path, crop_rect=None):
    """Download an image asset from URL with retries, optionally crop/resize, and save clean RGB JPEG."""
    import io
    from PIL import Image

    last_exc = None
    for attempt in range(4):
        if attempt > 0:
            time.sleep(1.5 * attempt)
        try:
            req = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64)"})
            with urllib.request.urlopen(req, timeout=30) as resp:
                data = resp.read()
            with Image.open(io.BytesIO(data)) as im:
                im = im.convert("RGB")
                if crop_rect and len(crop_rect) == 4:
                    w, h = im.size
                    box = (
                        int(round(crop_rect[0] * w)),
                        int(round(crop_rect[1] * h)),
                        int(round(crop_rect[2] * w)),
                        int(round(crop_rect[3] * h)),
                    )
                    im = im.crop(box)
                if im.width > 1440 or im.height > 1080:
                    im.thumbnail((1440, 1080), Image.Resampling.LANCZOS)
                buf = io.BytesIO()
                im.save(buf, format="JPEG", quality=92)
                out_bytes = buf.getvalue()
            if out_bytes[:3] == b"\xff\xd8\xff":
                with open(dst_path, "wb") as f:
                    f.write(out_bytes)
                return len(out_bytes)
        except Exception as exc:
            last_exc = exc
    raise RuntimeError(f"Failed to download {url} after 4 attempts: {last_exc}")


def _known_phases_for_nvi(rel_path, known_phases):
    norm = rel_path.replace("\\", "/")
    top = norm.split("/", 1)[0]
    stem = os.path.splitext(os.path.basename(norm))[0]
    for cand in (stem, top):
        if cand in known_phases:
            return set(known_phases[cand])
    for key, vals in known_phases.items():
        if key.lower() == stem.lower() or key.lower() == top.lower():
            return set(vals)
    return None


def check_nvi_phases_guard(unpack_dir, profile, verbose=False):
    """Audit all .nvi manifests inside kept component folders for unexpected phases or new manifests."""
    kp = profile.get("known_phases", {})
    keep_top_dirs = profile.get("prune", {}).get("keep_top_dirs", [])
    scanned_paths = []
    if keep_top_dirs:
        for top in keep_top_dirs:
            sub = os.path.join(unpack_dir, top)
            if not os.path.isdir(sub):
                continue
            for root, _, files in os.walk(sub):
                for fn in sorted(files):
                    if fn.lower().endswith(".nvi"):
                        p = os.path.join(root, fn)
                        rel = os.path.relpath(p, unpack_dir).replace("\\", "/")
                        scanned_paths.append((p, rel))
    if not scanned_paths:
        for rel in ("Display.Driver/DisplayDriver.nvi", "HDAudio/HDAudio.nvi", "PhysX/PhysX.nvi"):
            p = os.path.join(unpack_dir, rel.replace("/", os.sep))
            if os.path.isfile(p):
                scanned_paths.append((p, rel))

    unknown_total = []
    for path, label in scanned_paths:
        known = _known_phases_for_nvi(label, kp)
        root = ET.parse(path).getroot()
        phase_details = {}
        for el in root.findall(".//phases//*"):
            ph = el.attrib.get("phase")
            if ph:
                phase_details.setdefault(ph, []).append(
                    f"<{el.tag} {' '.join(f'{k}={v!r}' for k, v in el.attrib.items() if k != 'phase')}>"
                )
        if known is None:
            unknown = sorted(phase_details) or ["<unlisted-nvi-manifest>"]
            unknown_total.append((label, unknown))
            print(f"[!] PHASE GUARD WARNING ({label}): unexpected .nvi manifest inside kept package dir: {unknown}")
            continue
        unknown = sorted(set(phase_details) - known)
        if unknown:
            unknown_total.append((label, unknown))
            print(f"[!] PHASE GUARD WARNING ({label}): new unknown NVI phase(s) detected: {unknown}")
            for u in unknown:
                print(f"    -> {u}: {' ; '.join(phase_details[u][:4])}")
        elif verbose:
            print(f"[+] {label}: {len(phase_details)} phase(s), all match whitelist.")
    if not unknown_total:
        print(f"[+] Phase Guard passed: all {len(scanned_paths)} kept NVI manifest(s) match verified whitelist.")
    return unknown_total


def check_container_plugins_guard(unpack_dir, profile, verbose=False):
    """Return sorted list of unknown DLL/EXE binaries inside Display.NvContainer/plugins."""
    known_plugins = {x.lower() for x in profile.get("prune", {}).get("known_container_plugins", [])}
    plugins_dir = os.path.join(unpack_dir, "Display.Driver", "Display.NvContainer", "plugins")
    unknown_plugins = []
    if os.path.isdir(plugins_dir):
        for root, _, files in os.walk(plugins_dir):
            for fn in sorted(files):
                if fn.lower().endswith((".dll", ".exe")) and fn.lower() not in known_plugins:
                    unknown_plugins.append(os.path.relpath(os.path.join(root, fn), plugins_dir).replace("\\", "/"))
    unknown_plugins.sort()
    if unknown_plugins:
        print(f"[!] Unknown Display.NvContainer plugins detected: {unknown_plugins}")
    elif verbose:
        print("[+] Display.NvContainer plugins match known baseline.")
    return unknown_plugins


def _read_nvi_string(nvi_path, str_name, default):
    if not os.path.isfile(nvi_path):
        return default
    root = ET.parse(nvi_path).getroot()
    for s in root.findall(".//strings/string"):
        if s.attrib.get("name") == str_name and "value" in s.attrib:
            return s.attrib["value"]
    return default


def parse_msvcrt_metadata(unpack_dir, profile):
    """Extract VC++ Runtime version, minimum Bld, and x64/x86 installer filenames from MSVCRT/*.nvi."""
    defaults = profile.get("vcpp_defaults", {})
    vcpp_ver = defaults.get("version", "14.42")
    min_bld = int(defaults.get("min_build", 34438))
    x64_exe = defaults.get("x64_exe", "vc_redist.x64.exe")
    x86_exe = defaults.get("x86_exe", "vc_redist.x86.exe")

    nvi_files = sorted(glob.glob(os.path.join(unpack_dir, "MSVCRT", "*.nvi")))
    if not nvi_files:
        return vcpp_ver, min_bld, x64_exe, x86_exe

    root = ET.parse(nvi_files[0]).getroot()
    for tag in root.findall(".//properties/string") + root.findall(".//strings/string"):
        if tag.attrib.get("name") == "MSVCRTVersion" and "value" in tag.attrib:
            raw = tag.attrib["value"].strip()
            parts = raw.split(".")
            if len(parts) >= 3 and parts[2].isdigit():
                vcpp_ver = f"{parts[0]}.{parts[1]}"
                min_bld = int(parts[2])
            break

    for exe_el in root.findall(".//phases//exe"):
        ph = exe_el.attrib.get("phase", "").lower()
        nm = exe_el.attrib.get("name", "").strip()
        if not nm:
            continue
        if "x64" in ph and "repair" not in ph:
            x64_exe = nm
        elif "x86" in ph and "repair" not in ph:
            x86_exe = nm

    return vcpp_ver, min_bld, x64_exe, x86_exe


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
    ppc_inf = "nvppc.inf"
    if os.path.isdir(ppc_dir):
        cands = sorted(
            (fn for fn in os.listdir(ppc_dir) if fn.lower().endswith(".inf")),
            key=lambda fn: (0 if fn.lower() == "nvppc.inf" else 1, fn.lower()),
        )
        if cands:
            ppc_inf = cands[0]
    return hda_infs, ppc_inf


def extract_package_versions(unpack_dir, orig_exe, profile, nvcpl_files=None, mutant_hwids=None):
    """Extract Display, PhysX, HDAudio, VC++, and profile contracts for Showcase/package_meta.json."""
    ver_match = re.search(r"(\d{3}\.\d{2})", os.path.basename(orig_exe or ""))
    drv_fallback = ver_match.group(1) if ver_match else "000.00"
    disp_ver = _read_nvi_string(os.path.join(unpack_dir, "Display.Driver", "DisplayDriver.nvi"), "version", drv_fallback)
    physx_ver = _read_nvi_string(os.path.join(unpack_dir, "PhysX", "PhysX.nvi"), "version", "9.26.0904")
    hda_ver = _read_nvi_string(os.path.join(unpack_dir, "HDAudio", "HDAudio.nvi"), "version", "1.4.6.6")
    vcpp_ver, vcpp_min_build, vcpp_x64_exe, vcpp_x86_exe = parse_msvcrt_metadata(unpack_dir, profile)
    hda_infs, ppc_inf = _discover_component_infs(unpack_dir)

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
        "ppc_inf": ppc_inf,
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
        "display_verify_files": list(profile.get("display_verify_files", ["nvinfo.pb", "nvapi64.dll"])),
        "ppc_device_ids": list(profile.get("ppc_device_ids", [])),
        "component_sizes_mb": measure_component_sizes_mb(unpack_dir, profile),
        "mutant_hwids": sorted({h.strip() for h in (mutant_hwids or []) if h.strip()}),
    }


def generate_physx_manifest(unpack_dir, profile):
    """Convert PhysX/PhysX.nvi into PhysX/physx_manifest.json for the Rust installer."""
    physx_dir = os.path.join(unpack_dir, "PhysX")
    nvi_path = os.path.join(physx_dir, "PhysX.nvi")
    if not os.path.isfile(nvi_path):
        raise RuntimeError(f"Missing {nvi_path}")

    root = ET.parse(nvi_path).getroot()
    vars_map = {}
    for s in root.findall(".//strings/string"):
        if "name" in s.attrib and "value" in s.attrib:
            vars_map[s.attrib["name"]] = s.attrib["value"]

    version = vars_map.get("version", "9.26.0904")

    def expand(val):
        out = val
        for _ in range(3):
            out = out.replace("${{AgeiaSoftwareKey}}", "HKLM\\SOFTWARE\\AGEIA Technologies")
            out = out.replace("${{NvidiaSoftwareKey}}", "HKLM\\SOFTWARE\\NVIDIA Corporation")
            out = out.replace("${{NvidiaProgramFilesX86}}\\PhysX", "${InstallLocation}")
            out = out.replace("${{InstallLocation}}", "${InstallLocation}")
            for k, v in vars_map.items():
                out = out.replace(f"${{{{{k}}}}}", v)
        if "${{" in out or "}}" in out:
            raise RuntimeError(f"Unexpanded NVI macro in PhysX manifest: {out}")
        return out

    copy_files = []
    registries = []
    path_add = ""
    nvi_upgrade_codes = []

    for prop in root.findall(".//properties/string"):
        pname = prop.attrib.get("name", "").lower()
        pval = prop.attrib.get("value", "").strip()
        if "upgradecode" in pname and pval.startswith("{"):
            nvi_upgrade_codes.append(pval)

    phases = root.find("phases")
    if phases is not None:
        for st in phases.findall("standard"):
            phase_name = st.attrib.get("phase", "")
            if phase_name == "copyFiles":
                for cf in st.findall("copyFile"):
                    src = cf.attrib.get("source", "")
                    tgt = expand(cf.attrib.get("target", ""))
                    if tgt.startswith("${InstallLocation}\\"):
                        tgt = tgt[len("${InstallLocation}\\"):]
                    copy_files.append({"source": src, "target": tgt})
            elif phase_name in ("addRegistries", "addRegistries64"):
                view = "x64" if phase_name == "addRegistries64" else "x86"
                for reg in st.findall("addRegistry"):
                    registries.append({
                        "view": view,
                        "key": expand(reg.attrib.get("keyName", "")),
                        "value_name": reg.attrib.get("valueName", ""),
                        "type": reg.attrib.get("type", ""),
                        "value": expand(reg.attrib.get("value", "")),
                        "split": reg.attrib.get("split", "|"),
                    })
            elif phase_name == "AddEnvSettings":
                for ap in st.findall("addPath"):
                    path_add = expand(ap.attrib.get("target", ""))

    upgrade_codes = nvi_upgrade_codes or list(profile.get("physx_default_upgrade_codes", []))
    manifest = {
        "version": version,
        "upgrade_codes": upgrade_codes,
        "copy_files": copy_files,
        "registries": registries,
        "path_add": path_add,
    }

    out_path = os.path.join(physx_dir, "physx_manifest.json")
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
    print(f"[+] Generated PhysX/physx_manifest.json ({len(copy_files)} files, {len(registries)} registry entries).")


def sign_with_timestamp(signtool, pfx_path, pfx_pass, target_path, timestamp_url="http://timestamp.digicert.com"):
    """Sign a PE/CAT artifact with RFC3161 timestamp, retrying across fallback TSA servers."""
    tsa_candidates = []
    for url in [timestamp_url, "http://timestamp.sectigo.com", "http://rfc3161timestamp.globalsign.com/advanced"]:
        if url and url not in tsa_candidates:
            tsa_candidates.append(url)
    last_res = None
    for round_idx in range(2):
        for tsa in tsa_candidates:
            if round_idx > 0 or tsa != tsa_candidates[0]:
                time.sleep(1.5)
            res = subprocess.run(
                [signtool, "sign", "/f", pfx_path, "/p", pfx_pass, "/fd", "SHA256", "/tr", tsa, "/td", "SHA256", target_path],
                capture_output=True,
                text=True,
            )
            if res.returncode == 0:
                if res.stdout:
                    print(res.stdout.strip())
                return
            last_res = res
            print(f"[!] Timestamp attempt failed ({tsa}): {res.stderr.strip() or res.stdout.strip()}")
    raise subprocess.CalledProcessError(
        last_res.returncode if last_res else 1,
        [signtool, "sign", target_path],
        output=last_res.stdout if last_res else "",
        stderr=last_res.stderr if last_res else "",
    )


def _build_rust_binary(repo_dir, package, exe_name, crate_subdir, offline=False):
    """Compile a Rust binary from the workspace (or standalone crate fallback) with static CRT."""
    ws_root = os.path.join(repo_dir, "src")
    ws_manifest = os.path.join(ws_root, "Cargo.toml")
    crate_dir = os.path.join(ws_root, crate_subdir)
    crate_manifest = os.path.join(crate_dir, "Cargo.toml")

    if os.path.isfile(ws_manifest):
        cwd = ws_root
        cmd = ["cargo", "build", "--release", "-p", package]
        candidates = [
            os.path.join(ws_root, "target", "release", exe_name),
            os.path.join(crate_dir, "target", "release", exe_name),
        ]
    elif os.path.isfile(crate_manifest):
        cwd = crate_dir
        cmd = ["cargo", "build", "--release"]
        candidates = [os.path.join(crate_dir, "target", "release", exe_name)]
    else:
        raise RuntimeError(f"Rust Cargo.toml missing: {crate_manifest}")

    if offline:
        cmd.append("--offline")

    print(f"[*] Building {package} ({' '.join(cmd)}, static CRT)...")
    env = os.environ.copy()
    cur_rustflags = env.get("RUSTFLAGS", "").strip()
    if cur_rustflags and "+crt-static" not in cur_rustflags:
        env["RUSTFLAGS"] = f"{cur_rustflags} -C target-feature=+crt-static"
    custom_target = env.get("CARGO_TARGET_DIR")
    if custom_target:
        resolved_target = custom_target if os.path.isabs(custom_target) else os.path.join(cwd, custom_target)
        candidates.insert(0, os.path.join(resolved_target, "release", exe_name))

    subprocess.run(cmd, cwd=cwd, env=env, check=True)
    for path in candidates:
        if os.path.isfile(path):
            return path
    raise RuntimeError(f"Compiled {exe_name} not found in any expected target dir: {candidates}")


def build_and_install_rust_setup(repo_dir, unpack_dir, signtool, pfx_path, pfx_pass, timestamp_url, offline=False):
    """Compile open_franken_setup in release mode, sign setup.exe, and place it into unpack_dir."""
    built_exe = _build_rust_binary(repo_dir, "open_franken_setup", "setup.exe", "setup_rust", offline=offline)
    dst_exe = os.path.join(unpack_dir, "setup.exe")
    shutil.copy2(built_exe, dst_exe)

    print("[*] Signing native setup.exe with RFC3161 timestamp...")
    sign_with_timestamp(signtool, pfx_path, pfx_pass, dst_exe, timestamp_url)


def _dir_size_mb(path):
    total = 0
    for root, _, files in os.walk(path):
        for fn in files:
            try:
                total += os.path.getsize(os.path.join(root, fn))
            except OSError:
                pass
    return max(500, round(total / (1024 * 1024)))


def apply_beta_trim(unpack_dir, profile):
    """Remove NVI2, NVIDIA App, Telemetry, and all NVI/Ext installer remnants per build profile."""
    prune_cfg = profile.get("prune", {})
    keep_top_dirs = set(prune_cfg.get("keep_top_dirs", []))
    keep_top_files = {x.lower() for x in prune_cfg.get("keep_top_files", ["setup.exe"])}

    removed = 0
    for entry in os.listdir(unpack_dir):
        full = os.path.join(unpack_dir, entry)
        if os.path.isdir(full):
            if entry not in keep_top_dirs:
                shutil.rmtree(full)
                removed += 1
        else:
            if entry.lower() not in keep_top_files:
                os.remove(full)
                removed += 1

    for relp in prune_cfg.get("extra_cleanup_relpaths", []):
        p = os.path.join(unpack_dir, relp.replace("/", os.sep))
        if os.path.isfile(p):
            os.remove(p)

    # Also strip any future MSVCRuntime_*.nvi regardless of year suffix
    for nvi in glob.glob(os.path.join(unpack_dir, "MSVCRT", "*.nvi")):
        os.remove(nvi)

    print(f"[+] Payload trim complete ({removed} bloat root items + NVI2/Ext files stripped).")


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


def prepare_beta_showcase_and_meta(unpack_dir, repo_dir, meta, cache_dir, offline=False):
    """Write Showcase/showcase.json, reuse/download validated Beta covers, and write Showcase/package_meta.json."""
    from PIL import Image

    src_json = os.path.join(repo_dir, "data", "games_showcase.json")
    showcase_dir = os.path.join(unpack_dir, "Showcase")
    os.makedirs(showcase_dir, exist_ok=True)
    sc_cache = os.path.join(cache_dir, "showcase")
    os.makedirs(sc_cache, exist_ok=True)

    with open(src_json, "r", encoding="utf-8") as f:
        all_games = json.load(f)

    beta_games = [g for g in all_games if g.get("beta")]
    if not beta_games:
        beta_games = all_games[:4]

    for item in beta_games:
        url = item.get("cover_url", "")
        fname = item.get("slide_file", "")
        expected_sha = item.get("sha256", "").strip().lower()
        if url and fname:
            dst = os.path.join(showcase_dir, fname)
            crop = item.get("crop_rect")
            key_src = f"{url}|{json.dumps(crop, sort_keys=True)}".encode("utf-8")
            cache_name = f"{hashlib.sha256(key_src).hexdigest()[:16]}_{fname}"
            cached_path = os.path.join(sc_cache, cache_name)
            cached_ok = False
            if os.path.isfile(cached_path) and os.path.getsize(cached_path) > 1024:
                try:
                    with Image.open(cached_path) as im:
                        im.verify()
                    if not expected_sha or _file_sha256(cached_path) == expected_sha:
                        cached_ok = True
                except Exception:
                    try:
                        os.remove(cached_path)
                    except OSError:
                        pass
            if cached_ok:
                shutil.copy2(cached_path, dst)
                print(f"[+] Cached Beta cover: Showcase/{fname} ({os.path.getsize(dst)} bytes)")
            else:
                if offline:
                    raise RuntimeError(f"Offline mode enabled and showcase cover missing from cache: {cached_path} ({fname})")
                size = download_cover_file(url, dst, crop)
                if size is not None:
                    if expected_sha and _file_sha256(dst) != expected_sha:
                        raise RuntimeError(f"Cover SHA256 mismatch for {fname}")
                    tmp_cache = f"{cached_path}.{os.getpid()}.tmp"
                    shutil.copy2(dst, tmp_cache)
                    os.replace(tmp_cache, cached_path)
                    print(f"[+] Downloaded Beta cover: Showcase/{fname} ({size} bytes)")

    with open(os.path.join(showcase_dir, "showcase.json"), "w", encoding="utf-8") as f:
        json.dump(beta_games, f, ensure_ascii=False, indent=2)

    meta_out = dict(meta)
    meta_out["estimated_mb"] = _dir_size_mb(unpack_dir)
    if "component_sizes_mb" in meta_out:
        nvpi_dir = os.path.join(unpack_dir, "NVProfileInspector")
        if os.path.isdir(nvpi_dir):
            sizes = dict(meta_out["component_sizes_mb"])
            sizes["nvpi"] = _dir_exact_mb(nvpi_dir, sizes.get("nvpi", 2))
            meta_out["component_sizes_mb"] = sizes
    with open(os.path.join(showcase_dir, "package_meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta_out, f, indent=2)
    print(f"[+] Showcase ready ({len(beta_games)} slides, estimated size ~{meta_out['estimated_mb']} MiB).")


def build_rust_sfx_stub(repo_dir, ver_str, offline=False):
    """Compile open_franken_sfx (native Rust SFX) in release mode and append OFD metadata."""
    built_exe = _build_rust_binary(repo_dir, "open_franken_sfx", "sfx_stub.exe", "sfx_rust", offline=offline)

    with open(built_exe, "rb") as f:
        clean_pe = f.read()

    cfg = (
        ";!@OFD@!1\r\n"
        f"version={ver_str}\r\n"
        f"install_dir=%SystemDrive%\\NVIDIA\\OpenFrankenDriver\\{ver_str}\r\n"
        ";!@OFD_END@!\r\n"
    ).encode("utf-8")
    print(f"[+] Pure Rust SFX stub ready: PE={len(clean_pe)} bytes, Config={len(cfg)} bytes")
    return clean_pe + cfg


def _discover_dangling_copy_infs(driver_dir, parsed_sections_by_inf, explicit_dangling):
    """Find both configured dangling CopyINF targets and any CopyINF absent from Display.Driver."""
    infs_present = {fn.lower() for fn in os.listdir(driver_dir) if fn.lower().endswith(".inf")}
    dangling = set(explicit_dangling)
    for sections in parsed_sections_by_inf.values():
        for sec_lines in sections.values():
            for row in sec_lines:
                if "=" not in row:
                    continue
                k, v = row.split("=", 1)
                if k.strip().strip('"').lower() == "copyinf":
                    for tok in v.split(","):
                        t = tok.strip().strip('"').lower()
                        if t and t not in infs_present:
                            dangling.add(t)
    return dangling


def prune_display_driver(unpack_dir, profile, strip_wsl=True, strip_oem_infs=False):
    """Strip dead NVI2 remnants, telemetry, dangling CopyINF, and optional WSL2 libs inside Display.Driver."""
    driver_dir = os.path.join(unpack_dir, "Display.Driver")
    if not os.path.isdir(driver_dir):
        return

    prune_cfg = profile.get("prune", {})
    remove_basenames = {x.lower() for x in prune_cfg.get("remove_basenames", [])}

    def _is_wsl_so_token(tok):
        t = tok.strip().strip('"').lower()
        return t.endswith(".so") or ".so." in t

    if strip_wsl:
        remove_basenames.update(x.lower() for x in prune_cfg.get("wsl_elf_basenames", ["nvidia-smi", "nvidia-ngx-updater"]))
        for root, _, files in os.walk(driver_dir):
            for fn in files:
                low = fn.lower()
                if _is_wsl_so_token(low):
                    remove_basenames.add(low)

    removed_oems = 0
    if strip_oem_infs:
        for fn in list(os.listdir(driver_dir)):
            if fn.lower().endswith(".inf") and fn.lower() != "nv_dispi.inf":
                os.remove(os.path.join(driver_dir, fn))
                removed_oems += 1

    parsed_map = {}
    inf_cache = {}
    for fn in os.listdir(driver_dir):
        if fn.lower().endswith(".inf"):
            p = os.path.join(driver_dir, fn)
            lines, inf_enc = inf_utils.read_inf_lines_auto(p)
            inf_cache[fn] = (p, lines, inf_enc)
            parsed_map[fn] = inf_utils.parse_inf_sections(lines)

    dangling_copy_infs = _discover_dangling_copy_infs(
        driver_dir,
        parsed_map,
        {x.lower() for x in prune_cfg.get("dangling_copy_infs", ["nvpcf.inf", "nvppc.inf"])},
    )

    for fn, (inf_path, lines, inf_enc) in inf_cache.items():
        eol = inf_utils.detect_eol(lines)
        all_secs = parsed_map[fn]
        copy_sections = set()
        for sec_lines in all_secs.values():
            for row in sec_lines:
                if "=" in row:
                    k, v = row.split("=", 1)
                    if k.strip().strip('"').lower() == "copyfiles":
                        for tok in v.split(","):
                            t = tok.strip().strip('"').lower()
                            if t and not t.startswith("@"):
                                copy_sections.add(t)

        new_lines = []
        cur_sec_low = ""
        in_sdf = False
        in_inc_sub = False
        in_copy = False
        scrubbed_lines = 0
        skip_continuation = False

        idx = 0
        while idx < len(lines):
            line = lines[idx]
            s = inf_utils.strip_inf_comment(line)
            if skip_continuation:
                scrubbed_lines += 1
                skip_continuation = s.endswith("\\")
                idx += 1
                continue

            if s.startswith("[") and s.endswith("]"):
                cur_sec_low = s[1:-1].strip().lower()
                in_sdf = cur_sec_low.startswith("sourcedisksfiles")
                in_inc_sub = cur_sec_low.startswith("includedsubpackages")
                in_copy = cur_sec_low in copy_sections
                new_lines.append(line)
                idx += 1
                continue
            if not s:
                new_lines.append(line)
                idx += 1
                continue

            low = s.lower()
            drop = False
            replaced_line = None
            next_idx = idx + 1
            if strip_wsl and "usermodedrivernamewsl" in low:
                drop = True
            elif "=" in s:
                lhs, rhs = s.split("=", 1)
                lhs_l = lhs.strip().strip('"').lower()
                rhs_l = rhs.strip().strip('"').lower()
                if lhs_l == "copyinf":
                    full_rhs, next_idx = inf_utils.collect_logical_rhs(lines, idx, rhs)
                    changed, kept = inf_utils.filter_copyinf_tokens(full_rhs, dangling_copy_infs)
                    if not kept:
                        drop = True
                    elif changed or next_idx > idx + 1:
                        replaced_line = f"CopyINF = {', '.join(kept)}{eol}"
                elif lhs_l == "copyfiles":
                    full_rhs, next_idx = inf_utils.collect_logical_rhs(lines, idx, rhs)
                    raw_toks = [t.strip() for t in full_rhs.split(",") if t.strip()]
                    kept = []
                    changed = False
                    for t in raw_toks:
                        if t.startswith("@"):
                            fn_tok = t[1:].strip().strip('"').lower()
                            if fn_tok in remove_basenames or (strip_wsl and _is_wsl_so_token(fn_tok)):
                                changed = True
                                continue
                        kept.append(t)
                    if changed:
                        if not kept:
                            drop = True
                        else:
                            replaced_line = f"CopyFiles = {', '.join(kept)}{eol}"
                    elif next_idx > idx + 1:
                        new_lines.extend(lines[idx:next_idx])
                        idx = next_idx
                        continue
                elif in_sdf and (lhs_l in remove_basenames or (strip_wsl and _is_wsl_so_token(lhs_l))):
                    drop = True
                elif in_inc_sub and (rhs_l in remove_basenames or (strip_wsl and _is_wsl_so_token(rhs_l))):
                    drop = True
            elif in_copy:
                parts = [p.strip().strip('"').lower() for p in s.split(",")[:2]]
                if any(p in remove_basenames or (strip_wsl and _is_wsl_so_token(p)) for p in parts if p):
                    drop = True

            if drop:
                scrubbed_lines += 1
                skip_continuation = next_idx == idx + 1 and s.endswith("\\")
                idx = next_idx
                continue
            if replaced_line is not None:
                scrubbed_lines += 1
                new_lines.append(replaced_line)
                idx = next_idx
                continue
            new_lines.append(line)
            idx = next_idx

        if scrubbed_lines > 0:
            inf_utils.write_inf_lines_auto(inf_path, new_lines, inf_enc)

    reclaimed = 0
    removed_files = 0
    for root, _, files in os.walk(driver_dir):
        for fn in files:
            low = fn.lower()
            if low in remove_basenames or (strip_wsl and _is_wsl_so_token(low)):
                p = os.path.join(root, fn)
                try:
                    reclaimed += os.path.getsize(p)
                    os.remove(p)
                    removed_files += 1
                except OSError:
                    pass

    print(
        f"[+] Pruned Display.Driver: removed {removed_files} files "
        f"({reclaimed / (1024 * 1024):.1f} MiB), {removed_oems} OEM INFs"
        + (" [telemetry + WSL2 stripped]" if strip_wsl else " [telemetry stripped, WSL2 kept]")
    )


def _find_source_or_compressed(full_path):
    """Check whether `full_path` or its Windows cabinet compressed counterpart (.??_) exists."""
    if os.path.isfile(full_path):
        return True
    root_no_ext, ext = os.path.splitext(full_path)
    if len(ext) >= 3:
        comp_path = root_no_ext + ext[:-1] + "_"
        if os.path.isfile(comp_path):
            return True
    parent = os.path.dirname(full_path) or "."
    base_stem = os.path.basename(root_no_ext).lower()
    if os.path.isdir(parent):
        for fn in os.listdir(parent):
            fn_l = fn.lower()
            if fn_l.endswith("_") and os.path.splitext(fn_l)[0] == base_stem:
                return True
    return False


def _verify_inf_source_files_exist(base_dir, inf_path):
    """Verify every SourceDisksFiles, CopyFiles, and CopyINF target inside an INF resolves cleanly."""
    lines, _ = inf_utils.read_inf_lines_auto(inf_path)
    inf_label = os.path.basename(inf_path)
    sections = inf_utils.parse_inf_sections(lines)

    sdf_names = set()
    copy_sections = set()
    copy_at_files = set()
    copy_inf_targets = []

    for rows in sections.values():
        for s in rows:
            if "=" in s:
                k, v = s.split("=", 1)
                kl = k.strip().lower()
                if kl == "copyfiles":
                    for sec in v.split(","):
                        sec_clean = sec.strip()
                        if sec_clean.startswith("@"):
                            at_fn = sec_clean[1:].strip().strip('"').lower()
                            if at_fn:
                                copy_at_files.add(at_fn)
                        elif sec_clean:
                            copy_sections.add(sec_clean.lower())
                elif kl == "copyinf":
                    for target in v.split(","):
                        t = target.strip().strip('"')
                        if t:
                            copy_inf_targets.append(t)

    missing = []
    for sec_name, sec_rows in sections.items():
        if not sec_name.startswith("sourcedisksfiles"):
            continue
        for s in sec_rows:
            if "=" not in s:
                continue
            fname, rhs = [p.strip() for p in s.split("=", 1)]
            fname = fname.strip('"')
            sdf_names.add(fname.lower())
            subdir = ""
            if "," in rhs:
                parts = rhs.split(",")
                if len(parts) > 1:
                    subdir = parts[1].strip().strip('"\\')
            rel = os.path.join(subdir, fname) if subdir else fname
            full = os.path.join(base_dir, rel)
            if not _find_source_or_compressed(full):
                missing.append(rel)

    if missing:
        raise RuntimeError(f"Smoke check failed: {inf_label} references missing SourceDisksFiles: {missing[:10]}")

    dangling_copy = []
    for at_fn in sorted(copy_at_files):
        if at_fn not in sdf_names:
            dangling_copy.append(f"CopyFiles=@{at_fn}")
    for csec in sorted(copy_sections):
        if csec not in sections:
            dangling_copy.append(f"CopyFiles={csec} (missing section)")
            continue
        for row in sections[csec]:
            parts = [p.strip().strip('"') for p in row.split(",")]
            src_name = (parts[1] if len(parts) > 1 and parts[1] else parts[0]).lower()
            if src_name and src_name not in sdf_names:
                dangling_copy.append(f"[{csec}] -> {row}")

    if dangling_copy:
        raise RuntimeError(f"Smoke check failed: {inf_label} dangling CopyFiles refs: {dangling_copy[:10]}")

    missing_copy_inf = [t for t in copy_inf_targets if not os.path.isfile(os.path.join(base_dir, t))]
    if missing_copy_inf:
        raise RuntimeError(f"Smoke check failed: {inf_label} references missing CopyINF targets: {missing_copy_inf[:10]}")


def find_mutant_oem_collisions(driver_dir, mutant_hwids):
    """Identify non-primary OEM INFs that literally list any mutant VEN_10DE HWID without RM1457588."""
    mutant_set = {h.upper().split("&REV_", 1)[0] for h in mutant_hwids}
    dev_rx = re.compile(r'=\s*[^,\s]+\s*,\s*"?(PCI\\VEN_10DE&[^\s;,"]+)"?', re.I)
    collisions = []
    for fn in sorted(os.listdir(driver_dir)):
        if not fn.lower().endswith(".inf") or fn.lower() == "nv_dispi.inf":
            continue
        p = os.path.join(driver_dir, fn)
        lines, _ = inf_utils.read_inf_lines_auto(p)
        clean_lines = [inf_utils.strip_inf_comment(l) for l in lines]
        oem_hwids = set()
        for cl in clean_lines:
            m = dev_rx.search(cl)
            if m:
                oem_hwids.add(m.group(1).strip('"').upper().split("&REV_", 1)[0])
        matched = sorted(mutant_set & oem_hwids)
        if matched:
            has_rm = any("RM1457588" in cl.upper() for cl in clean_lines)
            collisions.append((fn, matched, has_rm))
    return collisions


_KNOWN_WIN_SYSTEM_DLLS = {
    "advapi32.dll", "bcrypt.dll", "cfgmgr32.dll", "comctl32.dll", "comdlg32.dll",
    "crypt32.dll", "d3d11.dll", "dbghelp.dll", "dwmapi.dll", "dxgi.dll",
    "gdi32.dll", "gdiplus.dll", "imm32.dll", "iphlpapi.dll", "kernel32.dll",
    "msimg32.dll", "msvcrt.dll", "netapi32.dll", "ntdll.dll", "ole32.dll",
    "oleacc.dll", "oleaut32.dll", "oledlg.dll", "opengl32.dll", "powrprof.dll",
    "psapi.dll", "rpcrt4.dll", "secur32.dll", "setupapi.dll", "shell32.dll",
    "shlwapi.dll", "ucrtbase.dll", "uiautomationcore.dll", "user32.dll",
    "userenv.dll", "uxtheme.dll", "version.dll", "winhttp.dll", "winmm.dll",
    "winspool.drv", "ws2_32.dll", "wtsapi32.dll",
    # System32 / DriverStore NVIDIA user-mode libraries
    "nvcpl.dll", "nvapi64.dll", "nvapi.dll",
}


def read_pe_imports(data):
    """Return lowercase imported DLL basenames parsed from a PE/PE32+ binary."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        return []
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_off + 24 > len(data) or data[pe_off : pe_off + 4] != b"PE\x00\x00":
        return []
    nsec = struct.unpack_from("<H", data, pe_off + 6)[0]
    opt_sz = struct.unpack_from("<H", data, pe_off + 20)[0]
    opt_off = pe_off + 24
    if opt_off + 2 > len(data):
        return []
    magic = struct.unpack_from("<H", data, opt_off)[0]
    dd_off = opt_off + (112 if magic == 0x20B else 96 if magic == 0x10B else -1)
    if dd_off < 0 or dd_off + 16 > len(data):
        return []
    imp_rva, _ = struct.unpack_from("<II", data, dd_off + 8)
    if imp_rva == 0:
        return []

    sec_off = opt_off + opt_sz
    secs = []
    for i in range(nsec):
        off = sec_off + i * 40
        if off + 40 > len(data):
            break
        _, vsz, va, rsz, ra = struct.unpack_from("<8sIIII", data, off)
        secs.append((va, max(vsz, rsz), ra))

    def rva_to_off(rva):
        for va, span, ra in secs:
            if va <= rva < va + span and ra > 0:
                delta = rva - va
                if ra + delta < len(data):
                    return ra + delta
        return None

    desc_off = rva_to_off(imp_rva)
    dlls = []
    while desc_off is not None and desc_off + 20 <= len(data):
        oft, _, _, name_rva, first_thunk = struct.unpack_from("<IIIII", data, desc_off)
        if name_rva == 0 and first_thunk == 0:
            break
        if name_rva != 0:
            no = rva_to_off(name_rva)
            if no is not None:
                end = data.find(b"\x00", no)
                if end > no:
                    dlls.append(data[no:end].decode("ascii", errors="replace").lower())
        desc_off += 20
    return dlls


def verify_nvcpl_pe_imports(file_bytes_by_name):
    """Verify extracted NVCPL EXEs/DLLs have no unbundled non-system DLL imports."""
    present = {k.lower() for k in file_bytes_by_name}
    missing = []
    for fname, raw in sorted(file_bytes_by_name.items()):
        if not fname.lower().endswith((".exe", ".dll")):
            continue
        for dll in read_pe_imports(raw):
            if dll in present or dll in _KNOWN_WIN_SYSTEM_DLLS:
                continue
            if dll.startswith(("api-ms-win-", "ext-ms-win-")):
                continue
            missing.append((fname, dll))
    return missing


def _iter_inner_nvcpl_archives(pkg_path):
    """Yield (label, file_bytes_dict_lower) for flat .appx/.msix or nested .msixbundle/.appxbundle."""
    low = pkg_path.lower()
    with zipfile.ZipFile(pkg_path, "r") as zf:
        if low.endswith((".appxbundle", ".msixbundle")):
            inners = [
                i for i in zf.infolist()
                if not i.is_dir() and i.filename.lower().endswith((".appx", ".msix"))
            ]
            inners.sort(
                key=lambda i: (
                    0 if "x64" in i.filename.lower() else (2 if "arm" in i.filename.lower() or "x86" in i.filename.lower() else 1),
                    i.filename.lower(),
                )
            )
            for inner in inners:
                inner_bytes = zf.read(inner)
                with zipfile.ZipFile(io.BytesIO(inner_bytes), "r") as izf:
                    yield f"{pkg_path}::{inner.filename}", {
                        os.path.basename(m.filename).lower(): izf.read(m)
                        for m in izf.infolist()
                        if not m.is_dir()
                    }
        else:
            yield pkg_path, {
                os.path.basename(m.filename).lower(): zf.read(m)
                for m in zf.infolist()
                if not m.is_dir()
            }


def select_nvcpl_appx(unpack_dir, profile):
    """Find best NVCPL .appx/.msix/.appxbundle/.msixbundle containing required Win32 NVCPL files (preferring x64)."""
    nvcpl_cfg = profile.get("nvcpl", {})
    appx_list = []
    for g in nvcpl_cfg.get(
        "appx_globs",
        [
            "Display.Driver/NVCPL/*.appx",
            "Display.Driver/NVCPL/*.msix",
            "Display.Driver/NVCPL/*.msixbundle",
            "Display.Driver/NVCPL/*.appxbundle",
        ],
    ):
        appx_list.extend(sorted(glob.glob(os.path.join(unpack_dir, g.replace("/", os.sep)))))
    if not appx_list:
        return None, set()
    req = [f.lower() for f in nvcpl_cfg.get("files", ["nvcplui.exe", "nvcpluir.dll"])]
    appx_sorted = sorted(
        appx_list,
        key=lambda p: (
            0 if "x64" in os.path.basename(p).lower() else 1,
            1 if p.lower().endswith("bundle") else 0,
            os.path.basename(p).lower(),
        ),
    )
    best = appx_sorted[0]
    best_names = set()
    for cand in appx_sorted:
        try:
            for label, files_map in _iter_inner_nvcpl_archives(cand):
                names = set(files_map.keys())
                if all(r in names for r in req):
                    return cand, names
                if len(names) > len(best_names):
                    best = cand
                    best_names = names
        except Exception:
            continue
    return best, best_names


def extract_nvcpl_files(unpack_dir, dst_dir, profile):
    """Extract Win32 Display.NVCPL binaries from .appx/.msix or bundle and verify PE imports."""
    nvcpl_cfg = profile.get("nvcpl", {})
    cpl_files = list(nvcpl_cfg.get("files", ["nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"]))
    appx_path, _ = select_nvcpl_appx(unpack_dir, profile)
    if not appx_path:
        raise RuntimeError("No Control Panel .appx/.msix/.bundle found under Display.Driver/NVCPL/!")

    req_low = [f.lower() for f in cpl_files]
    chosen_map = None
    fallback_map = {}
    for _, files_map in _iter_inner_nvcpl_archives(appx_path):
        if all(r in files_map for r in req_low):
            chosen_map = files_map
            break
        if len(files_map) > len(fallback_map):
            fallback_map = files_map
    files_map = chosen_map if chosen_map is not None else fallback_map

    os.makedirs(dst_dir, exist_ok=True)
    extracted_bytes = {}
    for name in cpl_files:
        raw = files_map.get(name.lower())
        if raw is None:
            raise RuntimeError(f"Missing {name} inside {appx_path}")
        with open(os.path.join(dst_dir, name), "wb") as dst_f:
            dst_f.write(raw)
        extracted_bytes[name] = raw

    missing_imp = verify_nvcpl_pe_imports(extracted_bytes)
    if missing_imp:
        raise RuntimeError(f"Unbundled NVCPL PE DLL import(s) detected: {missing_imp}")
    return cpl_files


def run_driver_audit(unpack_dir, repo_dir, orig_exe, profile):
    """Run non-destructive pre-flight audit for future NVIDIA driver compatibility."""
    print("\n" + "=" * 75)
    print(" OpenFrankenDriver v2 - Driver Package Audit (--audit-only)")
    print("=" * 75)

    target_inf = os.path.join(unpack_dir, "Display.Driver", "nv_dispi.inf")
    inf_rep = inf_inject.inject(target_inf, dry_run=True)

    unknown_phases = check_nvi_phases_guard(unpack_dir, profile, verbose=True)

    vcpp_ver, vcpp_min_build, vcpp_x64, vcpp_x86 = parse_msvcrt_metadata(unpack_dir, profile)
    print(f"[+] MSVCRT detected: VC++ {vcpp_ver} (min Bld={vcpp_min_build}), x64={vcpp_x64}, x86={vcpp_x86}")

    nvcpl_cfg = profile.get("nvcpl", {})
    appx_path, names = select_nvcpl_appx(unpack_dir, profile)
    if appx_path:
        expected = [f.lower() for f in nvcpl_cfg.get("files", [])]
        missing = [f for f in expected if f not in names]
        print(f"[+] NVCPL AppX ({os.path.basename(appx_path)}): {len(names)} entries; missing={missing}")
        if not missing:
            for _, fmap in _iter_inner_nvcpl_archives(appx_path):
                if all(f in fmap for f in expected):
                    imp_missing = verify_nvcpl_pe_imports({f: fmap[f] for f in expected})
                    if imp_missing:
                        print(f"[!] NVCPL unbundled PE imports: {imp_missing}")
                    else:
                        print("[+] NVCPL PE imports verified (zero missing non-system DLLs).")
                    break
    else:
        print("[!] NVCPL AppX NOT found under Display.Driver/NVCPL/")

    unknown_plugins = check_container_plugins_guard(unpack_dir, profile, verbose=True)

    collisions = find_mutant_oem_collisions(os.path.join(unpack_dir, "Display.Driver"), inf_rep["mutant_hwids"])
    if collisions:
        print(f"[i] Mutant HWIDs also listed in OEM INFs ({len(collisions)} INFs; shielded by package_meta mutant_hwids guard):")
        for fn, hwlist, has_rm in collisions[:8]:
            print(f"    - {fn}: {hwlist[:3]} (RM1457588={has_rm})")
    else:
        print("[+] Zero mutant HWID collisions inside laptop OEM INFs.")

    top_dirs = sorted(e for e in os.listdir(unpack_dir) if os.path.isdir(os.path.join(unpack_dir, e)))
    known_top = set(profile.get("prune", {}).get("known_top_dirs", []))
    new_top = sorted(d for d in top_dirs if known_top and d not in known_top)
    if new_top:
        print(f"[!] New top-level directories detected (will be stripped unless added to keep_top_dirs): {new_top}")
    print(f"[+] Top-level directories ({len(top_dirs)}): {top_dirs}")
    print("=" * 75)
    return {"unknown_phases": unknown_phases, "unknown_plugins": unknown_plugins, "new_top_dirs": new_top}


def run_beta_smoke_check(unpack_dir, signtool, profile):
    """Validate Beta payload: INFs, signed nv_disp.cat, signed setup.exe, PhysX JSON, Showcase, and bloat removal."""
    print("\n[6/8] Running pre-pack Beta Smoke Check...")

    inf_path = os.path.join(unpack_dir, "Display.Driver", "nv_dispi.inf")
    cdf_path = os.path.join(unpack_dir, "Display.Driver", "nv_disp.cdf")
    if os.path.exists(cdf_path):
        raise RuntimeError("Beta smoke check failed: temporary Display.Driver/nv_disp.cdf was not removed!")

    inf_lines_main, _ = inf_utils.read_inf_lines_auto(inf_path)
    inf_text = "".join(inf_lines_main)
    if "RM1457588" not in inf_text or "OpenFrankenDriver" not in inf_text:
        raise RuntimeError("Beta smoke check failed: RM1457588 / OpenFrankenDriver entries missing from nv_dispi.inf!")

    drv_dir = os.path.join(unpack_dir, "Display.Driver")
    checked_infs = 0
    bad_cats = []
    for fn in sorted(os.listdir(drv_dir)):
        if not fn.lower().endswith(".inf"):
            continue
        p = os.path.join(drv_dir, fn)
        _verify_inf_source_files_exist(drv_dir, p)
        checked_infs += 1
        inf_lines, _ = inf_utils.read_inf_lines_auto(p)
        inf_secs = inf_utils.parse_inf_sections(inf_lines)
        for clean_l in inf_secs.get("version", []):
            if "=" in clean_l:
                k, v = [pt.strip() for pt in clean_l.split("=", 1)]
                v_clean = v.strip('"')
                if k.lower().startswith("catalogfile") and v_clean:
                    if not os.path.isfile(os.path.join(drv_dir, v_clean)):
                        bad_cats.append((fn, v_clean))
    if bad_cats:
        raise RuntimeError(f"Beta smoke check failed: INF references missing CatalogFile: {bad_cats[:5]}")

    for entry in sorted(os.listdir(unpack_dir)):
        if entry.lower() == "display.driver":
            continue
        sub_dir = os.path.join(unpack_dir, entry)
        if not os.path.isdir(sub_dir):
            continue
        for root, _, files in os.walk(sub_dir):
            for fn in sorted(files):
                if fn.lower().endswith(".inf"):
                    _verify_inf_source_files_exist(root, os.path.join(root, fn))
                    checked_infs += 1

    print(f"[+] Smoke check verified SourceDisksFiles/CopyFiles/CopyINF across {checked_infs} INFs")

    cat_path = os.path.join(unpack_dir, "Display.Driver", "nv_disp.cat")
    res_cat = subprocess.run([signtool, "verify", "/pa", cat_path], capture_output=True, text=True)
    if res_cat.returncode != 0:
        raise RuntimeError(f"Beta smoke check failed: nv_disp.cat invalid!\n{res_cat.stderr}")

    setup_path = os.path.join(unpack_dir, "setup.exe")
    res_exe = subprocess.run([signtool, "verify", "/pa", setup_path], capture_output=True, text=True)
    if res_exe.returncode != 0:
        raise RuntimeError(f"Beta smoke check failed: setup.exe signature invalid!\n{res_exe.stderr}")

    req_list = [
        os.path.join(unpack_dir, "FrankenDriver", "FrankenDriver.cer"),
        os.path.join(unpack_dir, "HDAudio", "nvhda.inf"),
        os.path.join(unpack_dir, "PhysX", "physx_manifest.json"),
        os.path.join(unpack_dir, "Showcase", "showcase.json"),
        os.path.join(unpack_dir, "Showcase", "package_meta.json"),
    ]
    nvcpl_dir = os.path.join(unpack_dir, "Display.NVCPL")
    nvcpl_bytes = {}
    for nf in profile.get("nvcpl", {}).get("files", ["nvcplui.exe"]):
        p_nf = os.path.join(nvcpl_dir, nf)
        req_list.append(p_nf)
        if os.path.isfile(p_nf):
            with open(p_nf, "rb") as f_nf:
                nvcpl_bytes[nf] = f_nf.read()
    missing_imp = verify_nvcpl_pe_imports(nvcpl_bytes)
    if missing_imp:
        raise RuntimeError(f"Beta smoke check failed: NVCPL PE missing imports: {missing_imp}")
    for npf in profile.get("nvpi", {}).get("files", []):
        req_list.append(os.path.join(unpack_dir, "NVProfileInspector", npf))

    for req in req_list:
        if not os.path.isfile(req):
            raise RuntimeError(f"Beta smoke check failed: missing {req}")

    with open(os.path.join(unpack_dir, "PhysX", "physx_manifest.json"), "r", encoding="utf-8") as f:
        pm = json.load(f)
    views = {r["view"] for r in pm.get("registries", [])}
    if not (views & {"x86", "x64"}):
        raise RuntimeError(f"Beta smoke check failed: physx_manifest.json missing x86/x64 views ({views})")

    with open(os.path.join(unpack_dir, "Showcase", "showcase.json"), "r", encoding="utf-8") as f:
        slides = json.load(f)
    if len(slides) < 4:
        raise RuntimeError(f"Beta smoke check failed: expected >= 4 Beta slides, got {len(slides)}")
    for s in slides:
        img = os.path.join(unpack_dir, "Showcase", s["slide_file"])
        if not os.path.isfile(img):
            raise RuntimeError(f"Beta smoke check failed: missing cover {img}")

    for forbidden in profile.get("prune", {}).get("forbidden_smoke_paths", []):
        if os.path.exists(os.path.join(unpack_dir, forbidden.replace("/", os.sep))):
            raise RuntimeError(f"Beta smoke check failed: forbidden bloat item still present: {forbidden}")

    print(f"[+] Beta Smoke Check passed! Verified INF integrity, v2 nv_disp.cat, signed setup.exe, PhysX JSON, {len(slides)}-game Showcase, and zero telemetry.")
