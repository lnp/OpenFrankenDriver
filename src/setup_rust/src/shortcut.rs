//! Native COM IShellLinkW shortcut creation & cleanup for Control Panel / NVPI.

use std::ffi::c_void;
use std::fs;
use std::path::Path;

use crate::win32::{self, to_wide, GUID};

const CLSID_SHELL_LINK: GUID = GUID {
    data1: 0x00021401,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_ISHELL_LINK_W: GUID = GUID {
    data1: 0x000214F9,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};
const IID_IPERSIST_FILE: GUID = GUID {
    data1: 0x0000010B,
    data2: 0x0000,
    data3: 0x0000,
    data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
};

extern "system" {
    fn CoInitializeEx(pvReserved: *const c_void, dwCoInit: u32) -> i32;
    fn CoUninitialize();
    fn CoCreateInstance(
        rclsid: *const GUID,
        pUnkOuter: *mut c_void,
        dwClsContext: u32,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> i32;
}

unsafe fn vtbl_slot(obj: *mut c_void, idx: usize) -> usize {
    let vtbl = *(obj as *const *const usize);
    *vtbl.add(idx)
}

struct ComGuard {
    should_uninit: bool,
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct ComPtr(*mut c_void);

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                type FnRelease = unsafe extern "system" fn(*mut c_void) -> u32;
                let release: FnRelease = std::mem::transmute(vtbl_slot(self.0, 2));
                release(self.0);
            }
        }
    }
}

fn check_hr(stage: &str, hr: i32) -> Result<(), String> {
    if hr < 0 {
        Err(format!("{stage} failed: 0x{hr:08X}"))
    } else {
        Ok(())
    }
}

pub fn create_shortcut(
    lnk_path: &Path,
    target_path: &Path,
    work_dir: &Path,
    icon_path: &Path,
    desc: &str,
) -> Result<(), String> {
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

    unsafe {
        let hr_init = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED);
        if hr_init < 0 && hr_init != RPC_E_CHANGED_MODE {
            return Err(format!("CoInitializeEx failed: 0x{hr_init:08X}"));
        }
        let _com = ComGuard {
            should_uninit: hr_init >= 0,
        };

        let mut psl_raw: *mut c_void = std::ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut psl_raw,
        );
        if hr < 0 || psl_raw.is_null() {
            return Err(format!("CoCreateInstance(ShellLink) failed: 0x{hr:08X}"));
        }
        let psl = ComPtr(psl_raw);

        type FnSetStr = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;
        type FnSetIcon = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;
        type FnQi = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;
        type FnSave = unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32;

        let set_desc: FnSetStr = std::mem::transmute(vtbl_slot(psl.0, 7)); // IShellLinkW::SetDescription
        let set_work: FnSetStr = std::mem::transmute(vtbl_slot(psl.0, 9)); // IShellLinkW::SetWorkingDirectory
        let set_icon: FnSetIcon = std::mem::transmute(vtbl_slot(psl.0, 17)); // IShellLinkW::SetIconLocation
        let set_path: FnSetStr = std::mem::transmute(vtbl_slot(psl.0, 20)); // IShellLinkW::SetPath
        let qi: FnQi = std::mem::transmute(vtbl_slot(psl.0, 0));

        let w_target = to_wide(&target_path.to_string_lossy());
        let w_work = to_wide(&work_dir.to_string_lossy());
        let w_icon = to_wide(&icon_path.to_string_lossy());
        let w_desc = to_wide(desc);

        check_hr("IShellLinkW::SetPath", set_path(psl.0, w_target.as_ptr()))?;
        check_hr("IShellLinkW::SetWorkingDirectory", set_work(psl.0, w_work.as_ptr()))?;
        check_hr("IShellLinkW::SetDescription", set_desc(psl.0, w_desc.as_ptr()))?;
        check_hr("IShellLinkW::SetIconLocation", set_icon(psl.0, w_icon.as_ptr(), 0))?;

        let mut ppf_raw: *mut c_void = std::ptr::null_mut();
        check_hr("IUnknown::QueryInterface(IPersistFile)", qi(psl.0, &IID_IPERSIST_FILE, &mut ppf_raw))?;
        if ppf_raw.is_null() {
            return Err("QueryInterface(IPersistFile) returned null".to_string());
        }
        let ppf = ComPtr(ppf_raw);
        let save: FnSave = std::mem::transmute(vtbl_slot(ppf.0, 6)); // IPersistFile::Save
        let _ = fs::remove_file(lnk_path);
        let w_lnk = to_wide(&lnk_path.to_string_lossy());
        check_hr("IPersistFile::Save", save(ppf.0, w_lnk.as_ptr(), 1))?;
        win32::sh_notify_create(lnk_path);
        if let Some(parent) = lnk_path.parent() {
            win32::sh_notify_updatedir(parent);
        }
        Ok(())
    }
}

fn remove_shortcuts_where<F: Fn(&str) -> bool>(dir: &Path, pred: F) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut removed_any = false;
    for ent in entries.flatten() {
        let p = ent.path();
        if !p.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("lnk")).unwrap_or(false) {
            continue;
        }
        let name = ent.file_name().to_string_lossy().into_owned();
        if pred(&name) {
            if fs::remove_file(&p).is_ok() {
                win32::sh_notify_delete(&p);
                removed_any = true;
            }
        }
    }
    if removed_any {
        win32::sh_notify_updatedir(dir);
    }
}

pub fn remove_nvcpl_shortcuts(dir: &Path) {
    remove_shortcuts_where(dir, |name| {
        let low = name.to_ascii_lowercase();
        low == "nvidia control panel.lnk"
            || low == "nvcpl.lnk"
            || name.starts_with("Панель управления NVIDIA")
    });
}

pub fn remove_matching_shortcuts(dir: &Path) {
    remove_shortcuts_where(dir, |name| {
        let low = name.to_ascii_lowercase();
        low == "nvidia control panel.lnk"
            || low == "nvcpl.lnk"
            || low == "nvidia profile inspector.lnk"
            || low == "nvidia app.lnk"
            || low == "geforce experience.lnk"
            || low == "nvidia geforce experience.lnk"
            || name.starts_with("Панель управления NVIDIA")
            || name.starts_with("Удалить OpenFrankenDriver")
            || low.starts_with("uninstall openfrankendriver")
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_valid_windows_lnk_file() {
        let tmp = std::env::temp_dir().join(format!("ofd_lnk_test_{}.lnk", std::process::id()));
        let _ = fs::remove_file(&tmp);
        let cmd = win32::system_directory().join("cmd.exe");
        let work = win32::system_directory();
        create_shortcut(&tmp, &cmd, &work, &cmd, "OFD Shortcut Test").expect("create_shortcut failed");
        let meta = fs::metadata(&tmp).expect(".lnk missing on disk");
        assert!(meta.len() > 100, "unexpected small .lnk size: {}", meta.len());
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn remove_matching_shortcuts_cleans_nv_app_and_preserves_other_links() {
        let dir = std::env::temp_dir().join(format!("ofd_lnk_clean_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "NVIDIA App.lnk",
            "GeForce Experience.lnk",
            "NVIDIA GeForce Experience.lnk",
            "NVIDIA Control Panel.lnk",
            "Steam.lnk",
            "Google Chrome.lnk",
        ] {
            fs::write(dir.join(name), b"lnk").unwrap();
        }
        remove_matching_shortcuts(&dir);
        assert!(!dir.join("NVIDIA App.lnk").exists());
        assert!(!dir.join("GeForce Experience.lnk").exists());
        assert!(!dir.join("NVIDIA GeForce Experience.lnk").exists());
        assert!(!dir.join("NVIDIA Control Panel.lnk").exists());
        assert!(dir.join("Steam.lnk").exists());
        assert!(dir.join("Google Chrome.lnk").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
