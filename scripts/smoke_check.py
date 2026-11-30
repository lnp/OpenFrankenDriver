"""Pre-pack INF/PE/signature smoke checks for OpenFrankenDriver v2 packages."""

import json
import os
import subprocess

import inf_utils
import nvcpl_pkg
import prune


def _find_source_or_compressed(full_path):
    """Check whether `full_path` or its Windows cabinet compressed counterpart (.??_) exists."""
    if os.path.isfile(full_path):
        return True
    parent = os.path.dirname(full_path) or "."
    base = os.path.basename(full_path)
    for comp in prune.compressed_variants(base):
        if os.path.isfile(os.path.join(parent, comp)):
            return True
    base_stem = os.path.splitext(base)[0].lower()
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
    addreg_sections = set()
    regdll_sections = set()
    service_targets = []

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
                elif kl == "addreg":
                    for sec in v.split(","):
                        sec_clean = sec.strip().strip('"').lower()
                        if sec_clean:
                            addreg_sections.add(sec_clean)
                elif kl == "registerdlls":
                    for sec in v.split(","):
                        sec_clean = sec.strip().strip('"').lower()
                        if sec_clean:
                            regdll_sections.add(sec_clean)
                elif kl == "addservice":
                    parts = [p.strip().strip('"') for p in v.split(",")]
                    if len(parts) >= 3 and parts[2]:
                        service_targets.append(parts[2].lower())
                    if len(parts) >= 4 and parts[3]:
                        service_targets.append(parts[3].lower())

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

    dangling_directives = []
    for asec in sorted(addreg_sections):
        if asec not in sections:
            dangling_directives.append(f"AddReg={asec} (missing section)")
    for rsec in sorted(regdll_sections):
        if rsec not in sections:
            dangling_directives.append(f"RegisterDlls={rsec} (missing section)")
    for ssec in sorted(set(service_targets)):
        if ssec not in sections:
            dangling_directives.append(f"AddService -> [{ssec}] (missing section)")
    if dangling_directives:
        raise RuntimeError(f"Smoke check failed: {inf_label} dangling directive refs: {dangling_directives[:10]}")


def run_infverif_check(driver_dir, infverif_exe):
    """Run WDK infverif.exe across kept Display.Driver/*.inf files when WDK tool is available."""
    infs = sorted(fn for fn in os.listdir(driver_dir) if fn.lower().endswith(".inf"))
    if not infs:
        return 0
    for fn in infs:
        inf_path = os.path.join(driver_dir, fn)
        res = subprocess.run([infverif_exe, "/v", inf_path], capture_output=True, text=True, check=False)
        if res.returncode != 0:
            detail = (res.stderr or res.stdout or "").strip()
            raise RuntimeError(f"WDK infverif.exe failed for {fn} (rc={res.returncode}):\n{detail[:1500]}")
    print(f"[+] WDK infverif.exe passed across {len(infs)} Display.Driver INF(s)")
    return len(infs)


def run_beta_smoke_check(unpack_dir, signtool, profile, discover_component_infs, infverif=None):
    """Validate Beta payload: INFs, signed nv_disp.cat, signed setup.exe, PhysX JSON, package_meta, and bloat removal."""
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

    print(f"[+] Smoke check verified SourceDisksFiles/CopyFiles/CopyINF/AddReg/Services/RegisterDlls across {checked_infs} INFs")
    if infverif and os.path.isfile(infverif):
        run_infverif_check(drv_dir, infverif)
    else:
        print("[*] WDK infverif.exe not present; static INF directive checks passed.")

    cat_path = os.path.join(unpack_dir, "Display.Driver", "nv_disp.cat")
    res_cat = subprocess.run([signtool, "verify", "/pa", cat_path], capture_output=True, text=True)
    if res_cat.returncode != 0:
        raise RuntimeError(f"Beta smoke check failed: nv_disp.cat invalid!\n{res_cat.stderr}")

    setup_path = os.path.join(unpack_dir, "setup.exe")
    res_exe = subprocess.run([signtool, "verify", "/pa", setup_path], capture_output=True, text=True)
    if res_exe.returncode != 0:
        raise RuntimeError(f"Beta smoke check failed: setup.exe signature invalid!\n{res_exe.stderr}")

    hda_infs, ppc_infs = discover_component_infs(unpack_dir)
    req_list = [
        os.path.join(unpack_dir, "FrankenDriver", "FrankenDriver.cer"),
        os.path.join(unpack_dir, "PhysX", "physx_manifest.json"),
        os.path.join(unpack_dir, "Showcase", "package_meta.json"),
    ]
    for h_inf in hda_infs:
        req_list.append(os.path.join(unpack_dir, "HDAudio", h_inf))
    if os.path.isdir(os.path.join(unpack_dir, "PPC")):
        for p_inf in ppc_infs:
            req_list.append(os.path.join(unpack_dir, "PPC", p_inf))
    nvcpl_dir = os.path.join(unpack_dir, "Display.NVCPL")
    nvcpl_bytes = {}
    for nf in profile.get("nvcpl", {}).get("files", ["nvcplui.exe"]):
        p_nf = os.path.join(nvcpl_dir, nf)
        req_list.append(p_nf)
        if os.path.isfile(p_nf):
            with open(p_nf, "rb") as f_nf:
                nvcpl_bytes[nf] = f_nf.read()
    missing_imp = nvcpl_pkg.verify_nvcpl_pe_imports(nvcpl_bytes)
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

    for forbidden in profile.get("prune", {}).get("forbidden_smoke_paths", []):
        if os.path.exists(os.path.join(unpack_dir, forbidden.replace("/", os.sep))):
            raise RuntimeError(f"Beta smoke check failed: forbidden bloat item still present: {forbidden}")

    print("[+] Beta Smoke Check passed! Verified INF integrity, v2 nv_disp.cat, signed setup.exe, PhysX JSON, baked V12+ UI ready, and zero telemetry.")
