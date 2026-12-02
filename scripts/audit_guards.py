"""Pre-build driver audit guards: NVI phases, NvContainer plugins, MSVCRT parsing, OEM collisions."""

import glob
import os
import re
import xml.etree.ElementTree as ET

import inf_utils
import inject as inf_inject
import nvcpl_pkg


def _classify_nvi_manifest(rel_path, profile):
    """Return ('executed', whitelist_set), ('pruned_dead', None), or ('unlisted', None)."""
    kp = profile.get("known_phases", {})
    norm = rel_path.replace("\\", "/")
    norm_l = norm.lower()
    if norm_l == "display.driver/displaydriver.nvi" and "displaydriver" not in {k.lower() for k in kp}:
        return "pruned_dead", None
    top = norm_l.split("/", 1)[0]
    stem = os.path.splitext(os.path.basename(norm))[0]
    stem_l = stem.lower()

    for key, vals in kp.items():
        if key.lower() == stem_l:
            return "executed", set(vals)
    mapped_key = None
    if top == "msvcrt" and stem_l.startswith("msvcruntime"):
        mapped_key = "msvcrt"
    elif top == "ppc" and stem_l == "usbc":
        mapped_key = "ppc"
    if mapped_key:
        for key, vals in kp.items():
            if key.lower() == mapped_key:
                return "executed", set(vals)

    return "unlisted", None


def iter_kept_nvi_manifests(unpack_dir, profile):
    """Return sorted `[(abs_path, rel_path), ...]` for kept component `.nvi` manifests."""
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
    return scanned_paths


def check_nvi_phases_guard(unpack_dir, profile, verbose=False):
    """Audit kept/translated .nvi manifests for unknown phases or unexpected .nvi files (skipping deleted DisplayDriver.nvi)."""
    scanned_paths = iter_kept_nvi_manifests(unpack_dir, profile)

    unknown_total = []
    checked_count = 0
    for path, label in scanned_paths:
        kind, known = _classify_nvi_manifest(label, profile)
        root = ET.parse(path).getroot()
        phase_details = {}
        for el in root.findall(".//phases//*"):
            ph = el.attrib.get("phase")
            if ph:
                phase_details.setdefault(ph, []).append(
                    f"<{el.tag} {' '.join(f'{k}={v!r}' for k, v in el.attrib.items() if k != 'phase')}>"
                )
        if kind == "pruned_dead":
            if verbose:
                print(f"[i] {label}: pruned/unexecuted NVI ({len(phase_details)} phase(s), skipped).")
            continue
        checked_count += 1
        if kind == "unlisted":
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
        print(f"[+] Phase Guard passed: {checked_count} active NVI manifest(s) verified cleanly.")
    return unknown_total


def list_container_plugins(unpack_dir):
    """Return sorted relative paths of plugin binaries (including cabinet-compressed .dl_/.ex_) inside Display.NvContainer/plugins."""
    plugins_dir = os.path.join(unpack_dir, "Display.Driver", "Display.NvContainer", "plugins")
    out = []
    if os.path.isdir(plugins_dir):
        for root, _, files in os.walk(plugins_dir):
            for fn in sorted(files):
                low = fn.lower()
                if low.endswith((".dll", ".exe", ".dl_", ".ex_")):
                    rel = os.path.relpath(os.path.join(root, fn), plugins_dir).replace("\\", "/")
                    if rel.lower().endswith(".dl_"):
                        rel = rel[:-1] + "l"
                    elif rel.lower().endswith(".ex_"):
                        rel = rel[:-1] + "e"
                    out.append(rel)
    return sorted(out)


def find_unknown_container_plugins(kept_plugins, profile):
    """Return kept Display.NvContainer plugins absent from profile.prune.known_container_plugins (when configured)."""
    known_raw = profile.get("prune", {}).get("known_container_plugins", [])
    if not known_raw:
        return []
    known = {x.replace("\\", "/").lower() for x in known_raw}
    return [p for p in kept_plugins if p.replace("\\", "/").lower() not in known]


def check_container_plugins_guard(unpack_dir, profile, verbose=False):
    """List kept Display.NvContainer plugins and flag unknown new plugins vs known_container_plugins."""
    strip_set = {
        x.lower()
        for x in profile.get("prune", {}).get("strip_container_plugins", [])
    }
    plugins = list_container_plugins(unpack_dir)
    kept_plugins = [rel for rel in plugins if os.path.basename(rel).lower() not in strip_set]
    unknown_plugins = find_unknown_container_plugins(kept_plugins, profile)
    if verbose and kept_plugins:
        print(f"[i] Display.NvContainer plugins kept ({len(kept_plugins)}): {kept_plugins}")
    if unknown_plugins:
        print(f"[!] CONTAINER GUARD WARNING: unknown kept Display.NvContainer plugin(s): {unknown_plugins}")
    return kept_plugins


def find_unknown_top_dirs(unpack_dir, profile):
    """Return `(stripped_top_dirs, unknown_stripped_top_dirs)` vs keep_top_dirs & known_stripped_top_dirs."""
    prune_cfg = profile.get("prune", {})
    keep_top = {x.lower() for x in prune_cfg.get("keep_top_dirs", [])}
    known_stripped = {x.lower() for x in prune_cfg.get("known_stripped_top_dirs", [])}
    top_dirs = sorted(e for e in os.listdir(unpack_dir) if os.path.isdir(os.path.join(unpack_dir, e)))
    stripped = sorted(d for d in top_dirs if keep_top and d.lower() not in keep_top)
    unknown = sorted(d for d in stripped if known_stripped and d.lower() not in known_stripped) if known_stripped else []
    return stripped, unknown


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

    root = None
    for nf in nvi_files:
        cand_root = ET.parse(nf).getroot()
        if any(
            tag.attrib.get("name") == "MSVCRTVersion"
            for tag in cand_root.findall(".//properties/string") + cand_root.findall(".//strings/string")
        ):
            root = cand_root
            break
    if root is None:
        root = ET.parse(nvi_files[0]).getroot()
    for tag in root.findall(".//properties/string") + root.findall(".//strings/string"):
        if tag.attrib.get("name") == "MSVCRTVersion" and "value" in tag.attrib:
            raw = tag.attrib["value"].strip()
            parts = raw.split(".")
            if len(parts) >= 3 and parts[2].isdigit():
                vcpp_ver = f"{parts[0]}.{parts[1]}"
                min_bld = int(parts[2])
            break

    parsed_x64 = None
    parsed_x86 = None
    for exe_el in root.findall(".//phases//exe"):
        ph = exe_el.attrib.get("phase", "").lower()
        nm = exe_el.attrib.get("name", "").strip()
        if not nm:
            continue
        if "x64" in ph and "repair" not in ph:
            parsed_x64 = nm
        elif "x86" in ph and "repair" not in ph:
            parsed_x86 = nm

    if parsed_x64 is not None or parsed_x86 is not None:
        x64_exe = parsed_x64 or ""
        x86_exe = parsed_x86 or ""

    return vcpp_ver, min_bld, x64_exe, x86_exe


def find_mutant_oem_collisions(driver_dir, mutant_hwids, display_inf="nv_dispi.inf"):
    """Identify non-primary OEM INFs that literally list any mutant VEN_10DE HWID without RM1457588."""
    mutant_set = {h.upper().split("&REV_", 1)[0] for h in mutant_hwids}
    dev_rx = inf_utils.DEV_HWID_RX
    primary_low = (display_inf or "nv_dispi.inf").lower()
    collisions = []
    for fn in sorted(os.listdir(driver_dir)):
        if not fn.lower().endswith(".inf") or fn.lower() == primary_low:
            continue
        p = os.path.join(driver_dir, fn)
        lines, _ = inf_utils.read_inf_lines_auto(p)
        clean_lines = list(inf_utils.collapse_inf_continuations(lines))
        oem_hwids = set()
        for cl in clean_lines:
            m = dev_rx.search(cl)
            if m:
                oem_hwids.add(m.group(2).strip('"').upper().split("&REV_", 1)[0])
        matched = sorted(mutant_set & oem_hwids)
        if matched:
            has_rm = any("RM1457588" in cl.upper() for cl in clean_lines)
            collisions.append((fn, matched, has_rm))
    return collisions


def run_driver_audit(unpack_dir, repo_dir, orig_exe, profile, display_inf="nv_dispi.inf"):
    """Run non-destructive pre-flight audit for future NVIDIA driver compatibility."""
    print("\n" + "=" * 75)
    print(" OpenFrankenDriver v2 - Driver Package Audit (--audit-only)")
    print("=" * 75)

    target_inf = os.path.join(unpack_dir, "Display.Driver", display_inf)
    inf_rep = inf_inject.inject(target_inf, dry_run=True)

    unknown_phases = check_nvi_phases_guard(unpack_dir, profile, verbose=True)

    vcpp_ver, vcpp_min_build, vcpp_x64, vcpp_x86 = parse_msvcrt_metadata(unpack_dir, profile)
    print(f"[+] MSVCRT detected: VC++ {vcpp_ver} (min Bld={vcpp_min_build}), x64={vcpp_x64}, x86={vcpp_x86}")

    nvcpl_cfg = profile.get("nvcpl", {})
    appx_path, names = nvcpl_pkg.select_nvcpl_appx(unpack_dir, profile)
    if appx_path:
        expected = [f.lower() for f in nvcpl_cfg.get("files", [])]
        req_files = [f.lower() for f in nvcpl_cfg.get("required_files", ["nvcplui.exe", "nvcpluir.dll"])]
        missing = [f for f in expected if f not in names]
        missing_req = [f for f in req_files if f not in names]
        print(f"[+] NVCPL AppX ({os.path.basename(appx_path)}): {len(names)} entries; missing={missing}")
        if not missing_req:
            wanted = {f.lower() for f in expected} | {f.lower() for f in req_files}
            for _, izf in nvcpl_pkg._iter_inner_zip_files(appx_path):
                fmap = nvcpl_pkg._collect_zip_members(izf, wanted_basenames=wanted)
                if all(f in fmap for f in req_files):
                    resolved = nvcpl_pkg._resolve_transitive_pe_members(izf, fmap)
                    imp_missing = nvcpl_pkg.verify_nvcpl_pe_imports(resolved)
                    if imp_missing:
                        print(f"[!] NVCPL unbundled PE imports: {imp_missing}")
                    else:
                        print(f"[+] NVCPL PE imports verified ({len(resolved)} files, zero missing non-system DLLs).")
                    break
    else:
        print("[!] NVCPL AppX NOT found under Display.Driver/NVCPL/")

    kept_plugins = check_container_plugins_guard(unpack_dir, profile, verbose=True)
    unknown_plugins = find_unknown_container_plugins(kept_plugins, profile)

    collisions = find_mutant_oem_collisions(
        os.path.join(unpack_dir, "Display.Driver"),
        inf_rep["mutant_hwids"],
        display_inf=display_inf,
    )
    if collisions:
        print(f"[i] Mutant HWIDs also listed in OEM INFs ({len(collisions)} INFs; shielded by package_meta mutant_hwids guard):")
        for fn, hwlist, has_rm in collisions[:8]:
            print(f"    - {fn}: {hwlist[:3]} (RM1457588={has_rm})")
    else:
        print("[+] Zero mutant HWID collisions inside laptop OEM INFs.")

    keep_top = {x.lower() for x in profile.get("prune", {}).get("keep_top_dirs", [])}
    top_dirs = sorted(e for e in os.listdir(unpack_dir) if os.path.isdir(os.path.join(unpack_dir, e)))
    stripped_top, unknown_top = find_unknown_top_dirs(unpack_dir, profile)
    print(f"[+] Top-level directories ({len(top_dirs)}): kept={sorted(d for d in top_dirs if d.lower() in keep_top)}, stripped={stripped_top}")
    if unknown_top:
        print(f"[!] TOP-DIR GUARD WARNING: new unrecognized root dir(s) will be stripped: {unknown_top}")
    print("=" * 75)
    return {
        "unknown_phases": unknown_phases,
        "kept_plugins": kept_plugins,
        "unknown_plugins": unknown_plugins,
        "stripped_top_dirs": stripped_top,
        "unknown_top_dirs": unknown_top,
    }
