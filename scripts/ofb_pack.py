"""OFB1 chunked Brotli archive packer and TOC inspector for OpenFrankenDriver."""

import argparse
from collections import deque
from concurrent.futures import ThreadPoolExecutor
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import zlib

try:
    import brotli as _brotli
except ImportError:
    _brotli = None

OFB1_MAGIC = b"OFB1"
OFB1_VERSION = 1
OFB1_HEADER_LEN = 24
DEFAULT_CHUNK_SIZE = 32 * 1024 * 1024
DEFAULT_BROTLI_QUALITY = 7
DEFAULT_BROTLI_LGWIN = 24

GROUP_BOOTSTRAP = 0
GROUP_CORE = 1
GROUP_PHYSX = 2
GROUP_VCPP = 3

CODEC_STORE = 0
CODEC_BROTLI = 1

BOOTSTRAP_REL_PATHS = frozenset({
    "showcase/package_meta.json",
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


def _compress_brotli_or_store(raw: bytes, quality: int, lgwin: int = DEFAULT_BROTLI_LGWIN):
    raw_len = len(raw)
    raw_crc = zlib.crc32(raw) & 0xFFFFFFFF
    if quality <= 0 or raw_len == 0 or _brotli is None:
        return raw, CODEC_STORE, raw_len, raw_crc
    comp = _brotli.compress(raw, quality=quality, lgwin=lgwin)
    if len(comp) + 64 < raw_len:
        return comp, CODEC_BROTLI, raw_len, raw_crc
    return raw, CODEC_STORE, raw_len, raw_crc


def _encode_str(buf: bytearray, s: str):
    b = s.encode("utf-8")
    if len(b) > 0xFFFF:
        raise ValueError(f"Path exceeds 65535 UTF-8 bytes: {s}")
    buf.extend(struct.pack("<H", len(b)))
    buf.extend(b)


def pack_ofb(
    src_dir: str,
    out_path: str,
    quality: int = DEFAULT_BROTLI_QUALITY,
    chunk_size: int = DEFAULT_CHUNK_SIZE,
    max_workers: int = 16,
    offline: bool = False,
    prefix_bytes: bytes = b"",
):
    """Pack `src_dir` into an OFB1 chunked Brotli archive (optionally preceded by `prefix_bytes`) and return stats dict."""
    if chunk_size <= 0 or chunk_size > 64 * 1024 * 1024:
        raise ValueError(f"chunk_size must be in 1..67108864 bytes, got {chunk_size}")
    if quality > 0 and _brotli is None:
        uv_exe = shutil.which("uv")
        if uv_exe:
            prefix_tmp = None
            try:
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
                if prefix_bytes:
                    out_dir = os.path.dirname(os.path.abspath(out_path))
                    os.makedirs(out_dir, exist_ok=True)
                    fd, prefix_tmp = tempfile.mkstemp(dir=out_dir, prefix="ofd_stub_")
                    with os.fdopen(fd, "wb") as pf:
                        pf.write(prefix_bytes)
                    cmd.extend(["--prefix-file", prefix_tmp])
                subprocess.run(cmd, check=True)
                return inspect_ofb(out_path, offset=len(prefix_bytes))
            finally:
                if prefix_tmp and os.path.isfile(prefix_tmp):
                    try:
                        os.remove(prefix_tmp)
                    except OSError:
                        pass
        raise RuntimeError(
            "Python module 'brotli' is required to pack OFB1 archives (install via `pip install brotli` or install `uv`)."
        )

    t0 = time.perf_counter()
    dirs, files = collect_entries(src_dir)

    def _iter_raw_chunks():
        idx = 0
        for grp in (GROUP_BOOTSTRAP, GROUP_CORE, GROUP_PHYSX, GROUP_VCPP):
            cur_buf = bytearray()
            cur_slices = []

            for fid, (_, full, sz, fg) in enumerate(files):
                if fg != grp or sz == 0:
                    continue
                pos = 0
                with open(full, "rb") as f:
                    while pos < sz:
                        space = chunk_size - len(cur_buf)
                        if space == 0:
                            yield idx, grp, bytes(cur_buf), cur_slices
                            idx += 1
                            cur_buf = bytearray()
                            cur_slices = []
                            space = chunk_size
                        block = f.read(min(space, sz - pos))
                        if not block:
                            break
                        coff = len(cur_buf)
                        cur_buf.extend(block)
                        take = len(block)
                        cur_slices.append((fid, pos, coff, take))
                        pos += take
                        if len(cur_buf) >= chunk_size:
                            yield idx, grp, bytes(cur_buf), cur_slices
                            idx += 1
                            cur_buf = bytearray()
                            cur_slices = []
            if cur_slices or cur_buf:
                yield idx, grp, bytes(cur_buf), cur_slices
                idx += 1

    def _work(item):
        idx, grp, raw, slices = item
        comp, codec, ulen, raw_crc = _compress_brotli_or_store(raw, quality=quality)
        return idx, grp, comp, codec, ulen, raw_crc, slices

    # Bound in-flight chunks & spill compressed blocks to temp file so peak RAM stays ~250 MiB.
    chunk_meta = {}
    out_dir = os.path.dirname(os.path.abspath(out_path))
    os.makedirs(out_dir, exist_ok=True)
    with tempfile.TemporaryFile(dir=out_dir, prefix="ofd_pack_") as tmp_data:
        if max_workers <= 1:
            for item in _iter_raw_chunks():
                idx, grp, comp, codec, ulen, raw_crc, slices = _work(item)
                tmp_data.write(comp)
                chunk_meta[idx] = (grp, len(comp), ulen, raw_crc, codec, slices)
        else:
            max_in_flight = max(2, max_workers * 2)
            with ThreadPoolExecutor(max_workers=max_workers) as ex:
                pending = deque()
                chunk_iter = iter(_iter_raw_chunks())
                exhausted = False
                while not exhausted or pending:
                    while not exhausted and len(pending) < max_in_flight:
                        try:
                            item = next(chunk_iter)
                        except StopIteration:
                            exhausted = True
                            break
                        pending.append(ex.submit(_work, item))
                    if pending:
                        idx, grp, comp, codec, ulen, raw_crc, slices = pending.popleft().result()
                        tmp_data.write(comp)
                        chunk_meta[idx] = (grp, len(comp), ulen, raw_crc, codec, slices)

        toc = bytearray()
        toc.extend(struct.pack("<I", len(dirs)))
        for d in dirs:
            _encode_str(toc, d)

        toc.extend(struct.pack("<I", len(files)))
        file_entries = []
        for rel, _, sz, grp in files:
            _encode_str(toc, rel)
            toc.extend(struct.pack("<QB", sz, grp))
            file_entries.append({"path": rel, "size": sz, "group": grp})

        chunk_count = len(chunk_meta)
        toc.extend(struct.pack("<I", chunk_count))
        chunk_entries = []
        offset = 0
        for idx in range(chunk_count):
            grp, clen, ulen, raw_crc, codec, slices = chunk_meta[idx]
            toc.extend(struct.pack("<QIIIBBI", offset, clen, ulen, raw_crc, codec, grp, len(slices)))
            for fid, foff, coff, slen in slices:
                toc.extend(struct.pack("<IQII", fid, foff, coff, slen))
            chunk_entries.append({
                "offset": offset,
                "clen": clen,
                "ulen": ulen,
                "crc32": raw_crc,
                "codec": codec,
                "group": grp,
                "slices": len(slices),
            })
            offset += clen

        toc_bytes = bytes(toc)
        toc_crc = zlib.crc32(toc_bytes) & 0xFFFFFFFF
        total_len = OFB1_HEADER_LEN + len(toc_bytes) + offset

        with open(out_path, "wb") as fout:
            if prefix_bytes:
                fout.write(prefix_bytes)
            fout.write(struct.pack("<4sIIIQ", OFB1_MAGIC, OFB1_VERSION, toc_crc, len(toc_bytes), total_len))
            fout.write(toc_bytes)
            tmp_data.seek(0)
            shutil.copyfileobj(tmp_data, fout, length=4 * 1024 * 1024)

    elapsed = time.perf_counter() - t0
    sz_mb = os.path.getsize(out_path) / (1024 * 1024)
    print(f"[+] Packed OFB1 archive (Brotli q={quality}, {chunk_count} chunks): {sz_mb:.1f} MiB in {elapsed:.1f}s")
    return {
        "version": OFB1_VERSION,
        "total_len": total_len,
        "dirs": dirs,
        "files": file_entries,
        "chunks": chunk_entries,
        "paths_lower": {fe["path"].lower() for fe in file_entries},
    }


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
    p.add_argument("--prefix-file")
    args = p.parse_args(argv)
    prefix = b""
    if args.prefix_file:
        with open(args.prefix_file, "rb") as pf:
            prefix = pf.read()
    pack_ofb(
        args.src_dir,
        args.out_ofb,
        quality=args.quality,
        chunk_size=args.chunk_size,
        max_workers=args.workers,
        offline=args.offline,
        prefix_bytes=prefix,
    )


if __name__ == "__main__":
    main()
