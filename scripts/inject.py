import argparse
import json
import os
import re


SEC_17134 = "nvidia_devices.ntamd64.10.0...17134"
SEC_26200 = "nvidia_devices.ntamd64.10.0...26200"

# Ordered fallback donor HWIDs per template architecture in case NVIDIA retires a single old donor SKU.
FALLBACK_DONORS = {
    "PCI\\VEN_10DE&DEV_1E04": ["PCI\\VEN_10DE&DEV_1E07", "PCI\\VEN_10DE&DEV_1E84", "PCI\\VEN_10DE&DEV_1F08"],
    "PCI\\VEN_10DE&DEV_2182": ["PCI\\VEN_10DE&DEV_2184", "PCI\\VEN_10DE&DEV_2187", "PCI\\VEN_10DE&DEV_1F91"],
    "PCI\\VEN_10DE&DEV_1F36&SUBSYS_10501028": ["PCI\\VEN_10DE&DEV_1F08", "PCI\\VEN_10DE&DEV_1F02"],
    "PCI\\VEN_10DE&DEV_2204": ["PCI\\VEN_10DE&DEV_2206", "PCI\\VEN_10DE&DEV_2208", "PCI\\VEN_10DE&DEV_2216"],
    "PCI\\VEN_10DE&DEV_2230&SUBSYS_145910DE": ["PCI\\VEN_10DE&DEV_2484", "PCI\\VEN_10DE&DEV_2488"],
    "PCI\\VEN_10DE&DEV_2507": ["PCI\\VEN_10DE&DEV_2504", "PCI\\VEN_10DE&DEV_2582"],
    "PCI\\VEN_10DE&DEV_2689": ["PCI\\VEN_10DE&DEV_2684", "PCI\\VEN_10DE&DEV_2704"],
    "PCI\\VEN_10DE&DEV_2684": ["PCI\\VEN_10DE&DEV_2704", "PCI\\VEN_10DE&DEV_2782"],
    "PCI\\VEN_10DE&DEV_27B0&SUBSYS_16FA10DE": ["PCI\\VEN_10DE&DEV_2782", "PCI\\VEN_10DE&DEV_2786"],
    "PCI\\VEN_10DE&DEV_26B1&SUBSYS_16A110DE": ["PCI\\VEN_10DE&DEV_2684", "PCI\\VEN_10DE&DEV_2704"],
    "PCI\\VEN_10DE&DEV_2B85": ["PCI\\VEN_10DE&DEV_2B87", "PCI\\VEN_10DE&DEV_2C02", "PCI\\VEN_10DE&DEV_2684"],
}


def _parse_inf_sections(lines):
    """Parse INF lines into a lowercase section-name -> list of stripped lines map."""
    sections = {}
    current = None
    for line in lines:
        s = line.strip()
        if s.startswith("[") and s.endswith("]"):
            current = s[1:-1].strip().lower()
            sections.setdefault(current, [])
        elif current is not None:
            sections[current].append(s)
    return sections


def _find_donor_section(hwid_to_section, donor_hwid):
    """Find matching INF SectionXXX by exact donor HWID, base VEN+DEV prefix, or fallback donors."""
    up = donor_hwid.upper()
    if up in hwid_to_section:
        return hwid_to_section[up]
    for fb in FALLBACK_DONORS.get(up, []):
        if fb in hwid_to_section:
            return hwid_to_section[fb]
    base_dev = up.split("&SUBSYS_", 1)[0]
    for inf_hw, sec in hwid_to_section.items():
        if inf_hw == base_dev or inf_hw.startswith(base_dev + "&"):
            return sec
    return None


def _build_section_map(table_lines, templates, all_sections):
    """Resolve logical SectionXXX names to actual INF sections via donor HWIDs and fallbacks."""
    hwid_to_section = {}
    for line in table_lines:
        m = re.search(r"=\s*(Section\d+)\s*,\s*(PCI\\VEN_10DE&[^\s;]+)", line, re.I)
        if m:
            hwid_to_section[m.group(2).upper()] = m.group(1)

    resolved = {}
    for fallback_sec, donor_hwid in templates.items():
        actual = _find_donor_section(hwid_to_section, donor_hwid)
        if actual:
            resolved[fallback_sec] = actual
        elif fallback_sec.lower() in all_sections:
            resolved[fallback_sec] = fallback_sec
        else:
            raise RuntimeError(
                f"Unable to resolve INF section for template {fallback_sec} (donor {donor_hwid})"
            )
    return resolved


def _rewrite_device_lines(entries, section_map, table_name):
    """Rewrite SectionXXX references using section_map and verify unique HWIDs."""
    rewritten = []
    seen_hwids = set()
    for entry in entries:
        m_sec = re.search(r"=\s*(Section\d+)\s*,\s*(PCI\\VEN_10DE&[^\s;]+)", entry, re.I)
        if not m_sec:
            raise RuntimeError(f"Invalid device entry in {table_name}: {entry}")
        orig_sec = m_sec.group(1)
        hwid = m_sec.group(2).upper()
        if hwid in seen_hwids:
            raise RuntimeError(f"Duplicate HWID detected in {table_name}: {hwid}")
        seen_hwids.add(hwid)

        target_sec = section_map.get(orig_sec, orig_sec)
        if target_sec != orig_sec:
            entry = re.sub(rf"=\s*{re.escape(orig_sec)}\s*,", f"= {target_sec},", entry, count=1)
        rewritten.append((entry.rstrip("\r\n") + "\n", target_sec))
    return rewritten


def _collect_rm_addreg_sections(target_install_sections, all_sections):
    """Find all nv_miscBase_addreg__XX sections referenced by target install sections."""
    rm_sections = set()
    for sec in target_install_sections:
        sec_lines = all_sections.get(sec.lower())
        if not sec_lines:
            raise RuntimeError(f"Resolved install section [{sec}] does not exist in INF!")
        body = "\n".join(sec_lines)
        for match in re.findall(r"nv_miscBase_addreg__\d+", body, re.I):
            rm_sections.add(match.lower())
    if not rm_sections:
        raise RuntimeError("No nv_miscBase_addreg__XX sections found for target install sections!")
    return rm_sections


def _os_build_from_section(sec_lower):
    m = re.search(r"\.\.\.(\d+)$", sec_lower)
    return int(m.group(1)) if m else 0


def _read_inf_lines_auto(path):
    """Read INF file preserving detected encoding (UTF-16LE BOM/heuristic or latin1)."""
    with open(path, "rb") as f:
        raw = f.read()
    if raw.startswith(b"\xff\xfe") or (len(raw) >= 8 and raw[1] == 0 and raw[3] == 0):
        txt = raw.decode("utf-16-le", errors="replace").lstrip("\ufeff")
        return txt.splitlines(keepends=True), "utf-16-le"
    return raw.decode("latin1", errors="replace").splitlines(keepends=True), "latin1"


def inject(src_inf, dst_inf=None, db_path=None):
    """Patch nv_dispi.inf dynamically across all NVIDIA_Devices NTamd64 OS tables + RM1457588 bypass."""
    if dst_inf is None:
        dst_inf = src_inf

    if db_path is None:
        base_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        db_path = os.path.join(base_dir, "data", "devices.json")

    if not os.path.exists(db_path):
        raise FileNotFoundError(f"Device database not found at: {db_path}")

    with open(db_path, "r", encoding="utf-8") as f:
        db = json.load(f)

    devices_17134 = db.get("devices_17134", [])
    devices_26200 = db.get("devices_26200", [])
    templates = db.get("section_templates", {})
    strings = db.get("strings", [])

    lines, inf_encoding = _read_inf_lines_auto(src_inf)

    all_sections = _parse_inf_sections(lines)
    # Match [NVIDIA_Devices.NTamd64.10.0...17134], [...26200], and any future Windows builds [...28xxx]
    device_tables = [
        sec for sec in all_sections
        if sec.startswith("nvidia_devices.ntamd64.10.0")
    ]
    if not device_tables:
        raise RuntimeError("No [NVIDIA_Devices.NTamd64.10.0...] sections found in nv_dispi.inf!")

    table_injections = {}
    used_install_sections = set()
    for sec in device_tables:
        build_num = _os_build_from_section(sec)
        use_modern = (sec == SEC_26200) or (build_num >= 26200)
        tbl_key = "devices_26200" if use_modern else "devices_17134"
        dev_list = devices_26200 if use_modern else devices_17134
        sec_map = _build_section_map(all_sections[sec], templates.get(tbl_key, {}), all_sections)
        rewritten = _rewrite_device_lines(dev_list, sec_map, tbl_key)
        table_injections[sec] = (build_num, rewritten)
        used_install_sections.update(target_sec for _, target_sec in rewritten)

    rm_sections = _collect_rm_addreg_sections(used_install_sections, all_sections)
    pending_rm = set(rm_sections)

    new_lines = []
    current_sec = None
    has_rm_in_current = False
    injected_tables = {}

    for line in lines:
        s = line.strip()

        # Remove laptop platform power controller INF reference (NVPCF)
        if "nvpcf.inf" in s.lower():
            continue

        if s.startswith("[") and s.endswith("]"):
            if current_sec and current_sec.lower() in pending_rm:
                if not has_rm_in_current:
                    new_lines.append("HKR,,RM1457588,%REG_DWORD%,1\n")
                pending_rm.remove(current_sec.lower())

            sec = s[1:-1].strip()
            sec_lower = sec.lower()
            current_sec = sec
            has_rm_in_current = False

            if sec_lower in table_injections:
                build_num, entries = table_injections[sec_lower]
                label = f"OS >= {build_num}" if build_num >= 26200 else f"OS < 26200 ({build_num or 'base'})"
                new_lines.append(line)
                new_lines.append("; ====================================================================\n")
                new_lines.append(f"; OpenFrankenDriver: {len(entries)} Mutant / Laptop GPU entries for {label}\n")
                new_lines.append("; ====================================================================\n")
                for dev_line, _ in entries:
                    new_lines.append(dev_line)
                new_lines.append("; ====================================================================\n\n")
                injected_tables[sec_lower] = len(entries)
                continue

            new_lines.append(line)
            continue

        if current_sec and current_sec.lower() in pending_rm and "rm1457588" in s.lower():
            has_rm_in_current = True

        new_lines.append(line)

    if current_sec and current_sec.lower() in pending_rm:
        if not has_rm_in_current:
            new_lines.append("HKR,,RM1457588,%REG_DWORD%,1\n")
        pending_rm.remove(current_sec.lower())

    if len(injected_tables) != len(table_injections):
        raise RuntimeError(f"INF injection mismatch: expected {list(table_injections)}, got {list(injected_tables)}")
    if pending_rm:
        raise RuntimeError(f"Failed to inject RM1457588 into sections: {sorted(pending_rm)}")

    new_lines.append("\n; ====================================================================\n")
    new_lines.append("; OpenFrankenDriver: Mutant Model String Definitions\n")
    new_lines.append("; ====================================================================\n")
    for st in strings:
        new_lines.append(st + "\n" if not st.endswith("\n") else st)
    new_lines.append("\n")

    with open(dst_inf, "wb") as f:
        text_out = "".join(new_lines)
        if inf_encoding == "utf-16-le":
            f.write(b"\xff\xfe" + text_out.encode("utf-16-le"))
        else:
            f.write(text_out.encode("latin1"))

    print(f"[+] INF Patch Complete: {dst_inf}")
    for sec_name, cnt in injected_tables.items():
        print(f"    - Injected into [{sec_name}]: True ({cnt} entries)")
    print(f"    - Model strings added: {len(strings)}")
    print(f"    - Error 43 bypass (RM1457588) verified in: {sorted(rm_sections)}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Inject OpenFrankenDriver device definitions into NVIDIA INF")
    parser.add_argument("src", help="Source nv_dispi.inf file path")
    parser.add_argument("dst", nargs="?", default=None, help="Destination nv_dispi.inf file path (optional)")
    parser.add_argument("--db", default=None, help="Path to devices.json database (optional)")
    args = parser.parse_args()

    inject(args.src, args.dst, args.db)
