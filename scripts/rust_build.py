"""Rust binary compilation & content-hash engine caching (`setup.exe`, `sfx_stub.exe`)."""

import hashlib
import os
import shutil
import subprocess

import signing

_HASH_EXTS = (".rs", ".toml", ".lock", ".rc", ".ico", ".manifest")


def compute_engine_source_hash(repo_dir):
    """Compute deterministic SHA-256 over Rust workspace sources + baked V12+ asset (excluding target/)."""
    h = hashlib.sha256()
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

    cfg = (
        ";!@OFD@!1\r\n"
        f"version={ver_str}\r\n"
        f"install_dir=%SystemDrive%\\NVIDIA\\OpenFrankenDriver\\{ver_str}\r\n"
        ";!@OFD_END@!\r\n"
    ).encode("utf-8")
    print(f"[+] Pure Rust SFX stub ready: PE={len(clean_pe)} bytes, Config={len(cfg)} bytes")
    return clean_pe + cfg
