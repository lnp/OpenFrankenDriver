"""Pre-build driver audit guards: NVI phases, NvContainer plugins, MSVCRT parsing, OEM collisions."""

import glob
import os
import re
import xml.etree.ElementTree as ET

import inf_utils
import inject as inf_inject
import nvcpl_pkg
import physx_pkg


_STANDARD_NON_EXEC_NVIS = {
    "display.driver/displaydriver.nvi",
    "hdaudio/hdaudio.nvi",
    "ppc/usbc.nvi",
}


def _is_expected_nvi_manifest(rel_path):
    norm_l = rel_path.replace("\\", "/").lower()
    if norm_l in _STANDARD_NON_EXEC_NVIS or norm_l == "physx/physx.nvi":
        return True
    return norm_l.startswith("msvcrt/msvcruntime") and norm_l.endswith(".nvi")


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
    """Audit kept `.nvi` manifests: validate executable `PhysX.nvi` and flag unexpected `.nvi` files."""
    scanned_paths = iter_kept_nvi_manifests(unpack_dir, profile)

    unknown_total = []
    checked_count = 0
    for path, label in scanned_paths:
        norm_l = label.replace("\\", "/").lower()
        if norm_l == "physx/physx.nvi":
            checked_count += 1
            try:
                physx_pkg.parse_physx_nvi(path, profile=profile, ignore_unknown=False)
                if verbose:
                    print(f"[+] {label}: all executable phases/elements supported.")
            except RuntimeError as exc:
                unknown_total.append((label, [str(exc)]))
                print(f"[!] PHASE GUARD WARNING ({label}): {exc}")
            continue
        if _is_expected_nvi_manifest(label):
            if verbose:
                print(f"[i] {label}: standard metadata-only NVI (phases not executed by setup_rust).")
            continue
        unknown_total.append((label, ["<unlisted-nvi-manifest>"]))
        print(f"[!] PHASE GUARD WARNING ({label}): unexpected .nvi manifest inside kept package dir")
    if not unknown_total:
        print(f"[+] Phase Guard passed: {checked_count} executable NVI manifest(s) verified cleanly.")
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


def find_unexpected_container_plugins(kept_plugins, profile):
    """Return kept Display.NvContainer plugins whose basename is outside prune.expected_container_plugins."""
    expected_raw = profile.get("prune", {}).get("expected_container_plugins", [])
    if not expected_raw:
        return []
    expected_set = {x.lower() for x in expected_raw}
    return [rel for rel in kept_plugins if os.path.basename(rel).lower() not in expected_set]


def find_unknown_archive_top_dirs(top_dirs, profile):
    """Return (stripped_top, new_unknown_top) comparing `top_dirs` against keep_top_dirs + known_nv_bloat_top."""
    prune_cfg = profile.get("prune", {})
    keep_top = {x.lower() for x in prune_cfg.get("keep_top_dirs", [])}
    known_bloat = {
        x.lower()
        for x in prune_cfg.get(
            "known_nv_bloat_top",
            [
                "nvi2", "nvapp", "nvapp.messagebus", "nvbackend", "nvcontainer", "nvcpl",
                "nvdlisr", "nvpcf", "nvtelemetry", "nvvad", "frameviewsdk", "shadowplay",
                "display.optimus", "display.update", "update.core",
            ],
        )
    }
    sorted_top = sorted(top_dirs or [])
    stripped_top = sorted(d for d in sorted_top if keep_top and d.lower() not in keep_top)
    new_unknown_top = sorted(d for d in stripped_top if d.lower() not in known_bloat)
    return stripped_top, new_unknown_top


def check_container_plugins_guard(unpack_dir, profile, verbose=False):
    """Return and optionally log kept Display.NvContainer plugins after strip_container_plugins."""
    strip_set = {
        x.lower()
        for x in profile.get("prune", {}).get("strip_container_plugins", [])
    }
    plugins = list_container_plugins(unpack_dir)
    kept_plugins = [rel for rel in plugins if os.path.basename(rel).lower() not in strip_set]
    if verbose and kept_plugins:
        print(f"[i] Display.NvContainer plugins kept ({len(kept_plugins)}): {kept_plugins}")
    return kept_plugins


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

    roots_to_scan = [ET.parse(nf).getroot() for nf in nvi_files]
    root = None
    for cand_root in roots_to_scan:
        if any(
            tag.attrib.get("name") == "MSVCRTVersion"
            for tag in cand_root.findall(".//properties/string") + cand_root.findall(".//strings/string")
        ):
            root = cand_root
            break
    if root is None:
        root = roots_to_scan[0]
    for tag in root.findall(".//properties/string") + root.findall(".//strings/string"):
        if tag.attrib.get("name") == "MSVCRTVersion" and "value" in tag.attrib:
            raw = tag.attrib["value"].strip()
            if "${{" in raw:
                raise RuntimeError(f"Unresolved NVI macro in MSVCRTVersion: {raw}")
            parts = raw.split(".")
            if len(parts) >= 3 and parts[2].isdigit():
                vcpp_ver = f"{parts[0]}.{parts[1]}"
                min_bld = int(parts[2])
            break

    parsed_x64 = None
    parsed_x86 = None
    for r in roots_to_scan:
        for exe_el in r.findall(".//phases//exe"):
            ph = exe_el.attrib.get("phase", "").lower()
            nm = exe_el.attrib.get("name", "").strip()
            if not nm or "repair" in ph:
                continue
            if "${{" in nm:
                raise RuntimeError(f"Unresolved NVI macro in MSVCRT <exe name>: {nm}")
            nm_low = nm.lower()
            if "x64" in ph or "amd64" in ph or "x64" in nm_low or "amd64" in nm_low:
                parsed_x64 = parsed_x64 or nm
            elif "x86" in ph or "x86" in nm_low:
                parsed_x86 = parsed_x86 or nm

    if parsed_x64 is not None or parsed_x86 is not None:
        x64_exe = parsed_x64 or ""
        x86_exe = parsed_x86 or ""

    msvcrt_dir = os.path.join(unpack_dir, "MSVCRT")
    if os.path.isdir(msvcrt_dir):
        disk_exes = sorted(fn for fn in os.listdir(msvcrt_dir) if fn.lower().endswith(".exe"))
        mapped = {x.lower() for x in (x64_exe, x86_exe) if x}
        unmapped = [fn for fn in disk_exes if fn.lower() not in mapped]
        if unmapped:
            raise RuntimeError(
                f"Unmapped MSVCRT installer exe(s) in {msvcrt_dir}: {unmapped} "
                f"(parsed x64={x64_exe!r}, x86={x86_exe!r})"
            )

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


def run_driver_audit(unpack_dir, repo_dir, orig_exe, profile, display_inf="nv_dispi.inf", archive_top_dirs=None):
    """Run non-destructive pre-flight audit for future NVIDIA driver compatibility."""
    print("\n" + "=" * 75)
    print(" OpenFrankenDriver v2 - Driver Package Audit (--audit-only)")
    print("=" * 75)

    target_inf = os.path.join(unpack_dir, "Display.Driver", display_inf)
    inf_rep = inf_inject.inject(target_inf, dry_run=True, profile=profile, allow_partial_os_skip=True)

    alerts = []
    unknown_phases = check_nvi_phases_guard(unpack_dir, profile, verbose=True)
    if unknown_phases:
        alerts.append(f"unknown/invalid NVI manifests: {[u[0] for u in unknown_phases]}")
    if os.path.isdir(os.path.join(unpack_dir, "PhysX")) and not os.path.isfile(os.path.join(unpack_dir, "PhysX", "PhysX.nvi")):
        print("[!] ALERT: PhysX/ directory present without PhysX/PhysX.nvi!")
        alerts.append("missing PhysX/PhysX.nvi while PhysX/ dir exists")

    try:
        vcpp_ver, vcpp_min_build, vcpp_x64, vcpp_x86 = parse_msvcrt_metadata(unpack_dir, profile)
        print(f"[+] MSVCRT detected: VC++ {vcpp_ver} (min Bld={vcpp_min_build}), x64={vcpp_x64}, x86={vcpp_x86}")
    except RuntimeError as exc:
        print(f"[!] ALERT: MSVCRT metadata error: {exc}")
        alerts.append(str(exc))

    nvcpl_cfg = profile.get("nvcpl", {})
    nvcpl_info = nvcpl_pkg.inspect_nvcpl_package(unpack_dir, profile, resolve_imports=True)
    if nvcpl_info:
        appx_path = nvcpl_info["appx_path"]
        names = nvcpl_info["names"]
        expected = [f.lower() for f in nvcpl_cfg.get("files", [])]
        req_files = nvcpl_info["req_core"]
        missing = [f for f in expected if f not in names]
        missing_req = [f for f in req_files if f not in names]
        print(f"[+] NVCPL AppX ({os.path.basename(appx_path)}): {len(names)} entries; missing={missing}")
        if missing_req:
            print(f"[!] ALERT: Missing required NVCPL files: {missing_req}")
            alerts.append(f"missing required NVCPL files: {missing_req}")
        else:
            imp_missing = nvcpl_info["missing_imports"]
            if imp_missing:
                print(f"[!] NVCPL unbundled PE imports: {imp_missing}")
                alerts.append(f"unbundled NVCPL PE imports: {imp_missing}")
            else:
                print(f"[+] NVCPL PE imports verified ({len(nvcpl_info['files_map'])} files, zero missing non-system DLLs).")
    else:
        print("[!] NVCPL AppX NOT found under Display.Driver/NVCPL/")
        alerts.append("NVCPL AppX not found")

    if inf_rep.get("skipped_optional_templates"):
        print(f"[i] Optional legacy GPU template(s) skipped (not in driver INF): {inf_rep['skipped_optional_templates']}")
    if inf_rep.get("partial_build_skips"):
        print(f"[!] ALERT: Mutant template(s) unmapped in OS build table(s): {inf_rep['partial_build_skips']}")
        alerts.append(f"partial_build_skips: {inf_rep['partial_build_skips']}")
    degraded_donors = {
        k: v for k, v in (inf_rep.get("donor_modes") or {}).items()
        if not str(v).startswith("exact")
    }
    if degraded_donors:
        print(f"[i] INF donor match fallback summary: {degraded_donors}")
    drv_dir_audit = os.path.join(unpack_dir, "Display.Driver")
    extra_disp_infs = sorted(
        fn for fn in os.listdir(drv_dir_audit)
        if fn.lower().startswith("nv_disp") and fn.lower().endswith(".inf")
        and fn.lower() not in {display_inf.lower(), "nv_dispwi.inf"}
    )
    if extra_disp_infs:
        print(f"[i] Extra Display.Driver/nv_disp*.inf files detected: {extra_disp_infs}")

    kept_plugins = check_container_plugins_guard(unpack_dir, profile, verbose=True)
    unexpected_plugins = find_unexpected_container_plugins(kept_plugins, profile)
    if unexpected_plugins:
        print(f"[!] ALERT: Unexpected Display.NvContainer plugin(s) kept (not in expected list): {unexpected_plugins}")
        alerts.append(f"unexpected Display.NvContainer plugins: {unexpected_plugins}")
    strip_plug_names = {x.lower() for x in profile.get("prune", {}).get("strip_container_plugins", [])}
    all_plugs = list_container_plugins(unpack_dir)
    if not all_plugs:
        print("[!] ALERT: Display.NvContainer/plugins directory missing or empty (moved?)")
        alerts.append("Display.NvContainer/plugins missing or empty")
    stripped_plugins = [rel for rel in all_plugs if os.path.basename(rel).lower() in strip_plug_names]
    if stripped_plugins:
        print(f"[+] Display.NvContainer plugins stripped ({len(stripped_plugins)}): {stripped_plugins}")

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

    if archive_top_dirs is not None:
        top_dirs = sorted(archive_top_dirs)
    else:
        top_dirs = sorted(e for e in os.listdir(unpack_dir) if os.path.isdir(os.path.join(unpack_dir, e)))
    stripped_top, new_unknown_top = find_unknown_archive_top_dirs(top_dirs, profile)
    keep_top = {x.lower() for x in profile.get("prune", {}).get("keep_top_dirs", [])}
    print(f"[+] Top-level directories ({len(top_dirs)}): kept={sorted(d for d in top_dirs if d.lower() in keep_top)}, stripped={stripped_top}")
    if new_unknown_top:
        print(f"[!] NEW top-level NVIDIA folder(s) outside known list (will be stripped): {new_unknown_top}")
        alerts.append(f"new unknown top-level directories: {new_unknown_top}")
    print("=" * 75)
    return {
        "alerts": alerts,
        "unknown_phases": unknown_phases,
        "kept_plugins": kept_plugins,
        "unexpected_plugins": unexpected_plugins,
        "stripped_top_dirs": stripped_top,
        "new_unknown_top_dirs": new_unknown_top,
    }
