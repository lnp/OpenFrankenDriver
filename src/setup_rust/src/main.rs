//! OpenFrankenDriver Beta native Rust setup & uninstaller entrypoint.

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod gpu;
mod i18n;
mod installer;
mod json_mini;
mod physx_manifest;
mod shortcut;
mod slides;
mod sys_ops;
mod ui;
mod uninstaller;
mod win32;

use std::fs;
use std::path::{Path, PathBuf};

use crate::i18n::tr;
use crate::installer::InstallOptions;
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

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn write_json_report(
    report_path: Option<&Path>,
    mode: &str,
    ok: bool,
    exit_code: i32,
    driver_version: &str,
    details: &[(&str, String)],
    errors: &[String],
) {
    let Some(path) = report_path else {
        return;
    };
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let det_json: String = details
        .iter()
        .map(|(k, v)| format!("    \"{}\": \"{}\"", json_escape(k), json_escape(v)))
        .collect::<Vec<_>>()
        .join(",\n");
    let err_json: String = errors
        .iter()
        .map(|e| format!("    \"{}\"", json_escape(e)))
        .collect::<Vec<_>>()
        .join(",\n");
    let body = format!(
        "{{\n  \"mode\": \"{}\",\n  \"ok\": {},\n  \"exit_code\": {},\n  \"driver_version\": \"{}\",\n  \"details\": {{\n{}\n  }},\n  \"errors\": [\n{}\n  ]\n}}\n",
        json_escape(mode),
        if ok { "true" } else { "false" },
        exit_code,
        json_escape(driver_version),
        det_json,
        err_json,
    );
    if let Err(e) = fs::write(path, body) {
        win32::log_line(&format!("WARNING: Failed to write --report-json {}: {e}", path.display()));
    }
}

fn run_validate_package_mode(pkg_root: &Path, report_path: Option<&Path>) -> i32 {
    let mut errors: Vec<String> = Vec::new();
    let mut details: Vec<(&str, String)> = Vec::new();
    details.push(("package_root", pkg_root.display().to_string()));

    let mut drv_ver = String::new();
    match gpu::try_load_package_meta(pkg_root) {
        Ok(meta) => {
            drv_ver = meta.driver_version.clone();
            details.push(("display_inf", meta.display_inf.clone()));
            details.push(("catalog_file", meta.catalog_file.clone()));

            let cer = pkg_root.join("FrankenDriver").join("FrankenDriver.cer");
            if !cer.is_file() {
                errors.push(format!("Missing certificate: {}", cer.display()));
            }
            let inf = pkg_root.join("Display.Driver").join(&meta.display_inf);
            if !inf.is_file() {
                errors.push(format!("Missing display INF: {}", inf.display()));
            } else {
                match fs::read(&inf) {
                    Ok(bytes) => {
                        let txt = gpu::decode_inf_text(&bytes);
                        if !txt.contains("RM1457588") {
                            errors.push(format!("INF missing RM1457588 Error 43 bypass: {}", inf.display()));
                        }
                    }
                    Err(e) => errors.push(format!("Cannot read INF {}: {e}", inf.display())),
                }
            }
            if !meta.catalog_file.is_empty() {
                let cat = pkg_root.join("Display.Driver").join(&meta.catalog_file);
                if !cat.is_file() {
                    errors.push(format!("Missing catalog file: {}", cat.display()));
                }
            }
            for req_f in &meta.nvcpl_required_files {
                let fp = pkg_root.join("Display.NVCPL").join(req_f);
                if !fp.is_file() {
                    errors.push(format!("Missing required Win32 NVCPL file: {}", fp.display()));
                }
            }
            if meta.nvcpl_required_files.is_empty() {
                let nvcpl_exe = pkg_root.join("Display.NVCPL").join("nvcplui.exe");
                if !nvcpl_exe.is_file() {
                    errors.push(format!("Missing Win32 NVCPL: {}", nvcpl_exe.display()));
                }
            }
            if pkg_root.join("PhysX").is_dir() {
                let pm = pkg_root.join("PhysX").join("physx_manifest.json");
                if !pm.is_file() {
                    errors.push(format!("Missing PhysX manifest: {}", pm.display()));
                } else {
                    match fs::read_to_string(&pm).and_then(|txt| {
                        physx_manifest::parse_manifest(&txt)
                            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
                    }) {
                        Ok(parsed) => {
                            details.push(("physx_files", parsed.copy_files.len().to_string()));
                        }
                        Err(e) => errors.push(format!("Invalid PhysX manifest: {e}")),
                    }
                }
            }
            for hda in &meta.hdaudio_infs {
                let hp = pkg_root.join("HDAudio").join(hda);
                if pkg_root.join("HDAudio").is_dir() && !hp.is_file() {
                    errors.push(format!("Missing HDAudio INF: {}", hp.display()));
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
        win32::log_line(&msg);
        ofd_core::cli::write_console(&msg);
    } else {
        let msg = format!("VALIDATE FAILED: {}", errors.join(" | "));
        win32::log_line(&msg);
        ofd_core::cli::write_console(&msg);
    }
    code
}

fn run_verify_installed_mode(pkg_root: &Path, report_path: Option<&Path>) -> i32 {
    let mut errors: Vec<String> = Vec::new();
    let mut details: Vec<(&str, String)> = Vec::new();

    let expected_ver = gpu::try_load_package_meta(pkg_root)
        .map(|m| m.driver_version)
        .unwrap_or_default();
    let active_ver = win32::active_nvidia_display_version().unwrap_or_default();
    details.push(("expected_version", expected_ver.clone()));
    details.push(("active_driver_version", active_ver.clone()));

    if active_ver.is_empty() {
        errors.push("No active NVIDIA display driver found".to_string());
    } else if !expected_ver.is_empty() && active_ver != expected_ver {
        errors.push(format!("DriverVersion mismatch: active={active_ver}, expected={expected_ver}"));
    }

    let devs = win32::check_nvidia_gpu_devnode_status();
    if devs.is_empty() {
        errors.push("No NVIDIA PCI Display GPU devnode present".to_string());
    } else {
        let bad: Vec<String> = devs
            .iter()
            .filter(|(_, _, p)| *p != 0 && *p != 14)
            .map(|(id, _, p)| format!("{id} Code {p}"))
            .collect();
        let pending = devs.iter().any(|(_, _, p)| *p == 14);
        details.push(("gpu_devnodes", devs.len().to_string()));
        details.push(("pending_reboot_code14", pending.to_string()));
        if !bad.is_empty() {
            errors.push(format!("GPU devnode problem(s): {}", bad.join(", ")));
        }
    }

    let ngx_ok = win32::reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", RegView::Native64);
    details.push(("ngxcore_present", ngx_ok.to_string()));
    if !ngx_ok {
        errors.push("NGXCore registry key missing".to_string());
    }

    let svc_ok = win32::is_service_running("NVDisplay.ContainerLocalSystem");
    details.push(("nvdisplay_container_running", svc_ok.to_string()));

    let nvcpl_exe = win32::program_files_64()
        .join("NVIDIA Corporation")
        .join("Control Panel Client")
        .join("nvcplui.exe");
    let nvcpl_ok = nvcpl_exe.is_file()
        && fs::read(&nvcpl_exe)
            .map(|b| b.len() >= 2 && &b[..2] == b"MZ")
            .unwrap_or(false);
    details.push(("nvcpl_exe_valid", nvcpl_ok.to_string()));
    if !nvcpl_ok {
        errors.push(format!("Win32 NVCPL executable missing or invalid: {}", nvcpl_exe.display()));
    }

    let physx_dir = win32::program_files_x86().join("NVIDIA Corporation").join("PhysX");
    details.push(("physx_present", physx_dir.is_dir().to_string()));

    let arp_ver = win32::reg_read_string(crate::sys_ops::ARP_KEY_PATH, "DisplayVersion", RegView::Native64).unwrap_or_default();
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
        win32::log_line(&msg);
        ofd_core::cli::write_console(&msg);
    } else {
        let msg = format!("VERIFY FAILED: {}", errors.join(" | "));
        win32::log_line(&msg);
        ofd_core::cli::write_console(&msg);
    }
    code
}

fn setup_usage_text() -> &'static str {
    "OpenFrankenDriver Setup Engine\r\n\
Usage: setup.exe [OPTIONS]\r\n\
  --silent, -s, /s, /q     Unattended install/uninstall (returns 3010 if reboot required)\r\n\
  --uninstall, /uninstall  Uninstall driver, NVCPL, PhysX and restore policies\r\n\
  --clean                  Perform clean install (purge legacy caches & OEM INFs)\r\n\
  --nvpi                   Install bundled NVIDIA Profile Inspector (default)\r\n\
  --no-nvpi                Skip NVIDIA Profile Inspector installation\r\n\
  --no-wu-block            Allow Windows Update driver overwrites\r\n\
  --no-physx               Skip PhysX installation\r\n\
  --no-hdaudio             Skip HD Audio driver installation\r\n\
  --no-nvcpl               Skip classic Win32 Control Panel installation\r\n\
  --no-vcpp                Skip VC++ Redistributable installation\r\n\
  --dry-run                Simulate full pipeline in VirtualOps without OS changes\r\n\
  --validate-package       Validate driver package structure without admin rights\r\n\
  --verify-installed       Verify live installed driver, devnode, NGXCore, NVCPL & ARP\r\n\
  --package-dir <path>     Override package directory (instead of setup.exe parent)\r\n\
  --log-file <path>        Override setup.log output file path\r\n\
  --report-json <path>     Write machine-readable JSON result report\r\n\
  --lang=ru|en             Force UI/log language\r\n\
  --version                Print setup engine version\r\n\
  --help, -h, /?           Show this help message"
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        win32::log_line(&format!("FATAL PANIC: {info}"));
    }));

    let args: Vec<String> = std::env::args().skip(1).collect();
    i18n::init_from_args(&args);
    let cli = ofd_core::cli::parse_cli_args(&args, false);

    if let Some(ref custom_log) = cli.log_file {
        ofd_core::logging::set_custom_log_path(custom_log);
    }

    let pkg_root = resolve_package_root(cli.package_dir.as_deref());

    if cli.help {
        ofd_core::cli::write_console(setup_usage_text());
        std::process::exit(0);
    }
    if cli.version {
        let pkg_ver = gpu::try_load_package_meta(&pkg_root)
            .map(|m| m.driver_version)
            .unwrap_or_else(|_| "unbundled".to_string());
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

    let conflict = (cli.validate_package && (cli.verify_installed || cli.uninstall || cli.dry_run))
        || (cli.verify_installed && (cli.uninstall || cli.dry_run));
    if conflict {
        let msg = tr(
            "Конфликт режимов: --validate-package, --verify-installed и установка/удаление взаимоисключающие.",
            "Conflicting modes: --validate-package, --verify-installed, and install/uninstall are mutually exclusive.",
        );
        win32::log_line(&format!("CLI ERROR: {msg}"));
        write_json_report(cli.report_json.as_deref(), "cli-error", false, 2, "", &[], &[msg.to_string()]);
        ofd_core::cli::write_console(&format!("{msg}\r\n\r\n{}", setup_usage_text()));
        std::process::exit(2);
    }

    if cli.validate_package {
        let code = run_validate_package_mode(&pkg_root, cli.report_json.as_deref());
        std::process::exit(code);
    }
    if cli.verify_installed {
        let code = run_verify_installed_mode(&pkg_root, cli.report_json.as_deref());
        std::process::exit(code);
    }

    let is_uninstall = cli.uninstall;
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

    let is_clean = cli.clean;
    let is_nvpi = cli.nvpi;
    let no_nvpi = cli.no_nvpi;
    let allow_wu_drivers = cli.allow_wu_drivers;
    let no_physx = cli.no_physx;
    let no_hdaudio = cli.no_hdaudio;
    let no_nvcpl = cli.no_nvcpl;
    let is_vcpp = cli.no_vcpp;
    let is_dry_run = cli.dry_run;
    let no_vcpp = is_vcpp;
    let meta = if is_uninstall {
        gpu::load_package_meta(&pkg_root)
    } else {
        match gpu::try_load_package_meta(&pkg_root) {
            Ok(m) => m,
            Err(e) if is_dry_run && !pkg_root.join("Showcase").join("package_meta.json").exists() => {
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
                std::process::exit(1);
            }
        }
    };
    let sys = gpu::detect_system_summary(&meta);

    let (os_build, os_disp, sb) = win32::read_windows_diag_info();
    let sb_str = sb.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
    win32::reset_session_log(&[
        format!("=== OpenFrankenDriver {} Session (Uninstall={}, Silent={}, DryRun={}, CleanFlag={}) ===", meta.driver_version, is_uninstall, is_silent, is_dry_run, is_clean),
        format!("OS: Windows Build {} ({}) | SecureBoot={} | SafeMode={}", os_build, os_disp, sb_str, win32::is_safe_mode()),
        format!("PackageRoot: {}", pkg_root.display()),
        format!("GPUs: {}", if sys.gpu_names.is_empty() { "none".to_string() } else { sys.gpu_names.join(" | ") }),
        format!("HWIDs: {}", if sys.hwids.is_empty() { "none".to_string() } else { sys.hwids.join(", ") }),
        format!("PrevDriver: {:?} | PrevOFD: {:?} | VC++(x64={}, x86={})", sys.current_driver_version, sys.openfranken_installed_version, sys.vc_x64_ok, sys.vc_x86_ok),
    ]);

    let mut opts = InstallOptions::default();
    opts.clean_install = is_clean;
    if no_nvpi { opts.install_nvpi = false; } else if is_nvpi { opts.install_nvpi = true; }
    opts.block_wu = !allow_wu_drivers;
    if no_physx { opts.install_physx = false; }
    if no_hdaudio { opts.install_hdaudio = false; }
    if no_nvcpl { opts.install_nvcpl = false; }
    if no_vcpp { opts.install_vcpp = false; }

    if is_dry_run {
        let dry = sys_ops::VirtualOps::for_dry_run(&pkg_root, &meta);
        let mut dry_errs = Vec::new();
        let code = if is_uninstall {
            match uninstaller::run_uninstall_with_ops(&dry, |_, msg| win32::log_line(&format!("[DRY-RUN] {msg}"))) {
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
        write_json_report(
            cli.report_json.as_deref(),
            if is_uninstall { "dry-run-uninstall" } else { "dry-run-install" },
            code == 0,
            code,
            &meta.driver_version,
            &[("trace_ops", dry.trace.borrow().len().to_string())],
            &dry_errs,
        );
        if std::env::var_os("OFD_SFX_OWNS_CLEANUP").is_none() {
            installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, false);
        }
        std::process::exit(code);
    }

    if is_silent {
        let mut s_errs = Vec::new();
        let code = if is_uninstall {
            match uninstaller::run_uninstall(|_, msg| win32::log_line(msg)) {
                Ok(reboot_req) => {
                    uninstaller::schedule_self_cleanup_if_installed(reboot_req);
                    if reboot_req { 3010 } else { 0 }
                }
                Err(e) => {
                    win32::log_line(&format!("SILENT UNINSTALL ERROR: {e}"));
                    s_errs.push(e);
                    1
                }
            }
        } else {
            let (code, reboot_req) = match installer::run_install(&pkg_root, &meta, &sys, &opts, |_, msg| win32::log_line(msg), |_| {}) {
                Ok(rep) => (if rep.reboot_required { 3010 } else { 0 }, rep.reboot_required),
                Err(e) => {
                    win32::log_line(&format!("SILENT INSTALL ERROR: {e}"));
                    s_errs.push(e);
                    (1, false)
                }
            };
            if std::env::var_os("OFD_SFX_OWNS_CLEANUP").is_none() {
                installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, reboot_req);
            }
            code
        };
        write_json_report(
            cli.report_json.as_deref(),
            if is_uninstall { "silent-uninstall" } else { "silent-install" },
            code == 0 || code == 3010,
            code,
            &meta.driver_version,
            &[],
            &s_errs,
        );
        std::process::exit(code);
    }

    let seed = win32::tick_count() ^ (std::process::id() as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    let slides = slides::load_from_package(&pkg_root, seed);
    let code = ui::run_gui(pkg_root, meta, sys, slides, is_uninstall, opts);
    std::process::exit(code);
}
