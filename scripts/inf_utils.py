"""Shared Windows INF parsing, scrubbing, tool-lookup, and profile helpers for OpenFrankenDriver."""

import glob
import hashlib
import json
import os
import re
import shutil
import subprocess


VER_RX = re.compile(r"(?<![0-9])(\d{3}\.\d{2}(?:\.\d+)?)(?![0-9])")
DEV_HWID_RX = re.compile(r'=\s*([^,]+?)\s*,\s*"?(PCI\\VEN_10DE&[^\s;,"]+)"?', re.I)


def load_build_profile(repo_dir):
    """Load data/build_profile.json cleanly."""
    p = os.path.join(repo_dir, "data", "build_profile.json")
    if not os.path.isfile(p):
        raise FileNotFoundError(f"Missing build profile: {p}")
    with open(p, "r", encoding="utf-8") as f:
        return json.load(f)


def resolve_cache_dir(repo_dir, explicit_cache=None):
    chosen = os.path.abspath(explicit_cache) if explicit_cache else os.path.join(repo_dir, "build_cache")
    os.makedirs(chosen, exist_ok=True)
    return chosen


def read_release_version(repo_dir):
    """Read installer release version (e.g. '2.0.2') from src/setup_rust/Cargo.toml, or None."""
    cargo_toml = os.path.join(repo_dir, "src", "setup_rust", "Cargo.toml")
    if not os.path.isfile(cargo_toml):
        return None
    try:
        with open(cargo_toml, "r", encoding="utf-8") as f:
            txt = f.read()
    except OSError:
        return None
    m = re.search(r'(?m)^\s*version\s*=\s*"([^"]+)"', txt)
    return m.group(1).strip() if m else None


def default_output_exe_path(ver_str, repo_dir, release_ver=None):
    rver = (release_ver or read_release_version(repo_dir) or "").strip().lstrip("vV")
    tag = f"v{rver}" if rver else "v2"
    return os.path.join(os.path.dirname(os.path.abspath(repo_dir)), f"OpenFrankenDriver_{tag}_{ver_str}.exe")


def file_sha256(path):
    """Stream-compute lowercase SHA-256 hex digest of a file."""
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(8 * 1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


def _sdk_version_key(path):
    m = re.search(r"\\(\d+)\.(\d+)\.(\d+)\.(\d+)\\", path)
    if m:
        return tuple(int(g) for g in m.groups())
    return (0, 0, 0, 0)


def find_tool(name, fallback_paths=None, sdk_x64=False):
    found = shutil.which(name)
    if found:
        return found
    if sdk_x64:
        kits_root = os.path.join(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"), "Windows Kits", "10", "bin")
        candidates = glob.glob(os.path.join(kits_root, "*", "x64", name))
        candidates.sort(key=_sdk_version_key, reverse=True)
        for c in candidates:
            if os.path.isfile(c):
                return c
    for p in (fallback_paths or []):
        if os.path.exists(p):
            return p
    return None


def find_seven_zip(explicit_path=None):
    return explicit_path or find_tool(
        "7z.exe",
        [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"],
    )


def list_archive_top_dirs(seven_zip, archive_path):
    """List sorted top-level directory names inside an archive via fast `7z l -ba`."""
    res = subprocess.run(
        [seven_zip, "l", "-ba", archive_path],
        capture_output=True,
        text=True,
        errors="replace",
        check=True,
    )
    tops = set()
    for line in (res.stdout or "").splitlines():
        if len(line) <= 53:
            continue
        rel = line[53:].strip().replace("/", "\\")
        if "\\" in rel:
            top = rel.split("\\", 1)[0].strip()
            if top:
                tops.add(top)
    return sorted(tops)


def find_infverif(explicit_path=None, makecat_path=None):
    """Auto-locate WDK infverif.exe near makecat.exe or under Windows Kits 10/11 Tools/bin."""
    if explicit_path:
        return explicit_path
    cands = []
    if makecat_path:
        mc_dir = os.path.dirname(os.path.abspath(makecat_path))
        cands.append(os.path.join(mc_dir, "infverif.exe"))
        parent = os.path.dirname(mc_dir)
        cands.append(os.path.join(parent, "x64", "infverif.exe"))
    kits_root = os.path.join(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"), "Windows Kits", "10")
    for sub in ("Tools", "bin"):
        found = glob.glob(os.path.join(kits_root, sub, "*", "x64", "infverif.exe"))
        found.sort(key=_sdk_version_key, reverse=True)
        cands.extend(found)
    return find_tool("infverif.exe", cands, sdk_x64=True)


def discover_component_infs(unpack_dir):
    """Discover HDAudio/*.inf and PPC/*.inf filenames cleanly."""
    hda_dir = os.path.join(unpack_dir, "HDAudio")
    hda_infs = []
    if os.path.isdir(hda_dir):
        hda_infs = sorted(fn for fn in os.listdir(hda_dir) if fn.lower().endswith(".inf"))
    if not hda_infs:
        hda_infs = ["nvhda.inf"]

    ppc_dir = os.path.join(unpack_dir, "PPC")
    ppc_infs = []
    if os.path.isdir(ppc_dir):
        ppc_infs = sorted(fn for fn in os.listdir(ppc_dir) if fn.lower().endswith(".inf"))
    if not ppc_infs:
        ppc_infs = ["nvppc.inf"]
    return hda_infs, ppc_infs


def strip_inf_comment(line):
    """Strip ';' comments outside double quotes and trim surrounding whitespace."""
    in_quotes = False
    for idx, ch in enumerate(line):
        if ch == '"':
            in_quotes = not in_quotes
        elif ch == ";" and not in_quotes:
            return line[:idx].strip()
    return line.strip()


def collapse_inf_continuations(raw_lines):
    """Yield comment-stripped logical INF lines, joining trailing '\\' continuations."""
    buf = ""
    for raw in raw_lines:
        s = strip_inf_comment(raw)
        if not s:
            if buf:
                yield buf
                buf = ""
            continue
        if buf:
            s = buf + " " + s
            buf = ""
        if s.endswith("\\"):
            buf = s[:-1].rstrip()
        else:
            yield s
    if buf:
        yield buf


def detect_eol(lines):
    """Detect dominant line ending ('\\r\\n' or '\\n') for INF preservation."""
    for ln in lines[:100]:
        if ln.endswith("\r\n"):
            return "\r\n"
        if ln.endswith("\n"):
            return "\n"
    return "\r\n"


def read_inf_lines_auto(inf_path):
    """Read an INF file detecting UTF-16LE (BOM or null-byte heuristic), UTF-8 BOM, or latin1 cleanly."""
    with open(inf_path, "rb") as f:
        raw = f.read()
    is_utf16_no_bom = (
        (len(raw) >= 8 and raw[1] == 0 and raw[3] == 0)
        or (len(raw) >= 4 and len(raw) % 2 == 0 and raw[1::2].count(0) > len(raw) // 4)
    )
    if raw.startswith(b"\xff\xfe") or is_utf16_no_bom:
        txt = raw.decode("utf-16-le", errors="replace").lstrip("\ufeff")
        return txt.splitlines(keepends=True), "utf-16-le"
    if raw.startswith(b"\xef\xbb\xbf"):
        return raw[3:].decode("utf-8", errors="replace").splitlines(keepends=True), "utf-8-sig"
    return raw.decode("latin1", errors="replace").splitlines(keepends=True), "latin1"


def collect_logical_rhs(lines, start_idx, first_rhs):
    """Consume any `\\` INF line continuations starting at `start_idx`, returning (combined_rhs, next_idx)."""
    parts = []
    cur = first_rhs
    idx = start_idx
    while True:
        c = cur.strip()
        cont = c.endswith("\\")
        if cont:
            c = c[:-1].rstrip().rstrip(",").strip()
        if c:
            parts.append(c)
        if not cont:
            break
        nxt = idx + 1
        while nxt < len(lines):
            raw_next = lines[nxt]
            stripped_raw = raw_next.strip()
            if not stripped_raw or stripped_raw.startswith("["):
                return ", ".join(parts), nxt
            if stripped_raw.startswith(";"):
                nxt += 1
                continue
            break
        if nxt >= len(lines):
            return ", ".join(parts), nxt
        idx = nxt
        cur = strip_inf_comment(lines[idx])
    return ", ".join(parts), idx + 1


def write_inf_lines_auto(inf_path, lines, encoding):
    """Write an INF file preserving UTF-16LE (with BOM), UTF-8 (with BOM), or latin1 safely."""
    text_out = "".join(lines)
    with open(inf_path, "wb") as f:
        if encoding == "utf-16-le":
            f.write(b"\xff\xfe" + text_out.encode("utf-16-le"))
        elif encoding == "utf-8-sig":
            f.write(b"\xef\xbb\xbf" + text_out.encode("utf-8", errors="replace"))
        elif encoding == "utf-8":
            f.write(text_out.encode("utf-8", errors="replace"))
        else:
            f.write(text_out.encode("latin1", errors="replace"))


def parse_inf_sections(lines):
    """Parse INF lines into a lowercase section-name -> list of logical lines map."""
    sections = {}
    current = None
    for s in collapse_inf_continuations(lines):
        if s.startswith("[") and s.endswith("]"):
            current = s[1:-1].strip().lower()
            sections.setdefault(current, [])
        elif current is not None and s:
            sections[current].append(s)
    return sections


def filter_copyinf_tokens(rhs, dropped_targets_lower):
    """Filter dropped INF basenames from a CopyINF RHS; return (changed, kept_tokens)."""
    raw_toks = [t.strip() for t in rhs.split(",") if t.strip()]
    kept = [t for t in raw_toks if t.strip('"').lower() not in dropped_targets_lower]
    return len(kept) != len(raw_toks), kept


def compressed_variants(basename):
    """Return Windows cabinet compressed filename variants (e.g. foo.dl_, nvinfo.p_, nvinfo.pb_, nvidia-smi_)."""
    low = basename.lower()
    stem, ext = os.path.splitext(low)
    out = set()
    if len(ext) >= 3:
        out.add(stem + ext[:-1] + "_")
    if len(ext) >= 2:
        out.add(stem + ext + "_")
    elif not ext and stem:
        out.add(stem + "_")
    return out


_SDF_SUFFIX_MAP = {
    ".dl_": ".dll",
    ".ex_": ".exe",
    ".sy_": ".sys",
    ".da_": ".dat",
    ".bi_": ".bin",
    ".tx_": ".txt",
    ".xm_": ".xml",
    ".pb_": ".pb",
    ".cu_": ".cubin",
}


def add_sdf_decompressed_entries(sections, direct_out, by_stem):
    """Populate SourceDisksFiles target maps from already-parsed INF sections."""
    for sec_name, rows in sections.items():
        if not sec_name.startswith("sourcedisksfiles"):
            continue
        for row in rows:
            if "=" not in row:
                continue
            lhs = row.split("=", 1)[0].strip().strip('"')
            if not lhs:
                continue
            low = lhs.lower()
            tgt_stem, tgt_ext = os.path.splitext(low)
            if low.endswith("_") and (not tgt_ext or len(tgt_ext) >= 5):
                direct_out.setdefault(low, lhs[:-1])
            if tgt_stem:
                cands = by_stem.setdefault(tgt_stem, [])
                if lhs not in cands:
                    cands.append(lhs)


def collect_sdf_decompressed_map(driver_dir):
    """Collect SourceDisksFiles target names (and compressed aliases) for arbitrary .??_ catalog expansion."""
    direct_out = {}
    by_stem = {}
    if not os.path.isdir(driver_dir):
        return direct_out, by_stem
    for fn in sorted(os.listdir(driver_dir)):
        if not fn.lower().endswith(".inf"):
            continue
        try:
            lines, _ = read_inf_lines_auto(os.path.join(driver_dir, fn))
        except OSError:
            continue
        add_sdf_decompressed_entries(parse_inf_sections(lines), direct_out, by_stem)
    return direct_out, by_stem


def decompressed_name_for(fname, sdf_map=None):
    """Resolve decompressed filename for a compressed `.??_` / extensionless `_` payload."""
    low = fname.lower()
    if not (low.endswith("_") and len(low) >= 2):
        return None
    stem, ext = os.path.splitext(fname)
    low_ext = ext.lower()
    if isinstance(sdf_map, tuple) and len(sdf_map) == 2:
        direct_out, by_stem = sdf_map
        if low in direct_out:
            return direct_out[low]
        if not low_ext:
            plain_stem = stem[:-1]
            for tgt in by_stem.get(plain_stem.lower(), []):
                if tgt.lower() == plain_stem.lower():
                    return tgt
        else:
            ext_prefix = low_ext[:-1]
            for tgt in by_stem.get(stem.lower(), []):
                tgt_low = tgt.lower()
                tgt_ext = os.path.splitext(tgt_low)[1]
                if tgt_low != low and tgt_ext.startswith(ext_prefix):
                    return stem + os.path.splitext(tgt)[1]
    if low_ext in _SDF_SUFFIX_MAP:
        return stem + _SDF_SUFFIX_MAP[low_ext]
    return None


def extract_inf_catalog_file(all_sections, default=None):
    """Extract CatalogFile.NTamd64 (preferred) or generic CatalogFile* from parsed INF sections."""
    cat_amd64 = None
    cat_generic = None
    for row in all_sections.get("version", []):
        if "=" not in row:
            continue
        k, v = row.split("=", 1)
        kl = k.strip().lower()
        cat = v.strip().strip('"')
        if not cat:
            continue
        if kl == "catalogfile.ntamd64":
            cat_amd64 = cat
            break
        if kl.startswith("catalogfile") and cat_generic is None:
            cat_generic = cat
    return cat_amd64 or cat_generic or default


def collect_copyfiles_sections(all_sections):
    """Return lowercase CopyFiles section names referenced inside parsed INF sections (ignoring @file tokens)."""
    refs = set()
    for sec_lines in all_sections.values():
        for row in sec_lines:
            if "=" not in row:
                continue
            k, v = row.split("=", 1)
            if k.strip().lower() == "copyfiles":
                for tok in v.split(","):
                    t = tok.strip().strip('"').lower()
                    if t and not t.startswith("@"):
                        refs.add(t)
    return refs


def discover_amd64_device_tables(all_sections, require_present=True):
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
            if "ntamd64" in cand and (not require_present or cand in all_sections) and cand not in seen:
                discovered.append(cand)
                seen.add(cand)
    if discovered:
        return discovered
    return sorted(sec for sec in all_sections if sec.startswith("nvidia_devices.ntamd64"))
