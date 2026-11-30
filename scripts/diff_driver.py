"""Structural snapshot & fail-closed baseline diff tool for new NVIDIA driver drops."""

import argparse
import glob
import json
import os
import sys
import xml.etree.ElementTree as ET

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.dirname(SCRIPT_DIR)
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

import inf_utils
import nvcpl_pkg
import physx_pkg


def _collect_nvi_phases(unpack_dir, profile):
    phases = {}
    keep_dirs = profile.get("prune", {}).get("keep_top_dirs") or [
        "Display.Driver",
        "HDAudio",
        "PhysX",
        "MSVCRT",
        "PPC",
    ]
    for top in keep_dirs:
        sub = os.path.join(unpack_dir, top)
        if not os.path.isdir(sub):
            continue
        for root, _, files in os.walk(sub):
            for fn in sorted(files):
                if fn.lower().endswith(".nvi"):
                    p = os.path.join(root, fn)
                    rel = os.path.relpath(p, unpack_dir).replace("\\", "/")
                    try:
                        root_xml = ET.parse(p).getroot()
                        found = sorted({el.attrib["phase"] for el in root_xml.findall(".//phases//*") if "phase" in el.attrib})
                    except Exception:
                        found = ["<parse-error>"]
                    phases[rel] = found
    return phases


def _collect_container_plugins(unpack_dir):
    plugins_dir = os.path.join(unpack_dir, "Display.Driver", "Display.NvContainer", "plugins")
    out = []
    if os.path.isdir(plugins_dir):
        for root, _, files in os.walk(plugins_dir):
            for fn in sorted(files):
                if fn.lower().endswith((".dll", ".exe")):
                    out.append(os.path.relpath(os.path.join(root, fn), plugins_dir).replace("\\", "/"))
    return sorted(out)


def _collect_display_inf_summary(unpack_dir):
    disp_dir = os.path.join(unpack_dir, "Display.Driver")
    if not os.path.isdir(disp_dir):
        return {"present": False, "oem_inf_count": 0, "manufacturer_tables": [], "destination_dirs_count": 0, "sections_count": 0}
    infs = sorted(fn for fn in os.listdir(disp_dir) if fn.lower().endswith(".inf"))
    main_inf = os.path.join(disp_dir, "nv_dispi.inf")
    if not os.path.isfile(main_inf) and infs:
        main_inf = os.path.join(disp_dir, infs[0])
    if not os.path.isfile(main_inf):
        return {"present": False, "oem_inf_count": len(infs), "manufacturer_tables": [], "destination_dirs_count": 0, "sections_count": 0}

    lines, _ = inf_utils.read_inf_lines_auto(main_inf)
    secs = inf_utils.parse_inf_sections(lines)
    mfg_tables = []
    for row in secs.get("manufacturer", []):
        if "=" not in row:
            continue
        rhs = row.split("=", 1)[1].strip()
        parts = [p.strip().strip('"') for p in rhs.split(",") if p.strip()]
        if not parts:
            continue
        base = parts[0]
        if len(parts) == 1:
            mfg_tables.append(base)
        else:
            for plat in parts[1:]:
                if "ntamd64" in plat.lower():
                    mfg_tables.append(f"{base}.{plat}")
    if not mfg_tables:
        mfg_tables = sorted(s for s in secs if s.startswith("nvidia_devices.ntamd64"))

    return {
        "present": True,
        "oem_inf_count": len(infs),
        "manufacturer_tables": sorted(set(mfg_tables)),
        "destination_dirs_count": len(secs.get("destinationdirs", [])),
        "sections_count": len(secs),
    }


def _collect_nvcpl_summary(unpack_dir, profile):
    nvcpl_dir = os.path.join(unpack_dir, "Display.Driver", "NVCPL")
    archives = []
    if os.path.isdir(nvcpl_dir):
        archives = sorted(
            fn for fn in os.listdir(nvcpl_dir)
            if fn.lower().endswith((".appx", ".msix", ".msixbundle", ".appxbundle"))
        )
    best, names = nvcpl_pkg.select_nvcpl_appx(unpack_dir, profile)
    missing_imports = []
    if best and os.path.isfile(best):
        req = {f.lower() for f in profile.get("nvcpl", {}).get("files", ["nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"])}
        chosen_sub = {}
        for _lbl, fmap in nvcpl_pkg.iter_inner_nvcpl_archives(best):
            sub = {k: v for k, v in fmap.items() if k in req}
            if req and req.issubset(sub):
                chosen_sub = sub
                break
            if len(sub) > len(chosen_sub):
                chosen_sub = sub
        if chosen_sub:
            missing_imports = [f"{fn}:{dll}" for fn, dll in nvcpl_pkg.verify_nvcpl_pe_imports(chosen_sub)]
    return {
        "archives": archives,
        "selected": os.path.basename(best) if best else None,
        "files_present": sorted(names),
        "missing_imports": sorted(set(missing_imports)),
    }


def capture_driver_snapshot(unpack_dir, profile):
    """Capture structural snapshot of an extracted NVIDIA driver package."""
    top_dirs = sorted(
        e for e in os.listdir(unpack_dir)
        if os.path.isdir(os.path.join(unpack_dir, e))
    )
    drv_ver = ""
    disp_nvi = os.path.join(unpack_dir, "Display.Driver", "DisplayDriver.nvi")
    if os.path.isfile(disp_nvi):
        try:
            root = ET.parse(disp_nvi).getroot()
            for s in root.findall(".//strings/string"):
                if s.attrib.get("name", "").lower() == "version":
                    drv_ver = s.attrib.get("value", "")
                    break
        except Exception:
            pass

    physx_nvi = os.path.join(unpack_dir, "PhysX", "PhysX.nvi")
    physx_targets = []
    if os.path.isfile(physx_nvi):
        try:
            manifest = physx_pkg.parse_physx_nvi(physx_nvi, profile=profile)
            physx_targets = sorted(f["target"] for f in manifest.get("copy_files", []))
        except Exception as exc:
            physx_targets = [f"<error:{exc}>"]

    return {
        "schema_version": 1,
        "driver_version": drv_ver,
        "top_dirs": top_dirs,
        "nvi_phases": _collect_nvi_phases(unpack_dir, profile),
        "container_plugins": _collect_container_plugins(unpack_dir),
        "display_inf": _collect_display_inf_summary(unpack_dir),
        "nvcpl": _collect_nvcpl_summary(unpack_dir, profile),
        "physx": {"present": os.path.isfile(physx_nvi), "confirm_targets": physx_targets},
    }


def diff_driver_snapshots(baseline, current):
    """Compare current package snapshot against baseline; return breaking/warnings/info lists."""
    breaking = []
    warnings = []
    info = []

    b_ver = baseline.get("driver_version") or "?"
    c_ver = current.get("driver_version") or "?"
    if b_ver != c_ver:
        info.append(f"driver_version changed: {b_ver} -> {c_ver}")

    b_disp = baseline.get("display_inf", {})
    c_disp = current.get("display_inf", {})
    if not c_disp.get("present") or not c_disp.get("manufacturer_tables"):
        breaking.append("Display.Driver INF missing or no ntamd64 Manufacturer tables detected")
    else:
        lost_tables = sorted(set(b_disp.get("manufacturer_tables", [])) - set(c_disp.get("manufacturer_tables", [])))
        if lost_tables:
            warnings.append(f"Display INF Manufacturer tables removed/renamed: {lost_tables}")

    b_phases = baseline.get("nvi_phases", {})
    c_phases = current.get("nvi_phases", {})
    for rel, phases in sorted(c_phases.items()):
        old_p = set(b_phases.get(rel, []))
        new_p = sorted(set(phases) - old_p)
        if rel not in b_phases:
            breaking.append(f"New unexpected .nvi manifest vs baseline: {rel} phases={phases}")
        elif new_p:
            breaking.append(f"New NVI phases in {rel} vs baseline: {new_p}")

    b_plugs = set(baseline.get("container_plugins", []))
    c_plugs = set(current.get("container_plugins", []))
    new_plugs = sorted(c_plugs - b_plugs)
    if new_plugs:
        breaking.append(f"New Display.NvContainer plugins vs baseline: {new_plugs}")

    b_cpl = baseline.get("nvcpl", {})
    c_cpl = current.get("nvcpl", {})
    if b_cpl.get("archives") and not c_cpl.get("archives"):
        breaking.append("Display.Driver/NVCPL archives disappeared in current drop")
    if c_cpl.get("missing_imports"):
        breaking.append(f"Unbundled NVCPL PE/delay imports: {c_cpl['missing_imports']}")

    b_physx = baseline.get("physx", {})
    c_physx = current.get("physx", {})
    if b_physx.get("present") and not c_physx.get("present"):
        breaking.append("PhysX/PhysX.nvi missing vs baseline")
    elif b_physx.get("confirm_targets") and not c_physx.get("confirm_targets"):
        breaking.append("PhysX.nvi copyFiles targets missing vs baseline")

    b_top = set(baseline.get("top_dirs", []))
    c_top = set(current.get("top_dirs", []))
    if c_top - b_top:
        warnings.append(f"New top-level directories vs baseline: {sorted(c_top - b_top)}")
    if b_top - c_top:
        warnings.append(f"Removed top-level directories vs baseline: {sorted(b_top - c_top)}")

    return {"breaking": breaking, "warnings": warnings, "info": info}


def run_baseline_diff(unpack_dir, profile, baseline_path=None, write_snapshot_path=None):
    """Capture current snapshot, optionally save it, and fail on breaking structural shifts vs baseline."""
    snap = capture_driver_snapshot(unpack_dir, profile)
    if write_snapshot_path:
        os.makedirs(os.path.dirname(os.path.abspath(write_snapshot_path)), exist_ok=True)
        with open(write_snapshot_path, "w", encoding="utf-8", newline="\n") as f:
            json.dump(snap, f, indent=2, ensure_ascii=False)
            f.write("\n")
        print(f"[+] Saved NVIDIA package snapshot -> {write_snapshot_path}")

    report = None
    if baseline_path:
        with open(baseline_path, "r", encoding="utf-8") as f:
            base = json.load(f)
        report = diff_driver_snapshots(base, snap)
        for line in report["info"]:
            print(f"[*] DIFF INFO: {line}")
        for line in report["warnings"]:
            print(f"[!] DIFF WARN: {line}")
        for line in report["breaking"]:
            print(f"[-] DIFF BREAKING: {line}")
        if not report["breaking"]:
            print(f"[+] Baseline structural diff clean vs {baseline_path}")
    return snap, report


def main(argv=None):
    import beta_builder

    parser = argparse.ArgumentParser(description="Structural snapshot and baseline diff for NVIDIA driver packages")
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_snap = sub.add_parser("snapshot", help="Capture structural JSON snapshot of an unpacked NVIDIA driver")
    p_snap.add_argument("--unpacked-dir", required=True)
    p_snap.add_argument("--out", required=True)

    p_diff = sub.add_parser("diff", help="Compare unpacked NVIDIA driver (or snapshot JSON) against baseline")
    p_diff.add_argument("--baseline", required=True)
    p_diff.add_argument("--unpacked-dir")
    p_diff.add_argument("--target-snapshot")

    args = parser.parse_args(argv)
    prof = beta_builder.load_build_profile(REPO_ROOT)
    if args.cmd == "snapshot":
        run_baseline_diff(args.unpacked_dir, prof, write_snapshot_path=args.out)
    elif args.cmd == "diff":
        if args.unpacked_dir:
            _, rep = run_baseline_diff(args.unpacked_dir, prof, baseline_path=args.baseline)
        elif args.target_snapshot:
            with open(args.baseline, "r", encoding="utf-8") as f1, open(args.target_snapshot, "r", encoding="utf-8") as f2:
                rep = diff_driver_snapshots(json.load(f1), json.load(f2))
                for k, tag in (("info", "[*]"), ("warnings", "[!]"), ("breaking", "[-]")):
                    for line in rep[k]:
                        print(f"{tag} DIFF {k.upper()}: {line}")
        else:
            parser.error("Provide --unpacked-dir or --target-snapshot")
        if rep and rep["breaking"]:
            sys.exit(1)


if __name__ == "__main__":
    main()
