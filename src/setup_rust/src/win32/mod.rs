//! Native Win32 helpers: Registry (32/64 view), SetupAPI, Service Control, MSI, Processes, Logging.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

mod devnode;
mod ffi;
mod process;
mod registry;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::path::{Path, PathBuf};

pub use ofd_core::logging::{
    acquire_single_instance_mutex, get_live_log_text, log_file_path, log_line,
    program_data_dir, reset_session_log, sh_folder_path,
};
pub use ofd_core::win_types::to_wide;

use ffi::*;

pub use devnode::{
    active_nvidia_display_state, check_and_fix_msi_interrupt_mode,
    check_nvidia_gpu_devnode_status, enum_pci_nvidia_devices, EnumDevice,
    read_windows_diag_info, remove_dangling_root_devices, remove_phantom_nvidia_devices,
    resolve_driver_store_inf_path, resolve_driver_store_location, uninstall_msi_by_upgrade_codes,
};
pub use ffi::{
    CSIDL_APPDATA, CSIDL_COMMON_DESKTOPDIRECTORY, CSIDL_COMMON_PROGRAMS,
    CSIDL_DESKTOPDIRECTORY, CSIDL_LOCAL_APPDATA, CSIDL_PROGRAMS, GUID, HANDLE, HWND, RegView,
};
#[cfg(test)]
pub use process::run_hidden_timeout;
pub use process::{
    delete_service, is_service_running, run_hidden_timeout_with_ticks,
    schedule_dir_delete_on_reboot, schedule_dir_self_cleanup, start_service, stop_service,
    terminate_processes_by_name, terminate_processes_by_names,
};
pub use registry::{
    reg_delete_tree, reg_delete_value, reg_ensure_key, reg_enum_subkeys, reg_key_exists,
    reg_read_dword, reg_read_string, reg_read_string_checked, reg_set_dword,
    reg_set_expand_string, reg_set_multi_sz, reg_set_string, reg_value_exists,
};

pub use ofd_core::gdi_shared::{confirm_yesno_warning_box, show_error_box, show_error_box_owned};

/// Restrict runtime DLL loading to `System32` (+ SxS activation context / explicit full paths)
/// to harden against accidental DLL search-order hijacking from `Downloads`.
pub fn harden_dll_search_order() {
    const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    }
}

/// Open an external URL without inheriting admin rights directly into a browser child when possible
/// (Explorer delegates URL launch at desktop user integrity level).
pub fn open_url_external(url: &str) {
    let explorer = PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()))
        .join("explorer.exe");
    if explorer.is_file() && std::process::Command::new(&explorer).arg(url).spawn().is_ok() {
        return;
    }
    let _ = std::process::Command::new("cmd").args(["/c", "start", "", url]).spawn();
}

/// Copy UTF-8 string to Windows Clipboard as CF_UNICODETEXT (CRLF normalized).
pub fn set_clipboard_unicode(hwnd: HWND, text: &str) -> bool {
    let normalized = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut wide: Vec<u16> = normalized.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * 2;

    const GMEM_MOVEABLE: u32 = 0x0002;
    const GMEM_ZEROINIT: u32 = 0x0040;
    const CF_UNICODETEXT: u32 = 13;

    unsafe {
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(hwnd) != 0 || OpenClipboard(std::ptr::null_mut()) != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        if !opened {
            return false;
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            return false;
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr, byte_len);
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            return false;
        }
        CloseClipboard();
    }
    true
}

pub fn tick_count() -> u64 {
    unsafe { GetTickCount64() }
}

pub fn is_safe_mode() -> bool {
    unsafe { GetSystemMetrics(67 /* SM_CLEANBOOT */) != 0 }
}

pub fn system_directory() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    PathBuf::from(root).join("System32")
}

pub fn syswow_directory() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    PathBuf::from(root).join("SysWOW64")
}

pub fn program_files_64() -> PathBuf {
    ofd_core::logging::program_files_64()
}

pub fn program_files_x86() -> PathBuf {
    ofd_core::logging::program_files_x86()
}

fn sh_notify_event(event_id: i32, path: &Path) {
    let w = to_wide(&path.to_string_lossy());
    unsafe { SHChangeNotify(event_id, SHCNF_PATHW | SHCNF_FLUSHNOWAIT, w.as_ptr() as *const c_void, std::ptr::null()) };
}

pub fn sh_notify_create(path: &Path) {
    sh_notify_event(SHCNE_CREATE, path);
}

pub fn sh_notify_delete(path: &Path) {
    sh_notify_event(SHCNE_DELETE, path);
}

pub fn sh_notify_updatedir(dir: &Path) {
    sh_notify_event(SHCNE_UPDATEDIR, dir);
}

pub fn sh_notify_assoc_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSHNOWAIT, std::ptr::null(), std::ptr::null()) };
}

pub fn broadcast_env_change() {
    let env_w = to_wide("Environment");
    let mut res: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env_w.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            3000,
            &mut res,
        );
    }
}

/// Enable SE_SHUTDOWN_NAME and trigger clean system reboot (returning error diagnostics on failure).
pub fn reboot_system_now_detailed() -> Result<(), String> {
    ofd_core::win_api::reboot_system_now_detailed()
}

/// Enable SE_SHUTDOWN_NAME and trigger clean system reboot.
#[allow(dead_code)]
pub fn reboot_system_now() -> bool {
    ofd_core::win_api::reboot_system_now()
}

fn format_upper_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02X}");
    }
    s
}

unsafe fn cert_context_sha1(ctx: *const c_void) -> Option<String> {
    const CERT_SHA1_HASH_PROP_ID: u32 = 3;
    if ctx.is_null() {
        return None;
    }
    let mut len: u32 = 0;
    if CertGetCertificateContextProperty(ctx, CERT_SHA1_HASH_PROP_ID, std::ptr::null_mut(), &mut len) == 0 || len == 0 || len > 64 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if CertGetCertificateContextProperty(ctx, CERT_SHA1_HASH_PROP_ID, buf.as_mut_ptr(), &mut len) == 0 {
        return None;
    }
    Some(format_upper_hex(&buf[..len as usize]))
}

struct CerFileHandles {
    store: HANDLE,
    msg: HANDLE,
    ctx: *const c_void,
}

impl Drop for CerFileHandles {
    fn drop(&mut self) {
        unsafe {
            if !self.ctx.is_null() {
                CertFreeCertificateContext(self.ctx);
            }
            if !self.store.is_null() {
                CertCloseStore(self.store, 0);
            }
            if !self.msg.is_null() {
                CryptMsgClose(self.msg);
            }
        }
    }
}

fn query_cer_file(cer_path: &Path) -> Result<CerFileHandles, String> {
    const CERT_QUERY_OBJECT_FILE: u32 = 1;
    const CERT_QUERY_CONTENT_FLAG_CERT: u32 = 1 << 1;
    const CERT_QUERY_FORMAT_FLAG_ALL: u32 = 0xE;

    let w = to_wide(&cer_path.to_string_lossy());
    let mut enc: u32 = 0;
    let mut ctype: u32 = 0;
    let mut ftype: u32 = 0;
    let mut store: HANDLE = std::ptr::null_mut();
    let mut msg: HANDLE = std::ptr::null_mut();
    let mut ctx: *const c_void = std::ptr::null();
    let ok = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            w.as_ptr() as *const c_void,
            CERT_QUERY_CONTENT_FLAG_CERT,
            CERT_QUERY_FORMAT_FLAG_ALL,
            0,
            &mut enc,
            &mut ctype,
            &mut ftype,
            &mut store,
            &mut msg,
            &mut ctx,
        )
    };
    let handles = CerFileHandles { store, msg, ctx };
    if ok == 0 || handles.ctx.is_null() {
        return Err(format!("Invalid X.509 certificate file: {}", cer_path.display()));
    }
    Ok(handles)
}

fn read_cer_sha1_thumbprint(cer_path: &Path) -> Result<String, String> {
    let handles = query_cer_file(cer_path)?;
    let hash = unsafe { cert_context_sha1(handles.ctx) };
    hash.ok_or_else(|| format!("Failed reading SHA-1 thumbprint from {}", cer_path.display()))
}

const CERT_STORE_PROV_SYSTEM_W: *const c_void = 10usize as *const c_void;
const CERT_SYSTEM_STORE_LOCAL_MACHINE: u32 = 0x0002_0000;
const CERT_STORE_OPEN_EXISTING_FLAG: u32 = 0x0000_4000;
const CERT_STORE_ADD_REPLACE_EXISTING: u32 = 3;

/// Import an X.509 certificate file into a LocalMachine certificate store (`Root`, `CA`, `TrustedPublisher`)
/// natively via `crypt32.dll`. Returns `Ok(true)` if newly added or `Ok(false)` if an identical thumbprint
/// was already present in that store (still refreshed with `CERT_STORE_ADD_REPLACE_EXISTING`).
pub fn import_cert_to_machine_store(
    store_name: &str,
    cer_path: &Path,
    expected_thumbprint: Option<&str>,
) -> Result<bool, String> {
    let handles = query_cer_file(cer_path)?;
    let target_sha1 = unsafe { cert_context_sha1(handles.ctx) }
        .ok_or_else(|| format!("Failed reading SHA-1 thumbprint from {}", cer_path.display()))?;
    if let Some(exp) = expected_thumbprint.map(str::trim).filter(|s| !s.is_empty()) {
        if !target_sha1.eq_ignore_ascii_case(exp) {
            return Err(format!(
                "Certificate TOCTOU mismatch for {}: expected {exp}, got {target_sha1}",
                cer_path.display()
            ));
        }
    }

    let w_store = to_wide(store_name);
    let h_store = unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            0,
            0,
            CERT_SYSTEM_STORE_LOCAL_MACHINE,
            w_store.as_ptr() as *const c_void,
        )
    };
    if h_store.is_null() {
        let err = unsafe { GetLastError() };
        return Err(format!("CertOpenStore(LocalMachine\\{store_name}) failed err={err}"));
    }

    let mut already_present = false;
    unsafe {
        let mut prev: *const c_void = std::ptr::null();
        loop {
            let cur = CertEnumCertificatesInStore(h_store, prev);
            if cur.is_null() {
                break;
            }
            if cert_context_sha1(cur).is_some_and(|h| h.eq_ignore_ascii_case(&target_sha1)) {
                already_present = true;
                CertFreeCertificateContext(cur);
                break;
            }
            prev = cur;
        }
    }

    let ok = unsafe {
        CertAddCertificateContextToStore(
            h_store,
            handles.ctx,
            CERT_STORE_ADD_REPLACE_EXISTING,
            std::ptr::null_mut(),
        )
    };
    let add_err = if ok == 0 { unsafe { GetLastError() } } else { 0 };
    unsafe { CertCloseStore(h_store, 0); }
    if ok == 0 {
        return Err(format!("CertAddCertificateContextToStore(LocalMachine\\{store_name}) failed err={add_err}"));
    }
    log_line(&format!(
        "CERT_STORE({store_name}): sha1={target_sha1} already_present={already_present} imported ok"
    ));
    Ok(!already_present)
}

/// Delete all certificates matching SHA-1 `thumbprint` from a LocalMachine certificate store via `crypt32.dll`.
pub fn delete_cert_from_machine_store(store_name: &str, thumbprint: &str) -> Result<usize, String> {
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    let thumb = thumbprint.trim();
    if thumb.is_empty() {
        return Ok(0);
    }
    let w_store = to_wide(store_name);
    let h_store = unsafe {
        CertOpenStore(
            CERT_STORE_PROV_SYSTEM_W,
            0,
            0,
            CERT_SYSTEM_STORE_LOCAL_MACHINE | CERT_STORE_OPEN_EXISTING_FLAG,
            w_store.as_ptr() as *const c_void,
        )
    };
    if h_store.is_null() {
        let err = unsafe { GetLastError() };
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(0);
        }
        return Err(format!("CertOpenStore(LocalMachine\\{store_name}) failed err={err}"));
    }

    let mut deleted = 0usize;
    'outer: loop {
        let mut prev: *const c_void = std::ptr::null();
        loop {
            let cur = unsafe { CertEnumCertificatesInStore(h_store, prev) };
            if cur.is_null() {
                break 'outer;
            }
            let matched = unsafe { cert_context_sha1(cur) }
                .is_some_and(|h| h.eq_ignore_ascii_case(thumb));
            if matched {
                let dup = unsafe { CertDuplicateCertificateContext(cur) };
                unsafe { CertFreeCertificateContext(cur); }
                if dup.is_null() {
                    let err = unsafe { GetLastError() };
                    unsafe { CertCloseStore(h_store, 0); }
                    return Err(format!("CertDuplicateCertificateContext({store_name}) failed err={err}"));
                }
                if unsafe { CertDeleteCertificateFromStore(dup) } == 0 {
                    let err = unsafe { GetLastError() };
                    unsafe { CertCloseStore(h_store, 0); }
                    return Err(format!("CertDeleteCertificateFromStore({store_name}) failed err={err}"));
                }
                deleted += 1;
                // Restart store enumeration from NULL so deletion cannot invalidate iterator state.
                continue 'outer;
            }
            prev = cur;
        }
    }
    unsafe { CertCloseStore(h_store, 0); }
    if deleted > 0 {
        log_line(&format!("CERT_STORE({store_name}): deleted {deleted} cert(s) matching {thumb}"));
    }
    Ok(deleted)
}

fn collect_pkcs7_cert_sha1s(signed_file: &Path) -> Option<Vec<String>> {
    const CERT_QUERY_OBJECT_FILE: u32 = 1;
    const CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED: u32 = 1 << 8;
    const CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED: u32 = 1 << 10;
    const CERT_QUERY_FORMAT_FLAG_ALL: u32 = 0xE;

    let w = to_wide(&signed_file.to_string_lossy());
    let mut enc: u32 = 0;
    let mut ctype: u32 = 0;
    let mut ftype: u32 = 0;
    let mut store: HANDLE = std::ptr::null_mut();
    let mut msg: HANDLE = std::ptr::null_mut();
    let mut ctx: *const c_void = std::ptr::null();
    let ok = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            w.as_ptr() as *const c_void,
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED | CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_ALL,
            0,
            &mut enc,
            &mut ctype,
            &mut ftype,
            &mut store,
            &mut msg,
            &mut ctx,
        )
    };
    if ok == 0 || store.is_null() {
        unsafe {
            if !ctx.is_null() {
                CertFreeCertificateContext(ctx);
            }
            if !store.is_null() {
                CertCloseStore(store, 0);
            }
            if !msg.is_null() {
                CryptMsgClose(msg);
            }
        }
        return None;
    }
    let mut hashes = Vec::new();
    unsafe {
        let mut prev: *const c_void = std::ptr::null();
        loop {
            let cur = CertEnumCertificatesInStore(store, prev);
            if cur.is_null() {
                break;
            }
            if let Some(h) = cert_context_sha1(cur) {
                hashes.push(h);
            }
            prev = cur;
        }
        if !ctx.is_null() {
            CertFreeCertificateContext(ctx);
        }
        CertCloseStore(store, 0);
        if !msg.is_null() {
            CryptMsgClose(msg);
        }
    }
    Some(hashes)
}

/// Verify `cer_path` is a valid X.509 cert matching BOTH `setup.exe` (when signed) and `catalog_path` (when signed),
/// returning its uppercase SHA-1 thumbprint for ARP tracking & clean removal.
pub fn verify_package_cer_and_thumbprint(cer_path: &Path, catalog_path: &Path) -> Result<Option<String>, String> {
    let thumb = read_cer_sha1_thumbprint(cer_path)?;
    if let Ok(cur_exe) = std::env::current_exe() {
        if let Some(exe_certs) = collect_pkcs7_cert_sha1s(&cur_exe) {
            if !exe_certs.iter().any(|h| h == &thumb) {
                return Err(format!(
                    "Certificate mismatch: FrankenDriver.cer ({thumb}) is not part of setup.exe Authenticode signature."
                ));
            }
        }
    }
    if !catalog_path.as_os_str().is_empty() {
        if !catalog_path.is_file() {
            return Err(format!("Catalog file is missing: {}", catalog_path.display()));
        }
        let cat_certs = collect_pkcs7_cert_sha1s(catalog_path).ok_or_else(|| {
            format!(
                "Catalog signature is missing or invalid: {}",
                catalog_path.display()
            )
        })?;
        if !cat_certs.iter().any(|h| h == &thumb) {
            return Err(format!(
                "Certificate mismatch: FrankenDriver.cer ({thumb}) does not match {} signature.",
                catalog_path.display()
            ));
        }
    }
    Ok(Some(thumb))
}
