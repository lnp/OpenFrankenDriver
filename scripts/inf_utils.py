"""Shared Windows INF parsing, encoding, and scrubbing helpers for OpenFrankenDriver."""

import re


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
    if raw.startswith(b"\xff\xfe") or (len(raw) >= 8 and raw[1] == 0 and raw[3] == 0):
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
