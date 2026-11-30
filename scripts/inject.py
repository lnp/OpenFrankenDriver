import argparse
import json
import os
import re

import inf_utils


def _load_dangling_copy_infs(base_dir):
    profile_path = os.path.join(base_dir, "data", "build_profile.json")
    if os.path.isfile(profile_path):
        try:
            with open(profile_path, "r", encoding="utf-8") as f:
                prof = json.load(f)
            vals = prof.get("prune", {}).get("dangling_copy_infs", [])
            if vals:
                return {v.strip().strip('"').lower() for v in vals}
        except Exception:
            pass
    return {"nvpcf.inf", "nvppc.inf"}


def load_devices_database(db_path=None):
    """Load data/devices.json (schema_version 2 unified format or legacy format) cleanly."""
    base_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    if db_path is None:
        db_path = os.path.join(base_dir, "data", "devices.json")
    if not os.path.exists(db_path):
        raise FileNotFoundError(f"Device database not found at: {db_path}")

    with open(db_path, "r", encoding="utf-8") as f:
        db = json.load(f)

    if "devices" in db and "templates" in db:
        templates = db["templates"]
        devices = db["devices"]
        seen = set()
        seen_keys = set()
        for dev in devices:
            for field in ("key", "template", "hwid", "name"):
                if not str(dev.get(field, "")).strip():
                    raise RuntimeError(f"devices.json entry missing '{field}': {dev}")
            tpl = dev["template"]
            if tpl not in templates:
                raise RuntimeError(f"devices.json unknown template '{tpl}' for {dev['key']}")
            key_low = dev["key"].strip().lower()
            if key_low in seen_keys:
                raise RuntimeError(f"Duplicate key detected in devices.json: {dev['key']}")
            seen_keys.add(key_low)
            hw = dev["hwid"].strip().upper()
            if hw in seen:
                raise RuntimeError(f"Duplicate HWID detected in devices.json: {hw}")
            seen.add(hw)
        return {"templates": templates, "devices": devices}

    # Legacy fallback (v1 schema)
    devices_17134 = db.get("devices_17134", [])
    devices_26200 = db.get("devices_26200", [])
    str_map = {}
    for row in db.get("strings", []):
        if "=" in row:
            k, v = row.split("=", 1)
            str_map[k.strip()] = v.strip().strip('"')
    t17 = db.get("section_templates", {}).get("devices_17134", {})
    t26 = db.get("section_templates", {}).get("devices_26200", {})
    donor_to_26 = {v: k for k, v in t26.items()}
    templates = {
        sec: {
            "donor": donor,
            "fallbacks": [],
            "fallback_sections": {"17134": sec, "26200": donor_to_26.get(donor, sec)},
        }
        for sec, donor in t17.items()
    }
    devices = []
    for row in devices_17134:
        lhs, rhs = row.split("=", 1)
        key = lhs.strip().strip("%")
        sec, hw = [p.strip() for p in rhs.split(",", 1)]
        if key not in str_map:
            raise RuntimeError(f"devices.json missing string definition for %{key}%!")
        devices.append({"key": key, "template": sec, "hwid": hw, "name": str_map[key]})
    return {"templates": templates, "devices": devices}


def _find_donor_section(hwid_to_section, tpl_spec):
    """Find matching INF install section via exact donor HWID, fallbacks, or base VEN+DEV prefix."""
    donor_up = tpl_spec["donor"].upper()
    if donor_up in hwid_to_section:
        return hwid_to_section[donor_up], "exact"
    for fb in tpl_spec.get("fallbacks", []):
        fb_up = fb.upper()
        if fb_up in hwid_to_section:
            return hwid_to_section[fb_up], "fallback"
    base_dev = donor_up.split("&SUBSYS_", 1)[0]
    for inf_hw, sec in hwid_to_section.items():
        if inf_hw == base_dev or inf_hw.startswith(base_dev + "&"):
            return sec, "prefix"
    return None, "missing"


def _os_build_from_section(sec_lower):
    m = re.search(r"\.\.\.(\d+)$", sec_lower)
    return int(m.group(1)) if m else 0


def _build_section_map(table_lines, templates, all_sections, build_num, allow_fallback_sections=False):
    """Resolve logical GPU templates to actual INF install sections inside one device table."""
    hwid_to_section = {}
    existing_hwids = set()
    dev_rx = re.compile(r'=\s*([^,]+?)\s*,\s*"?(PCI\\VEN_10DE&[^\s;,"]+)"?', re.I)
    for line in table_lines:
        m = dev_rx.search(line)
        if m:
            hw = re.sub(r"&REV_[0-9A-F]+", "", m.group(2).strip('"').upper())
            hwid_to_section[hw] = m.group(1).strip()
            existing_hwids.add(hw)

    resolved = {}
    modes = {}
    build_key = str(build_num) if build_num else "17134"
    for tpl_name, tpl_spec in templates.items():
        actual, mode = _find_donor_section(hwid_to_section, tpl_spec)
        if actual:
            resolved[tpl_name] = actual
            modes[tpl_name] = mode
            continue
        fb_secs = tpl_spec.get("fallback_sections", {})
        fb_sec = fb_secs.get(build_key) or (fb_secs.get("26200") if build_num >= 26200 else fb_secs.get("17134"))
        if allow_fallback_sections and fb_sec and fb_sec.lower() in all_sections:
            print(f"[!] WARNING: Donor missing for '{tpl_name}', using static fallback_section [{fb_sec}]")
            resolved[tpl_name] = fb_sec
            modes[tpl_name] = "fallback_section"
        else:
            raise RuntimeError(
                f"Unable to resolve INF section for template '{tpl_name}' (donor {tpl_spec['donor']}). "
                "Update data/devices.json donors or pass --allow-fallback-sections after verification."
            )
    return resolved, existing_hwids, modes


def _discover_device_tables(all_sections):
    """Discover amd64 Models tables via [Manufacturer], falling back to NVIDIA_Devices.NTamd64*."""
    discovered = []
    seen = set()
    for row in all_sections.get("manufacturer", []):
        if "=" not in row:
            continue
        _, rhs = row.split("=", 1)
        parts = [p.strip().strip('"').lower() for p in rhs.split(",") if p.strip().strip('"')]
        if not parts:
            continue
        base = parts[0]
        candidates = [base] if len(parts) == 1 else [f"{base}.{dec}" for dec in parts[1:]]
        for cand in candidates:
            if "ntamd64" in cand and cand in all_sections and cand not in seen:
                discovered.append(cand)
                seen.add(cand)
    if discovered:
        return discovered
    return [sec for sec in all_sections if sec.startswith("nvidia_devices.ntamd64")]


def _collect_rm_addreg_sections(target_install_sections, all_sections):
    """Find all nv_miscBase_addreg* (or AddReg sections carrying RM1457588) for each target install section."""
    all_rm_sections = set()
    for root_sec in sorted(target_install_sections, key=str.lower):
        visited = set()
        queue = [root_sec.lower()]
        per_sec_rm = set()

        while queue:
            sec_low = queue.pop(0)
            if sec_low in visited:
                continue
            visited.add(sec_low)
            sec_lines = all_sections.get(sec_low)
            if sec_lines is None:
                raise RuntimeError(f"Resolved install section [{sec_low}] does not exist in INF!")
            for row in sec_lines:
                if "=" in row:
                    k, v = row.split("=", 1)
                    kl = k.strip().lower()
                    if kl == "addreg":
                        for tok in v.split(","):
                            ref = tok.strip().strip('"').lower()
                            if not ref:
                                continue
                            if ref.startswith("nv_miscbase_addreg") or any(
                                "rm1457588" in ln.lower() for ln in all_sections.get(ref, [])
                            ):
                                per_sec_rm.add(ref)
                    elif kl == "needs":
                        for tok in v.split(","):
                            ref = tok.strip().strip('"').lower()
                            if ref and ref in all_sections and ref not in visited:
                                queue.append(ref)
                for match in re.findall(r"nv_miscBase_addreg__\d+", row, re.I):
                    per_sec_rm.add(match.lower())

        if not per_sec_rm:
            raise RuntimeError(f"No nv_miscBase_addreg sections found for target install section [{root_sec}]!")
        all_rm_sections.update(per_sec_rm)
    return all_rm_sections


def inject(src_inf, dst_inf=None, db_path=None, dry_run=False, allow_fallback_sections=False):
    """Patch nv_dispi.inf dynamically across all Manufacturer / NVIDIA_Devices.NTamd64* OS tables + RM1457588 bypass."""
    if dst_inf is None:
        dst_inf = src_inf

    base_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    dangling_copy_infs = _load_dangling_copy_infs(base_dir)
    db = load_devices_database(db_path)
    templates = db["templates"]
    devices = db["devices"]

    lines, inf_encoding = inf_utils.read_inf_lines_auto(src_inf)
    eol = inf_utils.detect_eol(lines)
    all_sections = inf_utils.parse_inf_sections(lines)

    existing_string_keys = {
        row.split("=", 1)[0].strip().lower()
        for row in all_sections.get("strings", [])
        if "=" in row
    }
    strings_to_add = [
        f'{dev["key"]} = "{dev["name"]}"'
        for dev in devices
        if dev["key"].strip().lower() not in existing_string_keys
    ]

    # Match [Manufacturer] amd64 targets (plus NVIDIA_Devices.NTamd64* fallback for synthetic minimal INFs)
    device_tables = _discover_device_tables(all_sections)
    if not device_tables:
        raise RuntimeError("No amd64 device tables ([Manufacturer] / [NVIDIA_Devices.NTamd64...]) found in INF!")

    table_injections = {}
    used_install_sections = set()
    donor_modes_summary = {}
    stock_collisions = set()

    for sec in device_tables:
        build_num = _os_build_from_section(sec)
        sec_map, existing_hwids, modes = _build_section_map(
            all_sections[sec],
            templates,
            all_sections,
            build_num,
            allow_fallback_sections=allow_fallback_sections,
        )
        donor_modes_summary[sec] = modes
        entries = []
        for dev in devices:
            hw_up = re.sub(r"&REV_[0-9A-F]+", "", dev["hwid"].strip().upper())
            if hw_up in existing_hwids:
                stock_collisions.add(hw_up)
                continue
            target_sec = sec_map[dev["template"]]
            line_out = f'%{dev["key"]}% = {target_sec}, {dev["hwid"].strip()}{eol}'
            entries.append((line_out, target_sec))
            used_install_sections.add(target_sec)
        table_injections[sec] = (build_num, entries)

    rm_sections = _collect_rm_addreg_sections(used_install_sections, all_sections)
    pending_rm = set(rm_sections)

    new_lines = []
    current_sec = None
    has_rm_in_current = False
    injected_tables = {}
    strings_inserted = False

    def _emit_strings_block():
        nonlocal strings_inserted
        if strings_inserted:
            return
        strings_inserted = True
        if not strings_to_add:
            return
        if "strings" not in all_sections:
            new_lines.append(f"{eol}[Strings]{eol}")
        new_lines.append(f"{eol}; ===================================================================={eol}")
        new_lines.append(f"; OpenFrankenDriver: Mutant Model String Definitions{eol}")
        new_lines.append(f"; ===================================================================={eol}")
        for st in strings_to_add:
            new_lines.append(st.rstrip("\r\n") + eol)
        new_lines.append(eol)

    idx = 0
    while idx < len(lines):
        line = lines[idx]
        s = inf_utils.strip_inf_comment(line)

        if "=" in s:
            k_part, v_part = s.split("=", 1)
            if k_part.strip().lower() == "copyinf":
                full_rhs, next_idx = inf_utils.collect_logical_rhs(lines, idx, v_part)
                changed, kept = inf_utils.filter_copyinf_tokens(full_rhs, dangling_copy_infs)
                if not kept:
                    idx = next_idx
                    continue
                if changed or next_idx > idx + 1:
                    new_lines.append(f"CopyINF = {', '.join(kept)}{eol}")
                    idx = next_idx
                    continue

        if s.startswith("[") and s.endswith("]"):
            if current_sec and current_sec.lower() in pending_rm:
                if not has_rm_in_current:
                    new_lines.append(f"HKR,,RM1457588,%REG_DWORD%,1{eol}")
                pending_rm.remove(current_sec.lower())
            if current_sec and current_sec.lower() == "strings":
                _emit_strings_block()

            sec = s[1:-1].strip()
            sec_lower = sec.lower()
            current_sec = sec
            has_rm_in_current = False

            if sec_lower in table_injections:
                build_num, entries = table_injections[sec_lower]
                label = f"OS >= {build_num}" if build_num >= 26200 else f"OS < 26200 ({build_num or 'base'})"
                new_lines.append(line)
                new_lines.append(f"; ===================================================================={eol}")
                new_lines.append(f"; OpenFrankenDriver: {len(entries)} Mutant / Laptop GPU entries for {label}{eol}")
                new_lines.append(f"; ===================================================================={eol}")
                for dev_line, _ in entries:
                    new_lines.append(dev_line)
                new_lines.append(f"; ===================================================================={eol}{eol}")
                injected_tables[sec_lower] = len(entries)
                idx += 1
                continue

            new_lines.append(line)
            idx += 1
            continue

        if current_sec and current_sec.lower() in pending_rm and re.search(
            r"^\s*HKR\s*,\s*,\s*RM1457588\s*,[^,]*,\s*1\b",
            s,
            re.I,
        ):
            has_rm_in_current = True

        new_lines.append(line)
        idx += 1

    if current_sec and current_sec.lower() in pending_rm:
        if not has_rm_in_current:
            if new_lines and not new_lines[-1].endswith(("\n", "\r")):
                new_lines[-1] = new_lines[-1] + eol
            new_lines.append(f"HKR,,RM1457588,%REG_DWORD%,1{eol}")
        pending_rm.remove(current_sec.lower())

    if len(injected_tables) != len(table_injections):
        raise RuntimeError(f"INF injection mismatch: expected {list(table_injections)}, got {list(injected_tables)}")
    if pending_rm:
        raise RuntimeError(f"Failed to inject RM1457588 into sections: {sorted(pending_rm)}")

    _emit_strings_block()

    if not dry_run:
        inf_utils.write_inf_lines_auto(dst_inf, new_lines, inf_encoding)

    report = {
        "injected_tables": injected_tables,
        "strings_added": len(strings_to_add),
        "rm_sections": sorted(rm_sections),
        "donor_modes": donor_modes_summary,
        "stock_collisions": sorted(stock_collisions),
        "mutant_hwids": [d["hwid"].strip() for d in devices],
    }

    action_label = "INF Audit (dry-run)" if dry_run else "INF Patch Complete"
    print(f"[+] {action_label}: {dst_inf}")
    for sec_name, count in injected_tables.items():
        print(f"    - Table [{sec_name}]: {count} entries")
    print(f"    - Model strings added: {len(strings_to_add)}")
    print(f"    - Error 43 bypass (RM1457588) verified in: {sorted(rm_sections)}")
    if stock_collisions:
        print(f"    - Skipped already-in-stock HWIDs: {sorted(stock_collisions)}")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("inf", help="Path to Display.Driver/nv_dispi.inf")
    parser.add_argument("--dry-run", action="store_true", help="Analyze INF without writing changes")
    parser.add_argument(
        "--allow-fallback-sections",
        action="store_true",
        help="Allow static fallback_sections when all donor HWIDs are missing from an INF table",
    )
    args = parser.parse_args()
    inject(args.inf, dry_run=args.dry_run, allow_fallback_sections=args.allow_fallback_sections)
