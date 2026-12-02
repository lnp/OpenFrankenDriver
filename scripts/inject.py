import argparse
import json
import os
import re

import inf_utils


def load_devices_database(db_path=None):
    """Load data/devices.json (schema_version 2 unified format) cleanly."""
    base_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    if db_path is None:
        db_path = os.path.join(base_dir, "data", "devices.json")
    if not os.path.exists(db_path):
        raise FileNotFoundError(f"Device database not found at: {db_path}")

    with open(db_path, "r", encoding="utf-8") as f:
        db = json.load(f)

    if "devices" not in db or "templates" not in db:
        raise RuntimeError(f"devices.json missing required 'templates'/'devices' keys: {db_path}")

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
    m = re.search(r"\.\.\.(\d+)(?:\.\d+)*$", sec_lower)
    return int(m.group(1)) if m else 0


def _build_section_map(table_lines, templates, raise_on_missing=True):
    """Resolve logical GPU templates to actual INF install sections inside one device table."""
    hwid_to_section = {}
    hwid_to_sections = {}
    existing_hwids = set()
    for line in table_lines:
        m = inf_utils.DEV_HWID_RX.search(line)
        if m:
            hw = re.sub(r"&REV_[0-9A-F]+", "", m.group(2).strip('"').upper())
            sec_name = m.group(1).strip()
            hwid_to_section.setdefault(hw, sec_name)
            hwid_to_sections.setdefault(hw, set()).add(sec_name)
            existing_hwids.add(hw)

    resolved = {}
    modes = {}
    for tpl_name, tpl_spec in templates.items():
        actual, mode = _find_donor_section(hwid_to_section, tpl_spec)
        if actual:
            resolved[tpl_name] = actual
            modes[tpl_name] = mode
            continue
        if raise_on_missing:
            raise RuntimeError(
                f"Unable to resolve INF section for template '{tpl_name}' (donor {tpl_spec['donor']}). "
                "Update data/devices.json donors."
            )
    return resolved, existing_hwids, modes, hwid_to_sections


def _enqueue_install_variants(base_low, all_sections, queue, visited):
    """Queue undecorated / .NTamd64 / .NT and matching .HW / .Software INF sub-sections present in INF."""
    for cand in (
        base_low,
        f"{base_low}.ntamd64",
        f"{base_low}.nt",
        f"{base_low}.hw",
        f"{base_low}.ntamd64.hw",
        f"{base_low}.software",
        f"{base_low}.ntamd64.software",
    ):
        if cand in all_sections and cand not in visited and cand not in queue:
            queue.append(cand)


def _find_sec_rm_addregs(root_sec, all_sections):
    """Traverse AddReg/Needs (including `.NTamd64`/`.HW`/`.Software` sub-sections) and return `nv_miscBase_addreg*` / RM1457588 sections."""
    visited = set()
    queue = []
    _enqueue_install_variants(root_sec.lower(), all_sections, queue, visited)
    if not queue:
        raise RuntimeError(f"Resolved install section [{root_sec.lower()}] does not exist in INF!")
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
                        if ref:
                            _enqueue_install_variants(ref, all_sections, queue, visited)
            for match in re.findall(r"nv_miscBase_addreg__\d+", row, re.I):
                per_sec_rm.add(match.lower())
    return per_sec_rm


def _collect_rm_addreg_sections(target_install_sections, all_sections):
    """Find all nv_miscBase_addreg* (or AddReg sections carrying RM1457588) for each target install section."""
    all_rm_sections = set()
    for root_sec in sorted(target_install_sections, key=str.lower):
        per_sec_rm = _find_sec_rm_addregs(root_sec, all_sections)
        if not per_sec_rm:
            raise RuntimeError(f"No nv_miscBase_addreg sections found for target install section [{root_sec}]!")
        all_rm_sections.update(per_sec_rm)
    return all_rm_sections


def inject(src_inf, dst_inf=None, db_path=None, dry_run=False):
    """Patch nv_dispi.inf dynamically across all Manufacturer / NVIDIA_Devices.NTamd64* OS tables + RM1457588 bypass."""
    if dst_inf is None:
        dst_inf = src_inf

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
    device_tables = inf_utils.discover_amd64_device_tables(all_sections)
    if not device_tables:
        raise RuntimeError("No amd64 device tables ([Manufacturer] / [NVIDIA_Devices.NTamd64...]) found in INF!")

    table_injections = {sec: (_os_build_from_section(sec), []) for sec in device_tables}
    used_install_sections = set()
    donor_modes_summary = {}
    stock_collisions = set()

    tables_by_build = {}
    resolved_tpls_any = set()
    for sec in device_tables:
        build_num = _os_build_from_section(sec)
        sec_map, existing_hwids, modes, hwid_to_sec = _build_section_map(
            all_sections[sec],
            templates,
            raise_on_missing=False,
        )
        donor_modes_summary[sec] = modes
        resolved_tpls_any.update(sec_map.keys())
        tables_by_build.setdefault(build_num, []).append((sec, sec_map, modes, existing_hwids, hwid_to_sec))

    missing_templates = [
        f"{tpl_name} (donor {tpl_spec['donor']})"
        for tpl_name, tpl_spec in templates.items()
        if tpl_name not in resolved_tpls_any
    ]
    if missing_templates:
        raise RuntimeError(
            "Unable to resolve INF section for template(s) "
            f"{missing_templates} in any OS build table. Update data/devices.json donors."
        )

    _MODE_RANK = {"exact": 0, "fallback": 1, "prefix": 2}
    stock_collision_sections = set()
    partial_build_skips = {}
    for build_num, build_tables in sorted(tables_by_build.items()):
        all_existing_for_build = set()
        hwid_to_sec_for_build = {}
        resolved_for_build = set()
        for _, sec_map, _, ex, hw_map in build_tables:
            all_existing_for_build.update(ex)
            resolved_for_build.update(sec_map.keys())
            for hw_k, sec_set in hw_map.items():
                hwid_to_sec_for_build.setdefault(hw_k, set()).update(sec_set)
        missing_in_build = sorted(set(templates) - resolved_for_build)
        if missing_in_build:
            partial_build_skips[str(build_num)] = missing_in_build
            print(
                f"[!] WARNING: OS build {build_num} partial table skipped unmapped template(s) "
                f"{missing_in_build} — affected GPUs will NOT install on build {build_num}."
            )
        for dev in devices:
            hw_up = re.sub(r"&REV_[0-9A-F]+", "", dev["hwid"].strip().upper())
            if hw_up in all_existing_for_build:
                stock_collisions.add(hw_up)
                if hw_up in hwid_to_sec_for_build:
                    stock_collision_sections.update(hwid_to_sec_for_build[hw_up])
                continue
            candidates = [
                (_MODE_RANK.get(modes.get(dev["template"], "prefix"), 3), idx_t, sec, sec_map[dev["template"]])
                for idx_t, (sec, sec_map, modes, _, _) in enumerate(build_tables)
                if dev["template"] in sec_map
            ]
            if candidates:
                candidates.sort(key=lambda item: (item[0], item[1]))
                _, _, sec, target_sec = candidates[0]
                line_out = f'%{dev["key"]}% = {target_sec}, {dev["hwid"].strip()}{eol}'
                table_injections[sec][1].append((line_out, target_sec))
                used_install_sections.add(target_sec)

    rm_sections = _collect_rm_addreg_sections(used_install_sections, all_sections)
    for stock_sec in sorted(stock_collision_sections, key=str.lower):
        if stock_sec in used_install_sections:
            continue
        stock_rm = _find_sec_rm_addregs(stock_sec, all_sections)
        if stock_rm:
            rm_sections.update(stock_rm)
        else:
            print(
                f"[!] WARNING: Stock-colliding section [{stock_sec}] has no nv_miscBase_addreg* / RM1457588; "
                "verify whether NVIDIA natively supports that HWID without Error 43."
            )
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
            r"^\s*HKR\s*,[^,]*,\s*RM1457588\b",
            s,
            re.I,
        ):
            if re.search(r"^\s*HKR\s*,\s*,\s*RM1457588\s*,[^,]*,\s*(?:0x0*1|1)\b", s, re.I):
                has_rm_in_current = True
                new_lines.append(line)
            else:
                if not has_rm_in_current:
                    new_lines.append(f"HKR,,RM1457588,%REG_DWORD%,1{eol}")
                    has_rm_in_current = True
            idx += 1
            continue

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
        "partial_build_skips": partial_build_skips,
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
    args = parser.parse_args()
    inject(args.inf, dry_run=args.dry_run)
