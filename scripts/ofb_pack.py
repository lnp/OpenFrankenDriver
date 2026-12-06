"""OFB1 chunked Brotli archive packer and TOC inspector for OpenFrankenDriver."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import os
import shutil
import struct
import subprocess
import sys
import time
import zlib

try:
    import brotli as _brotli
except ImportError:
    _brotli = None

OFB1_MAGIC = b"OFB1"
OFB1_VERSION = 1
OFB1_HEADER_LEN = 24
DEFAULT_CHUNK_SIZE = 8 * 1024 * 1024
DEFAULT_BROTLI_QUALITY = 7

GROUP_BOOTSTRAP = 0
GROUP_CORE = 1
GROUP_PHYSX = 2
GROUP_VCPP = 3

CODEC_STORE = 0
CODEC_BROTLI = 1

BOOTSTRAP_REL_PATHS = frozenset({
    "setup.exe",
    "uninstaller.exe",
    "showcase/package_meta.json",
    "frankendriver/frankendriver.cer",
    "physx/physx_manifest.json",
})


def classify_group(rel_posix: str) -> int:
    """Assign extraction priority group (0=Bootstrap, 1=Core, 2=PhysX, 3=VCPP)."""
    low = rel_posix.replace("\\", "/").strip().lower()
    if low in BOOTSTRAP_REL_PATHS:
        return GROUP_BOOTSTRAP
    if low.startswith("physx/"):
        return GROUP_PHYSX
    if low.startswith("msvcrt/"):
        return GROUP_VCPP
    return GROUP_CORE


def collect_entries(src_dir: str):
    """Collect sorted relative directories and `(rel_posix, abs_path, size, group)` file tuples."""
    dirs = set()
    files = []
    for root, dnames, fnames in os.walk(src_dir):
        dnames.sort()
        fnames.sort()
        rel_root = os.path.relpath(root, src_dir).replace("\\", "/")
        if rel_root != ".":
            dirs.add(rel_root)
        for fn in fnames:
            full = os.path.join(root, fn)
            rel = fn if rel_root == "." else f"{rel_root}/{fn}"
            sz = os.path.getsize(full)
            grp = classify_group(rel)
            files.append((rel, full, sz, grp))
    files.sort(key=lambda item: (item[3], item[0].lower()))
    return sorted(dirs), files


def _compress_brotli_or_store(raw: bytes, quality: int):
    raw_len = len(raw)
    raw_crc = zlib.crc32(raw) & 0xFFFFFFFF
    if quality <= 0 or raw_len == 0 or _brotli is None:
        return raw, CODEC_STORE, raw_len, raw_crc
    comp = _brotli.compress(raw, quality=quality)
    if len(comp) + 64 < raw_len:
        return comp, CODEC_BROTLI, raw_len, raw_crc
    return raw, CODEC_STORE, raw_len, raw_crc


def _encode_str(buf: bytearray, s: str):
    b = s.encode("utf-8")
    if len(b) > 0xFFFF:
        raise ValueError(f"Path exceeds 65535 UTF-8 bytes: {s}")
    buf.extend(struct.pack("<H", len(b)))
    buf.extend(b)


def pack_ofb(src_dir: str, out_path: str, quality: int = DEFAULT_BROTLI_QUALITY, chunk_size: int = DEFAULT_CHUNK_SIZE, max_workers: int = 16, offline: bool = False):
    """Pack `src_dir` into an OFB1 chunked Brotli archive at `out_path` and return stats dict."""
    if quality > 0 and _brotli is None:
        uv_exe = shutil.which("uv")
        if uv_exe:
            cmd = [
                uv_exe,
                "run",
                *(["--offline"] if offline else []),
                "--with",
                "brotli",
                "python",
                os.path.abspath(__file__),
                src_dir,
                out_path,
                "--quality",
                str(quality),
                "--chunk-size",
                str(chunk_size),
                "--workers",
                str(max_workers),
            ]
            subprocess.run(cmd, check=True)
            return inspect_ofb(out_path)
        raise RuntimeError(
            "Python module 'brotli' is required to pack OFB1 archives (install via `pip install brotli` or install `uv`)."
        )

    t0 = time.perf_counter()
    dirs, files = collect_entries(src_dir)

    raw_chunks = []  # (group, bytes, [(file_id, file_off, chunk_off, len)])
    for grp in (GROUP_BOOTSTRAP, GROUP_CORE, GROUP_PHYSX, GROUP_VCPP):
        cur_buf = bytearray()
        cur_slices = []

        def flush_grp(g=grp):
            nonlocal cur_buf, cur_slices
            if cur_slices or cur_buf:
                raw_chunks.append((g, bytes(cur_buf), cur_slices))
                cur_buf = bytearray()
                cur_slices = []

        for fid, (_, full, sz, fg) in enumerate(files):
            if fg != grp or sz == 0:
                continue
            with open(full, "rb") as f:
                data = f.read()
            pos = 0
            while pos < sz:
                space = chunk_size - len(cur_buf)
                if space == 0:
                    flush_grp()
                    space = chunk_size
                take = min(space, sz - pos)
                coff = len(cur_buf)
                cur_buf.extend(data[pos : pos + take])
                cur_slices.append((fid, pos, coff, take))
                pos += take
                if len(cur_buf) >= chunk_size:
                    flush_grp()
        flush_grp()

    def _work(item):
        idx, (grp, raw, slices) = item
        comp, codec, ulen, raw_crc = _compress_brotli_or_store(raw, quality=quality)
        return idx, grp, comp, codec, ulen, raw_crc, slices

    compressed = [None] * len(raw_chunks)
    if len(raw_chunks) <= 1 or max_workers <= 1:
        for item in enumerate(raw_chunks):
            res = _work(item)
            compressed[res[0]] = res[1:]
    else:
        with ThreadPoolExecutor(max_workers=min(max_workers, len(raw_chunks))) as ex:
            for res in ex.map(_work, enumerate(raw_chunks)):
                compressed[res[0]] = res[1:]

    toc = bytearray()
    toc.extend(struct.pack("<I", len(dirs)))
    for d in dirs:
        _encode_str(toc, d)

    toc.extend(struct.pack("<I", len(files)))
    for rel, _, sz, grp in files:
        _encode_str(toc, rel)
        toc.extend(struct.pack("<QB", sz, grp))

    toc.extend(struct.pack("<I", len(compressed)))
    offset = 0
    for grp, comp, codec, ulen, raw_crc, slices in compressed:
        clen = len(comp)
        toc.extend(struct.pack("<QIIIBBI", offset, clen, ulen, raw_crc, codec, grp, len(slices)))
        for fid, foff, coff, slen in slices:
            toc.extend(struct.pack("<IQII", fid, foff, coff, slen))
        offset += clen

    toc_bytes = bytes(toc)
    toc_crc = zlib.crc32(toc_bytes) & 0xFFFFFFFF
    total_len = OFB1_HEADER_LEN + len(toc_bytes) + offset

    os.makedirs(os.path.dirname(os.path.abspath(out_path)), exist_ok=True)
    with open(out_path, "wb") as fout:
        fout.write(struct.pack("<4sIIIQ", OFB1_MAGIC, OFB1_VERSION, toc_crc, len(toc_bytes), total_len))
        fout.write(toc_bytes)
        for _, comp, *_ in compressed:
            fout.write(comp)

    elapsed = time.perf_counter() - t0
    sz_mb = os.path.getsize(out_path) / (1024 * 1024)
    print(f"[+] Packed OFB1 archive (Brotli q={quality}, {len(compressed)} chunks): {sz_mb:.1f} MiB in {elapsed:.1f}s")
    return inspect_ofb(out_path)


def inspect_ofb(file_path: str, offset: int = 0) -> dict:
    """Parse and CRC-verify an OFB1 archive at `offset`, returning TOC summary."""
    with open(file_path, "rb") as f:
        f.seek(offset)
        hdr = f.read(OFB1_HEADER_LEN)
        if len(hdr) != OFB1_HEADER_LEN:
            raise RuntimeError(f"Truncated OFB1 header in {file_path} at offset {offset}")
        magic, ver, toc_crc, toc_len, total_len = struct.unpack("<4sIIIQ", hdr)
        if magic != OFB1_MAGIC or ver != OFB1_VERSION:
            raise RuntimeError(f"Invalid OFB1 header magic/version in {file_path}: {magic!r} v{ver}")
        toc_bytes = f.read(toc_len)
        if len(toc_bytes) != toc_len:
            raise RuntimeError(f"Truncated OFB1 TOC in {file_path}")
        actual_crc = zlib.crc32(toc_bytes) & 0xFFFFFFFF
        if actual_crc != toc_crc:
            raise RuntimeError(f"OFB1 TOC CRC32 mismatch in {file_path}: {actual_crc:08x} != {toc_crc:08x}")

    pos = 0

    def _ru16():
        nonlocal pos
        v = struct.unpack_from("<H", toc_bytes, pos)[0]
        pos += 2
        return v

    def _ru32():
        nonlocal pos
        v = struct.unpack_from("<I", toc_bytes, pos)[0]
        pos += 4
        return v

    def _ru64():
        nonlocal pos
        v = struct.unpack_from("<Q", toc_bytes, pos)[0]
        pos += 8
        return v

    def _rstr():
        nonlocal pos
        n = _ru16()
        s = toc_bytes[pos : pos + n].decode("utf-8")
        pos += n
        return s

    dir_count = _ru32()
    dirs = [_rstr() for _ in range(dir_count)]
    file_count = _ru32()
    files = []
    for _ in range(file_count):
        rel = _rstr()
        sz = _ru64()
        grp = toc_bytes[pos]
        pos += 1
        files.append({"path": rel, "size": sz, "group": grp})

    chunk_count = _ru32()
    chunks = []
    for _ in range(chunk_count):
        off, clen, ulen, raw_crc, codec, grp, sc = struct.unpack_from("<QIIIBBI", toc_bytes, pos)
        pos += 26
        pos += sc * 20
        chunks.append({"offset": off, "clen": clen, "ulen": ulen, "crc32": raw_crc, "codec": codec, "group": grp, "slices": sc})

    return {
        "version": ver,
        "total_len": total_len,
        "dirs": dirs,
        "files": files,
        "chunks": chunks,
        "paths_lower": {fe["path"].lower() for fe in files},
    }


def main(argv=None):
    p = argparse.ArgumentParser(description="Pack directory into OFB1 chunked Brotli archive")
    p.add_argument("src_dir")
    p.add_argument("out_ofb")
    p.add_argument("--quality", type=int, default=DEFAULT_BROTLI_QUALITY)
    p.add_argument("--chunk-size", type=int, default=DEFAULT_CHUNK_SIZE)
    p.add_argument("--workers", type=int, default=16)
    p.add_argument("--offline", action="store_true")
    args = p.parse_args(argv)
    pack_ofb(args.src_dir, args.out_ofb, quality=args.quality, chunk_size=args.chunk_size, max_workers=args.workers, offline=args.offline)


if __name__ == "__main__":
    main()
