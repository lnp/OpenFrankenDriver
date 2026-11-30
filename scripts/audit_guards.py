"""Pre-build driver audit guards: NVI phases, NvContainer plugins, MSVCRT parsing, OEM collisions."""

import glob
import os
import re
import xml.etree.ElementTree as ET

import inf_utils
import inject as inf_inject
import nvcpl_pkg


def _known_phases_for_nvi(rel_path, known_phases):
    norm = rel_path.replace("\\", "/")
    top = norm.split("/", 1)[0].lower()
    stem = os.path.splitext(os.path.basename(norm))[0]
    stem_l = stem.lower()
    if stem in known_phases:
        return set(known_phases[stem])
    for key, vals in known_phases.items():
        if key.lower() == stem_l:
            return set(vals)
    # Versioned/alternate known component manifests inside MSVCRT and PPC dirs
    mapped_key = None
    if top == "msvcrt" and stem_l.startswith("msvcruntime"):
        mapped_key = "MSVCRT"
    elif top == "ppc" and stem_l == "usbc":
        mapped_key = "PPC"
    if mapped_key:
        for key, vals in known_phases.items():
            if key.lower() == mapped_key.lower():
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


def find_mutant_oem_collisions(driver_dir, mutant_hwids):
    """Identify non-primary OEM INFs that literally list any mutant VEN_10DE HWID without RM1457588."""
    mutant_set = {h.upper().split("&REV_", 1)[0] for h in mutant_hwids}
    dev_rx = re.compile(r'=\s*[^,\r\n]+?\s*,\s*"?(PCI\\VEN_10DE&[^\s;,"]+)"?', re.I)
    collisions = []
    for fn in sorted(os.listdir(driver_dir)):
        if not fn.lower().endswith(".inf") or fn.lower() == "nv_dispi.inf":
            continue
        p = os.path.join(driver_dir, fn)
        lines, _ = inf_utils.read_inf_lines_auto(p)
        clean_lines = list(inf_utils.collapse_inf_continuations(lines))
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
    appx_path, names = nvcpl_pkg.select_nvcpl_appx(unpack_dir, profile)
    if appx_path:
        expected = [f.lower() for f in nvcpl_cfg.get("files", [])]
        missing = [f for f in expected if f not in names]
        print(f"[+] NVCPL AppX ({os.path.basename(appx_path)}): {len(names)} entries; missing={missing}")
        if not missing:
            for _, fmap in nvcpl_pkg.iter_inner_nvcpl_archives(appx_path):
                if all(f in fmap for f in expected):
                    imp_missing = nvcpl_pkg.verify_nvcpl_pe_imports({f: fmap[f] for f in expected})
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
