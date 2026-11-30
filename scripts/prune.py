"""INF & payload pruning helpers (telemetry, NVI2 remnants, dangling CopyINF, WSL2 libs, OEM INFs)."""

import glob
import os
import shutil

import inf_utils


def compressed_variants(basename):
    """Return Windows cabinet compressed filename variants (e.g. foo.dl_, nvinfo.p_, nvinfo.pb_)."""
    stem, ext = os.path.splitext(basename.lower())
    out = set()
    if len(ext) >= 3:
        out.add(stem + ext[:-1] + "_")
    if len(ext) >= 2:
        out.add(stem + ext + "_")
    return out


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

            drop = False
            replaced_line = None
            next_idx = idx + 1
            lhs_pre = s.split("=", 1)[0].strip().strip('"').lower() if "=" in s else ""
            if strip_wsl and lhs_pre == "usermodedrivernamewsl":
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

    remove_compressed = set()
    for r in remove_basenames:
        remove_compressed.update(compressed_variants(r))

    reclaimed = 0
    removed_files = 0
    for root, _, files in os.walk(driver_dir):
        for fn in files:
            low = fn.lower()
            if (
                low in remove_basenames
                or low in remove_compressed
                or (strip_wsl and _is_wsl_so_token(low))
            ):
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


def apply_beta_trim(unpack_dir, profile):
    """Remove NVI2, NVIDIA App, Telemetry, and all NVI/Ext installer remnants per build profile."""
    prune_cfg = profile.get("prune", {})
    keep_top_dirs = {x.lower() for x in prune_cfg.get("keep_top_dirs", [])}
    keep_top_files = {x.lower() for x in prune_cfg.get("keep_top_files", ["setup.exe"])}

    removed = 0
    for entry in os.listdir(unpack_dir):
        full = os.path.join(unpack_dir, entry)
        if os.path.isdir(full):
            if entry.lower() not in keep_top_dirs:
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

    for nvi in glob.glob(os.path.join(unpack_dir, "MSVCRT", "*.nvi")):
        os.remove(nvi)

    print(f"[+] Payload trim complete ({removed} bloat root items + NVI2/Ext files stripped).")
