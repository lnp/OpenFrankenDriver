//! OpenFrankenDriver Pure-Rust Self-Extracting Launcher (Win32 GDI+ UI + sevenz-turbo).

#![cfg_attr(not(test), windows_subsystem = "windows")]
#![allow(non_snake_case, clippy::upper_case_acronyms)]

mod extract;
mod sfx_meta;
#[cfg(test)]
mod tests;
mod ui;

use std::ffi::c_void;
use std::process::Command;

use ofd_core::cli::{parse_cli_args, write_console};
use ofd_core::constants::{SETUP_MUTEX, SFX_MUTEX};
use ofd_core::i18n::{init_from_args, tr};
use ofd_core::win_types::{to_wide, HWND, OwnedHandle};

use extract::{cleanup_partial_unpack_dir, extract_archive, UiShared};
use sfx_meta::inspect_sfx_exe;
use ui::run_gui_unpack;

fn sfx_usage_text() -> &'static str {
    "OpenFrankenDriver Monolithic SFX Launcher\r\n\
Usage: OpenFrankenDriver.exe [OPTIONS]\r\n\
  --verify                 Verify bounded 7z payload and ;!@OFD@!1 metadata without extracting\r\n\
  --version                Print SFX stub and embedded package version\r\n\
  --help, -h, /?           Show this help message\r\n\
  --silent, -s, /s, /q     Unattended unpack and forward flags to setup.exe\r\n\
  --clean, --nvpi, ...     All setup.exe flags are forwarded automatically"
}

extern "system" {
    fn OpenMutexW(dwDesiredAccess: u32, bInheritHandle: i32, lpName: *const u16) -> *mut c_void;
    fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
}

const MB_OK: u32 = 0x0000_0000;
const MB_ICONERROR: u32 = 0x0000_0010;

pub(crate) fn log_sfx_line(msg: &str) {
    ofd_core::logging::log_line(&format!("[SFX] {msg}"));
}

pub(crate) fn show_error_msg(msg: &str, title: &str) {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            to_wide(msg).as_ptr(),
            to_wide(title).as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn acquire_sfx_single_instance() -> Result<*mut c_void, String> {
    let err_msg = tr(
        "Установщик или распаковщик OpenFrankenDriver уже запущен.",
        "OpenFrankenDriver extractor or setup is already running.",
    );
    let existing = unsafe {
        OwnedHandle::new(OpenMutexW(0x0010_0000 /* SYNCHRONIZE */, 0, to_wide(SETUP_MUTEX).as_ptr()))
    };
    if existing.is_some() {
        return Err(err_msg.to_string());
    }
    ofd_core::logging::acquire_single_instance_mutex(SFX_MUTEX).map_err(|()| err_msg.to_string())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    init_from_args(&args);
    let cli = parse_cli_args(&args, true);

    if let Some(ref custom_log) = cli.log_file {
        ofd_core::logging::set_custom_log_path(custom_log);
    }

    if cli.help {
        write_console(sfx_usage_text());
        std::process::exit(0);
    }

    let is_silent = cli.silent;
    if !cli.unknown.is_empty() {
        let msg = format!(
            "{}: {}",
            tr("Неизвестный аргумент командной строки", "Unknown command-line argument(s)"),
            cli.unknown.join(" ")
        );
        log_sfx_line(&msg);
        write_console(&format!("{msg}\r\n\r\n{}", sfx_usage_text()));
        std::process::exit(2);
    }

    if cli.version {
        let payload_ver = std::env::current_exe()
            .ok()
            .and_then(|p| inspect_sfx_exe(&p).ok())
            .map(|m| m.version)
            .unwrap_or_else(|| "unbundled".to_string());
        write_console(&format!("open_franken_sfx {} (payload={})", env!("CARGO_PKG_VERSION"), payload_ver));
        std::process::exit(0);
    }

    if cli.verify {
        let exe_path = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                let msg = format!("VERIFY ERROR: current_exe failed: {e}");
                log_sfx_line(&msg);
                write_console(&msg);
                std::process::exit(1);
            }
        };
        match inspect_sfx_exe(&exe_path) {
            Ok(m) => {
                write_console(&format!(
                    "OK: version={} archive_offset={} archive_len={} install_dir={}",
                    m.version,
                    m.archive_offset,
                    m.archive_len,
                    m.install_dir.display()
                ));
                std::process::exit(0);
            }
            Err(e) => {
                let msg = format!("VERIFY ERROR: {e}");
                log_sfx_line(&msg);
                write_console(&msg);
                std::process::exit(1);
            }
        }
    }

    let _sfx_mutex = match acquire_sfx_single_instance() {
        Ok(h) => h,
        Err(msg) => {
            log_sfx_line(&msg);
            if !is_silent {
                show_error_msg(&msg, "openfrankendriver");
            }
            std::process::exit(1);
        }
    };

    let exe_path = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            let msg = format!("current_exe failed: {e}");
            log_sfx_line(&msg);
            if !is_silent {
                show_error_msg(&msg, "openfrankendriver");
            }
            std::process::exit(1);
        }
    };

    let meta = match inspect_sfx_exe(&exe_path) {
        Ok(m) => m,
        Err(e) => {
            log_sfx_line(&format!("inspect_sfx_exe failed: {e}"));
            if !is_silent {
                show_error_msg(&e, "openfrankendriver");
            }
            std::process::exit(1);
        }
    };

    if is_silent {
        let shared = UiShared::new();
        if let Err(e) = extract_archive(&exe_path, &meta, &shared) {
            log_sfx_line(&format!("Silent extract failed: {e}"));
            cleanup_partial_unpack_dir(&meta.install_dir);
            std::process::exit(1);
        }
        let setup_exe = meta.install_dir.join("setup.exe");
        let code = match Command::new(&setup_exe)
            .current_dir(&meta.install_dir)
            .env("OFD_SFX_OWNS_CLEANUP", "1")
            .args(&args)
            .status()
        {
            Ok(st) => st.code().unwrap_or(0),
            Err(e) => {
                log_sfx_line(&format!("Silent setup.exe launch failed: {e}"));
                1
            }
        };
        cleanup_partial_unpack_dir(&meta.install_dir);
        std::process::exit(code);
    }

    let code = run_gui_unpack(exe_path, meta, args);
    std::process::exit(code);
}
