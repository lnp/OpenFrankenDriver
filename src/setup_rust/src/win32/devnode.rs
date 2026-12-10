//! SetupAPI, CfgMgr32 devnode inspection/cleanup, MSI upgrade-code removal, and DriverStore lookup.

use std::path::PathBuf;

use ofd_core::logging::log_line;
use ofd_core::win_types::{from_wide, to_wide};

use super::ffi::*;
use super::registry::{reg_read_dword, reg_read_string, reg_set_dword};

#[derive(Debug, Clone)]
pub struct EnumDevice {
    pub instance_id: String,
    pub desc: String,
    pub class_name: String,
    pub is_display_class_guid: bool,
    pub is_display_gpu: bool,
    pub hwids: Vec<String>,
    pub driver_key: String,
    pub dev_inst: u32,
}

fn is_display_class_guid(g: &GUID) -> bool {
    g.data1 == 0x4d36_e968
        && g.data2 == 0xe325
        && g.data3 == 0x11ce
        && g.data4 == [0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18]
}

fn is_pci_display_device(class_name: &str, display_guid: bool, hwids: &[String], compat_ids: &[String]) -> bool {
    let cls = class_name.trim().to_ascii_lowercase();
    if cls == "media" || cls == "usb" || cls == "hdc" {
        return false;
    }
    if display_guid || cls == "display" {
        return true;
    }
    let has_non_display_cc = hwids.iter().chain(compat_ids.iter()).any(|id| {
        let up = id.to_ascii_uppercase();
        up.contains("CC_0403") || up.contains("CC_0C80") || up.contains("CC_0C03")
    });
    if has_non_display_cc {
        return false;
    }
    hwids.iter().chain(compat_ids.iter()).any(|id| {
        let up = id.to_ascii_uppercase();
        up.contains("CC_03")
    })
}

pub fn enum_pci_nvidia_devices(present_only: bool) -> Vec<EnumDevice> {
    let mut out = Vec::new();
    let flags = if present_only {
        DIGCF_ALLCLASSES | DIGCF_PRESENT
    } else {
        DIGCF_ALLCLASSES
    };
    let pci_w = to_wide("PCI");
    unsafe {
        let devs = SetupDiGetClassDevsW(std::ptr::null(), pci_w.as_ptr(), std::ptr::null_mut(), flags);
        if devs.is_null() || devs as isize == -1 {
            return out;
        }
        let mut did: SP_DEVINFO_DATA = std::mem::zeroed();
        did.cb_size = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let mut idx = 0u32;
        while SetupDiEnumDeviceInfo(devs, idx, &mut did) != 0 {
            idx += 1;
            let mut id_buf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(devs, &did, id_buf.as_mut_ptr(), id_buf.len() as u32, std::ptr::null_mut()) == 0 {
                continue;
            }
            let inst = from_wide(&id_buf);
            if !inst.to_ascii_uppercase().contains("VEN_10DE") {
                continue;
            }
            let desc = read_dev_prop_str(devs, &did, SPDRP_DEVICEDESC).unwrap_or_default();
            let class_name = read_dev_prop_str(devs, &did, SPDRP_CLASS).unwrap_or_default();
            let driver_key = read_dev_prop_str(devs, &did, SPDRP_DRIVER).unwrap_or_default();
            let hwids = read_dev_prop_multi_sz(devs, &did, SPDRP_HARDWAREID);
            let compat_ids = read_dev_prop_multi_sz(devs, &did, SPDRP_COMPATIBLEIDS);
            let display_guid = is_display_class_guid(&did.class_guid);
            let is_display_gpu = is_pci_display_device(&class_name, display_guid, &hwids, &compat_ids);
            out.push(EnumDevice {
                instance_id: inst,
                desc,
                class_name,
                is_display_class_guid: display_guid,
                is_display_gpu,
                hwids,
                driver_key,
                dev_inst: did.dev_inst,
            });
        }
        SetupDiDestroyDeviceInfoList(devs);
    }
    out
}

unsafe fn query_dev_prop_bytes(devs: HANDLE, did: &SP_DEVINFO_DATA, prop: u32) -> Option<Vec<u8>> {
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut cap = 1024usize;
    for _ in 0..2 {
        let mut buf = vec![0u8; cap];
        let mut reg_typ = 0u32;
        let mut req = 0u32;
        if SetupDiGetDeviceRegistryPropertyW(
            devs,
            did,
            prop,
            &mut reg_typ,
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut req,
        ) != 0
        {
            let used = (req as usize).min(buf.len());
            buf.truncate(used);
            return Some(buf);
        }
        if GetLastError() == ERROR_INSUFFICIENT_BUFFER && (req as usize) > buf.len() {
            cap = (req as usize) + 4;
            continue;
        }
        return None;
    }
    None
}

unsafe fn read_dev_prop_str(devs: HANDLE, did: &SP_DEVINFO_DATA, prop: u32) -> Option<String> {
    let bytes = query_dev_prop_bytes(devs, did, prop)?;
    let wides: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some(from_wide(&wides))
}

unsafe fn read_dev_prop_multi_sz(devs: HANDLE, did: &SP_DEVINFO_DATA, prop: u32) -> Vec<String> {
    let Some(bytes) = query_dev_prop_bytes(devs, did, prop) else {
        return Vec::new();
    };
    let buf: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let mut res = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        if buf[start] == 0 {
            break;
        }
        let end = buf[start..].iter().position(|&c| c == 0).map(|p| start + p).unwrap_or(buf.len());
        res.push(String::from_utf16_lossy(&buf[start..end]));
        start = end + 1;
    }
    res
}

unsafe fn remove_devnode(devs: HANDLE, did: &SP_DEVINFO_DATA) -> bool {
    let mut params = SP_REMOVEDEVICE_PARAMS {
        class_install_header: SP_CLASSINSTALL_HEADER {
            cb_size: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            install_function: DIF_REMOVE,
        },
        scope: DI_REMOVEDEVICE_GLOBAL,
        hw_profile: 0,
    };
    SetupDiSetClassInstallParamsW(
        devs,
        did,
        &mut params as *mut SP_REMOVEDEVICE_PARAMS as *const SP_CLASSINSTALL_HEADER,
        std::mem::size_of::<SP_REMOVEDEVICE_PARAMS>() as u32,
    ) != 0
        && SetupDiCallClassInstaller(DIF_REMOVE, devs, did) != 0
}

/// Remove phantom (disconnected / non-present) NVIDIA PCI & HDAudio devices.
pub fn remove_phantom_nvidia_devices() -> usize {
    let mut removed = 0usize;
    unsafe {
        let devs = SetupDiGetClassDevsW(std::ptr::null(), std::ptr::null(), std::ptr::null_mut(), DIGCF_ALLCLASSES);
        if devs.is_null() || devs as isize == -1 {
            return 0;
        }
        let mut did: SP_DEVINFO_DATA = std::mem::zeroed();
        did.cb_size = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let mut idx = 0u32;
        while SetupDiEnumDeviceInfo(devs, idx, &mut did) != 0 {
            idx += 1;
            let mut id_buf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(devs, &did, id_buf.as_mut_ptr(), id_buf.len() as u32, std::ptr::null_mut()) == 0 {
                continue;
            }
            let inst_up = from_wide(&id_buf).to_ascii_uppercase();
            if !(inst_up.starts_with("PCI\\VEN_10DE") || inst_up.starts_with("HDAUDIO\\FUNC_01&VEN_10DE")) {
                continue;
            }
            let mut st = 0u32;
            let mut prob = 0u32;
            let cm = CM_Get_DevNode_Status(&mut st, &mut prob, did.dev_inst, 0);
            if cm == CR_NO_SUCH_DEVNODE && remove_devnode(devs, &did) {
                log_line(&format!("Removed phantom device: {inst_up}"));
                removed += 1;
            }
        }
        SetupDiDestroyDeviceInfoList(devs);
    }
    removed
}

/// Remove dangling ROOT\NVMODULETRACKER or ROOT\NVVHCI virtual devices if present.
pub fn remove_dangling_root_devices(prefixes: &[&str]) -> usize {
    let mut removed = 0usize;
    let only_root_prefixes = !prefixes.is_empty()
        && prefixes
            .iter()
            .all(|p| p.trim().to_ascii_uppercase().starts_with("ROOT\\"));
    let root_w = only_root_prefixes.then(|| to_wide("ROOT"));
    let enumerator_ptr = root_w.as_ref().map(|w| w.as_ptr()).unwrap_or(std::ptr::null());
    unsafe {
        let devs = SetupDiGetClassDevsW(std::ptr::null(), enumerator_ptr, std::ptr::null_mut(), DIGCF_ALLCLASSES);
        if devs.is_null() || devs as isize == -1 {
            return 0;
        }
        let mut did: SP_DEVINFO_DATA = std::mem::zeroed();
        did.cb_size = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let mut idx = 0u32;
        while SetupDiEnumDeviceInfo(devs, idx, &mut did) != 0 {
            idx += 1;
            let mut id_buf = [0u16; 512];
            if SetupDiGetDeviceInstanceIdW(devs, &did, id_buf.as_mut_ptr(), id_buf.len() as u32, std::ptr::null_mut()) == 0 {
                continue;
            }
            let inst_up = from_wide(&id_buf).to_ascii_uppercase();
            if prefixes.iter().any(|p| inst_up.starts_with(&p.to_ascii_uppercase())) && remove_devnode(devs, &did) {
                log_line(&format!("Removed dangling virtual device: {inst_up}"));
                removed += 1;
            }
        }
        SetupDiDestroyDeviceInfoList(devs);
    }
    removed
}

/// Reproduces DisplayDriverExt.dll's CheckDriverInterruptModeIssue / FixDriverInterruptModeIssue:
/// If RMIntrDisableMsixOnNextReload != 0 and MSISupported == 1, resets MSISupported = 0 and restarts GPU.
/// Returns `true` if a device restart failed/requires reboot.
pub fn check_and_fix_msi_interrupt_mode() -> bool {
    let mut needs_reboot = false;
    let devs_info = enum_pci_nvidia_devices(true);
    for dev in devs_info {
        let dev_params_key = format!(r"HKLM\SYSTEM\CurrentControlSet\Enum\{}\Device Parameters", dev.instance_id);
        let flag = reg_read_dword(&dev_params_key, "RMIntrDisableMsixOnNextReload", RegView::Native64).unwrap_or(0);
        if flag == 0 {
            continue;
        }
        let msi_key = format!(r"{dev_params_key}\Interrupt Management\MessageSignaledInterruptProperties");
        if reg_read_dword(&msi_key, "MSISupported", RegView::Native64) == Some(1) {
            log_line(&format!("RMIntrDisableMsixOnNextReload active on {}; disabling MSISupported", dev.instance_id));
            match reg_set_dword(&msi_key, "MSISupported", 0, RegView::Native64) {
                Ok(()) => {
                    if !restart_device_by_instance(&dev.instance_id) {
                        needs_reboot = true;
                    }
                }
                Err(e) => {
                    log_line(&format!("WARNING: could not set MSISupported=0 on {} ({e}); reboot required.", dev.instance_id));
                    needs_reboot = true;
                }
            }
        }
    }
    needs_reboot
}

fn restart_device_by_instance(instance_id: &str) -> bool {
    let w_inst = to_wide(instance_id);
    unsafe {
        let devs = SetupDiCreateDeviceInfoList(std::ptr::null(), std::ptr::null_mut());
        if devs.is_null() || devs as isize == -1 {
            return false;
        }
        let mut did: SP_DEVINFO_DATA = std::mem::zeroed();
        did.cb_size = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
        let mut ok = if SetupDiOpenDeviceInfoW(devs, w_inst.as_ptr(), std::ptr::null_mut(), 0, &mut did) != 0 {
            let params = SP_PROPCHANGE_PARAMS {
                class_install_header: SP_CLASSINSTALL_HEADER {
                    cb_size: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                    install_function: DIF_PROPERTYCHANGE,
                },
                state_change: DICS_PROPCHANGE,
                scope: DICS_FLAG_GLOBAL,
                hw_profile: 0,
            };
            SetupDiSetClassInstallParamsW(
                devs, &did,
                &params.class_install_header,
                std::mem::size_of::<SP_PROPCHANGE_PARAMS>() as u32,
            ) != 0 && SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, devs, &did) != 0
        } else {
            false
        };
        if ok {
            let mut dev_params: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
            dev_params.cb_size = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
            if SetupDiGetDeviceInstallParamsW(devs, &did, &mut dev_params) != 0
                && (dev_params.flags & (DI_NEEDREBOOT | DI_NEEDRESTART)) != 0
            {
                log_line(&format!(
                    "MSI restart on {instance_id} flagged DI_NEEDREBOOT/DI_NEEDRESTART (Flags=0x{:08X}); reboot required.",
                    dev_params.flags
                ));
                ok = false;
            }
        }
        SetupDiDestroyDeviceInfoList(devs);
        ok
    }
}

pub fn resolve_driver_store_inf_path(inf_path_or_oem: &str) -> Option<PathBuf> {
    let w = to_wide(inf_path_or_oem);
    let mut buf = [0u16; 520];
    let mut req = 0u32;
    let ok = unsafe {
        SetupGetInfDriverStoreLocationW(
            w.as_ptr(), std::ptr::null(), std::ptr::null(),
            buf.as_mut_ptr(), buf.len() as u32, &mut req,
        )
    };
    if ok != 0 {
        let p = PathBuf::from(from_wide(&buf));
        if p.is_file() || p.parent().is_some_and(|parent| parent.is_dir()) {
            return Some(p);
        }
    }
    None
}

pub fn resolve_driver_store_location(inf_path_or_oem: &str) -> Option<PathBuf> {
    resolve_driver_store_inf_path(inf_path_or_oem).and_then(|p| {
        let parent = p.parent()?;
        parent.is_dir().then(|| parent.to_path_buf())
    })
}

pub fn uninstall_msi_by_upgrade_codes(upgrade_codes: &[&str]) -> bool {
    let mut reboot_required = false;
    unsafe {
        let mut prev_hwnd: HWND = std::ptr::null_mut();
        let prev_ui = MsiSetInternalUI(2 /* INSTALLUILEVEL_NONE */, &mut prev_hwnd);
        let mut targets: Vec<(String, String, [u16; 64])> = Vec::new();
        for code in upgrade_codes {
            let w_code = to_wide(code);
            let mut idx = 0u32;
            loop {
                let mut prod_buf = [0u16; 64];
                let rc = MsiEnumRelatedProductsW(w_code.as_ptr(), 0, idx, prod_buf.as_mut_ptr());
                if rc != 0 {
                    break;
                }
                let prod = from_wide(&prod_buf);
                targets.push(((*code).to_string(), prod, prod_buf));
                idx += 1;
            }
        }
        let reboot_suppress = to_wide("REBOOT=ReallySuppress");
        for (code, prod, prod_buf) in targets {
            log_line(&format!("Uninstalling old MSI product {prod} (UpgradeCode {code})"));
            let mut rc = MsiConfigureProductExW(prod_buf.as_ptr(), 0, 2 /* INSTALLSTATE_ABSENT */, reboot_suppress.as_ptr());
            for _ in 0..4 {
                if rc != 1618 {
                    break;
                }
                log_line(&format!("MSI mutex busy (1618) while uninstalling {prod}; retrying..."));
                std::thread::sleep(std::time::Duration::from_millis(1500));
                rc = MsiConfigureProductExW(prod_buf.as_ptr(), 0, 2 /* INSTALLSTATE_ABSENT */, reboot_suppress.as_ptr());
            }
            if rc == 3010 || rc == 1641 {
                reboot_required = true;
            }
            if rc != 0 {
                log_line(&format!("MsiConfigureProductExW({prod}) returned {rc}"));
            }
        }
        if prev_ui != 0 {
            let _ = MsiSetInternalUI(prev_ui, &mut prev_hwnd);
        }
    }
    reboot_required
}

/// Collect basic Windows OS build, display version, and Secure Boot state for logs.
pub fn read_windows_diag_info() -> (String, String, Option<u32>) {
    let cv = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = reg_read_string(cv, "CurrentBuildNumber", RegView::Native64)
        .or_else(|| reg_read_string(cv, "CurrentBuild", RegView::Native64))
        .unwrap_or_else(|| "?".to_string());
    let ubr = reg_read_dword(cv, "UBR", RegView::Native64).unwrap_or(0);
    let disp = reg_read_string(cv, "DisplayVersion", RegView::Native64)
        .or_else(|| reg_read_string(cv, "ReleaseId", RegView::Native64))
        .unwrap_or_else(|| "?".to_string());
    let sb = reg_read_dword(
        r"HKLM\SYSTEM\CurrentControlSet\Control\SecureBoot\State",
        "UEFISecureBootEnabled",
        RegView::Native64,
    );
    (format!("{build}.{ubr}"), disp, sb)
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone)]
pub(super) struct ActiveDisplayProbe {
    pub is_display_gpu: bool,
    pub is_display_class: bool,
    pub driver_key_empty: bool,
    pub healthy_prob0: bool,
    pub inf_path_lower: String,
    pub provider_lower: String,
    pub driver_version: Option<String>,
}

pub(super) fn evaluate_active_nvidia_display_state(probes: &[ActiveDisplayProbe]) -> (bool, Vec<String>) {
    let mut any_active = false;
    let mut versions: Vec<String> = Vec::new();
    for p in probes {
        if !p.is_display_gpu || !p.healthy_prob0 {
            continue;
        }
        if !p.is_display_class || p.driver_key_empty {
            return (false, Vec::new());
        }
        if p.inf_path_lower.contains("display.inf") || p.provider_lower.contains("microsoft") {
            return (false, Vec::new());
        }
        if p.provider_lower.contains("nvidia") || (p.provider_lower.is_empty() && p.inf_path_lower.starts_with("oem")) {
            any_active = true;
            if let Some(ref v) = p.driver_version {
                if !versions.iter().any(|existing| existing == v) {
                    versions.push(v.clone());
                }
            }
        } else {
            return (false, Vec::new());
        }
    }
    if any_active {
        (true, versions)
    } else {
        (false, Vec::new())
    }
}

/// Returns `(has_active, formatted_nvidia_versions)` when every healthy (`Problem == 0`) PCI VEN_10DE Display GPU
/// (device Class == "Display", bound `driver_key`, and not Microsoft Basic Display Adapter) is bound to NVIDIA.
pub fn active_nvidia_display_state() -> (bool, Vec<String>) {
    let mut probes = Vec::new();
    for dev in enum_pci_nvidia_devices(true) {
        if !dev.is_display_gpu {
            continue;
        }
        let mut st = 0u32;
        let mut prob = 0u32;
        let cr = unsafe { CM_Get_DevNode_Status(&mut st, &mut prob, dev.dev_inst, 0) };
        let healthy_prob0 = cr == 0 && prob == 0;
        let is_display_class = dev.is_display_class_guid || dev.class_name.trim().eq_ignore_ascii_case("Display");
        let driver_key_empty = dev.driver_key.trim().is_empty();
        let (inf_path_lower, provider_lower, driver_version) = if healthy_prob0 && !driver_key_empty {
            let drv_reg = format!(r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{}", dev.driver_key);
            let inf = reg_read_string(&drv_reg, "InfPath", RegView::Native64)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let prov = reg_read_string(&drv_reg, "ProviderName", RegView::Native64)
                .unwrap_or_default()
                .to_ascii_lowercase();
            let ver = reg_read_string(&drv_reg, "DriverVersion", RegView::Native64)
                .map(|raw| crate::gpu::format_nvidia_version(&raw));
            (inf, prov, ver)
        } else {
            (String::new(), String::new(), None)
        };
        probes.push(ActiveDisplayProbe {
            is_display_gpu: dev.is_display_gpu,
            is_display_class,
            driver_key_empty,
            healthy_prob0,
            inf_path_lower,
            provider_lower,
            driver_version,
        });
    }
    evaluate_active_nvidia_display_state(&probes)
}

/// Query CM_Get_DevNode_Status for present PCI Display VEN_10DE GPUs (excluding Audio/USB-C functions).
pub fn check_nvidia_gpu_devnode_status() -> Vec<(String, u32, u32)> {
    let mut res = Vec::new();
    for dev in enum_pci_nvidia_devices(true) {
        if !dev.is_display_gpu {
            continue;
        }
        let mut st = 0u32;
        let mut prob = 0u32;
        let cr = unsafe { CM_Get_DevNode_Status(&mut st, &mut prob, dev.dev_inst, 0) };
        if cr == 0 /* CR_SUCCESS */ {
            res.push((dev.instance_id, st, prob));
        } else {
            log_line(&format!("CM_Get_DevNode_Status({}) failed with CR=0x{cr:08X}", dev.instance_id));
        }
    }
    res
}
