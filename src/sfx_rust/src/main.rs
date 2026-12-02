//! OpenFrankenDriver Pure-Rust Self-Extracting Launcher (Win32 GDI UI + sevenz-turbo).

#![cfg_attr(not(test), windows_subsystem = "windows")]
#![allow(non_snake_case, clippy::upper_case_acronyms)]

mod extract;
mod sfx_meta;
#[cfg(test)]
mod tests;
mod ui;

use std::ffi::c_void;
use std::process::Command;

use ofd_core::cli::{cli_has_conflict, parse_cli_args, resolve_forwarded_cli_paths, write_console, write_json_report, CliArgs};
use ofd_core::constants::{APP_DIR_NAME, ARP_KEY_PATH, SETUP_MUTEX, SFX_MUTEX, UNINSTALLER_EXE};
use ofd_core::i18n::{init_from_lang, tr};
use ofd_core::win_types::{to_wide, HWND, OwnedHandle};

use extract::{cleanup_partial_unpack_dir, extract_archive, verify_archive_headers, UiShared};
use sfx_meta::inspect_sfx_exe;
use ui::run_gui_unpack;

fn write_sfx_json_report(
    report_path: Option<&std::path::Path>,
    mode: &str,
    ok: bool,
    exit_code: i32,
    driver_version: &str,
    err_msg: Option<&str>,
) {
    let errs: Vec<String> = err_msg.map(|m| vec![m.to_string()]).unwrap_or_default();
    write_json_report(report_path, mode, ok, exit_code, driver_version, &[], &errs);
}

fn sfx_usage_text() -> &'static str {
    "OpenFrankenDriver Monolithic SFX Launcher\r\n\
Usage: OpenFrankenDriver.exe [OPTIONS]\r\n\
  --verify                 Verify bounded 7z payload and ;!@OFD@!1 metadata without extracting\r\n\
  --verify-installed       Forward verification to installed uninstaller.exe without extracting\r\n\
  --uninstall, /uninstall  Forward uninstall to installed uninstaller.exe without extracting\r\n\
  --version                Print SFX stub and embedded package version\r\n\
  --help, -h, /?           Show this help message\r\n\
  --silent, -s, /s, /q     Unattended unpack and forward flags to setup.exe\r\n\
  --log-file <path>        Override setup.log path (resolved relative to caller CWD)\r\n\
  --report-json <path>     Write machine-readable JSON report (resolved relative to caller CWD)\r\n\
  --lang=ru|en             Force UI/log language\r\n\
  --clean, --nvpi, ...     All runtime setup.exe flags (--allow-wu-drivers, --no-*, etc.) are forwarded"
}

pub(crate) fn validate_sfx_cli_guard(cli: &CliArgs) -> Result<(), &'static str> {
    if cli.package_dir.is_some() || cli.validate_package || cli.dry_run {
        return Err(tr(
            "Флаги --package-dir, --validate-package и --dry-run поддерживаются только при прямом запуске setup.exe (без распаковки архива).",
            "Flags --package-dir, --validate-package, and --dry-run are only supported by setup.exe directly (without unpacking the SFX archive).",
        ));
    }
    if cli_has_conflict(cli) {
        return Err(tr(
            "Конфликт флагов командной строки: несовместимые режимы или взаимоисключающие параметры.",
            "Conflicting CLI flags: incompatible modes or mutually exclusive options.",
        ));
    }
    Ok(())
}

#[link(name = "advapi32")]
extern "system" {
    fn RegOpenKeyExW(
        hKey: *mut c_void,
        lpSubKey: *const u16,
        ulOptions: u32,
        samDesired: u32,
        phkResult: *mut *mut c_void,
    ) -> i32;
    fn RegQueryValueExW(
        hKey: *mut c_void,
        lpValueName: *const u16,
        lpReserved: *mut u32,
        lpType: *mut u32,
        lpData: *mut u8,
        lpcbData: *mut u32,
    ) -> i32;
    fn RegCloseKey(hKey: *mut c_void) -> i32;
}

fn read_arp_reg_string(value_name: &str) -> Option<String> {
    const HKEY_LOCAL_MACHINE: *mut c_void = 0x8000_0002usize as *mut c_void;
    const KEY_READ_WOW64_64KEY: u32 = 0x0002_0019 | 0x0000_0100;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;

    let subkey = ARP_KEY_PATH.strip_prefix(r"HKLM\").unwrap_or(ARP_KEY_PATH);
    let mut hkey: *mut c_void = std::ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, to_wide(subkey).as_ptr(), 0, KEY_READ_WOW64_64KEY, &mut hkey) };
    if rc != 0 || hkey.is_null() {
        return None;
    }
    let mut typ = 0u32;
    let mut bytes = 0u32;
    let val_w = to_wide(value_name);
    let q_rc = unsafe { RegQueryValueExW(hkey, val_w.as_ptr(), std::ptr::null_mut(), &mut typ, std::ptr::null_mut(), &mut bytes) };
    if q_rc != 0 || !matches!(typ, REG_SZ | REG_EXPAND_SZ) || bytes < 2 {
        unsafe { RegCloseKey(hkey) };
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize + 1) / 2 + 1];
    let mut cap = (buf.len() * 2) as u32;
    let q_rc2 = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null_mut(),
            &mut typ,
            buf.as_mut_ptr() as *mut u8,
            &mut cap,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if q_rc2 != 0 {
        return None;
    }
    let s = ofd_core::win_types::from_wide(&buf).trim().to_string();
    (!s.is_empty()).then_some(s)
}

pub(crate) fn parse_exe_path_from_cmd(raw: &str) -> Option<std::path::PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_part = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
        &trimmed[..idx + 4]
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    let clean = exe_part.trim();
    (!clean.is_empty()).then(|| std::path::PathBuf::from(clean))
}

fn resolve_installed_uninstaller_path() -> Option<std::path::PathBuf> {
    if let Some(loc) = read_arp_reg_string("InstallLocation") {
        let p = std::path::PathBuf::from(loc).join(UNINSTALLER_EXE);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(cmd) = read_arp_reg_string("UninstallString").or_else(|| read_arp_reg_string("QuietUninstallString")) {
        if let Some(p) = parse_exe_path_from_cmd(&cmd).filter(|p| p.is_file()) {
            return Some(p);
        }
    }
    let candidate = ofd_core::logging::program_files_64()
        .join(APP_DIR_NAME)
        .join(UNINSTALLER_EXE);
    candidate.is_file().then_some(candidate)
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

fn acquire_sfx_single_instance() -> Result<OwnedHandle, String> {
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
    let cli = parse_cli_args(&args, true);
    init_from_lang(cli.lang_is_ru);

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
        write_sfx_json_report(cli.report_json.as_deref(), "sfx-cli-error", false, 2, "", Some(&msg));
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
                write_sfx_json_report(cli.report_json.as_deref(), "sfx-verify", false, 1, "", Some(&msg));
                write_console(&msg);
                std::process::exit(1);
            }
        };
        match inspect_sfx_exe(&exe_path).and_then(|m| verify_archive_headers(&exe_path, &m).map(|cnt| (m, cnt))) {
            Ok((m, file_cnt)) => {
                write_sfx_json_report(cli.report_json.as_deref(), "sfx-verify", true, 0, &m.version, None);
                write_console(&format!(
                    "OK: version={} archive_offset={} archive_len={} files={} install_dir={}",
                    m.version,
                    m.archive_offset,
                    m.archive_len,
                    file_cnt,
                    m.install_dir.display()
                ));
                std::process::exit(0);
            }
            Err(e) => {
                let msg = format!("VERIFY ERROR: {e}");
                log_sfx_line(&msg);
                write_sfx_json_report(cli.report_json.as_deref(), "sfx-verify", false, 1, "", Some(&msg));
                write_console(&msg);
                std::process::exit(1);
            }
        }
    }

    if let Err(msg) = validate_sfx_cli_guard(&cli) {
        log_sfx_line(&format!("CLI GUARD: {msg}"));
        write_sfx_json_report(cli.report_json.as_deref(), "sfx-cli-error", false, 2, "", Some(msg));
        write_console(&format!("{msg}\r\n\r\n{}", sfx_usage_text()));
        if !is_silent {
            show_error_msg(msg, "openfrankendriver");
        }
        std::process::exit(2);
    }

    let forwarded_args = std::env::current_dir()
        .map(|cwd| resolve_forwarded_cli_paths(&args, &cwd))
        .unwrap_or_else(|_| args.clone());

    if cli.verify_installed {
        let Some(uninst) = resolve_installed_uninstaller_path() else {
            let msg = tr(
                "VERIFY ERROR: OpenFrankenDriver не установлен (uninstaller.exe не найден).",
                "VERIFY ERROR: OpenFrankenDriver is not installed (uninstaller.exe not found).",
            );
            log_sfx_line(msg);
            write_sfx_json_report(cli.report_json.as_deref(), "verify-installed", false, 1, "", Some(msg));
            write_console(msg);
            if !is_silent {
                show_error_msg(msg, "openfrankendriver");
            }
            std::process::exit(1);
        };
        let code = match Command::new(&uninst).args(&forwarded_args).status() {
            Ok(st) => st.code().unwrap_or(1),
            Err(e) => {
                let msg = format!("VERIFY ERROR: failed to launch {}: {e}", uninst.display());
                log_sfx_line(&msg);
                write_sfx_json_report(cli.report_json.as_deref(), "verify-installed", false, 1, "", Some(&msg));
                write_console(&msg);
                if !is_silent {
                    show_error_msg(&msg, "openfrankendriver");
                }
                1
            }
        };
        std::process::exit(code);
    }

    if cli.uninstall {
        let _sfx_mutex = match acquire_sfx_single_instance() {
            Ok(h) => h,
            Err(msg) => {
                log_sfx_line(&msg);
                write_sfx_json_report(cli.report_json.as_deref(), "uninstall-mutex-busy", false, 1, "", Some(&msg));
                write_console(&msg);
                if !is_silent {
                    show_error_msg(&msg, "openfrankendriver");
                }
                std::process::exit(1);
            }
        };
        let Some(uninst) = resolve_installed_uninstaller_path() else {
            let msg = tr(
                "UNINSTALL ERROR: OpenFrankenDriver не установлен (uninstaller.exe не найден).",
                "UNINSTALL ERROR: OpenFrankenDriver is not installed (uninstaller.exe not found).",
            );
            log_sfx_line(msg);
            write_sfx_json_report(cli.report_json.as_deref(), "uninstall", false, 1, "", Some(msg));
            write_console(msg);
            if !is_silent {
                show_error_msg(msg, "openfrankendriver");
            }
            std::process::exit(1);
        };
        let code = match Command::new(&uninst).args(&forwarded_args).status() {
            Ok(st) => st.code().unwrap_or(1),
            Err(e) => {
                let msg = format!("UNINSTALL ERROR: failed to launch {}: {e}", uninst.display());
                log_sfx_line(&msg);
                write_sfx_json_report(cli.report_json.as_deref(), "uninstall", false, 1, "", Some(&msg));
                write_console(&msg);
                if !is_silent {
                    show_error_msg(&msg, "openfrankendriver");
                }
                1
            }
        };
        std::process::exit(code);
    }

    let _sfx_mutex = match acquire_sfx_single_instance() {
        Ok(h) => h,
        Err(msg) => {
            log_sfx_line(&msg);
            write_sfx_json_report(cli.report_json.as_deref(), "sfx-mutex-busy", false, 1, "", Some(&msg));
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
            write_sfx_json_report(cli.report_json.as_deref(), "sfx-error", false, 1, "", Some(&msg));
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
            write_sfx_json_report(cli.report_json.as_deref(), "sfx-inspect-error", false, 1, "", Some(&e));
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
            write_sfx_json_report(cli.report_json.as_deref(), "sfx-extract-error", false, 1, &meta.version, Some(&e));
            cleanup_partial_unpack_dir(&meta.install_dir);
            std::process::exit(1);
        }
        let setup_exe = meta.install_dir.join("setup.exe");
        let code = match Command::new(&setup_exe)
            .current_dir(&meta.install_dir)
            .env("OFD_SFX_OWNS_CLEANUP", "1")
            .args(&forwarded_args)
            .status()
        {
            Ok(st) => st.code().unwrap_or(1),
            Err(e) => {
                let msg = format!("Silent setup.exe launch failed: {e}");
                log_sfx_line(&msg);
                write_sfx_json_report(cli.report_json.as_deref(), "sfx-launch-error", false, 1, &meta.version, Some(&msg));
                1
            }
        };
        cleanup_partial_unpack_dir(&meta.install_dir);
        std::process::exit(code);
    }

    let code = run_gui_unpack(exe_path, meta, forwarded_args);
    std::process::exit(code);
}
