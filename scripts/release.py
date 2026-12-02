"""One-command OpenFrankenDriver v2 release pipeline and manifest emitter.

Runs Rust/Python test suites, runs `build.run_build` in-process, verifies SFX overlay/archive
integrity (`7z t`, `7z l -slt`, and optional `--full-extract-test`), runs local headless CLI +
dry-run validation by default (`--no-headless-smoke` to skip), optionally checks/syncs docs
(`--check-docs` / `--sync-docs`), and writes `<output>.release.json`.
"""

import argparse
from datetime import datetime, timezone
import json
import os
import subprocess
import sys

SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.dirname(SCRIPT_DIR)
if SCRIPT_DIR not in sys.path:
    sys.path.insert(0, SCRIPT_DIR)

import build as build_mod  # noqa: E402
import inf_utils  # noqa: E402
import rust_build  # noqa: E402
import smoke_check  # noqa: E402
import sync_release_docs  # noqa: E402


def build_release_manifest(exe_path, pkg_meta, ssot, verified_at_utc=None):
    """Construct the declarative `<output>.release.json` summary payload."""
    size_bytes = os.path.getsize(exe_path)
    sha256 = inf_utils.file_sha256(exe_path)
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


def _run_step(title, cmd, cwd, env=None):
    print(f"\n==> {title}")
    print("   ", " ".join(cmd))
    subprocess.run(cmd, cwd=cwd, env=env, check=True)


def run_release(args, repo_dir=REPO_ROOT):
    """Execute full build + test + verification release workflow."""
    unpacked_dir = getattr(args, "unpacked_dir", None)
    nvidia_exe = getattr(args, "nvidia_exe", None)
    if unpacked_dir:
        if not os.path.isdir(unpacked_dir):
            raise FileNotFoundError(f"Pre-unpacked driver directory not found: {unpacked_dir}")
    elif not nvidia_exe or not os.path.isfile(nvidia_exe):
        raise FileNotFoundError(f"Official NVIDIA installer executable not found: {nvidia_exe}")
    if args.pfx and not os.path.isfile(args.pfx):
        raise FileNotFoundError(f"Signing PFX specified via --pfx not found: {args.pfx}")
    if not getattr(args, "no_headless_smoke", False):
        smoke_check.ensure_admin_for_headless()
    sz_pre = inf_utils.find_seven_zip(getattr(args, "seven_zip", None))
    if not sz_pre:
        raise RuntimeError("7z.exe not found; pass --seven-zip.")

    py = sys.executable
    cargo_manifest = os.path.join(repo_dir, "src", "Cargo.toml")
    resolved_cache = inf_utils.resolve_cache_dir(repo_dir, getattr(args, "cache_dir", None))
    force_rust_tests = bool(getattr(args, "rebuild_engine", False) or getattr(args, "force_rust_tests", False))
    rust_already_tested = (
        not force_rust_tests
        and not getattr(args, "prebuilt_engine", None)
        and rust_build.are_engines_cached_and_tested(repo_dir, cache_dir=resolved_cache)
    )

    if not args.skip_tests:
        if rust_already_tested:
            sh, xh = rust_build.get_engine_pair_hashes(repo_dir)
            print(f"\n==> [1/4] Rust engine unchanged & tested (setup={sh}, sfx={xh}); skipping redundant cargo test")
        else:
            _run_step(
                "[1/4] Running Rust workspace unit tests",
                ["cargo", "test", "--manifest-path", cargo_manifest, "--workspace"],
                cwd=repo_dir,
            )
        _run_step(
            "[2/4] Running Python pipeline unit tests",
            [py, "-m", "unittest", "discover", "-s", "tests", "-v", "-b"],
            cwd=repo_dir,
        )

    build_args = argparse.Namespace(
        nvidia_exe=os.path.abspath(nvidia_exe) if nvidia_exe else None,
        unpacked_dir=os.path.abspath(unpacked_dir) if unpacked_dir else None,
        output=os.path.abspath(args.output) if args.output else None,
        work_dir=getattr(args, "work_dir", None),
        cache_dir=getattr(args, "cache_dir", None),
        offline=bool(getattr(args, "offline", False)),
        audit_only=False,
        pfx=args.pfx,
        pfx_pass=args.pfx_pass,
        seven_zip=getattr(args, "seven_zip", None),
        signtool=getattr(args, "signtool", None),
        makecat=getattr(args, "makecat", None),
        infverif=getattr(args, "infverif", None),
        ignore_phase_guard=bool(getattr(args, "ignore_phase_guard", False)),
        keep_wsl=bool(getattr(args, "keep_wsl", False)),
        keep_oem_infs=bool(getattr(args, "keep_oem_infs", False)),
        sync_docs=False,
        prebuilt_engine=getattr(args, "prebuilt_engine", None),
        rebuild_engine=bool(getattr(args, "rebuild_engine", False)),
        keep_work=bool(getattr(args, "keep_work", False)),
    )
    print("\n==> [3/4] Building signed monolithic installer (in-process)")
    build_res = build_mod.run_build(build_args, repo_dir=repo_dir)
    out_exe = build_res["output_exe"]
    built_ver = build_res["driver_version"]
    pkg_meta = build_res["pkg_meta"]

    print("\n==> [4/4] Verifying SFX overlay, 7z archive integrity & payload index")
    ov = rust_build.verify_sfx_overlay_structure(out_exe)
    print(f"    overlay archive_offset={ov['archive_offset']}")
    sz = inf_utils.find_seven_zip(getattr(args, "seven_zip", None))
    if not sz:
        raise RuntimeError("7z.exe not found for SFX archive verification")
    subprocess.run([sz, "t", out_exe], capture_output=True, text=True, check=True)
    lst = subprocess.run([sz, "l", "-slt", out_exe], capture_output=True, text=True, check=True)
    paths_in_7z = {
        line.split("=", 1)[1].strip().replace("\\", "/").lower()
        for line in lst.stdout.splitlines()
        if line.strip().lower().startswith("path = ")
    }
    disp_inf = str(pkg_meta.get("display_inf", "nv_dispi.inf")).lower()
    cat_file = str(pkg_meta.get("catalog_file", "nv_disp.cat")).lower()
    nvcpl_req = [f"display.nvcpl/{str(fn).lower()}" for fn in pkg_meta.get("nvcpl_required_files", ["nvcplui.exe"])]
    req_entries = [
        "setup.exe",
        "showcase/package_meta.json",
        f"display.driver/{disp_inf}",
        f"display.driver/{cat_file}",
        "frankendriver/frankendriver.cer",
        *nvcpl_req,
    ]
    if str(pkg_meta.get("physx_version", "")).strip():
        req_entries.append("physx/physx_manifest.json")
    for req_entry in req_entries:
        if req_entry not in paths_in_7z:
            raise RuntimeError(f"7z archive listing missing required entry: {req_entry}")
    print(f"[+] SFX overlay & archive index check passed for {out_exe}")

    if getattr(args, "full_extract_test", False):
        sfx_env = os.environ.copy()
        sfx_env["OFD_TEST_EXE"] = out_exe
        _run_step(
            "[+] Verifying full SFX archive extraction & payload integrity (--full-extract-test)",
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

    if not getattr(args, "no_headless_smoke", False):
        headless_kwargs = {"built_sfx_exe": out_exe, "seven_zip": getattr(args, "seven_zip", None)}
        if getattr(args, "cache_dir", None):
            headless_kwargs["cache_dir"] = args.cache_dir
        if getattr(args, "prebuilt_engine", None):
            headless_kwargs["prebuilt_engine_dir"] = args.prebuilt_engine
        if rust_already_tested:
            headless_kwargs["skip_static_cli"] = True
        smoke_check.run_local_headless(**headless_kwargs)

    if not args.skip_tests and not getattr(args, "prebuilt_engine", None) and not rust_already_tested:
        rust_build.mark_engines_tested(repo_dir, cache_dir=resolved_cache)

    if getattr(args, "sync_docs", False):
        dl_url = getattr(args, "download_url", None)
        changed, _ = sync_release_docs.sync_all(repo_dir=repo_dir, version=built_ver, exe_path=out_exe, download_url=dl_url)
        print(f"[+] Release docs & SVGs synced ({len(changed)} file(s) updated).")
    else:
        changed, _ = sync_release_docs.sync_all(repo_dir=repo_dir, version=built_ver, exe_path=out_exe, check=True)
        if getattr(args, "check_docs", False) and changed:
            raise RuntimeError(f"Release docs & SVGs out of sync: {changed}")
        if changed:
            print(
                f"[i] Docs/SVGs still reflect the previous public release ({len(changed)} file(s)); "
                "run sync_release_docs.py --exe <exe> --download-url <url> after uploading."
            )
        else:
            print(f"[+] Release docs & SVGs match ver={built_ver}.")

    mutant_hwids = pkg_meta.get("mutant_hwids")
    if isinstance(mutant_hwids, list) and mutant_hwids:
        ssot = {
            "version": built_ver,
            "gpu_count": len(mutant_hwids),
            "nvpi_version": pkg_meta.get("nvpi_version", ""),
        }
    else:
        ssot = sync_release_docs.load_ssot(repo_dir, version=built_ver, exe_path=out_exe)
    manifest_path, payload = write_release_manifest(out_exe, pkg_meta, ssot)
    notes_path = f"{os.path.abspath(out_exe)}.release_notes.md"
    with open(notes_path, "w", encoding="utf-8", newline="\n") as nf:
        nf.write(sync_release_docs.render_release_notes_md(payload, download_url=getattr(args, "download_url", None)))
    print(f"\nRELEASE READY: {out_exe}")
    print(f"Release manifest written: {manifest_path}")
    print(f"Release notes template:   {notes_path}")
    print(json.dumps(payload, indent=2, ensure_ascii=False))
    return manifest_path, payload


def main(argv=None):
    parser = argparse.ArgumentParser(description="OpenFrankenDriver v2 1-command release builder and verifier")
    parser.add_argument("--nvidia-exe", help="Path to official NVIDIA DCH installer EXE")
    parser.add_argument("--unpacked-dir", help="Pre-extracted NVIDIA driver folder (skips 7z x in build step)")
    parser.add_argument("--output", help="Output installer EXE path (defaults to ../OpenFrankenDriver_v2_Beta_<ver>.exe)")
    parser.add_argument("--work-dir", help="Temporary working directory for build artifacts")
    parser.add_argument("--offline", action="store_true", help="Use offline mode for Cargo and build_cache")
    parser.add_argument("--keep-wsl", action="store_true", help="Retain WSL2 compute libraries")
    parser.add_argument("--keep-oem-infs", action="store_true", help="Retain laptop OEM INFs")
    parser.add_argument("--sync-docs", action="store_true", help="Automatically update README*.md / SVG assets after build")
    parser.add_argument("--download-url", help="Optional public download URL passed to sync_release_docs when --sync-docs is set")
    parser.add_argument("--check-docs", action="store_true", help="Fail build if README*.md / SVG assets differ from this release")
    parser.add_argument("--ignore-phase-guard", action="store_true", help="Allow unknown NVI phases or unlisted NVI manifests with warnings")
    parser.add_argument("--pfx", help="Custom PFX signing certificate path")
    parser.add_argument("--pfx-pass", help="PFX certificate password")
    parser.add_argument("--seven-zip", help="Path to 7z.exe")
    parser.add_argument("--signtool", help="Path to signtool.exe")
    parser.add_argument("--makecat", help="Path to makecat.exe")
    parser.add_argument("--cache-dir", help="Persistent cache dir for NVPI + compiled Rust engines")
    parser.add_argument("--prebuilt-engine", help="Directory containing prebuilt setup.exe & unsigned sfx_stub.exe")
    parser.add_argument("--rebuild-engine", action="store_true", help="Force Cargo recompilation instead of reusing engine cache")
    parser.add_argument("--force-rust-tests", action="store_true", help="Always re-run cargo test even when cached Rust engine hash is already stamped")
    parser.add_argument("--infverif", help="Optional path to WDK infverif.exe")
    parser.add_argument("--no-headless-smoke", action="store_true", help="Skip default local headless CLI & SFX verification")
    parser.add_argument("--full-extract-test", action="store_true", help="Run full multi-GB SFX decompression test via sevenz-turbo")
    parser.add_argument("--skip-tests", action="store_true", help="Skip pre-build unit tests (not recommended for releases)")
    parser.add_argument("--keep-work", action="store_true", help="Preserve build_temp temporary directories on failure/completion")
    args = parser.parse_args(argv)
    if not args.nvidia_exe and not args.unpacked_dir:
        parser.error("either --nvidia-exe or --unpacked-dir is required")
    run_release(args)


if __name__ == "__main__":
    main()
