//! OpenFrankenDriver Beta native Rust setup & uninstaller entrypoint.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod gpu;
pub(crate) use ofd_core::i18n;
mod installer;
mod json_mini;
mod ofb_archive;
mod package_meta;
mod physx_manifest;
mod shortcut;
mod slides;
mod sys_ops;
mod ui;
mod uninstaller;
mod win32;

use std::path::{Path, PathBuf};

use crate::i18n::tr;
use crate::installer::InstallOptions;
use crate::sys_ops::{LiveWin32Ops, SystemOps};
use crate::win32::RegView;

fn resolve_package_root(override_dir: Option<&Path>) -> PathBuf {
    if let Some(p) = override_dir {
        return p.to_path_buf();
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

use ofd_core::cli::write_json_report;

fn run_validate_package_mode_with_ops(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    report_path: Option<&Path>,
) -> i32 {
    let mut errors: Vec<String> = Vec::new();
    let mut details: Vec<(&str, String)> = Vec::new();
    details.push(("package_root", pkg_root.display().to_string()));

    let mut drv_ver = String::new();
    match package_meta::try_load_package_meta_with_ops(ops, pkg_root) {
        Ok(meta) => {
            drv_ver = meta.driver_version.clone();
            details.push(("display_inf", meta.display_inf.clone()));
            details.push(("catalog_file", meta.catalog_file.clone()));

            let cer = pkg_root.join("FrankenDriver").join("FrankenDriver.cer");
            if !ops.path_is_file(&cer) {
                errors.push(format!("Missing certificate: {}", cer.display()));
            }
            let inf = pkg_root.join("Display.Driver").join(&meta.display_inf);
            if !ops.path_is_file(&inf) {
                errors.push(format!("Missing display INF: {}", inf.display()));
            } else {
                match ops.read_bytes(&inf) {
                    Ok(bytes) => {
                        if !gpu::inf_bytes_have_active_bypass(&bytes, &meta.inf_bypass_markers) {
                            errors.push(format!("INF missing active RM1457588=1 Error 43 bypass: {}", inf.display()));
                        }
                    }
                    Err(e) => errors.push(format!("Cannot read INF {}: {e}", inf.display())),
                }
            }
            if !meta.catalog_file.is_empty() {
                let cat = pkg_root.join("Display.Driver").join(&meta.catalog_file);
                if !ops.path_is_file(&cat) {
                    errors.push(format!("Missing catalog file: {}", cat.display()));
                }
            }
            if !meta.eac_whql_catalog_file.is_empty() || !meta.eac_display_catalog_file.is_empty() {
                let franken_dir = pkg_root.join("FrankenDriver");
                if meta.eac_whql_catalog_file.is_empty() || meta.eac_display_catalog_file.is_empty() {
                    errors.push("Incomplete EAC catalog metadata in package_meta.json".to_string());
                } else {
                    for fn_eac in [&meta.eac_whql_catalog_file, &meta.eac_display_catalog_file] {
                        let p_eac = franken_dir.join(fn_eac);
                        if !ops.path_is_file(&p_eac) {
                            errors.push(format!("Missing EAC catalog file: {}", p_eac.display()));
                        }
                    }
                    details.push(("eac_compat_available", "true".to_string()));
                }
            }
            for req_f in &meta.nvcpl_required_files {
                let fp = pkg_root.join("Display.NVCPL").join(req_f);
                if !ops.path_is_file(&fp) {
                    errors.push(format!("Missing required Win32 NVCPL file: {}", fp.display()));
                }
            }
            if meta.nvcpl_required_files.is_empty() && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
                let nvcpl_exe = pkg_root.join("Display.NVCPL").join("nvcplui.exe");
                if !ops.path_is_file(&nvcpl_exe) {
                    errors.push(format!("Missing Win32 NVCPL: {}", nvcpl_exe.display()));
                }
            }
            if ops.path_is_dir(&pkg_root.join("PhysX")) {
                let pm = pkg_root.join("PhysX").join("physx_manifest.json");
                if !ops.path_is_file(&pm) {
                    errors.push(format!("Missing PhysX manifest: {}", pm.display()));
                } else {
                    match ops.read_to_string(&pm).and_then(|txt| physx_manifest::parse_manifest(&txt)) {
                        Ok(parsed) => {
                            details.push(("physx_files", parsed.copy_files.len().to_string()));
                        }
                        Err(e) => errors.push(format!("Invalid PhysX manifest: {e}")),
                    }
                }
            }
            if ops.path_is_dir(&pkg_root.join("HDAudio")) {
                let hda_list: Vec<String> = if meta.hdaudio_infs.is_empty() {
                    vec!["nvhda.inf".to_string()]
                } else {
                    meta.hdaudio_infs.clone()
                };
                for hda in &hda_list {
                    let hp = pkg_root.join("HDAudio").join(hda);
                    if !ops.path_is_file(&hp) {
                        errors.push(format!("Missing HDAudio INF: {}", hp.display()));
                    }
                }
            }
            if ops.path_is_dir(&pkg_root.join("NVProfileInspector")) {
                let nvpi_req: Vec<&str> = if meta.nvpi_files.is_empty() {
                    vec!["nvidiaProfileInspector.exe"]
                } else {
                    meta.nvpi_files.iter().map(|s| s.as_str()).collect()
                };
                for nf in nvpi_req {
                    let np = pkg_root.join("NVProfileInspector").join(nf);
                    if !ops.path_is_file(&np) {
                        errors.push(format!("Missing NVProfileInspector file: {}", np.display()));
                    }
                }
            }
        }
        Err(e) => errors.push(e),
    }

    let ok = errors.is_empty();
    let code = if ok { 0 } else { 1 };
    write_json_report(report_path, "validate-package", ok, code, &drv_ver, &details, &errors);
    if ok {
        let msg = format!("OK: package valid (version={}, root={})", drv_ver, pkg_root.display());
        ops.log_line(&msg);
        ofd_core::cli::write_console(&msg);
    } else {
        let msg = format!("VALIDATE FAILED: {}", errors.join(" | "));
        ops.log_line(&msg);
        ofd_core::cli::write_console(&msg);
    }
    code
}

fn run_verify_installed_mode_with_ops(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    check_nvcpl: bool,
    report_path: Option<&Path>,
) -> i32 {
    let mut errors: Vec<String> = Vec::new();
    let mut details: Vec<(&str, String)> = Vec::new();

    let expected_meta = package_meta::try_load_package_meta_with_ops(ops, pkg_root).or_else(|_| {
        let installed_dir = ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME);
        package_meta::try_load_package_meta_with_ops(ops, &installed_dir)
    });
    let expected_ver = expected_meta
        .as_ref()
        .map(|m| m.driver_version.clone())
        .unwrap_or_default();
    let active_vers = ops.active_nvidia_display_state().1;
    let active_ver = active_vers
        .iter()
        .find(|v| !expected_ver.is_empty() && gpu::nvidia_versions_match(v, &expected_ver))
        .or_else(|| active_vers.first())
        .cloned()
        .unwrap_or_default();
    details.push(("expected_version", expected_ver.clone()));
    details.push(("active_driver_version", active_ver.clone()));

    let devs = ops.check_nvidia_gpu_devnode_status();
    let pending = devs.iter().any(|(_, _, p)| *p == 14);
    let all_disabled = !devs.is_empty() && devs.iter().all(|(_, _, p)| *p == 22);
    if active_ver.is_empty() && !pending && !all_disabled {
        errors.push("No active NVIDIA display driver found".to_string());
    } else if all_disabled && active_ver.is_empty() {
        let markers = expected_meta
            .as_ref()
            .map(|m| m.inf_markers_display.clone())
            .unwrap_or_default();
        let inf_dir = ops.windows_inf_dir();
        if ops.find_nvidia_display_oem_infs(&inf_dir, &markers).is_empty() {
            errors.push("No NVIDIA Display OEM INF installed while all GPUs are disabled (Code 22)".to_string());
        }
    } else if !all_disabled && !expected_ver.is_empty() && !gpu::nvidia_versions_match(&active_ver, &expected_ver) {
        if pending {
            details.push(("version_pending_reboot", "true".to_string()));
        } else {
            errors.push(format!("DriverVersion mismatch: active={active_ver}, expected={expected_ver}"));
        }
    }

    if devs.is_empty() {
        errors.push("No NVIDIA PCI Display GPU devnode present".to_string());
    } else {
        let bad: Vec<String> = devs
            .iter()
            .filter(|(_, _, p)| *p != 0 && *p != 14 && *p != 22)
            .map(|(id, _, p)| format!("{id} Code {p}"))
            .collect();
        details.push(("gpu_devnodes", devs.len().to_string()));
        details.push(("pending_reboot_code14", pending.to_string()));
        if !bad.is_empty() {
            errors.push(format!("GPU devnode problem(s): {}", bad.join(", ")));
        }
    }

    let ngx_ok = ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", RegView::Native64);
    details.push(("ngxcore_present", ngx_ok.to_string()));
    if !ngx_ok {
        errors.push("NGXCore registry key missing".to_string());
    }

    let svc_ok = ops.is_service_running("NVDisplay.ContainerLocalSystem");
    details.push(("nvdisplay_container_running", svc_ok.to_string()));

    let installed_nvcpl_flag = ops.reg_read_dword(crate::sys_ops::ARP_KEY_PATH, "InstallNvcpl", RegView::Native64);
    let effective_check_nvcpl = check_nvcpl && installed_nvcpl_flag != Some(0);
    if !svc_ok && !pending && effective_check_nvcpl && devs.iter().any(|(_, _, p)| *p == 0) {
        errors.push("NVDisplay.ContainerLocalSystem service is not running".to_string());
    }

    if effective_check_nvcpl {
        let nvcpl_exe = ops
            .program_files_64()
            .join("NVIDIA Corporation")
            .join("Control Panel Client")
            .join("nvcplui.exe");
        let nvcpl_ok = ops.path_is_file(&nvcpl_exe)
            && ops
                .read_bytes(&nvcpl_exe)
                .map(|b| b.len() >= 2 && &b[..2] == b"MZ")
                .unwrap_or(false);
        details.push(("nvcpl_exe_valid", nvcpl_ok.to_string()));
        if !nvcpl_ok {
            errors.push(format!("Win32 NVCPL executable missing or invalid: {}", nvcpl_exe.display()));
        }
    } else {
        details.push(("nvcpl_exe_valid", "skipped".to_string()));
    }

    let physx_dir = ops.program_files_x86().join("NVIDIA Corporation").join("PhysX");
    details.push(("physx_present", ops.path_is_dir(&physx_dir).to_string()));

    let arp_ver = ops
        .reg_read_string(crate::sys_ops::ARP_KEY_PATH, "DisplayVersion", RegView::Native64)
        .unwrap_or_default();
    details.push(("arp_version", arp_ver.clone()));
    if arp_ver.is_empty() {
        errors.push("OpenFrankenDriver ARP Uninstall entry missing".to_string());
    }

    let ok = errors.is_empty();
    let code = if ok { 0 } else { 1 };
    let ver_out = if !active_ver.is_empty() { &active_ver } else { &expected_ver };
    write_json_report(report_path, "verify-installed", ok, code, ver_out, &details, &errors);
    if ok {
        let msg = format!("OK: installed driver verified (version={}, container_running={})", ver_out, svc_ok);
        ops.log_line(&msg);
        ofd_core::cli::write_console(&msg);
    } else {
        let msg = format!("VERIFY FAILED: {}", errors.join(" | "));
        ops.log_line(&msg);
        ofd_core::cli::write_console(&msg);
    }
    code
}

fn is_uninstaller_exe(exe_path: Option<&Path>) -> bool {
    exe_path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem.eq_ignore_ascii_case("uninstaller"))
}

fn should_probe_ofb(cli: &ofd_core::cli::CliArgs) -> bool {
    cli.verify || cli.version || (!cli.uninstall && cli.package_dir.is_none() && !cli.verify_installed)
}

fn resolve_is_uninstall_mode(
    cli_uninstall: bool,
    has_ofb: bool,
    package_dir: Option<&Path>,
    exe_path: Option<&Path>,
) -> bool {
    cli_uninstall || (!has_ofb && package_dir.is_none() && is_uninstaller_exe(exe_path))
}

fn resolve_initial_clean_install(cli_clean: bool, cli_no_clean: bool, is_uninstall: bool, sys: &gpu::SystemSummary) -> bool {
    if cli_clean {
        true
    } else if cli_no_clean || is_uninstall {
        false
    } else {
        sys.has_foreign_nvidia()
    }
}

fn setup_usage_text() -> &'static str {
    "OpenFrankenDriver Setup Engine\r\n\
Usage: setup.exe [OPTIONS]\r\n\
  --silent, -s, /s, /q     Unattended install/uninstall (returns 3010 if reboot required)\r\n\
  --uninstall, /uninstall  Uninstall driver, NVCPL, PhysX and restore policies\r\n\
  --clean                  Perform clean install (default when a 3rd-party NVIDIA driver is present)\r\n\
  --no-clean, --upgrade    Force upgrade install without wiping previous driver caches/apps\r\n\
  --nvpi                   Install bundled NVIDIA Profile Inspector (default)\r\n\
  --no-nvpi                Skip NVIDIA Profile Inspector installation\r\n\
  --allow-wu-drivers       Allow Windows Update driver overwrites (alias: --no-wu-block)\r\n\
  --eac-compat             Interactive EAC mode (WHQL PE catalog; shows 1 Windows prompt; not with --silent)\r\n\
  --no-physx               Skip PhysX installation\r\n\
  --no-hdaudio             Skip HD Audio driver installation\r\n\
  --no-nvcpl               Skip classic Win32 Control Panel installation\r\n\
  --no-vcpp                Skip VC++ Redistributable installation\r\n\
  --dry-run                Simulate full pipeline in VirtualOps without OS changes\r\n\
  --validate-package       Validate driver package structure and metadata\r\n\
  --verify-installed       Verify live installed driver, devnode, NGXCore, NVCPL & ARP\r\n\
  --verify                 Verify embedded OFB1 archive integrity cleanly without installing\r\n\
  --package-dir <path>     Override package directory (instead of setup.exe parent)\r\n\
  --log-file <path>        Override setup.log output file path\r\n\
  --report-json <path>     Write machine-readable JSON result report\r\n\
  --lang=ru|en             Force UI/log language\r\n\
  --version                Print setup engine version\r\n\
  --help, -h, /?           Show this help message"
}

fn main() {
    win32::harden_dll_search_order();
    std::panic::set_hook(Box::new(|info| {
        win32::log_line(&format!("FATAL PANIC: {info}"));
    }));

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let args = std::env::current_dir()
        .map(|cwd| ofd_core::cli::resolve_forwarded_cli_paths(&raw_args, &cwd))
        .unwrap_or(raw_args);
    let cli = ofd_core::cli::parse_cli_args(&args, true);
    i18n::init_from_lang(cli.lang_is_ru);

    if let Some(ref custom_log) = cli.log_file {
        ofd_core::logging::set_custom_log_path(custom_log);
    }

    if cli.help {
        ofd_core::cli::write_console(setup_usage_text());
        std::process::exit(0);
    }

    let cur_exe_opt = std::env::current_exe().ok();
    let probe_ofb = should_probe_ofb(&cli);
    let ofb_meta = if probe_ofb {
        if let Some(ref cur_exe) = cur_exe_opt {
            match ofb_archive::inspect_ofb_exe(cur_exe) {
                Ok(m) => m,
                Err(e) => {
                    let msg = format!("{e}");
                    win32::log_line(&format!("FATAL OFB1: {msg}"));
                    write_json_report(cli.report_json.as_deref(), "ofb-error", false, 1, "", &[], &[msg.clone()]);
                    if !cli.silent && !cli.verify && !cli.dry_run && !cli.validate_package {
                        win32::show_error_box("openfrankendriver", &msg);
                    } else {
                        ofd_core::cli::write_console(&format!("ERROR: {msg}"));
                    }
                    std::process::exit(1);
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    if cli.version {
        let pkg_ver = ofb_meta
            .as_ref()
            .map(|m| m.version.clone())
            .or_else(|| {
                let pr = resolve_package_root(cli.package_dir.as_deref());
                gpu::try_load_package_meta(&pr).ok().map(|m| m.driver_version)
            })
            .unwrap_or_else(|| "unbundled".to_string());
        ofd_core::cli::write_console(&format!(
            "open_franken_setup {} (driver_package={})",
            env!("CARGO_PKG_VERSION"),
            pkg_ver
        ));
        std::process::exit(0);
    }
    if !cli.unknown.is_empty() {
        let msg = format!(
            "{}: {}",
            tr("Неизвестный аргумент командной строки", "Unknown command-line argument(s)"),
            cli.unknown.join(" ")
        );
        win32::log_line(&format!("CLI ERROR: {msg}"));
        write_json_report(cli.report_json.as_deref(), "cli-error", false, 2, "", &[], &[msg.clone()]);
        ofd_core::cli::write_console(&format!("{msg}\r\n\r\n{}", setup_usage_text()));
        std::process::exit(2);
    }

    if ofd_core::cli::cli_has_conflict(&cli) {
        let msg = tr(
            "Конфликт флагов командной строки: несовместимые режимы или взаимоисключающие параметры.",
            "Conflicting CLI flags: incompatible modes or mutually exclusive options.",
        );
        win32::log_line(&format!("CLI ERROR: {msg}"));
        write_json_report(cli.report_json.as_deref(), "cli-error", false, 2, "", &[], &[msg.to_string()]);
        ofd_core::cli::write_console(&format!("{msg}\r\n\r\n{}", setup_usage_text()));
        std::process::exit(2);
    }

    if cli.verify {
        let Some(ref cur_exe) = cur_exe_opt else {
            ofd_core::cli::write_console("VERIFY FAILED: cannot resolve current executable path.");
            std::process::exit(1);
        };
        match ofb_archive::verify_overlay(cur_exe) {
            Ok(rep) => {
                let msg = format!(
                    "OK: OFB1 archive verified (version={}, files={}, chunks={}, bytes={}, elapsed={}ms)",
                    rep.version, rep.file_count, rep.chunk_count, rep.total_uncompressed_bytes, rep.elapsed_ms
                );
                ofd_core::cli::write_console(&msg);
                write_json_report(
                    cli.report_json.as_deref(),
                    "verify",
                    true,
                    0,
                    &rep.version,
                    &[
                        ("files", rep.file_count.to_string()),
                        ("chunks", rep.chunk_count.to_string()),
                        ("total_bytes", rep.total_uncompressed_bytes.to_string()),
                        ("elapsed_ms", rep.elapsed_ms.to_string()),
                    ],
                    &[],
                );
                std::process::exit(0);
            }
            Err(e) => {
                ofd_core::cli::write_console(&format!("VERIFY FAILED: {e}"));
                write_json_report(cli.report_json.as_deref(), "verify", false, 1, "", &[], &[e]);
                std::process::exit(1);
            }
        }
    }

    let mut pkg_root = resolve_package_root(cli.package_dir.as_deref());

    if (cli.validate_package || cli.dry_run) && ofb_meta.is_some() {
        let early_mode = if cli.validate_package { "validate-package" } else { "dry-run" };
        let ofb_ver = ofb_meta.as_ref().map(|m| m.version.as_str()).unwrap_or("");
        let Some(ref cur_exe) = cur_exe_opt else {
            let msg = "Failed to resolve current executable path for OFB1 unpack.".to_string();
            win32::log_line(&msg);
            write_json_report(cli.report_json.as_deref(), early_mode, false, 1, ofb_ver, &[], &[msg]);
            std::process::exit(1);
        };
        let meta_ofb = ofb_meta.as_ref().unwrap();
        let toc = match ofb_archive::load_toc(cur_exe, meta_ofb) {
            Ok(t) => t,
            Err(e) => {
                let msg = format!("OFB1 TOC FAILED: {e}");
                win32::log_line(&msg);
                ofd_core::cli::write_console(&msg);
                write_json_report(cli.report_json.as_deref(), early_mode, false, 1, ofb_ver, &[], &[msg]);
                std::process::exit(1);
            }
        };
        let temp_root = std::env::temp_dir().join(format!("ofd_cli_{}", std::process::id()));
        ofb_archive::cleanup_partial_unpack_dir(&temp_root);
        let (skip_px, skip_vc) = if cli.validate_package {
            (false, false)
        } else {
            (cli.no_physx || cli.uninstall, cli.no_vcpp || cli.uninstall)
        };
        if let Err(e) = ofb_archive::extract_all_sync(cur_exe, meta_ofb, &toc, &temp_root, skip_px, skip_vc) {
            ofb_archive::cleanup_partial_unpack_dir(&temp_root);
            let msg = format!("OFB1 EXTRACT FAILED: {e}");
            win32::log_line(&msg);
            ofd_core::cli::write_console(&msg);
            write_json_report(cli.report_json.as_deref(), early_mode, false, 1, ofb_ver, &[], &[msg]);
            std::process::exit(1);
        }
        if cli.validate_package {
            let code = run_validate_package_mode_with_ops(&LiveWin32Ops, &temp_root, cli.report_json.as_deref());
            ofb_archive::cleanup_partial_unpack_dir(&temp_root);
            std::process::exit(code);
        }
        pkg_root = temp_root;
    }

    if cli.validate_package {
        let code = run_validate_package_mode_with_ops(&LiveWin32Ops, &pkg_root, cli.report_json.as_deref());
        std::process::exit(code);
    }
    if cli.verify_installed {
        let code = run_verify_installed_mode_with_ops(&LiveWin32Ops, &pkg_root, !cli.no_nvcpl, cli.report_json.as_deref());
        std::process::exit(code);
    }

    let is_uninstall = resolve_is_uninstall_mode(
        cli.uninstall,
        ofb_meta.is_some(),
        cli.package_dir.as_deref(),
        cur_exe_opt.as_deref(),
    );
    let is_silent = cli.silent;

    let _instance_mutex = match win32::acquire_single_instance_mutex(ofd_core::constants::SETUP_MUTEX) {
        Ok(h) => h,
        Err(()) => {
            let msg = tr(
                "Установщик OpenFrankenDriver уже запущен.",
                "OpenFrankenDriver Setup is already running.",
            );
            win32::log_line(msg);
            write_json_report(cli.report_json.as_deref(), "mutex-busy", false, 1, "", &[], &[msg.to_string()]);
            if !is_silent {
                win32::show_error_box("openfrankendriver", msg);
            }
            std::process::exit(1);
        }
    };

    struct OfbRuntime {
        exe_path: PathBuf,
        meta: ofb_archive::OfbOverlayMeta,
        toc: ofb_archive::OfbToc,
        shared: std::sync::Arc<ofb_archive::UnpackShared>,
        created_dirs: std::collections::HashSet<PathBuf>,
    }

    let mut ofb_rt: Option<OfbRuntime> = None;
    if !cli.dry_run && !is_uninstall {
        if let (Some(ref cur_exe), Some(ref meta_ofb)) = (&cur_exe_opt, &ofb_meta) {
            pkg_root = meta_ofb.install_dir.clone();
            let toc = match ofb_archive::load_toc(cur_exe, meta_ofb) {
                Ok(t) => t,
                Err(e) => {
                    win32::log_line(&format!("FATAL OFB1 TOC: {e}"));
                    write_json_report(cli.report_json.as_deref(), "ofb-error", false, 1, &meta_ofb.version, &[], &[e.clone()]);
                    if !is_silent {
                        win32::show_error_box("openfrankendriver", &e);
                    }
                    std::process::exit(1);
                }
            };
            let shared = ofb_archive::UnpackShared::from_toc(&toc);
            {
                use std::sync::atomic::Ordering;
                if is_silent && cli.no_physx {
                    shared.skip_physx.store(true, Ordering::Release);
                }
                if is_silent && cli.no_vcpp {
                    shared.skip_vcpp.store(true, Ordering::Release);
                }
            }
            let created_dirs = match ofb_archive::extract_bootstrap(cur_exe, meta_ofb, &toc, &pkg_root, &shared) {
                Ok(d) => d,
                Err(e) => {
                    ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
                    win32::log_line(&format!("FATAL OFB1 BOOTSTRAP: {e}"));
                    write_json_report(cli.report_json.as_deref(), "ofb-error", false, 1, &meta_ofb.version, &[], &[e.clone()]);
                    if !is_silent {
                        win32::show_error_box("openfrankendriver", &e);
                    }
                    std::process::exit(1);
                }
            };
            ofb_rt = Some(OfbRuntime {
                exe_path: cur_exe.clone(),
                meta: meta_ofb.clone(),
                toc,
                shared,
                created_dirs,
            });
        }
    }

    let is_clean_flag = cli.clean;
    let no_clean_flag = cli.no_clean;
    let is_nvpi = cli.nvpi;
    let no_nvpi = cli.no_nvpi;
    let allow_wu_drivers = cli.allow_wu_drivers;
    let no_physx = cli.no_physx;
    let no_hdaudio = cli.no_hdaudio;
    let no_nvcpl = cli.no_nvcpl;
    let is_dry_run = cli.dry_run;
    let no_vcpp = cli.no_vcpp;
    let meta = if is_uninstall {
        gpu::try_load_package_meta(&pkg_root).unwrap_or_else(|_| {
            let installed_dir = win32::program_files_64().join(ofd_core::constants::APP_DIR_NAME);
            gpu::load_package_meta(&installed_dir)
        })
    } else {
        match gpu::try_load_package_meta(&pkg_root) {
            Ok(m) => m,
            Err(e) if is_dry_run
                && !pkg_root.join("Showcase").join("package_meta.json").exists()
                && !pkg_root.join("package_meta.json").exists() => {
                win32::log_line(&format!("WARNING: {e}; using compiled defaults for --dry-run."));
                gpu::PackageMeta::default()
            }
            Err(e) => {
                let msg = format!(
                    "{}\n{e}",
                    tr(
                        "Ошибка метаданных пакета Showcase\\package_meta.json:",
                        "Invalid or missing Showcase\\package_meta.json:"
                    )
                );
                win32::log_line(&format!("FATAL: {msg}"));
                write_json_report(cli.report_json.as_deref(), "meta-error", false, 1, "", &[], &[msg.clone()]);
                if !is_silent {
                    win32::show_error_box("openfrankendriver", &msg);
                }
                if ofb_rt.is_some() {
                    ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
                } else {
                    installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, false);
                }
                std::process::exit(1);
            }
        }
    };
    let dry_opt = is_dry_run.then(|| sys_ops::VirtualOps::for_dry_run(&pkg_root, &meta));
    let session_ops: &dyn sys_ops::SystemOps = dry_opt
        .as_ref()
        .map(|d| d as &dyn sys_ops::SystemOps)
        .unwrap_or(&sys_ops::LiveWin32Ops);
    let sys = if is_uninstall && (is_silent || is_dry_run) {
        gpu::SystemSummary::default()
    } else {
        gpu::detect_system_summary_with_ops(session_ops, &meta)
    };

    let (os_build, os_disp, sb) = session_ops.read_windows_diag_info();
    let sb_str = sb.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
    let is_clean = resolve_initial_clean_install(is_clean_flag, no_clean_flag, is_uninstall, &sys);
    win32::reset_session_log(&[
        format!("=== OpenFrankenDriver {} Session (Uninstall={}, Silent={}, DryRun={}, CleanFlag={}, NoCleanFlag={}, AutoClean={}) ===", meta.driver_version, is_uninstall, is_silent, is_dry_run, is_clean_flag, no_clean_flag, is_clean && !is_clean_flag),
        format!("OS: Windows Build {} ({}) | SecureBoot={} | SafeMode={}", os_build, os_disp, sb_str, session_ops.is_safe_mode()),
        format!("PackageRoot: {}", pkg_root.display()),
        format!("GPUs: {}", if sys.gpu_names.is_empty() { "none".to_string() } else { sys.gpu_names.join(" | ") }),
        format!("HWIDs: {}", if sys.hwids.is_empty() { "none".to_string() } else { sys.hwids.join(", ") }),
        format!("PrevDriver: {:?} | PrevOFD: {:?} | ForeignNV={} | VC++(x64={}, x86={})", sys.current_driver_version, sys.openfranken_installed_version, sys.has_foreign_nvidia(), sys.vc_x64_ok, sys.vc_x86_ok),
    ]);

    let avail = if let Some(ref rt) = ofb_rt {
        ui::ComponentAvailability::detect_with_ofb_toc(&rt.toc)
    } else {
        ui::ComponentAvailability::detect_with_ops(session_ops, &pkg_root)
    };
    let mut opts = InstallOptions::default();
    opts.clean_install = is_clean;
    if no_nvpi { opts.install_nvpi = false; } else if is_nvpi { opts.install_nvpi = true; }
    opts.block_wu = !allow_wu_drivers;
    opts.eac_compat = cli.eac_compat && avail.eac_compat;
    if cli.eac_compat && !avail.eac_compat {
        let msg = tr(
            "Флаг --eac-compat недоступен: в этом пакете отсутствуют файлы EAC-каталогов.",
            "--eac-compat is unavailable: EAC catalog files are missing from this package.",
        );
        win32::log_line(&format!("CLI ERROR: {msg}"));
        write_json_report(cli.report_json.as_deref(), "cli-error", false, 2, &meta.driver_version, &[], &[msg.to_string()]);
        ofd_core::cli::write_console(msg);
        if ofb_rt.is_some() {
            ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
        }
        std::process::exit(2);
    }
    if no_physx { opts.install_physx = false; }
    if no_hdaudio { opts.install_hdaudio = false; }
    if no_nvcpl { opts.install_nvcpl = false; }
    if no_vcpp { opts.install_vcpp = false; }
    opts.install_nvcpl &= avail.nvcpl;
    opts.install_hdaudio &= avail.hdaudio;
    opts.install_physx &= avail.physx;
    opts.install_nvpi &= avail.nvpi;
    opts.install_vcpp &= avail.vcpp;

    if let Some(ref rt) = ofb_rt {
        use std::sync::atomic::Ordering;
        if is_uninstall || (is_silent && !opts.install_vcpp) || (sys.vc_x64_ok && sys.vc_x86_ok) {
            rt.shared.skip_vcpp.store(true, Ordering::Release);
        }
        if is_uninstall || (is_silent && !opts.install_physx) {
            rt.shared.skip_physx.store(true, Ordering::Release);
        }
    }

    if let Some(dry) = dry_opt {
        let mut dry_errs = Vec::new();
        let code = if is_uninstall {
            match uninstaller::run_uninstall_with_meta_ops(&dry, &meta, |_, msg| win32::log_line(&format!("[DRY-RUN] {msg}"))) {
                Ok(_) => 0,
                Err(e) => {
                    win32::log_line(&format!("DRY-RUN UNINSTALL ERROR: {e}"));
                    dry_errs.push(e);
                    1
                }
            }
        } else {
            match installer::run_install_with_ops(&dry, &pkg_root, &meta, &sys, &opts, |_, msg| win32::log_line(&format!("[DRY-RUN] {msg}")), |_| {}) {
                Ok(_) => 0,
                Err(e) => {
                    win32::log_line(&format!("DRY-RUN INSTALL ERROR: {e}"));
                    dry_errs.push(e);
                    1
                }
            }
        };
        for line in dry.trace.borrow().iter() {
            win32::log_line(&format!("[DRY-RUN-OP] {line}"));
        }
        let ops_cnt = dry.trace.borrow().len();
        ofd_core::cli::write_console(&format!(
            "DRY-RUN {}: code={code}, ops={ops_cnt}, log={}",
            if is_uninstall { "UNINSTALL" } else { "INSTALL" },
            win32::log_file_path().display()
        ));
        write_json_report(
            cli.report_json.as_deref(),
            if is_uninstall { "dry-run-uninstall" } else { "dry-run-install" },
            code == 0,
            code,
            &meta.driver_version,
            &[("trace_ops", ops_cnt.to_string())],
            &dry_errs,
        );
        if ofb_meta.is_some() {
            ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
        }
        std::process::exit(code);
    }

    if is_silent {
        let silent_shared = if let Some(rt) = ofb_rt.take() {
            if !is_uninstall {
                if let Err(e) = ofb_archive::extract_remaining_groups(
                    &rt.exe_path,
                    &rt.meta,
                    &rt.toc,
                    &pkg_root,
                    &rt.shared,
                    rt.created_dirs,
                ) {
                    ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
                    win32::log_line(&format!("SILENT UNPACK ERROR: {e}"));
                    write_json_report(cli.report_json.as_deref(), "silent-install", false, 1, &meta.driver_version, &[], &[e]);
                    std::process::exit(1);
                }
            }
            Some(rt.shared)
        } else {
            None
        };
        let has_self_ofb = silent_shared.is_some();
        let silent_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut s_errs = Vec::new();
            let mut s_details: Vec<(&str, String)> = Vec::new();
            let code = if is_uninstall {
                match uninstaller::run_uninstall_with_meta(&meta, |_, msg| win32::log_line(msg)) {
                    Ok(reboot_req) => {
                        s_details.push(("reboot_required", reboot_req.to_string()));
                        s_details.push(("log_path", win32::log_file_path().display().to_string()));
                        // Never schedule MoveFileExW on reboot in --silent mode: caller controls when reboot occurs,
                        // and a queued deletion could wipe a freshly installed binary before reboot.
                        uninstaller::schedule_self_cleanup_if_installed(false);
                        if reboot_req { 3010 } else { 0 }
                    }
                    Err(e) => {
                        win32::log_line(&format!("SILENT UNINSTALL ERROR: {e}"));
                        s_details.push(("log_path", win32::log_file_path().display().to_string()));
                        s_errs.push(e);
                        1
                    }
                }
            } else {
                match installer::run_install_with_unpack(&pkg_root, &meta, &sys, &opts, silent_shared, |_, msg| win32::log_line(msg), |_| {}) {
                    Ok(rep) => {
                        s_details.push(("reboot_required", rep.reboot_required.to_string()));
                        s_details.push(("installed_components", rep.installed_components.join("; ")));
                        s_details.push(("warnings", rep.warnings.join("; ")));
                        s_details.push(("log_path", rep.log_path.display().to_string()));
                        if rep.reboot_required { 3010 } else { 0 }
                    }
                    Err(e) => {
                        win32::log_line(&format!("SILENT INSTALL ERROR: {e}"));
                        s_details.push(("log_path", win32::log_file_path().display().to_string()));
                        s_errs.push(e);
                        1
                    }
                }
            };
            (code, s_details, s_errs)
        }));
        let (code, s_details, s_errs) = match silent_res {
            Ok(v) => v,
            Err(_) => {
                win32::log_line("SILENT PANIC: caught unwind during unattended operation.");
                (
                    1,
                    vec![("log_path", win32::log_file_path().display().to_string())],
                    vec!["Unhandled panic during --silent operation (see setup.log)".to_string()],
                )
            }
        };
        if has_self_ofb {
            ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
        } else {
            installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, false);
        }
        write_json_report(
            cli.report_json.as_deref(),
            if is_uninstall { "silent-uninstall" } else { "silent-install" },
            code == 0 || code == 3010,
            code,
            &meta.driver_version,
            &s_details,
            &s_errs,
        );
        std::process::exit(code);
    }

    let bg_unpack = ofb_rt.map(|rt| {
        let shared = rt.shared;
        let join = if !is_uninstall {
            let shared_bg = std::sync::Arc::clone(&shared);
            let exe_bg = rt.exe_path;
            let meta_bg = rt.meta;
            let toc_bg = rt.toc;
            let dir_bg = pkg_root.clone();
            let created_bg = rt.created_dirs;
            Some(std::thread::spawn(move || {
                ofb_archive::extract_remaining_groups(&exe_bg, &meta_bg, &toc_bg, &dir_bg, &shared_bg, created_bg)
            }))
        } else {
            None
        };
        ui::OfbBackgroundUnpack { shared, join }
    });

    let code = ui::run_gui(pkg_root, meta, sys, avail, Vec::new(), is_uninstall, opts, cli.report_json.as_deref(), bg_unpack);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys_ops::VirtualOps;

    fn seed_valid_pkg(ops: &VirtualOps, root: &Path) {
        ops.seed_file(
            &root.join("Showcase").join("package_meta.json"),
            br#"{"driver_version":"621.40","display_inf":"nv_dispi.inf","catalog_file":"nv_disp.cat","nvcpl_required_files":["nvcplui.exe"]}"#,
        );
        ops.seed_file(&root.join("FrankenDriver").join("FrankenDriver.cer"), b"CER");
        ops.seed_file(
            &root.join("Display.Driver").join("nv_dispi.inf"),
            b"[nv_SoftwareDeviceSettings]\r\nHKR,,RM1457588,0x00010001,1\r\n",
        );
        ops.seed_file(&root.join("Display.Driver").join("nv_disp.cat"), b"CAT");
        ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"MZ");
    }

    #[test]
    fn validate_package_with_virtual_ops_checks_rm_bypass_and_files() {
        let root = Path::new(r"C:\PkgSim");
        let ops = VirtualOps::new_empty();
        seed_valid_pkg(&ops, root);
        assert_eq!(run_validate_package_mode_with_ops(&ops, root, None), 0);

        // Removing RM1457588=1 or commenting it out must fail validation
        ops.seed_file(
            &root.join("Display.Driver").join("nv_dispi.inf"),
            b"; HKR,,RM1457588,0x00010001,1\r\n",
        );
        assert_eq!(run_validate_package_mode_with_ops(&ops, root, None), 1);

        // Custom inf_bypass_markers contract passes when matching key=1 exists
        ops.seed_file(
            &root.join("Showcase").join("package_meta.json"),
            br#"{"driver_version":"621.40","display_inf":"nv_dispi.inf","catalog_file":"nv_disp.cat","nvcpl_required_files":["nvcplui.exe"],"inf_bypass_markers":["RM9999999"]}"#,
        );
        ops.seed_file(
            &root.join("Display.Driver").join("nv_dispi.inf"),
            b"[nv_SoftwareDeviceSettings]\r\nHKR,,RM9999999,0x00010001,1\r\n",
        );
        assert_eq!(run_validate_package_mode_with_ops(&ops, root, None), 0);

        // HDAudio dir present with empty hdaudio_infs validates nvhda.inf fallback cleanly
        ops.seed_dir(&root.join("HDAudio"));
        assert_eq!(run_validate_package_mode_with_ops(&ops, root, None), 1);
        ops.seed_file(&root.join("HDAudio").join("nvhda.inf"), b"[Version]\r\n");
        assert_eq!(run_validate_package_mode_with_ops(&ops, root, None), 0);
    }

    #[test]
    fn verify_installed_with_virtual_ops_checks_state_code22_and_version_mismatch() {
        let root = Path::new(r"C:\PkgSim");
        let ops = VirtualOps::new_empty();
        seed_valid_pkg(&ops, root);

        *ops.active_nv_version.borrow_mut() = Some("621.40".to_string());
        let _ = ops.reg_ensure_key(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", RegView::Native64);
        let _ = ops.reg_set_string(crate::sys_ops::ARP_KEY_PATH, "DisplayVersion", "621.40", RegView::Native64);
        ops.running_services
            .borrow_mut()
            .insert("nvdisplay.containerlocalsystem".to_string());
        ops.seed_file(
            &ops.program_files_64()
                .join("NVIDIA Corporation")
                .join("Control Panel Client")
                .join("nvcplui.exe"),
            b"MZ",
        );
        assert_eq!(run_verify_installed_mode_with_ops(&ops, root, true, None), 0);

        // Version mismatch without pending Code 14 must fail
        *ops.active_nv_version.borrow_mut() = Some("566.36".to_string());
        assert_eq!(run_verify_installed_mode_with_ops(&ops, root, true, None), 1);

        // Fallback to Program Files\OpenFrankenDriver\package_meta.json when pkg_root lacks metadata
        let pf_meta_dir = ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME);
        ops.seed_file(
            &pf_meta_dir.join("package_meta.json"),
            &ops.read_bytes(&root.join("Showcase").join("package_meta.json")).unwrap(),
        );
        assert_eq!(run_verify_installed_mode_with_ops(&ops, Path::new(r"C:\Downloads"), true, None), 1);
        *ops.active_nv_version.borrow_mut() = Some("621.40".to_string());
        assert_eq!(run_verify_installed_mode_with_ops(&ops, Path::new(r"C:\Downloads"), true, None), 0);
        *ops.active_nv_version.borrow_mut() = Some("566.36".to_string());

        // Code 22 all-disabled succeeds only when Display OEM INF is installed
        *ops.active_nv_version.borrow_mut() = None;
        *ops.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0x0180_2400, 22)];
        assert_eq!(run_verify_installed_mode_with_ops(&ops, root, true, None), 1);
        ops.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
        assert_eq!(run_verify_installed_mode_with_ops(&ops, root, true, None), 0);
    }

    #[test]
    fn resolve_initial_clean_install_honors_foreign_driver_and_cli_overrides() {
        let mut sys = gpu::SystemSummary::default();
        assert!(!resolve_initial_clean_install(false, false, false, &sys));
        assert!(resolve_initial_clean_install(true, false, false, &sys));

        sys.current_driver_version = Some("617.14".to_string());
        sys.foreign_nvidia_detected = true;
        assert!(resolve_initial_clean_install(false, false, false, &sys));
        assert!(!resolve_initial_clean_install(false, true, false, &sys));
        assert!(!resolve_initial_clean_install(false, false, true, &sys));

        sys.openfranken_installed_version = Some("621.40".to_string());
        sys.foreign_nvidia_detected = false;
        assert!(!resolve_initial_clean_install(false, false, false, &sys));
    }

    #[test]
    fn uninstaller_exe_and_ofb_probe_guards_work() {
        let base = ofd_core::cli::parse_cli_args(&[], true);
        assert!(should_probe_ofb(&base));

        let uninst_cli = ofd_core::cli::parse_cli_args(&["--uninstall".to_string()], true);
        assert!(!should_probe_ofb(&uninst_cli));

        let uninst_ver = ofd_core::cli::parse_cli_args(&["--uninstall".to_string(), "--version".to_string()], true);
        assert!(should_probe_ofb(&uninst_ver));

        let uninst_exe = Path::new(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe");
        let setup_exe = Path::new(r"C:\Temp\OpenFrankenDriver_v2_Beta_621.47.exe");
        assert!(resolve_is_uninstall_mode(false, false, None, Some(uninst_exe)));
        assert!(!resolve_is_uninstall_mode(false, true, None, Some(uninst_exe)));
        assert!(!resolve_is_uninstall_mode(false, false, Some(Path::new(r"C:\Pkg")), Some(uninst_exe)));
        assert!(!resolve_is_uninstall_mode(false, false, None, Some(setup_exe)));
        assert!(resolve_is_uninstall_mode(true, true, None, Some(setup_exe)));
    }
}
