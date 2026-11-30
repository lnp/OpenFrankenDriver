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

use std::path::PathBuf;

use crate::i18n::tr;
use crate::installer::InstallOptions;

fn resolve_package_root() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        win32::log_line(&format!("FATAL PANIC: {info}"));
    }));

    let args: Vec<String> = std::env::args().collect();
    i18n::init_from_args(&args);

    let is_uninstall = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--uninstall")
            || a.eq_ignore_ascii_case("-uninstall")
            || a.eq_ignore_ascii_case("/uninstall")
    });
    let is_silent = ofd_core::constants::has_silent_flag(&args);

    let _instance_mutex = match win32::acquire_single_instance_mutex(ofd_core::constants::SETUP_MUTEX) {
        Ok(h) => h,
        Err(()) => {
            let msg = tr(
                "Установщик OpenFrankenDriver уже запущен.",
                "OpenFrankenDriver Setup is already running.",
            );
            win32::log_line(msg);
            if !is_silent {
                win32::show_error_box("openfrankendriver", msg);
            }
            std::process::exit(1);
        }
    };

    let is_clean = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--clean")
            || a.eq_ignore_ascii_case("-clean")
            || a.eq_ignore_ascii_case("/clean")
    });
    let is_nvpi = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--nvpi")
            || a.eq_ignore_ascii_case("-nvpi")
            || a.eq_ignore_ascii_case("/nvpi")
    });
    let allow_wu_drivers = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--no-wu-block")
            || a.eq_ignore_ascii_case("--allow-wu-drivers")
            || a.eq_ignore_ascii_case("/no-wu-block")
    });
    let no_physx = args.iter().any(|a| a.eq_ignore_ascii_case("--no-physx") || a.eq_ignore_ascii_case("/no-physx"));
    let no_hdaudio = args.iter().any(|a| a.eq_ignore_ascii_case("--no-hdaudio") || a.eq_ignore_ascii_case("/no-hdaudio"));
    let no_nvcpl = args.iter().any(|a| a.eq_ignore_ascii_case("--no-nvcpl") || a.eq_ignore_ascii_case("/no-nvcpl"));
    let no_vcpp = args.iter().any(|a| a.eq_ignore_ascii_case("--no-vcpp") || a.eq_ignore_ascii_case("/no-vcpp"));
    let is_dry_run = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--dry-run")
            || a.eq_ignore_ascii_case("-dry-run")
            || a.eq_ignore_ascii_case("/dry-run")
    });

    let pkg_root = resolve_package_root();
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
    opts.install_nvpi = is_nvpi;
    opts.block_wu = !allow_wu_drivers;
    if no_physx { opts.install_physx = false; }
    if no_hdaudio { opts.install_hdaudio = false; }
    if no_nvcpl { opts.install_nvcpl = false; }
    if no_vcpp { opts.install_vcpp = false; }

    if is_dry_run {
        let dry = sys_ops::VirtualOps::for_dry_run(&pkg_root, &meta);
        let code = if is_uninstall {
            match uninstaller::run_uninstall_with_ops(&dry, |_, msg| win32::log_line(&format!("[DRY-RUN] {msg}"))) {
                Ok(_) => 0,
                Err(e) => {
                    win32::log_line(&format!("DRY-RUN UNINSTALL ERROR: {e}"));
                    1
                }
            }
        } else {
            match installer::run_install_with_ops(&dry, &pkg_root, &meta, &sys, &opts, |_, msg| win32::log_line(&format!("[DRY-RUN] {msg}")), |_| {}) {
                Ok(_) => 0,
                Err(e) => {
                    win32::log_line(&format!("DRY-RUN INSTALL ERROR: {e}"));
                    1
                }
            }
        };
        for line in dry.trace.borrow().iter() {
            win32::log_line(&format!("[DRY-RUN-OP] {line}"));
        }
        installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, false);
        std::process::exit(code);
    }

    if is_silent {
        let code = if is_uninstall {
            match uninstaller::run_uninstall(|_, msg| win32::log_line(msg)) {
                Ok(reboot_req) => {
                    uninstaller::schedule_self_cleanup_if_installed(reboot_req);
                    if reboot_req { 3010 } else { 0 }
                }
                Err(e) => {
                    win32::log_line(&format!("SILENT UNINSTALL ERROR: {e}"));
                    1
                }
            }
        } else {
            let res = installer::run_install(&pkg_root, &meta, &sys, &opts, |_, msg| win32::log_line(msg), |_| {});
            if std::env::var_os("OFD_SFX_OWNS_CLEANUP").is_none() {
                installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, false);
            }
            match res {
                Ok(rep) => {
                    if rep.reboot_required { 3010 } else { 0 }
                }
                Err(e) => {
                    win32::log_line(&format!("SILENT INSTALL ERROR: {e}"));
                    1
                }
            }
        };
        std::process::exit(code);
    }

    let seed = win32::tick_count() ^ (std::process::id() as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    let slides = slides::load_from_package(&pkg_root, seed);
    let code = ui::run_gui(pkg_root, meta, sys, slides, is_uninstall, opts);
    std::process::exit(code);
}
