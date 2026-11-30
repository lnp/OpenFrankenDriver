"""Pack pre-sampled V12+ 82x38 ASCII/Braille cover grids into compact RLE binary `data/showcase_v12.bin`."""

import base64
import json
import os
import struct
import sys

MAGIC = b"OFD_V12\x02"


def encode_cells_rle(raw_bytes, cols, rows):
    n_cells = cols * rows
    if len(raw_bytes) != n_cells * 6:
        raise ValueError(f"Expected {n_cells * 6} bytes, got {len(raw_bytes)}")

    def is_empty(i):
        o = i * 6
        return raw_bytes[o] <= 17 and raw_bytes[o + 1] <= 21 and raw_bytes[o + 2] <= 24 and raw_bytes[o + 5] == 0

    out = bytearray()
    i = 0
    while i < n_cells:
        if is_empty(i):
            run = 1
            while i + run < n_cells and run < 128 and is_empty(i + run):
                run += 1
            out.append(run - 1)  # 0..127 -> 1..128 empty cells
            i += run
        else:
            run = 1
            while i + run < n_cells and run < 128 and not is_empty(i + run):
                run += 1
            out.append(128 + run - 1)  # 128..255 -> 1..128 literal 6-byte cells
            start = i * 6
            out.extend(raw_bytes[start : start + run * 6])
            i += run
    return bytes(out)


def _pack_str(out, s):
    b = (s or "").encode("utf-8")
    out.extend(struct.pack("<H", len(b)))
    out.extend(b)


def build_pack(v12_json_path, showcase_json_path, out_bin_path):
    with open(v12_json_path, "r", encoding="utf-8") as f:
        v12_items = json.load(f)
    with open(showcase_json_path, "r", encoding="utf-8") as f:
        meta_by_id = {item["id"]: item for item in json.load(f)}

    if not v12_items:
        raise RuntimeError("Empty v12 showcase JSON")
    cols = int(v12_items[0]["cols"])
    rows = int(v12_items[0]["rows"])

    out = bytearray(MAGIC)
    out.extend(struct.pack("<HBB", len(v12_items), cols, rows))

    for item in v12_items:
        cid = item["id"]
        if int(item["cols"]) != cols or int(item["rows"]) != rows:
            raise ValueError(f"Dimension mismatch for {cid}")
        m = meta_by_id.get(cid, {})
        raw = base64.b64decode(item["b64"])
        rle = encode_cells_rle(raw, cols, rows)

        _pack_str(out, cid)
        _pack_str(out, m.get("title") or item.get("title", ""))
        _pack_str(out, m.get("title_en") or "")
        _pack_str(out, m.get("quote") or item.get("quote", ""))
        _pack_str(out, m.get("quote_en") or "")
        _pack_str(out, m.get("author") or item.get("author", ""))
        _pack_str(out, m.get("author_en") or "")
        _pack_str(out, m.get("kind") or "classic")
        flags = 1 if m.get("pinned") else 0
        out.append(flags)
        out.extend(struct.pack("<I", len(rle)))
        out.extend(rle)

    with open(out_bin_path, "wb") as f:
        f.write(out)
    print(f"[+] Packed {len(v12_items)} V12+ covers ({cols}x{rows}) -> {out_bin_path} ({len(out)} bytes)")


if __name__ == "__main__":
    repo_dir = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    src_json = sys.argv[1] if len(sys.argv) > 1 else os.path.join(
        r"C:\Users\l\.gemini\antigravity\brain\6b3e0947-43d2-41ca-b525-eac991d5fa08\scratch",
        "v12_all17.json",
    )
    showcase_meta = os.path.join(repo_dir, "data", "games_showcase.json")
    out_bin = os.path.join(repo_dir, "data", "showcase_v12.bin")
    build_pack(src_json, showcase_meta, out_bin)
