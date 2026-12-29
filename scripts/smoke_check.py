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


def _is_untrusted_root_detail(detail):
    low = (detail or "").lower()
    return (
        "0x800b0109" in low
        or "untrusted" in low
        or "not trusted by the trust provider" in low
        or "не является доверенным" in low
        or "корнев" in low
        or "доверен" in low
    )


def _verify_inf_in_catalog_offline(cat_path, inf_path):
    """Verify via Win32 WinTrust Catalog API that `inf_path` SIP hash (SHA256/SHA1) is embedded in `cat_path`."""
    import ctypes.wintypes as wt

    wintrust = ctypes.windll.wintrust
    kernel32 = ctypes.windll.kernel32

    class _CRYPTCATMEMBER(ctypes.Structure):
        _fields_ = [
            ("cbStruct", wt.DWORD),
            ("pwszReferenceTag", wt.LPWSTR),
            ("pwszFileName", wt.LPWSTR),
            ("gSubjectType", ctypes.c_byte * 16),
            ("fdwMemberFlags", wt.DWORD),
            ("pIndirectData", ctypes.c_void_p),
            ("dwCertVersion", wt.DWORD),
            ("dwReserved", wt.DWORD),
            ("hReserved", wt.HANDLE),
            ("sEncodedIndirectData_cb", wt.DWORD),
            ("_pad1", wt.DWORD),
            ("sEncodedIndirectData_pb", ctypes.POINTER(ctypes.c_ubyte)),
            ("sEncodedMemberInfo_cb", wt.DWORD),
            ("_pad2", wt.DWORD),
            ("sEncodedMemberInfo_pb", ctypes.c_void_p),
        ]

    wintrust.CryptCATOpen.restype = wt.HANDLE
    wintrust.CryptCATOpen.argtypes = [wt.LPWSTR, wt.DWORD, wt.HANDLE, wt.DWORD, wt.DWORD]
    wintrust.CryptCATEnumerateMember.restype = ctypes.POINTER(_CRYPTCATMEMBER)
    wintrust.CryptCATEnumerateMember.argtypes = [wt.HANDLE, ctypes.POINTER(_CRYPTCATMEMBER)]
    wintrust.CryptCATClose.argtypes = [wt.HANDLE]
    wintrust.CryptCATAdminAcquireContext2.argtypes = [ctypes.POINTER(wt.HANDLE), ctypes.c_void_p, wt.LPWSTR, ctypes.c_void_p, wt.DWORD]
    wintrust.CryptCATAdminCalcHashFromFileHandle2.argtypes = [wt.HANDLE, wt.HANDLE, ctypes.POINTER(wt.DWORD), ctypes.POINTER(ctypes.c_ubyte), wt.DWORD]
    wintrust.CryptCATAdminReleaseContext.argtypes = [wt.HANDLE, wt.DWORD]

    digests = []
    hf = kernel32.CreateFileW(inf_path, 0x80000000, 1, None, 3, 0x80, None)
    if hf in (0, -1, wt.HANDLE(-1).value):
        raise RuntimeError(f"Unable to open INF for offline catalog verification: {inf_path}")
    try:
        for alg in ("SHA256", "SHA1"):
            h_admin = wt.HANDLE()
            if not wintrust.CryptCATAdminAcquireContext2(ctypes.byref(h_admin), None, alg, None, 0):
                continue
            try:
                sz = wt.DWORD(64)
                buf = (ctypes.c_ubyte * 64)()
                kernel32.SetFilePointer(hf, 0, None, 0)
                if wintrust.CryptCATAdminCalcHashFromFileHandle2(h_admin, hf, ctypes.byref(sz), buf, 0) and sz.value > 0:
                    digests.append(bytes(buf[: sz.value]))
            finally:
                wintrust.CryptCATAdminReleaseContext(h_admin, 0)
    finally:
        kernel32.CloseHandle(hf)

    if not digests:
        return False

    hcat = wintrust.CryptCATOpen(cat_path, 0, None, 0, 0)
    if not hcat or hcat == wt.HANDLE(-1).value:
        return False
    try:
        member = wintrust.CryptCATEnumerateMember(hcat, None)
        while member:
            m = member.contents
            if m.sEncodedIndirectData_cb > 0 and m.sEncodedIndirectData_pb:
                blob = bytes(m.sEncodedIndirectData_pb[: m.sEncodedIndirectData_cb])
                if any(d in blob for d in digests):
                    return True
            member = wintrust.CryptCATEnumerateMember(hcat, member)
    finally:
        wintrust.CryptCATClose(hcat)
    return False


def _extract_signtool_signer_sha1(detail):
    """Extract leaf signer SHA-1 hash from `signtool verify /v` certificate chain output."""
    if not detail or "Signing Certificate Chain:" not in detail:
        return None
    chain_block = detail.split("Signing Certificate Chain:", 1)[1]
    for stop_tok in ("Timestamp", "File is not timestamped", "Successfully verified", "Number of files"):
        if stop_tok in chain_block:
            chain_block = chain_block.split(stop_tok, 1)[0]
    hashes = re.findall(r"SHA1\s+hash:\s*([0-9a-fA-F]{40})", chain_block, re.I)
    return hashes[-1].upper() if hashes else None


def verify_signed_with_cer_fallback(cmd, artifact_label, target_file, cer_path):
    """Run `signtool verify`, falling back to Authenticode thumbprint match against `cer_path` on UntrustedRoot (0x800b0109).

    Returns True when verified via UntrustedRoot fallback (so callers can skip redundant WinTrust /c checks).
    """
    run_cmd = list(cmd)
    if len(run_cmd) >= 2 and run_cmd[1].lower() == "verify" and "/v" not in [a.lower() for a in run_cmd]:
        run_cmd = [run_cmd[0], run_cmd[1], "/v", *run_cmd[2:]]
    res = subprocess.run(run_cmd, capture_output=True, text=True)
    if res.returncode == 0:
        return False
    detail = (res.stderr or res.stdout or "").strip()
    is_untrusted_root = _is_untrusted_root_detail(detail)
    if not (is_untrusted_root and cer_path and os.path.isfile(cer_path)):
        raise RuntimeError(f"Beta smoke check failed: {artifact_label}!\n{detail}")
    leaf_sha1 = _extract_signtool_signer_sha1(detail)
    if leaf_sha1 and leaf_sha1 == signing.cer_sha1_hex(cer_path):
        return True
    try:
        signing.verify_authenticode_thumbprint(target_file, cer_path)
    except RuntimeError as exc:
        raise RuntimeError(f"Beta smoke check failed: {artifact_label}!\n{detail}\n{exc}") from exc
    return True


def _find_source_or_compressed(full_path, dir_cache=None):
    """Check whether `full_path` or a strictly matching Windows cabinet compressed counterpart (.??_) exists."""
    if os.path.isfile(full_path):
        return True
    parent = os.path.dirname(full_path) or "."
    base = os.path.basename(full_path)
    for comp in inf_utils.compressed_variants(base):
        if os.path.isfile(os.path.join(parent, comp)):
            return True
    base_stem, base_ext = os.path.splitext(base.lower())
    if not base_ext:
        return False
    if dir_cache is not None:
        if parent not in dir_cache:
            dir_cache[parent] = [fn.lower() for fn in os.listdir(parent)] if os.path.isdir(parent) else []
        entries = dir_cache[parent]
    else:
        entries = [fn.lower() for fn in os.listdir(parent)] if os.path.isdir(parent) else []
    for fn_l in entries:
        if not fn_l.endswith("_"):
            continue
        comp_stem, comp_ext = os.path.splitext(fn_l)
        if comp_stem == base_stem and len(comp_ext) >= 3 and base_ext.startswith(comp_ext[:-1]):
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
    dir_cache = {}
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
            if not _find_source_or_compressed(full, dir_cache=dir_cache):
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
                "(setup.exe embeds requireAdministrator). "
                "Run from an elevated terminal or pass --no-headless-smoke."
            )


def _check_primary_inf_patched(inf_path, display_inf="nv_dispi.inf", profile=None):
    bypass_markers = [m.strip() for m in (profile or {}).get("inf_bypass_markers", ["RM1457588"]) if m.strip()] or ["RM1457588"]
    primary_marker = bypass_markers[0]
    rm_active_rx = re.compile(rf"^\s*hk[rl]\s*,[^,]*,\s*{re.escape(primary_marker)}\s*,[^,]*,\s*(?:0x0*1|1)\b", re.I)
    inf_lines_main, _ = inf_utils.read_inf_lines_auto(inf_path)
    inf_secs_main = inf_utils.parse_inf_sections(inf_lines_main)
    has_active_rm = any(
        rm_active_rx.search(ln)
        for rows in inf_secs_main.values()
        for ln in rows
    )
    has_ofd_str = any("openfrankendriver" in ln.lower() for ln in inf_secs_main.get("strings", []))
    if not has_active_rm or not (has_ofd_str or any("OpenFrankenDriver" in ln for ln in inf_lines_main)):
        raise RuntimeError(f"Beta smoke check failed: active {primary_marker}=1 / OpenFrankenDriver entries missing from {display_inf}!")
    return inf_lines_main, inf_secs_main


def _verify_non_display_infs(unpack_dir, profile=None):
    """Run static INF directive checks on kept component directories outside Display.Driver."""
    keep_top = {
        x.lower()
        for x in (profile or {}).get("prune", {}).get("keep_top_dirs", [])
    }
    checked = 0
    for entry in sorted(os.listdir(unpack_dir)):
        entry_l = entry.lower()
        if entry_l == "display.driver":
            continue
        if keep_top and entry_l not in keep_top:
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
    inf_lines_main, inf_secs_main = _check_primary_inf_patched(inf_path, display_inf=display_inf, profile=profile)
    drv_dir = os.path.join(unpack_dir, "Display.Driver")
    checked_infs = 0
    inf_cat_entries = []
    sdf_direct = {}
    sdf_by_stem = {}
    for fn in sorted(os.listdir(drv_dir)):
        if not fn.lower().endswith(".inf"):
            continue
        p = os.path.join(drv_dir, fn)
        preloaded = (inf_lines_main, inf_secs_main) if fn.lower() == display_inf.lower() else None
        inf_secs = _verify_inf_source_files_exist(drv_dir, p, preloaded=preloaded)
        inf_utils.add_sdf_decompressed_entries(inf_secs, sdf_direct, sdf_by_stem)
        checked_infs += 1
        selected_cat = inf_utils.extract_inf_catalog_file(inf_secs)
        if selected_cat:
            inf_cat_entries.append((fn, p, selected_cat))
    checked_infs += _verify_non_display_infs(unpack_dir, profile=profile)
    print(f"[+] Smoke check verified SourceDisksFiles/CopyFiles/CopyINF/AddReg/Services/RegisterDlls across {checked_infs} INFs")
    if infverif and os.path.isfile(infverif):
        run_infverif_check(drv_dir, infverif)
    else:
        print("[!] WARNING: WDK infverif.exe not found; skipped WDK INF validation (static directive checks passed).")
    return {
        "checked_infs": checked_infs,
        "inf_cat_entries": inf_cat_entries,
        "sdf_map": (sdf_direct, sdf_by_stem),
    }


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
        inf_lines_main, inf_secs_main = _check_primary_inf_patched(inf_path, display_inf=display_inf, profile=profile)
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
        checked_infs += _verify_non_display_infs(unpack_dir, profile=profile)

        print(f"[+] Smoke check verified SourceDisksFiles/CopyFiles/CopyINF/AddReg/Services/RegisterDlls across {checked_infs} INFs")
        if infverif and os.path.isfile(infverif):
            run_infverif_check(drv_dir, infverif)
        else:
            print("[!] WARNING: WDK infverif.exe not found; skipped WDK INF validation (static directive checks passed).")

    cat_path = os.path.join(unpack_dir, "Display.Driver", catalog_file)
    cer_path = os.path.join(unpack_dir, "FrankenDriver", "FrankenDriver.cer")

    root_untrusted = verify_signed_with_cer_fallback([signtool, "verify", "/pa", cat_path], f"{catalog_file} invalid", cat_path, cer_path)
    verified_cats = {os.path.normcase(os.path.abspath(cat_path)): (root_untrusted is True)}
    verified_pairs = inf_catalog_pairs or [(display_inf, inf_path, cat_path)]
    for inf_name, inf_file, pair_cat in verified_pairs:
        norm_cat = os.path.normcase(os.path.abspath(pair_cat))
        if norm_cat not in verified_cats:
            pair_untrusted = verify_signed_with_cer_fallback(
                [signtool, "verify", "/pa", pair_cat],
                f"{os.path.basename(pair_cat)} invalid",
                pair_cat,
                cer_path,
            )
            verified_cats[norm_cat] = (pair_untrusted is True)
        if verified_cats[norm_cat]:
            if not _verify_inf_in_catalog_offline(pair_cat, inf_file):
                raise RuntimeError(
                    f"Beta smoke check failed: {inf_name} hash NOT found in {os.path.basename(pair_cat)} (offline WinTrust check)!"
                )
            print(
                f"[+] Verified {inf_name} <-> {os.path.basename(pair_cat)} member hash offline (signing cert UntrustedRoot)."
            )
            continue
        res_cat_inf = subprocess.run([signtool, "verify", "/pa", "/c", pair_cat, inf_file], capture_output=True, text=True)
        if res_cat_inf.returncode != 0:
            detail_inf = (res_cat_inf.stderr or res_cat_inf.stdout or "").strip()
            if not _is_untrusted_root_detail(detail_inf):
                raise RuntimeError(
                    f"Beta smoke check failed: {inf_name} hash rejected by {os.path.basename(pair_cat)}!\n{detail_inf}"
                )
            if not _verify_inf_in_catalog_offline(pair_cat, inf_file):
                raise RuntimeError(
                    f"Beta smoke check failed: {inf_name} hash NOT found in {os.path.basename(pair_cat)} (offline WinTrust check)!\n{detail_inf}"
                )
            print(
                f"[+] Verified {inf_name} <-> {os.path.basename(pair_cat)} member hash offline (signing cert UntrustedRoot)."
            )

    verify_signed_with_cer_fallback(
        [signtool, "verify", "/pa", os.path.join(unpack_dir, "uninstaller.exe")],
        "uninstaller.exe signature invalid",
        os.path.join(unpack_dir, "uninstaller.exe"),
        cer_path,
    )

    pkg_meta_path = os.path.join(unpack_dir, "Showcase", "package_meta.json")
    hda_infs, ppc_infs = inf_utils.discover_component_infs(unpack_dir)
    req_list = [
        cer_path,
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
        expected_ms_exes = {x.lower() for x in (vcpp_x64, vcpp_x86) if x}
        extra_ms_exes = sorted(
            fn for fn in os.listdir(msvcrt_dir)
            if fn.lower().endswith(".exe") and fn.lower() not in expected_ms_exes
        )
        if extra_ms_exes:
            raise RuntimeError(
                f"Beta smoke check failed: unreferenced MSVCRT exe(s) {extra_ms_exes} "
                f"(expected x64={vcpp_x64!r}, x86={vcpp_x86!r})"
            )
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
    if os.path.isdir(physx_dir) or bool(str(pkg_meta_json.get("physx_version", "")).strip()):
        physx_manifest_path = os.path.join(physx_dir, "physx_manifest.json")
        if not os.path.isfile(physx_manifest_path):
            raise RuntimeError(f"Beta smoke check failed: missing {physx_manifest_path}")
        with open(physx_manifest_path, "r", encoding="utf-8") as f:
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
    keep_top_files = {"uninstaller.exe"}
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

    eac_whql_name = str(pkg_meta_json.get("eac_whql_catalog_file", "")).strip()
    eac_disp_name = str(pkg_meta_json.get("eac_display_catalog_file", "")).strip()
    if eac_whql_name or eac_disp_name:
        if not (eac_whql_name and eac_disp_name):
            raise RuntimeError(
                f"Beta smoke check failed: incomplete EAC catalog metadata "
                f"(eac_whql_catalog_file={eac_whql_name!r}, eac_display_catalog_file={eac_disp_name!r})"
            )
        franken_dir = os.path.join(unpack_dir, "FrankenDriver")
        eac_whql_path = os.path.join(franken_dir, eac_whql_name)
        eac_disp_path = os.path.join(franken_dir, eac_disp_name)
        for req_eac in (eac_whql_path, eac_disp_path):
            if not os.path.isfile(req_eac):
                raise RuntimeError(f"Beta smoke check failed: missing EAC catalog {req_eac}")
        eac_untrusted = verify_signed_with_cer_fallback(
            [signtool, "verify", "/pa", eac_disp_path],
            f"{eac_disp_name} invalid",
            eac_disp_path,
            cer_path,
        )
        if eac_untrusted is True:
            if not _verify_inf_in_catalog_offline(eac_disp_path, inf_path):
                raise RuntimeError(
                    f"Beta smoke check failed: {display_inf} hash NOT found in {eac_disp_name} (offline WinTrust check)!"
                )
        else:
            res_eac_inf = subprocess.run([signtool, "verify", "/pa", "/c", eac_disp_path, inf_path], capture_output=True, text=True)
            if res_eac_inf.returncode != 0:
                raise RuntimeError(f"Beta smoke check failed: {display_inf} rejected by {eac_disp_name}:\n{res_eac_inf.stderr or res_eac_inf.stdout}")
        res_whql = subprocess.run([signtool, "verify", "/pa", "/v", eac_whql_path], capture_output=True, text=True)
        whql_detail = f"{res_whql.stdout or ''}\n{res_whql.stderr or ''}"
        if res_whql.returncode != 0 or "Microsoft Windows Hardware Compatibility Publisher" not in whql_detail:
            raise RuntimeError(f"Beta smoke check failed: {eac_whql_name} is not a valid Microsoft WHQL catalog!")
        for pe_name in ("nvldumdx.dll", "nvlddmkm.sys"):
            pe_path = os.path.join(drv_dir, pe_name)
            if not os.path.isfile(pe_path):
                continue
            if _verify_inf_in_catalog_offline(eac_disp_path, pe_path):
                raise RuntimeError(
                    f"Beta smoke check failed: {eac_disp_name} must NOT contain PE hash for {pe_name}!"
                )
            res_pe_whql = subprocess.run([signtool, "verify", "/pa", "/c", eac_whql_path, pe_path], capture_output=True, text=True)
            if res_pe_whql.returncode != 0:
                raise RuntimeError(
                    f"Beta smoke check failed: {pe_name} failed verification against {eac_whql_name}!\n"
                    f"{res_pe_whql.stderr or res_pe_whql.stdout}"
                )
        print(f"[+] EAC A+ catalogs verified ({eac_disp_name} excludes PE, {eac_whql_name} validates WHQL PE).")

    print(f"[+] Beta Smoke Check passed! Verified INF integrity, v2 {catalog_file}, signed uninstaller.exe, PhysX JSON, baked V12+ UI ready, and zero telemetry.")


def _run_checked_cli(exe_path, args, expected_rc=0, label="CLI", timeout=120):
    res = subprocess.run([exe_path, *args], capture_output=True, text=True, check=False, timeout=timeout)
    if res.returncode != expected_rc:
        raise RuntimeError(
            f"{label} failed ({exe_path} {' '.join(args)}): rc={res.returncode} (expected {expected_rc})\n"
            f"stdout={res.stdout.strip()}\nstderr={res.stderr.strip()}"
        )
    return res.stdout


def _verify_real_built_package_headless(built_ofb_exe, package_dir=None):
    """Verify monolithic OFB1 overlay integrity, package_meta validation, and dry-run via the built EXE itself."""
    ver_out = _run_checked_cli(built_ofb_exe, ["--verify", "--lang=en"], expected_rc=0, label="built OFB1 --verify")
    pkg_args = ["--package-dir", os.path.abspath(package_dir)] if package_dir and os.path.isdir(package_dir) else []
    with tempfile.TemporaryDirectory(prefix="ofd_real_pkg_") as real_td:
        log_path = os.path.join(real_td, "real_headless.log")
        val_rep = os.path.join(real_td, "real_validate.json")
        dry_rep = os.path.join(real_td, "real_dry_run.json")
        _run_checked_cli(
            built_ofb_exe,
            ["--validate-package", *pkg_args, "--lang=en", "--log-file", log_path, "--report-json", val_rep],
            expected_rc=0,
            label="real package --validate-package",
        )
        with open(val_rep, "r", encoding="utf-8") as rf:
            vp = json.load(rf)
        expected_ver = str(vp.get("driver_version", "")).strip()
        if not vp.get("ok") or not expected_ver:
            raise RuntimeError(f"Real package --validate-package failed: {vp}")

        _run_checked_cli(
            built_ofb_exe,
            ["--dry-run", *pkg_args, "--silent", "--lang=en", "--log-file", log_path, "--report-json", dry_rep],
            expected_rc=0,
            label="real package --dry-run",
        )
        with open(dry_rep, "r", encoding="utf-8") as rf:
            dp = json.load(rf)
        if not dp.get("ok"):
            raise RuntimeError(f"Real package --dry-run JSON failed: {dp}")
        dry_clean_rep = os.path.join(real_td, "real_dry_clean.json")
        _run_checked_cli(
            built_ofb_exe,
            ["--dry-run", "--clean", *pkg_args, "--silent", "--lang=en", "--log-file", log_path, "--report-json", dry_clean_rep],
            expected_rc=0,
            label="real package --dry-run --clean",
        )
        with open(dry_clean_rep, "r", encoding="utf-8") as rf:
            dcp = json.load(rf)
        if not dcp.get("ok"):
            raise RuntimeError(f"Real package --dry-run --clean JSON failed: {dcp}")
        uninst_rep = os.path.join(real_td, "real_uninstall_dry.json")
        _run_checked_cli(
            built_ofb_exe,
            ["--uninstall", "--dry-run", *pkg_args, "--silent", "--lang=en", "--log-file", log_path, "--report-json", uninst_rep],
            expected_rc=0,
            label="real package --uninstall --dry-run",
        )
        with open(uninst_rep, "r", encoding="utf-8") as rf:
            up = json.load(rf)
        if not up.get("ok"):
            raise RuntimeError(f"Real package --uninstall --dry-run JSON failed: {up}")
        print(
            f"[+] Real built package --verify, --validate-package & --dry-run passed "
            f"(version={expected_ver}, ops={dp.get('details', {}).get('trace_ops', '?')}, {ver_out.strip()})"
        )


def run_local_headless(
    setup_exe=None,
    built_sfx_exe=None,
    cache_dir=None,
    prebuilt_engine_dir=None,
    skip_static_cli=False,
    package_dir=None,
    skip_overlay_check=False,
):
    """Execute headless CLI verification against compiled setup.exe and optional monolithic OFB1 EXE (requires Admin)."""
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

    if not skip_static_cli:
        if not os.path.isfile(setup_bin):
            raise FileNotFoundError(f"setup.exe not found for headless smoke: {setup_bin}")
        help_out = _run_checked_cli(setup_bin, ["--help"], expected_rc=0, label="setup --help")
        if "OpenFrankenDriver Setup Engine" not in help_out:
            raise RuntimeError(f"Unexpected setup --help output: {help_out!r}")
        ver_out = _run_checked_cli(setup_bin, ["--version"], expected_rc=0, label="setup --version")
        if "open_franken_setup" not in ver_out:
            raise RuntimeError(f"Unexpected setup --version output: {ver_out!r}")
        _run_checked_cli(setup_bin, ["--bogus-invalid-flag"], expected_rc=2, label="setup unknown flag")
        _run_checked_cli(setup_bin, ["--validate-package", "--verify-installed"], expected_rc=2, label="setup conflicting modes")

    if built_sfx_exe:
        if not skip_overlay_check:
            info = rust_build.verify_sfx_overlay_structure(built_sfx_exe)
            print(f"[+] Built OFB1 overlay verified ({built_sfx_exe}): archive_offset={info['archive_offset']}")
        _verify_real_built_package_headless(built_sfx_exe, package_dir=package_dir)

    print(f"[+] Local headless CLI + dry-run verification passed: {setup_bin}")
    return True
