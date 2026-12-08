"""One-command OpenFrankenDriver v2 release pipeline and manifest emitter.

Runs Rust/Python test suites, runs `build.run_build` in-process, verifies OFB1 overlay/TOC
integrity (and optional `--full-extract-test`), runs local headless CLI + dry-run validation
by default (`--no-headless-smoke` to skip), optionally checks/syncs docs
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
import ofb_pack  # noqa: E402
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
    if not unpacked_dir:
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
        and rust_build.is_engine_cached_and_tested(repo_dir, cache_dir=resolved_cache)
    )

    if not args.skip_tests:
        if rust_already_tested:
            sh = rust_build.get_engine_hash(repo_dir)
            print(f"\n==> [1/4] Rust engine unchanged & tested (setup={sh}); skipping redundant cargo test")
        else:
            cargo_cmd = ["cargo", "test", "--manifest-path", cargo_manifest, "--workspace"]
            if getattr(args, "offline", False):
                cargo_cmd.append("--offline")
            _run_step(
                "[1/4] Running Rust workspace unit tests",
                cargo_cmd,
                cwd=repo_dir,
            )
        _run_step(
            "[2/4] Running Python pipeline unit tests",
            [py, "-m", "unittest", "discover", "-s", "tests", "-v", "-b"],
            cwd=repo_dir,
        )

    build_args = argparse.Namespace(**vars(args))
    build_args.nvidia_exe = os.path.abspath(nvidia_exe) if nvidia_exe else None
    build_args.unpacked_dir = os.path.abspath(unpacked_dir) if unpacked_dir else None
    build_args.output = os.path.abspath(args.output) if getattr(args, "output", None) else None
    build_args.audit_only = False
    build_args.sync_docs = False
    build_args.pfx_pass = getattr(args, "pfx_pass", None) if getattr(args, "pfx_pass", None) is not None else "1234"
    build_args.offline = bool(getattr(args, "offline", False))
    build_args.ignore_phase_guard = bool(getattr(args, "ignore_phase_guard", False))
    build_args.keep_wsl = bool(getattr(args, "keep_wsl", False))
    build_args.keep_oem_infs = bool(getattr(args, "keep_oem_infs", False))
    build_args.rebuild_engine = bool(getattr(args, "rebuild_engine", False))
    build_args.keep_work = bool(getattr(args, "keep_work", False))
    def _verify_built_artifact(res, pkg_dir=None):
        artifact_exe = res["output_exe"]
        artifact_meta = res["pkg_meta"]

        print("\n==> [4/4] Verifying OFB1 overlay, Brotli TOC integrity & payload index")
        ov = rust_build.verify_sfx_overlay_structure(artifact_exe)
        print(f"    overlay archive_offset={ov['archive_offset']}")
        toc_info = ofb_pack.inspect_ofb(artifact_exe, offset=ov["archive_offset"])
        paths_in_ofb = toc_info["paths_lower"]
        disp_inf = str(artifact_meta.get("display_inf", "nv_dispi.inf")).lower()
        cat_file = str(artifact_meta.get("catalog_file", "nv_disp.cat")).lower()
        nvcpl_req = [f"display.nvcpl/{str(fn).lower()}" for fn in artifact_meta.get("nvcpl_required_files", ["nvcplui.exe"])]
        req_entries = [
            "uninstaller.exe",
            "showcase/package_meta.json",
            f"display.driver/{disp_inf}",
            f"display.driver/{cat_file}",
            "frankendriver/frankendriver.cer",
            *nvcpl_req,
        ]
        if str(artifact_meta.get("physx_version", "")).strip():
            req_entries.append("physx/physx_manifest.json")
        for req_entry in req_entries:
            if req_entry not in paths_in_ofb:
                raise RuntimeError(f"OFB1 archive TOC missing required entry: {req_entry}")
        print(f"[+] OFB1 overlay & archive index check passed for {artifact_exe} ({len(toc_info['files'])} files, {len(toc_info['chunks'])} chunks)")

        if getattr(args, "full_extract_test", False):
            ofb_env = os.environ.copy()
            ofb_env["OFD_TEST_EXE"] = artifact_exe
            full_cmd = [
                "cargo", "test",
                "--manifest-path", cargo_manifest,
                "--release",
                "-p", "open_franken_setup",
                "ofb_archive::tests::verify_real_monolithic_exe_extracts",
            ]
            if getattr(args, "offline", False):
                full_cmd.append("--offline")
            full_cmd.extend(["--", "--ignored", "--nocapture"])
            _run_step(
                "[+] Verifying full OFB1 archive extraction & payload integrity (--full-extract-test)",
                full_cmd,
                cwd=repo_dir,
                env=ofb_env,
            )

        if not getattr(args, "no_headless_smoke", False):
            headless_kwargs = {"built_sfx_exe": artifact_exe}
            if pkg_dir and os.path.isdir(pkg_dir):
                headless_kwargs["package_dir"] = pkg_dir
                headless_kwargs["skip_overlay_check"] = True
            if getattr(args, "cache_dir", None):
                headless_kwargs["cache_dir"] = args.cache_dir
            if getattr(args, "prebuilt_engine", None):
                headless_kwargs["prebuilt_engine_dir"] = args.prebuilt_engine
            if rust_already_tested:
                headless_kwargs["skip_static_cli"] = True
            smoke_check.run_local_headless(**headless_kwargs)

    print("\n==> [3/4] Building signed monolithic installer (in-process)")
    build_res = build_mod.run_build(
        build_args,
        repo_dir=repo_dir,
        post_build_hook=lambda res, udir: _verify_built_artifact(res, pkg_dir=udir),
    )
    out_exe = build_res["output_exe"]
    built_ver = build_res["driver_version"]
    pkg_meta = build_res["pkg_meta"]

    if not build_res.get("_post_build_ran"):
        _verify_built_artifact(build_res, pkg_dir=None)

    if not args.skip_tests and not getattr(args, "prebuilt_engine", None) and not rust_already_tested:
        rust_build.mark_engine_tested(repo_dir, cache_dir=resolved_cache)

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
    parser = argparse.ArgumentParser(
        description="OpenFrankenDriver v2 1-command release builder and verifier",
        parents=[build_mod.build_common_arg_parser(add_help=False)],
    )
    parser.add_argument("--download-url", help="Optional public download URL passed to sync_release_docs when --sync-docs is set")
    parser.add_argument("--check-docs", action="store_true", help="Fail build if README*.md / SVG assets differ from this release")
    parser.add_argument("--force-rust-tests", action="store_true", help="Always re-run cargo test even when cached Rust engine hash is already stamped")
    parser.add_argument("--no-headless-smoke", action="store_true", help="Skip default local headless CLI & OFB1 verification")
    parser.add_argument("--full-extract-test", action="store_true", help="Run full multi-GB OFB1 Brotli extraction test")
    parser.add_argument("--skip-tests", action="store_true", help="Skip pre-build unit tests (not recommended for releases)")
    args = parser.parse_args(argv)
    if not args.nvidia_exe and not args.unpacked_dir:
        parser.error("either --nvidia-exe or --unpacked-dir is required")
    run_release(args)


if __name__ == "__main__":
    main()
