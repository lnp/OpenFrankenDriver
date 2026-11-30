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
    program_data_dir, reset_session_log,
};
pub use ofd_core::win_types::{from_wide, to_wide};

use ffi::*;

pub use devnode::{
    active_nvidia_display_version, check_and_fix_msi_interrupt_mode,
    check_nvidia_gpu_devnode_status, enum_pci_nvidia_devices, has_active_nvidia_display_driver,
    read_windows_diag_info, remove_dangling_root_devices, remove_phantom_nvidia_devices,
    resolve_driver_store_location, uninstall_msi_by_upgrade_codes,
};
pub use ffi::{
    CSIDL_APPDATA, CSIDL_COMMON_DESKTOPDIRECTORY, CSIDL_COMMON_PROGRAMS,
    CSIDL_DESKTOPDIRECTORY, CSIDL_LOCAL_APPDATA, CSIDL_PROGRAMS, GUID, HANDLE, HWND, RegView,
};
#[cfg(test)]
pub use process::run_hidden_timeout;
pub use process::{
    is_service_running, run_hidden_timeout_with_ticks, schedule_dir_delete_on_reboot,
    schedule_dir_self_cleanup, start_service, stop_service, terminate_processes_by_name,
};
pub use registry::{
    reg_delete_tree, reg_delete_value, reg_ensure_key, reg_enum_subkeys, reg_key_exists,
    reg_read_dword, reg_read_string, reg_read_string_checked, reg_set_dword,
    reg_set_expand_string, reg_set_multi_sz, reg_set_string, reg_value_exists,
};

pub fn show_error_box(title: &str, msg: &str) {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            to_wide(msg).as_ptr(),
            to_wide(title).as_ptr(),
            0x0000_0010, /* MB_OK | MB_ICONERROR */
        );
    }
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
        if OpenClipboard(hwnd) == 0 && OpenClipboard(std::ptr::null_mut()) == 0 {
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
    std::env::var_os("ProgramW6432")
        .or_else(|| std::env::var_os("ProgramFiles"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
}

pub fn program_files_x86() -> PathBuf {
    std::env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"))
}

pub fn sh_folder_path(csidl: i32) -> Option<PathBuf> {
    let mut buf = [0u16; 320];
    let hr = unsafe { SHGetFolderPathW(std::ptr::null_mut(), csidl, std::ptr::null_mut(), 0, buf.as_mut_ptr()) };
    if hr == 0 {
        Some(PathBuf::from(from_wide(&buf)))
    } else {
        None
    }
}

pub fn sh_notify_path(path: &Path) {
    let w = to_wide(&path.to_string_lossy());
    unsafe { SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW | SHCNF_FLUSH, w.as_ptr() as *const c_void, std::ptr::null()) };
}

pub fn sh_notify_assoc_changed() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, std::ptr::null(), std::ptr::null()) };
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

/// Enable SE_SHUTDOWN_NAME and trigger clean system reboot.
pub fn reboot_system_now() -> bool {
    const TOKEN_ADJUST_PRIVILEGES: u32 = 0x0020;
    const TOKEN_QUERY: u32 = 0x0008;
    const SE_PRIVILEGE_ENABLED: u32 = 0x0000_0002;
    const EWX_REBOOT: u32 = 0x0000_0002;

    #[repr(C)]
    struct LUID_AND_ATTRIBUTES {
        luid: u64,
        attributes: u32,
    }
    #[repr(C)]
    struct TOKEN_PRIVILEGES {
        privilege_count: u32,
        privileges: [LUID_AND_ATTRIBUTES; 1],
    }

    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) != 0 {
            let mut luid = 0u64;
            let name = to_wide("SeShutdownPrivilege");
            if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0 {
                let tp = TOKEN_PRIVILEGES {
                    privilege_count: 1,
                    privileges: [LUID_AND_ATTRIBUTES { luid, attributes: SE_PRIVILEGE_ENABLED }],
                };
                AdjustTokenPrivileges(token, 0, &tp as *const _ as *const c_void, 0, std::ptr::null_mut(), std::ptr::null_mut());
            }
            CloseHandle(token);
        }
        ExitWindowsEx(EWX_REBOOT, 0x0002_0004 /* SHTDN_REASON_MAJOR_SOFTWARE | MINOR_INSTALLATION */) != 0
    }
}
