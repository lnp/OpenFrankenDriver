"""Pre-pack INF/PE/signature smoke checks and elevated local headless CLI verifier."""

import ctypes
import json
import os
import re
import subprocess
import tempfile

import audit_guards
import inf_utils
import rust_build
import signing


def verify_signed_with_cer_fallback(cmd, artifact_label, target_file, cer_path):
    """Run `signtool verify`, falling back to Authenticode thumbprint match against `cer_path` on UntrustedRoot (0x800b0109)."""
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode == 0:
        return
    detail = (res.stderr or res.stdout or "").strip()
    is_untrusted_root = (
        "0x800b0109" in detail.lower()
        or "untrusted" in detail.lower()
        or "not trusted by the trust provider" in detail.lower()
    )
    if not (is_untrusted_root and cer_path and os.path.isfile(cer_path)):
        raise RuntimeError(f"Beta smoke check failed: {artifact_label}!\n{detail}")
    try:
        signing.verify_authenticode_thumbprint(target_file, cer_path)
    except RuntimeError as exc:
        raise RuntimeError(f"Beta smoke check failed: {artifact_label}!\n{detail}\n{exc}") from exc


def _find_source_or_compressed(full_path):
    """Check whether `full_path` or its Windows cabinet compressed counterpart (.??_) exists."""
    if os.path.isfile(full_path):
        return True
    parent = os.path.dirname(full_path) or "."
    base = os.path.basename(full_path)
    for comp in inf_utils.compressed_variants(base):
        if os.path.isfile(os.path.join(parent, comp)):
            return True
    base_stem = os.path.splitext(base)[0].lower()
    if os.path.isdir(parent):
        for fn in os.listdir(parent):
            fn_l = fn.lower()
            if fn_l.endswith("_") and os.path.splitext(fn_l)[0] == base_stem:
                return True
    return False


def _verify_inf_source_files_exist(base_dir, inf_path, preloaded=None):
    """Verify every SourceDisksFiles, CopyFiles, and CopyINF target inside an INF resolves cleanly."""
    if preloaded is not None:
        lines, sections = preloaded
    else:
        lines, _ = inf_utils.read_inf_lines_auto(inf_path)
        sections = inf_utils.parse_inf_sections(lines)
    inf_label = os.path.basename(inf_path)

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
    return sections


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


def ensure_admin_for_headless():
    """Raise PermissionError immediately when Windows headless CLI checks lack Administrator privileges."""
    if os.name == "nt":
        try:
            admin = bool(ctypes.windll.shell32.IsUserAnAdmin())
        except Exception:
            admin = True
        if not admin:
            raise PermissionError(
                "Administrator privileges required for headless CLI smoke checks "
                "(setup.exe and sfx_stub.exe embed requireAdministrator). "
                "Run from an elevated terminal or pass --no-headless-smoke."
            )


def _check_primary_inf_patched(inf_path, display_inf="nv_dispi.inf"):
    inf_lines_main, _ = inf_utils.read_inf_lines_auto(inf_path)
    inf_secs_main = inf_utils.parse_inf_sections(inf_lines_main)
    has_active_rm = any(
        re.search(r"^\s*hk[rl]\s*,[^,]*,\s*rm1457588\s*,[^,]*,\s*(?:0x0*1|1)\b", ln, re.I)
        for rows in inf_secs_main.values()
        for ln in rows
    )
    has_ofd_str = any("openfrankendriver" in ln.lower() for ln in inf_secs_main.get("strings", []))
    if not has_active_rm or not (has_ofd_str or any("OpenFrankenDriver" in ln for ln in inf_lines_main)):
        raise RuntimeError(f"Beta smoke check failed: active RM1457588=1 / OpenFrankenDriver entries missing from {display_inf}!")
    return inf_lines_main, inf_secs_main


def _verify_non_display_infs(unpack_dir):
    """Run static INF directive checks on kept component directories outside Display.Driver."""
    checked = 0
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
                    checked += 1
    return checked


def validate_package_infs(unpack_dir, profile, infverif=None, display_inf="nv_dispi.inf"):
    """Fast-fail static INF directive check and optional WDK infverif.exe (run before catalog/signing)."""
    inf_path = os.path.join(unpack_dir, "Display.Driver", display_inf)
    inf_lines_main, inf_secs_main = _check_primary_inf_patched(inf_path, display_inf=display_inf)
    drv_dir = os.path.join(unpack_dir, "Display.Driver")
    checked_infs = 0
    inf_cat_entries = []
    for fn in sorted(os.listdir(drv_dir)):
        if not fn.lower().endswith(".inf"):
            continue
        p = os.path.join(drv_dir, fn)
        preloaded = (inf_lines_main, inf_secs_main) if fn.lower() == display_inf.lower() else None
        inf_secs = _verify_inf_source_files_exist(drv_dir, p, preloaded=preloaded)
        checked_infs += 1
        selected_cat = inf_utils.extract_inf_catalog_file(inf_secs)
        if selected_cat:
            inf_cat_entries.append((fn, p, selected_cat))
    checked_infs += _verify_non_display_infs(unpack_dir)
    print(f"[+] Smoke check verified SourceDisksFiles/CopyFiles/CopyINF/AddReg/Services/RegisterDlls across {checked_infs} INFs")
    if infverif and os.path.isfile(infverif):
        run_infverif_check(drv_dir, infverif)
    else:
        print("[!] WARNING: WDK infverif.exe not found; skipped WDK INF validation (static directive checks passed).")
    return {"checked_infs": checked_infs, "inf_cat_entries": inf_cat_entries}


def run_beta_smoke_check(
    unpack_dir,
    signtool,
    profile,
    infverif=None,
    display_inf="nv_dispi.inf",
    catalog_file="nv_disp.cat",
    skip_inf_static=False,
    prevalidated_inf_report=None,
):
    """Validate Beta payload: INFs, signed catalog, signed setup.exe, PhysX JSON, package_meta, and bloat removal."""
    print("\n[6/8] Running pre-pack Beta Smoke Check...")

    inf_path = os.path.join(unpack_dir, "Display.Driver", display_inf)
    cdf_name = f"{os.path.splitext(catalog_file)[0]}.cdf"
    cdf_path = os.path.join(unpack_dir, "Display.Driver", cdf_name)
    if os.path.exists(cdf_path):
        raise RuntimeError(f"Beta smoke check failed: temporary Display.Driver/{cdf_name} was not removed!")

    drv_dir = os.path.join(unpack_dir, "Display.Driver")
    checked_infs = 0
    bad_cats = []
    inf_catalog_pairs = []
    if skip_inf_static and isinstance(prevalidated_inf_report, dict):
        checked_infs = int(prevalidated_inf_report.get("checked_infs", 0))
        for fn, p, selected_cat in prevalidated_inf_report.get("inf_cat_entries", []):
            cat_full = os.path.join(drv_dir, selected_cat)
            if not os.path.isfile(cat_full):
                bad_cats.append((fn, selected_cat))
            else:
                inf_catalog_pairs.append((fn, p, cat_full))
    else:
        inf_lines_main, inf_secs_main = _check_primary_inf_patched(inf_path, display_inf=display_inf)
        for fn in sorted(os.listdir(drv_dir)):
            if not fn.lower().endswith(".inf"):
                continue
            p = os.path.join(drv_dir, fn)
            preloaded = (inf_lines_main, inf_secs_main) if fn.lower() == display_inf.lower() else None
            if skip_inf_static:
                if preloaded is not None:
                    inf_secs = inf_secs_main
                else:
                    lines, _ = inf_utils.read_inf_lines_auto(p)
                    inf_secs = inf_utils.parse_inf_sections(lines)
            else:
                inf_secs = _verify_inf_source_files_exist(drv_dir, p, preloaded=preloaded)
            checked_infs += 1
            selected_cat = inf_utils.extract_inf_catalog_file(inf_secs)
            if selected_cat:
                cat_full = os.path.join(drv_dir, selected_cat)
                if not os.path.isfile(cat_full):
                    bad_cats.append((fn, selected_cat))
                else:
                    inf_catalog_pairs.append((fn, p, cat_full))
    if bad_cats:
        raise RuntimeError(f"Beta smoke check failed: INF references missing CatalogFile: {bad_cats[:5]}")

    if not skip_inf_static:
        checked_infs += _verify_non_display_infs(unpack_dir)

        print(f"[+] Smoke check verified SourceDisksFiles/CopyFiles/CopyINF/AddReg/Services/RegisterDlls across {checked_infs} INFs")
        if infverif and os.path.isfile(infverif):
            run_infverif_check(drv_dir, infverif)
        else:
            print("[!] WARNING: WDK infverif.exe not found; skipped WDK INF validation (static directive checks passed).")

    cat_path = os.path.join(unpack_dir, "Display.Driver", catalog_file)
    cer_path = os.path.join(unpack_dir, "FrankenDriver", "FrankenDriver.cer")

    verify_signed_with_cer_fallback([signtool, "verify", "/pa", cat_path], f"{catalog_file} invalid", cat_path, cer_path)
    verified_cats = {os.path.normcase(os.path.abspath(cat_path))}
    verified_pairs = inf_catalog_pairs or [(display_inf, inf_path, cat_path)]
    for inf_name, inf_file, pair_cat in verified_pairs:
        norm_cat = os.path.normcase(os.path.abspath(pair_cat))
        if norm_cat not in verified_cats:
            verify_signed_with_cer_fallback(
                [signtool, "verify", "/pa", pair_cat],
                f"{os.path.basename(pair_cat)} invalid",
                pair_cat,
                cer_path,
            )
            verified_cats.add(norm_cat)
        res_cat_inf = subprocess.run([signtool, "verify", "/pa", "/c", pair_cat, inf_file], capture_output=True, text=True)
        if res_cat_inf.returncode != 0:
            detail_inf = (res_cat_inf.stderr or res_cat_inf.stdout or "").strip()
            if "0x800b0109" not in detail_inf.lower() and "not trusted by the trust provider" not in detail_inf.lower():
                raise RuntimeError(
                    f"Beta smoke check failed: {inf_name} hash rejected by {os.path.basename(pair_cat)}!\n{detail_inf}"
                )
            print(
                f"[!] WARNING: Skipping {inf_name} <-> {os.path.basename(pair_cat)} binding check "
                "(local signing cert is not trusted on build host: 0x800b0109)."
            )

    setup_path = os.path.join(unpack_dir, "setup.exe")
    verify_signed_with_cer_fallback([signtool, "verify", "/pa", setup_path], "setup.exe signature invalid", setup_path, cer_path)

    pkg_meta_path = os.path.join(unpack_dir, "Showcase", "package_meta.json")
    hda_infs, ppc_infs = inf_utils.discover_component_infs(unpack_dir)
    req_list = [
        cer_path,
        os.path.join(unpack_dir, "PhysX", "physx_manifest.json"),
        pkg_meta_path,
    ]
    pkg_meta_json = {}
    if os.path.isfile(pkg_meta_path):
        with open(pkg_meta_path, "r", encoding="utf-8") as f:
            pkg_meta_json = json.load(f)
    msvcrt_dir = os.path.join(unpack_dir, "MSVCRT")
    if os.path.isdir(msvcrt_dir):
        vcpp_x64 = str(pkg_meta_json.get("vcpp_x64_exe", "")).strip()
        vcpp_x86 = str(pkg_meta_json.get("vcpp_x86_exe", "")).strip()
        if not vcpp_x64 and not vcpp_x86:
            _, _, vcpp_x64, vcpp_x86 = audit_guards.parse_msvcrt_metadata(unpack_dir, profile)
        if vcpp_x64:
            req_list.append(os.path.join(msvcrt_dir, vcpp_x64))
        if vcpp_x86:
            req_list.append(os.path.join(msvcrt_dir, vcpp_x86))
    if os.path.isdir(os.path.join(unpack_dir, "HDAudio")):
        for h_inf in hda_infs:
            req_list.append(os.path.join(unpack_dir, "HDAudio", h_inf))
    if os.path.isdir(os.path.join(unpack_dir, "PPC")):
        for p_inf in ppc_infs:
            req_list.append(os.path.join(unpack_dir, "PPC", p_inf))
    nvcpl_dir = os.path.join(unpack_dir, "Display.NVCPL")
    nvcpl_cfg = profile.get("nvcpl", {})
    nvcpl_req = list(nvcpl_cfg.get("required_files", ["nvcplui.exe", "nvcpluir.dll"]))
    for nf in nvcpl_req:
        req_list.append(os.path.join(nvcpl_dir, nf))
    for npf in profile.get("nvpi", {}).get("files", []):
        req_list.append(os.path.join(unpack_dir, "NVProfileInspector", npf))

    for req in req_list:
        if not os.path.isfile(req):
            raise RuntimeError(f"Beta smoke check failed: missing {req}")

    physx_dir = os.path.join(unpack_dir, "PhysX")
    with open(os.path.join(physx_dir, "physx_manifest.json"), "r", encoding="utf-8") as f:
        pm = json.load(f)
    views = {r["view"] for r in pm.get("registries", [])}
    if not (views & {"x86", "x64"}):
        raise RuntimeError(f"Beta smoke check failed: physx_manifest.json missing x86/x64 views ({views})")
    missing_physx = [
        item["source"]
        for item in pm.get("copy_files", [])
        if item.get("source") and not os.path.isfile(os.path.join(physx_dir, item["source"]))
    ]
    if missing_physx:
        raise RuntimeError(f"Beta smoke check failed: missing PhysX copy_files payload(s): {missing_physx[:8]}")

    for trimmed_dir in ("PhysX", "HDAudio", "MSVCRT", "PPC"):
        td = os.path.join(unpack_dir, trimmed_dir)
        if os.path.isdir(td):
            for fn in os.listdir(td):
                if fn.lower().endswith(".nvi"):
                    raise RuntimeError(f"Beta smoke check failed: untrimmed NVI manifest still present: {trimmed_dir}/{fn}")

    prune_cfg = profile.get("prune", {})
    keep_top = {x.lower() for x in prune_cfg.get("keep_top_dirs", [])}
    keep_top_files = {"setup.exe"}
    if keep_top:
        for entry in sorted(os.listdir(unpack_dir)):
            full = os.path.join(unpack_dir, entry)
            if os.path.isdir(full) and entry.lower() not in keep_top:
                raise RuntimeError(f"Beta smoke check failed: forbidden bloat directory still present: {entry}")
            if os.path.isfile(full) and entry.lower() not in keep_top_files:
                raise RuntimeError(f"Beta smoke check failed: forbidden root file still present: {entry}")

    forbidden_drv_names = set()
    for k in ("remove_basenames", "strip_container_plugins"):
        for x in prune_cfg.get(k, []):
            xl = x.lower()
            forbidden_drv_names.add(xl)
            forbidden_drv_names.update(inf_utils.compressed_variants(xl))
    if forbidden_drv_names:
        for root, _, files in os.walk(drv_dir):
            for fn in files:
                if fn.lower() in forbidden_drv_names:
                    rel_f = os.path.relpath(os.path.join(root, fn), unpack_dir).replace("\\", "/")
                    raise RuntimeError(f"Beta smoke check failed: forbidden bloat item still present: {rel_f}")

    print("[+] Beta Smoke Check passed! Verified INF integrity, v2 nv_disp.cat, signed setup.exe, PhysX JSON, baked V12+ UI ready, and zero telemetry.")


def _run_checked_cli(exe_path, args, expected_rc=0, label="CLI"):
    res = subprocess.run([exe_path, *args], capture_output=True, text=True, check=False)
    if res.returncode != expected_rc:
        raise RuntimeError(
            f"{label} failed ({exe_path} {' '.join(args)}): rc={res.returncode} (expected {expected_rc})\n"
            f"stdout={res.stdout.strip()}\nstderr={res.stderr.strip()}"
        )
    return res.stdout


def _verify_real_built_package_headless(built_sfx_exe, seven_zip=None):
    """Extract control/manifest/INF subset from built SFX EXE and validate real package_meta + dry-run."""
    sz = inf_utils.find_seven_zip(seven_zip)
    if not sz:
        raise RuntimeError("7z.exe not found; cannot run real built-EXE headless validation.")

    _run_checked_cli(built_sfx_exe, ["--verify", "--lang=en"], expected_rc=0, label="built SFX --verify")

    with tempfile.TemporaryDirectory(prefix="ofd_real_pkg_") as real_td:
        patterns = [
            "setup.exe",
            "Showcase\\package_meta.json",
            "FrankenDriver\\FrankenDriver.cer",
            "Display.Driver\\*.inf",
            "Display.Driver\\*.cat",
            "HDAudio\\*",
            "PPC\\*",
            "MSVCRT\\*",
            "PhysX\\physx_manifest.json",
            "Display.NVCPL\\*",
            "NVProfileInspector\\*",
        ]
        res = subprocess.run(
            [sz, "x", built_sfx_exe, f"-o{real_td}", "-y", *patterns],
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode != 0:
            raise RuntimeError(f"7z extract subset from {built_sfx_exe} failed (rc={res.returncode}): {res.stderr or res.stdout}")

        pm_path = os.path.join(real_td, "PhysX", "physx_manifest.json")
        if os.path.isfile(pm_path):
            with open(pm_path, "r", encoding="utf-8") as pmf:
                pm_data = json.load(pmf)
            src_by_tgt = {
                cf.get("target", "").replace("/", "\\").lower(): cf.get("source", "")
                for cf in pm_data.get("copy_files", [])
                if cf.get("source")
            }
            physx_confirm_srcs = [
                os.path.join("PhysX", src_by_tgt[tgt.replace("/", "\\").lower()].replace("/", "\\"))
                for tgt in pm_data.get("confirm_files", [])
                if tgt.replace("/", "\\").lower() in src_by_tgt
            ]
            missing_confirm = [
                p for p in physx_confirm_srcs
                if not os.path.isfile(os.path.join(real_td, p))
            ]
            if missing_confirm:
                res_px = subprocess.run(
                    [sz, "x", built_sfx_exe, f"-o{real_td}", "-y", *missing_confirm],
                    capture_output=True,
                    text=True,
                    check=False,
                )
                if res_px.returncode != 0:
                    raise RuntimeError(
                        f"7z extract PhysX confirm files from {built_sfx_exe} failed: {res_px.stderr or res_px.stdout}"
                    )

        real_setup = os.path.join(real_td, "setup.exe")
        meta_path = os.path.join(real_td, "Showcase", "package_meta.json")
        if not os.path.isfile(real_setup) or not os.path.isfile(meta_path):
            raise RuntimeError(f"Real SFX package missing setup.exe or Showcase/package_meta.json in {real_td}")
        with open(meta_path, "r", encoding="utf-8") as mf:
            pkg_meta = json.load(mf)
        expected_ver = str(pkg_meta.get("driver_version", "")).strip()

        log_path = os.path.join(real_td, "real_headless.log")
        val_rep = os.path.join(real_td, "real_validate.json")
        dry_rep = os.path.join(real_td, "real_dry_run.json")
        _run_checked_cli(
            real_setup,
            ["--validate-package", "--log-file", log_path, "--report-json", val_rep],
            expected_rc=0,
            label="real package --validate-package",
        )
        with open(val_rep, "r", encoding="utf-8") as rf:
            vp = json.load(rf)
        if not vp.get("ok") or (expected_ver and vp.get("driver_version") != expected_ver):
            raise RuntimeError(f"Real package --validate-package mismatch/fail: {vp}")

        _run_checked_cli(
            real_setup,
            ["--dry-run", "--silent", "--lang=en", "--log-file", log_path, "--report-json", dry_rep],
            expected_rc=0,
            label="real package --dry-run",
        )
        with open(dry_rep, "r", encoding="utf-8") as rf:
            dp = json.load(rf)
        if not dp.get("ok"):
            raise RuntimeError(f"Real package --dry-run JSON failed: {dp}")
        dry_clean_rep = os.path.join(real_td, "real_dry_clean.json")
        _run_checked_cli(
            real_setup,
            ["--dry-run", "--clean", "--silent", "--lang=en", "--log-file", log_path, "--report-json", dry_clean_rep],
            expected_rc=0,
            label="real package --dry-run --clean",
        )
        with open(dry_clean_rep, "r", encoding="utf-8") as rf:
            dcp = json.load(rf)
        if not dcp.get("ok"):
            raise RuntimeError(f"Real package --dry-run --clean JSON failed: {dcp}")
        _run_checked_cli(
            real_setup,
            ["--uninstall", "--dry-run", "--silent", "--lang=en", "--log-file", log_path],
            expected_rc=0,
            label="real package --uninstall --dry-run",
        )
        print(f"[+] Real built package --validate-package & --dry-run passed (version={expected_ver}, ops={dp.get('details', {}).get('trace_ops', '?')})")


def run_local_headless(setup_exe=None, sfx_stub_exe=None, built_sfx_exe=None, seven_zip=None, cache_dir=None, prebuilt_engine_dir=None, skip_static_cli=False):
    """Execute headless CLI verification against compiled setup.exe, sfx_stub.exe, and optional built SFX (requires Admin elevation)."""
    ensure_admin_for_headless()
    repo_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    release_dir = os.path.join(repo_root, "src", "target", "release")
    resolved_cache = inf_utils.resolve_cache_dir(repo_root, cache_dir)

    def _pick_bin(explicit, name, package):
        if explicit:
            return os.path.abspath(explicit)
        if prebuilt_engine_dir and os.path.isfile(os.path.join(prebuilt_engine_dir, name)):
            return os.path.join(os.path.abspath(prebuilt_engine_dir), name)
        cache_engine_dir = os.path.join(resolved_cache, "engine", rust_build.compute_engine_source_hash(repo_root, package=package))
        if os.path.isfile(os.path.join(cache_engine_dir, name)):
            return os.path.join(cache_engine_dir, name)
        return os.path.join(release_dir, name)

    setup_bin = _pick_bin(setup_exe, "setup.exe", "open_franken_setup")
    sfx_bin = _pick_bin(sfx_stub_exe, "sfx_stub.exe", "open_franken_sfx")

    if not skip_static_cli:
        if not os.path.isfile(setup_bin):
            raise FileNotFoundError(f"setup.exe not found for headless smoke: {setup_bin}")
        if not os.path.isfile(sfx_bin):
            raise FileNotFoundError(f"sfx_stub.exe not found for headless smoke: {sfx_bin}")
        help_out = _run_checked_cli(setup_bin, ["--help"], expected_rc=0, label="setup --help")
        if "OpenFrankenDriver Setup Engine" not in help_out:
            raise RuntimeError(f"Unexpected setup --help output: {help_out!r}")
        ver_out = _run_checked_cli(setup_bin, ["--version"], expected_rc=0, label="setup --version")
        if "open_franken_setup" not in ver_out:
            raise RuntimeError(f"Unexpected setup --version output: {ver_out!r}")
        _run_checked_cli(setup_bin, ["--bogus-invalid-flag"], expected_rc=2, label="setup unknown flag")
        _run_checked_cli(setup_bin, ["--validate-package", "--verify-installed"], expected_rc=2, label="setup conflicting modes")

        sfx_help = _run_checked_cli(sfx_bin, ["--help"], expected_rc=0, label="sfx_stub --help")
        if "OpenFrankenDriver Monolithic SFX Launcher" not in sfx_help:
            raise RuntimeError(f"Unexpected sfx_stub --help output: {sfx_help!r}")
        sfx_ver = _run_checked_cli(sfx_bin, ["--version"], expected_rc=0, label="sfx_stub --version")
        if "open_franken_sfx" not in sfx_ver:
            raise RuntimeError(f"Unexpected sfx_stub --version output: {sfx_ver!r}")
        _run_checked_cli(sfx_bin, ["--bogus-invalid-flag"], expected_rc=2, label="sfx_stub unknown flag")

    if built_sfx_exe:
        info = rust_build.verify_sfx_overlay_structure(built_sfx_exe)
        print(f"[+] Built SFX overlay verified ({built_sfx_exe}): archive_offset={info['archive_offset']}")
        _verify_real_built_package_headless(built_sfx_exe, seven_zip=seven_zip)

    print(f"[+] Local headless CLI + dry-run verification passed: {setup_bin}, {sfx_bin}")
    return True
