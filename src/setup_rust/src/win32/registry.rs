//! Registry helpers supporting explicit 64-bit / 32-bit (`RegView`) access.

use ofd_core::win_types::{from_wide, to_wide};

use super::ffi::*;

fn split_reg_path(full: &str) -> Result<(HKEY, &str), String> {
    let normalized = full.trim();
    for (prefix, root) in [
        ("HKLM\\", HKEY_LOCAL_MACHINE),
        ("HKEY_LOCAL_MACHINE\\", HKEY_LOCAL_MACHINE),
        ("HKCU\\", HKEY_CURRENT_USER),
        ("HKEY_CURRENT_USER\\", HKEY_CURRENT_USER),
        ("HKCR\\", HKEY_CLASSES_ROOT),
        ("HKEY_CLASSES_ROOT\\", HKEY_CLASSES_ROOT),
    ] {
        if let Some(head) = normalized.get(..prefix.len()) {
            if head.eq_ignore_ascii_case(prefix) {
                return Ok((root, &normalized[prefix.len()..]));
            }
        }
    }
    Err(format!("Unsupported registry root in '{full}'"))
}

pub fn reg_key_exists(path: &str, view: RegView) -> bool {
    let Ok((root, sub)) = split_reg_path(path) else {
        return false;
    };
    let w_sub = to_wide(sub);
    let mut h: HKEY = std::ptr::null_mut();
    let rc = unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_QUERY_VALUE | view.sam(), &mut h) };
    if rc == ERROR_SUCCESS {
        unsafe { RegCloseKey(h) };
        true
    } else {
        false
    }
}

/// Safely read a `REG_SZ` or `REG_EXPAND_SZ` registry value, distinguishing missing (`Ok(None)`)
/// from transient/API errors (`Err(win32_code)`), retrying on `ERROR_MORE_DATA`.
pub fn reg_read_string_checked(path: &str, value_name: &str, view: RegView) -> Result<Option<String>, i32> {
    let (root, sub) = split_reg_path(path).map_err(|_| -1)?;
    let w_sub = to_wide(sub);
    let w_val = to_wide(value_name);
    let mut h: HKEY = std::ptr::null_mut();
    let open_rc = unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_READ | view.sam(), &mut h) };
    if open_rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if open_rc != ERROR_SUCCESS {
        return Err(open_rc);
    }

    let res = (|| {
        for _ in 0..4 {
            let mut typ: u32 = 0;
            let mut cb: u32 = 0;
            let rc = unsafe {
                RegQueryValueExW(h, w_val.as_ptr(), std::ptr::null_mut(), &mut typ, std::ptr::null_mut(), &mut cb)
            };
            if rc == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if rc != ERROR_SUCCESS {
                return Err(rc);
            }
            if typ != REG_SZ && typ != REG_EXPAND_SZ {
                return Err(-2);
            }
            if cb == 0 {
                return Ok(Some(String::new()));
            }
            let mut buf = vec![0u8; cb as usize + 2];
            cb = buf.len() as u32;
            let rc2 = unsafe {
                RegQueryValueExW(h, w_val.as_ptr(), std::ptr::null_mut(), &mut typ, buf.as_mut_ptr(), &mut cb)
            };
            if rc2 == ERROR_MORE_DATA {
                continue;
            }
            if rc2 == ERROR_FILE_NOT_FOUND {
                return Ok(None);
            }
            if rc2 != ERROR_SUCCESS {
                return Err(rc2);
            }
            if typ != REG_SZ && typ != REG_EXPAND_SZ {
                return Err(-2);
            }
            let u16_slice: Vec<u16> = buf[..cb as usize]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return Ok(Some(from_wide(&u16_slice)));
        }
        Err(ERROR_MORE_DATA)
    })();

    unsafe { RegCloseKey(h) };
    res
}

pub fn reg_value_exists(path: &str, value_name: &str, view: RegView) -> bool {
    let Ok((root, sub)) = split_reg_path(path) else {
        return false;
    };
    let w_sub = to_wide(sub);
    let w_val = to_wide(value_name);
    let mut h: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_READ | view.sam(), &mut h) } != ERROR_SUCCESS {
        return false;
    }
    let mut typ: u32 = 0;
    let mut cb: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(h, w_val.as_ptr(), std::ptr::null_mut(), &mut typ, std::ptr::null_mut(), &mut cb)
    };
    unsafe { RegCloseKey(h) };
    rc == ERROR_SUCCESS || rc == ERROR_MORE_DATA
}

pub fn reg_read_string(path: &str, value_name: &str, view: RegView) -> Option<String> {
    reg_read_string_checked(path, value_name, view).ok().flatten()
}

pub fn reg_read_dword(path: &str, value_name: &str, view: RegView) -> Option<u32> {
    let (root, sub) = split_reg_path(path).ok()?;
    let w_sub = to_wide(sub);
    let w_val = to_wide(value_name);
    let mut h: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_READ | view.sam(), &mut h) } != ERROR_SUCCESS {
        return None;
    }
    let mut typ: u32 = 0;
    let mut data: u32 = 0;
    let mut cb: u32 = 4;
    let rc = unsafe { RegQueryValueExW(h, w_val.as_ptr(), std::ptr::null_mut(), &mut typ, &mut data as *mut u32 as *mut u8, &mut cb) };
    unsafe { RegCloseKey(h) };
    if rc == ERROR_SUCCESS && typ == REG_DWORD {
        Some(data)
    } else {
        None
    }
}

pub fn reg_ensure_key(path: &str, view: RegView) -> Result<(), String> {
    let (root, sub) = split_reg_path(path)?;
    let w_sub = to_wide(sub);
    let mut h: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            root, w_sub.as_ptr(), 0, std::ptr::null_mut(), 0,
            KEY_WRITE | view.sam(), std::ptr::null(), &mut h, std::ptr::null_mut(),
        )
    };
    if rc == ERROR_SUCCESS {
        unsafe { RegCloseKey(h) };
        Ok(())
    } else {
        Err(format!("RegCreateKeyExW({path}) failed: {rc}"))
    }
}

fn reg_set_raw(path: &str, value_name: &str, typ: u32, data: &[u8], view: RegView) -> Result<(), String> {
    let (root, sub) = split_reg_path(path)?;
    let w_sub = to_wide(sub);
    let w_val = to_wide(value_name);
    let mut h: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            root, w_sub.as_ptr(), 0, std::ptr::null_mut(), 0,
            KEY_SET_VALUE | view.sam(), std::ptr::null(), &mut h, std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!("RegCreateKeyExW({path}) failed: {rc}"));
    }
    let val_ptr = if value_name.is_empty() { std::ptr::null() } else { w_val.as_ptr() };
    let rc2 = unsafe { RegSetValueExW(h, val_ptr, 0, typ, data.as_ptr(), data.len() as u32) };
    unsafe { RegCloseKey(h) };
    if rc2 == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("RegSetValueExW({path}\\{value_name}) failed: {rc2}"))
    }
}

pub fn reg_set_string(path: &str, value_name: &str, value: &str, view: RegView) -> Result<(), String> {
    let w = to_wide(value);
    let bytes: Vec<u8> = w.iter().flat_map(|u| u.to_le_bytes()).collect();
    reg_set_raw(path, value_name, REG_SZ, &bytes, view)
}

pub fn reg_set_expand_string(path: &str, value_name: &str, value: &str, view: RegView) -> Result<(), String> {
    let w = to_wide(value);
    let bytes: Vec<u8> = w.iter().flat_map(|u| u.to_le_bytes()).collect();
    reg_set_raw(path, value_name, REG_EXPAND_SZ, &bytes, view)
}

pub fn reg_set_dword(path: &str, value_name: &str, value: u32, view: RegView) -> Result<(), String> {
    reg_set_raw(path, value_name, REG_DWORD, &value.to_le_bytes(), view)
}

pub fn reg_set_multi_sz(path: &str, value_name: &str, items: &[&str], view: RegView) -> Result<(), String> {
    let mut w: Vec<u16> = Vec::new();
    for item in items {
        w.extend(item.encode_utf16());
        w.push(0);
    }
    w.push(0);
    let bytes: Vec<u8> = w.iter().flat_map(|u| u.to_le_bytes()).collect();
    reg_set_raw(path, value_name, REG_MULTI_SZ, &bytes, view)
}

pub fn reg_delete_value(path: &str, value_name: &str, view: RegView) {
    let Ok((root, sub)) = split_reg_path(path) else {
        return;
    };
    let w_sub = to_wide(sub);
    let w_val = to_wide(value_name);
    let mut h: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_SET_VALUE | view.sam(), &mut h) } == ERROR_SUCCESS {
        unsafe {
            RegDeleteValueW(h, w_val.as_ptr());
            RegCloseKey(h);
        }
    }
}

pub fn reg_delete_tree(path: &str, view: RegView) {
    let Ok((root, sub)) = split_reg_path(path) else {
        return;
    };
    let w_sub = to_wide(sub);
    let mut h: HKEY = std::ptr::null_mut();
    // Avoid KEY_ALL_ACCESS / KEY_WRITE (which fail with ACCESS_DENIED on SYSTEM-owned NVIDIA keys); RegDeleteTreeW only needs read-enum + DELETE.
    let access = DELETE | KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE | view.sam();
    if unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, access, &mut h) } == ERROR_SUCCESS {
        unsafe {
            RegDeleteTreeW(h, std::ptr::null());
            RegCloseKey(h);
        }
    }
    unsafe { RegDeleteKeyExW(root, w_sub.as_ptr(), view.sam(), 0) };
}

pub fn reg_enum_subkeys(path: &str, view: RegView) -> Vec<String> {
    let mut out = Vec::new();
    let Ok((root, sub)) = split_reg_path(path) else {
        return out;
    };
    let w_sub = to_wide(sub);
    let mut h: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(root, w_sub.as_ptr(), 0, KEY_ENUMERATE_SUB_KEYS | view.sam(), &mut h) } != ERROR_SUCCESS {
        return out;
    }
    let mut idx = 0u32;
    loop {
        let mut buf = [0u16; 260];
        let mut len = buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                h, idx, buf.as_mut_ptr(), &mut len,
                std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(),
            )
        };
        if rc == ERROR_NO_MORE_ITEMS || rc != ERROR_SUCCESS {
            break;
        }
        out.push(from_wide(&buf[..len as usize]));
        idx += 1;
    }
    unsafe { RegCloseKey(h) };
    out
}
