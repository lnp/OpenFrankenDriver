"""Rust binary compilation & content-hash engine caching (`setup.exe`, `sfx_stub.exe`)."""

import hashlib
import os
import shutil
import struct
import subprocess

import signing

_HASH_EXTS = (".rs", ".toml", ".lock", ".rc", ".ico", ".manifest")
_RUSTC_VER_CACHE = None


def _get_rustc_version():
    global _RUSTC_VER_CACHE
    if _RUSTC_VER_CACHE is None:
        try:
            _RUSTC_VER_CACHE = subprocess.run(
                ["rustc", "-V"], capture_output=True, text=True, timeout=5
            ).stdout.strip()
        except Exception:
            _RUSTC_VER_CACHE = ""
    return _RUSTC_VER_CACHE


def compute_engine_source_hash(repo_dir):
    """Compute deterministic SHA-256 over Rust toolchain/flags, workspace sources, and baked V12+ asset."""
    h = hashlib.sha256()
    h.update(
        f"rustc={_get_rustc_version()}|rustflags={os.environ.get('RUSTFLAGS', '').strip()}\x00".encode("utf-8")
    )
    src_root = os.path.join(repo_dir, "src")
    files = []
    if os.path.isdir(src_root):
        for root, dirs, names in os.walk(src_root):
            dirs[:] = sorted(d for d in dirs if d.lower() != "target")
            for fn in sorted(names):
                if fn.lower().endswith(_HASH_EXTS):
                    files.append(os.path.join(root, fn))
    v12_pack = os.path.join(repo_dir, "data", "showcase_v12.bin")
    if os.path.isfile(v12_pack):
        files.append(v12_pack)

    for path in sorted(files):
        rel = os.path.relpath(path, repo_dir).replace("\\", "/")
        h.update(rel.encode("utf-8"))
        h.update(b"\x00")
        with open(path, "rb") as f:
            for chunk in iter(lambda: f.read(65536), b""):
                h.update(chunk)
    return h.hexdigest()[:16]


def _build_rust_binary(repo_dir, package, exe_name, crate_subdir, offline=False):
    """Compile a Rust binary from the workspace (or standalone crate fallback) with static CRT."""
    ws_root = os.path.join(repo_dir, "src")
    ws_manifest = os.path.join(ws_root, "Cargo.toml")
    crate_dir = os.path.join(ws_root, crate_subdir)
    crate_manifest = os.path.join(crate_dir, "Cargo.toml")

    if os.path.isfile(ws_manifest):
        cwd = ws_root
        cmd = ["cargo", "build", "--release", "-p", package]
        candidates = [
            os.path.join(ws_root, "target", "release", exe_name),
            os.path.join(crate_dir, "target", "release", exe_name),
        ]
    elif os.path.isfile(crate_manifest):
        cwd = crate_dir
        cmd = ["cargo", "build", "--release"]
        candidates = [os.path.join(crate_dir, "target", "release", exe_name)]
    else:
        raise RuntimeError(f"Rust Cargo.toml missing: {crate_manifest}")

    if offline:
        cmd.append("--offline")

    print(f"[*] Building {package} ({' '.join(cmd)}, static CRT)...")
    env = os.environ.copy()
    cur_rustflags = env.get("RUSTFLAGS", "").strip()
    if cur_rustflags and "+crt-static" not in cur_rustflags:
        env["RUSTFLAGS"] = f"{cur_rustflags} -C target-feature=+crt-static"
    custom_target = env.get("CARGO_TARGET_DIR")
    if custom_target:
        resolved_target = custom_target if os.path.isabs(custom_target) else os.path.join(cwd, custom_target)
        candidates.insert(0, os.path.join(resolved_target, "release", exe_name))

    subprocess.run(cmd, cwd=cwd, env=env, check=True)
    for path in candidates:
        if os.path.isfile(path):
            return path
    raise RuntimeError(f"Compiled {exe_name} not found in any expected target dir: {candidates}")


def _prune_old_engine_caches(cache_dir, current_hash, keep_max=3):
    """Keep the most recent `keep_max` engine hash folders so build_cache stays bounded."""
    engine_root = os.path.join(cache_dir, "engine")
    if not os.path.isdir(engine_root):
        return
    entries = []
    for name in os.listdir(engine_root):
        full = os.path.join(engine_root, name)
        if name == current_hash or not os.path.isdir(full):
            continue
        try:
            entries.append((os.path.getmtime(full), full))
        except OSError:
            pass
    entries.sort(reverse=True)
    for _, old_dir in entries[max(0, keep_max - 1):]:
        shutil.rmtree(old_dir, ignore_errors=True)


def is_engine_cached(repo_dir, cache_dir=None):
    """Return True when both setup.exe and sfx_stub.exe exist in build_cache/engine/<src_hash>/."""
    resolved_cache = os.path.abspath(cache_dir) if cache_dir else os.path.join(repo_dir, "build_cache")
    src_hash = compute_engine_source_hash(repo_dir)
    engine_dir = os.path.join(resolved_cache, "engine", src_hash)
    return all(
        os.path.isfile(os.path.join(engine_dir, name)) and os.path.getsize(os.path.join(engine_dir, name)) > 0
        for name in ("setup.exe", "sfx_stub.exe")
    )


def resolve_rust_binary(
    repo_dir,
    package,
    exe_name,
    crate_subdir,
    cache_dir=None,
    offline=False,
    prebuilt_engine_dir=None,
    rebuild_engine=False,
):
    """Return prebuilt or content-hashed cached engine binary, building with Cargo only when needed."""
    if prebuilt_engine_dir:
        cand = os.path.join(prebuilt_engine_dir, exe_name)
        if not os.path.isfile(cand):
            raise RuntimeError(f"--prebuilt-engine missing {exe_name}: {cand}")
        print(f"[+] Using prebuilt {exe_name}: {cand}")
        return cand

    cache_path = None
    src_hash = None
    if cache_dir:
        src_hash = compute_engine_source_hash(repo_dir)
        engine_dir = os.path.join(cache_dir, "engine", src_hash)
        cache_path = os.path.join(engine_dir, exe_name)
        if not rebuild_engine and os.path.isfile(cache_path) and os.path.getsize(cache_path) > 0:
            print(f"[+] Reusing cached Rust {exe_name} (src_hash={src_hash}): {cache_path}")
            return cache_path

    built = _build_rust_binary(repo_dir, package, exe_name, crate_subdir, offline=offline)
    if cache_path:
        os.makedirs(os.path.dirname(cache_path), exist_ok=True)
        tmp = f"{cache_path}.{os.getpid()}.tmp"
        shutil.copy2(built, tmp)
        os.replace(tmp, cache_path)
        _prune_old_engine_caches(cache_dir, src_hash)
    return built


def build_and_install_rust_setup(
    repo_dir,
    unpack_dir,
    signtool,
    pfx_path,
    pfx_pass,
    timestamp_url,
    offline=False,
    cache_dir=None,
    prebuilt_engine_dir=None,
    rebuild_engine=False,
):
    """Resolve/compile setup.exe, sign it, and place it into unpack_dir."""
    built_exe = resolve_rust_binary(
        repo_dir,
        "open_franken_setup",
        "setup.exe",
        "setup_rust",
        cache_dir=cache_dir,
        offline=offline,
        prebuilt_engine_dir=prebuilt_engine_dir,
        rebuild_engine=rebuild_engine,
    )
    dst_exe = os.path.join(unpack_dir, "setup.exe")
    shutil.copy2(built_exe, dst_exe)

    print("[*] Signing native setup.exe..." if offline else "[*] Signing native setup.exe with RFC3161 timestamp...")
    signing.sign_with_timestamp(signtool, pfx_path, pfx_pass, dst_exe, timestamp_url, offline=offline)


def _pe_has_authenticode_sig(pe_bytes):
    if len(pe_bytes) < 0x40 or pe_bytes[:2] != b"MZ":
        return False
    pe_off = struct.unpack_from("<I", pe_bytes, 0x3C)[0]
    if pe_off + 24 > len(pe_bytes) or pe_bytes[pe_off : pe_off + 4] != b"PE\x00\x00":
        return False
    opt_off = pe_off + 24
    opt_sz = struct.unpack_from("<H", pe_bytes, pe_off + 20)[0]
    if opt_off + 2 > len(pe_bytes):
        return False
    magic = struct.unpack_from("<H", pe_bytes, opt_off)[0]
    dd_rel = 112 if magic == 0x20B else 96 if magic == 0x10B else -1
    if dd_rel < 0 or opt_sz < dd_rel + 40 or opt_off + dd_rel + 40 > len(pe_bytes):
        return False
    sec_rva, sec_sz = struct.unpack_from("<II", pe_bytes, opt_off + dd_rel + 4 * 8)
    return sec_rva != 0 or sec_sz != 0


def build_rust_sfx_stub(
    repo_dir,
    ver_str,
    offline=False,
    cache_dir=None,
    prebuilt_engine_dir=None,
    rebuild_engine=False,
):
    """Resolve/compile open_franken_sfx in release mode and append OFD metadata."""
    built_exe = resolve_rust_binary(
        repo_dir,
        "open_franken_sfx",
        "sfx_stub.exe",
        "sfx_rust",
        cache_dir=cache_dir,
        offline=offline,
        prebuilt_engine_dir=prebuilt_engine_dir,
        rebuild_engine=rebuild_engine,
    )
    with open(built_exe, "rb") as f:
        clean_pe = f.read()
    if _pe_has_authenticode_sig(clean_pe):
        raise RuntimeError(
            f"sfx_stub.exe already contains an Authenticode signature ({built_exe}); "
            "pass an unsigned sfx_stub.exe before attaching the 7z SFX overlay."
        )

    cfg = (
        ";!@OFD@!1\r\n"
        f"version={ver_str}\r\n"
        f"install_dir=%SystemDrive%\\NVIDIA\\OpenFrankenDriver\\{ver_str}\r\n"
        ";!@OFD_END@!\r\n"
    ).encode("utf-8")
    print(f"[+] Pure Rust SFX stub ready: PE={len(clean_pe)} bytes, Config={len(cfg)} bytes")
    return clean_pe + cfg


def _find_pe_end(head):
    """Compute byte offset where PE sections end (matching sfx_meta::find_pe_end)."""
    if len(head) < 0x40 or head[:2] != b"MZ":
        raise RuntimeError("Invalid PE MZ header")
    e_lfanew = struct.unpack_from("<I", head, 0x3C)[0]
    if e_lfanew + 24 > len(head) or head[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
        raise RuntimeError("Invalid PE NT header")
    num_sec = struct.unpack_from("<H", head, e_lfanew + 6)[0]
    opt_sz = struct.unpack_from("<H", head, e_lfanew + 20)[0]
    sec_tbl = e_lfanew + 24 + opt_sz
    sec_end = sec_tbl + num_sec * 40
    if sec_end > len(head):
        raise RuntimeError("PE section table exceeds header buffer")
    max_raw = sec_end
    for i in range(num_sec):
        off = sec_tbl + i * 40
        _, _, _, raw_sz, raw_ptr = struct.unpack_from("<8sIIII", head, off)
        if raw_ptr > 0:
            max_raw = max(max_raw, raw_ptr + raw_sz)
    return max_raw


def verify_sfx_overlay_structure(exe_path):
    """Pure-Python PE-overlay structural verification of ;!@OFD@!1 block + 7z header (ignores .rdata)."""
    head_limit = 16 * 1024 * 1024
    with open(exe_path, "rb") as f:
        data = f.read(head_limit)
    pe_end = _find_pe_end(data)
    overlay = data[pe_end:]
    start = overlay.find(b";!@OFD@!1")
    end = overlay.find(b";!@OFD_END@!", max(0, start))
    if start < 0 or end <= start:
        raise RuntimeError(f"Missing ;!@OFD@!1 ... ;!@OFD_END@! overlay block after pe_end={pe_end} in {exe_path}")
    meta_txt = overlay[start:end].decode("utf-8", errors="replace")
    if "version=" not in meta_txt or "install_dir=" not in meta_txt:
        raise RuntimeError(f"Incomplete ;!@OFD@!1 overlay metadata in {exe_path}: {meta_txt!r}")
    seven_rel = overlay.find(b"7z\xbc\xaf'\x1c", end)
    if seven_rel < 0:
        raise RuntimeError(f"Missing 7z signature after ;!@OFD_END@! in {exe_path}")
    return {"meta": meta_txt, "pe_end": pe_end, "archive_offset": pe_end + seven_rel}
