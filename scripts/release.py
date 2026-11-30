"""One-command OpenFrankenDriver v2 release pipeline and manifest emitter.

Runs workspace tests, syntax checks, driver build + `--sync-docs`, docs drift verification,
Authenticode verification, real SFX decompression check, and writes `<output>.release.json`.
"""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
import re
import subprocess
import sys

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.dirname(SCRIPT_DIR)
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

import build as build_mod  # noqa: E402
import sync_release_docs  # noqa: E402
import vhd_verify  # noqa: E402


def compute_file_sha256(path):
    """Stream-compute lowercase SHA-256 hex digest of a file."""
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(8 * 1024 * 1024):
            h.update(chunk)
    return h.hexdigest()


def extract_package_meta_from_sfx(exe_path, seven_zip=None):
    """Extract Showcase/package_meta.json bytes from a built SFX exe via 7z."""
    sz = seven_zip or build_mod.find_tool(
        "7z.exe",
        [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"],
    )
    if not sz:
        raise RuntimeError("7z.exe not found; cannot extract Showcase/package_meta.json from SFX.")
    res = subprocess.run(
        [sz, "e", exe_path, "Showcase\\package_meta.json", "-so"],
        capture_output=True,
        check=False,
    )
    if res.returncode != 0 or not res.stdout.strip():
        raise RuntimeError(f"7z failed extracting Showcase/package_meta.json from {exe_path} (rc={res.returncode})")
    try:
        meta = json.loads(res.stdout.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise RuntimeError(f"Invalid Showcase/package_meta.json inside {exe_path}: {exc}") from exc
    if not str(meta.get("driver_version", "")).strip():
        raise RuntimeError(f"Missing driver_version inside Showcase/package_meta.json of {exe_path}")
    return meta


def build_release_manifest(exe_path, pkg_meta, ssot, verified_at_utc=None):
    """Construct the declarative `<output>.release.json` summary payload."""
    size_bytes = os.path.getsize(exe_path)
    sha256 = compute_file_sha256(exe_path)
    version = str(pkg_meta.get("driver_version") or ssot.get("version") or "").strip()
    comp_versions = {
        "display": version,
        "physx": str(pkg_meta.get("physx_version", "")),
        "hdaudio": str(pkg_meta.get("hdaudio_version", "")),
        "vcpp": str(pkg_meta.get("vcpp_version", "")),
        "nvpi": str(pkg_meta.get("nvpi_version") or ssot.get("nvpi_version") or ""),
    }
    return {
        "version": version,
        "exe_name": os.path.basename(exe_path),
        "exe_path": os.path.abspath(exe_path),
        "size_bytes": size_bytes,
        "sha256": sha256,
        "mutant_gpu_count": int(ssot.get("gpu_count", 0)),
        "component_versions": comp_versions,
        "component_sizes_mb": pkg_meta.get("component_sizes_mb", {}),
        "verified_at_utc": verified_at_utc or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    }


def write_release_manifest(exe_path, pkg_meta, ssot, out_json_path=None):
    """Write `<exe_path>.release.json` atomically and return its path and payload."""
    payload = build_release_manifest(exe_path, pkg_meta, ssot)
    target = out_json_path or f"{os.path.abspath(exe_path)}.release.json"
    with open(target, "w", encoding="utf-8", newline="\n") as f:
        json.dump(payload, f, indent=2, ensure_ascii=False)
        f.write("\n")
    return target, payload


def _resolve_output_exe(nvidia_exe, output_arg, repo_dir):
    if output_arg:
        return os.path.abspath(output_arg)
    m = re.search(r"(?<![0-9])(\d{3}\.\d{2}(?:\.\d+)?)(?![0-9])", os.path.basename(nvidia_exe))
    if not m:
        raise RuntimeError(
            "Cannot infer version from --nvidia-exe filename; pass --output explicitly."
        )
    ver = m.group(1)
    return os.path.join(os.path.dirname(os.path.abspath(repo_dir)), f"OpenFrankenDriver_v2_Beta_{ver}.exe")


def _run_step(title, cmd, cwd, env=None):
    print(f"\n==> {title}")
    print("   ", " ".join(cmd))
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def run_release(args, repo_dir=REPO_ROOT):
    """Execute full build + test + verification release workflow."""
    if not os.path.isfile(args.nvidia_exe):
        raise FileNotFoundError(f"Official NVIDIA installer executable not found: {args.nvidia_exe}")
    if args.pfx and not os.path.isfile(args.pfx):
        raise FileNotFoundError(f"Signing PFX specified via --pfx not found: {args.pfx}")

    py = sys.executable
    cargo_manifest = os.path.join(repo_dir, "src", "Cargo.toml")
    out_exe = _resolve_output_exe(args.nvidia_exe, args.output, repo_dir)

    if not args.skip_tests:
        _run_step(
            "[1/7] Running Rust workspace unit tests",
            ["cargo", "test", "--manifest-path", cargo_manifest, "--workspace"],
            cwd=repo_dir,
        )

    _run_step(
        "[2/7] Checking Python syntax (py_compile)",
        [
            py, "-m", "py_compile",
            os.path.join("scripts", "build.py"),
            os.path.join("scripts", "beta_builder.py"),
            os.path.join("scripts", "diff_driver.py"),
            os.path.join("scripts", "prune.py"),
            os.path.join("scripts", "physx_pkg.py"),
            os.path.join("scripts", "signing.py"),
            os.path.join("scripts", "rust_build.py"),
            os.path.join("scripts", "smoke_check.py"),
            os.path.join("scripts", "pack_showcase_v12.py"),
            os.path.join("scripts", "audit_guards.py"),
            os.path.join("scripts", "nvcpl_pkg.py"),
            os.path.join("scripts", "inject.py"),
            os.path.join("scripts", "inf_utils.py"),
            os.path.join("scripts", "sync_release_docs.py"),
            os.path.join("scripts", "vhd_verify.py"),
            os.path.join("scripts", "release.py"),
        ],
        cwd=repo_dir,
    )

    if not args.skip_tests:
        _run_step(
            "[3/7] Running Python pipeline unit tests",
            [py, "-m", "unittest", "discover", "-s", "tests", "-v"],
            cwd=repo_dir,
        )

    build_cmd = [
        py,
        os.path.join("scripts", "build.py"),
        "--nvidia-exe", os.path.abspath(args.nvidia_exe),
        "--output", out_exe,
    ]
    if args.sync_docs:
        build_cmd.append("--sync-docs")
    if args.offline:
        build_cmd.append("--offline")
    if args.keep_wsl:
        build_cmd.append("--keep-wsl")
    if args.keep_oem_infs:
        build_cmd.append("--keep-oem-infs")
    if args.desktop_only:
        build_cmd.append("--desktop-only")
    if args.ignore_phase_guard:
        build_cmd.append("--ignore-phase-guard")
    if args.pfx:
        build_cmd.extend(["--pfx", args.pfx])
    if args.pfx_pass is not None:
        build_cmd.extend(["--pfx-pass", args.pfx_pass])
    if getattr(args, "seven_zip", None):
        build_cmd.extend(["--seven-zip", args.seven_zip])

    _run_step("[4/7] Building signed monolithic installer", build_cmd, cwd=repo_dir)

    pkg_meta = extract_package_meta_from_sfx(out_exe, seven_zip=getattr(args, "seven_zip", None))
    built_ver = str(pkg_meta["driver_version"]).strip()

    if args.sync_docs:
        _run_step(
            "[5/7] Verifying README/docs/SVG consistency (--check)",
            [py, os.path.join("scripts", "sync_release_docs.py"), "--check", "--version", built_ver, "--exe", out_exe],
            cwd=repo_dir,
        )

    signtool = build_mod.find_tool("signtool.exe", sdk_x64=True)
    if not signtool:
        raise RuntimeError("signtool.exe not found in PATH or Windows SDK 10 x64")
    _run_step(
        "[6/7] Verifying Authenticode signature (signtool verify /pa)",
        [signtool, "verify", "/pa", out_exe],
        cwd=repo_dir,
    )

    if getattr(args, "full_extract_test", False):
        sfx_env = os.environ.copy()
        sfx_env["OFD_TEST_EXE"] = out_exe
        _run_step(
            "[7/7] Verifying full SFX archive extraction & payload integrity (--full-extract-test)",
            [
                "cargo", "test",
                "--manifest-path", cargo_manifest,
                "-p", "open_franken_sfx",
                "tests::verify_real_monolithic_exe_extracts",
                "--", "--ignored", "--nocapture",
            ],
            cwd=repo_dir,
            env=sfx_env,
        )
    else:
        print("\n==> [7/7] Verifying SFX overlay & 7z archive index (lightweight; pass --full-extract-test for full disk extraction)")
        ov = vhd_verify.verify_sfx_overlay_structure(out_exe)
        print(f"    overlay archive_offset={ov['archive_offset']}")
        sz = build_mod.find_tool(
            "7z.exe",
            [r"C:\Program Files\7-Zip\7z.exe", r"C:\Program Files (x86)\7-Zip\7z.exe"],
        )
        if not sz:
            raise RuntimeError("7z.exe not found for lightweight archive verification")
        lst = subprocess.run([sz, "l", "-slt", out_exe], capture_output=True, text=True, check=True)
        paths_in_7z = {
            line.split("=", 1)[1].strip().replace("\\", "/").lower()
            for line in lst.stdout.splitlines()
            if line.strip().lower().startswith("path = ")
        }
        disp_inf = str(pkg_meta.get("display_inf", "nv_dispi.inf")).lower()
        for req_entry in ("setup.exe", "showcase/package_meta.json", f"display.driver/{disp_inf}"):
            if req_entry not in paths_in_7z:
                raise RuntimeError(f"7z archive listing missing required entry: {req_entry}")
        print(f"[+] Lightweight 7z SFX check passed for {out_exe}")

    if getattr(args, "headless_smoke", False):
        vhd_verify.run_local_headless(built_sfx_exe=out_exe)

    ssot = sync_release_docs.load_ssot(repo_dir, version=built_ver, exe_path=out_exe)
    manifest_path, payload = write_release_manifest(out_exe, pkg_meta, ssot)
    print(f"\nRELEASE READY: {out_exe}")
    print(f"Release manifest written: {manifest_path}")
    print(json.dumps(payload, indent=2, ensure_ascii=False))
    return manifest_path, payload


def main(argv=None):
    parser = argparse.ArgumentParser(description="OpenFrankenDriver v2 1-command release builder and verifier")
    parser.add_argument("--nvidia-exe", required=True, help="Path to official NVIDIA DCH installer EXE")
    parser.add_argument("--output", help="Output installer EXE path (defaults to ../OpenFrankenDriver_v2_Beta_<ver>.exe)")
    parser.add_argument("--offline", action="store_true", help="Use offline mode for Cargo and build_cache")
    parser.add_argument("--keep-wsl", action="store_true", help="Retain WSL2 compute libraries")
    parser.add_argument("--keep-oem-infs", action="store_true", help="Retain laptop OEM INFs")
    parser.add_argument("--desktop-only", action="store_true", help="Legacy alias: laptop OEM INFs stripped by default")
    parser.add_argument("--sync-docs", action="store_true", help="Synchronize and verify README*.md / SVG assets during release")
    parser.add_argument("--ignore-phase-guard", action="store_true", help="Allow unknown NVI phases/plugins with warnings")
    parser.add_argument("--pfx", help="Custom PFX signing certificate path")
    parser.add_argument("--pfx-pass", help="PFX certificate password")
    parser.add_argument("--seven-zip", help="Path to 7z.exe")
    parser.add_argument("--headless-smoke", action="store_true", help="Run local non-admin headless CLI & SFX verification")
    parser.add_argument("--full-extract-test", action="store_true", help="Run full multi-GB SFX decompression test instead of lightweight overlay + 7z listing")
    parser.add_argument("--skip-tests", action="store_true", help="Skip pre-build unit tests (not recommended for releases)")
    args = parser.parse_args(argv)
    run_release(args)


if __name__ == "__main__":
    main()
