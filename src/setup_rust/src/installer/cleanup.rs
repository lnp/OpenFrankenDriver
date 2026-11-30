//! Pre-stage cleanup, OEM INF pruning/backup, ARP conflict removal, and Windows Update policy snapshots.

use std::path::Path;

use crate::gpu::PackageMeta;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, SystemOps};
use crate::win32::{self, RegView};

pub(super) fn cleanup_conflicting_official_arp(ops: &dyn SystemOps, meta: &PackageMeta) -> usize {
    cleanup_official_arp_entries(ops, meta, false)
}

pub(super) fn cleanup_official_arp_entries(ops: &dyn SystemOps, meta: &PackageMeta, clean_all: bool) -> usize {
    let uninst_root = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    let official_prefix = meta.official_arp_prefix.to_ascii_uppercase();
    if official_prefix.is_empty() {
        return 0;
    }
    let mut count = 0usize;
    for sub in ops.reg_enum_subkeys(uninst_root, RegView::Native64) {
        if !sub.to_ascii_uppercase().starts_with(&official_prefix) {
            continue;
        }
        let suffix = &sub[official_prefix.len()..];
        if clean_all
            || meta
                .official_arp_conflict_suffixes
                .iter()
                .any(|s| suffix.eq_ignore_ascii_case(s))
        {
            ops.log_line(&format!("Removing official ARP entry: {sub}"));
            ops.reg_delete_tree(&format!(r"{uninst_root}\{sub}"), RegView::Native64);
            count += 1;
        }
    }
    count
}

pub(super) fn stop_processes_and_services_pre_stage<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    clean_install: bool,
    on_crt: &mut G,
) {
    ops.terminate_processes_by_name("nvcplui.exe");
    ops.terminate_processes_by_name("NvGpuUtilization.exe");
    ops.terminate_processes_by_name("nvidiaProfileInspector.exe");
    if clean_install {
        on_crt("CLEAN.MODE=ON");
        ops.log_line("Clean Install (pre-stage): stopping official NVIDIA processes and services...");
        for proc_name in [
            "NVIDIA App.exe",
            "NVIDIA Overlay.exe",
            "nvcontainer.exe",
            "nvsphelper64.exe",
            "PresentMon_x64.exe",
        ] {
            ops.terminate_processes_by_name(proc_name);
        }
        for svc in [
            "NVDisplay.ContainerLocalSystem",
            "NvContainerLocalSystem",
            "NvContainerNetworkService",
            "NvTelemetryContainer",
            "FvSvc",
            "nvsvc",
        ] {
            ops.stop_service(svc, 8_000);
        }
    } else {
        on_crt("STOP:NVCPL+GPUUtil");
        on_crt("SVC.STOP:NVDisplay.ContainerLS");
        ops.stop_service("NVDisplay.ContainerLocalSystem", 12_000);
        ops.stop_service("nvsvc", 5_000);
    }
}

pub(super) fn cleanup_existing_driver_after_stage<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    meta: &PackageMeta,
    on_crt: &mut G,
) {
    ops.log_line("Clean Install (post-stage): purging old PhysX, NVCPL, shortcuts, ARP, and NVIDIA registry...");
    on_crt("Clean: removing old PhysX/NVCPL");
    physx_manifest::uninstall_with_ops(ops);

    let pf64 = ops.program_files_64();
    let pfx86 = ops.program_files_x86();
    let common_app = ops.program_data_dir();
    for dir in [
        pf64.join("NVIDIA Corporation").join("Installer2"),
        pf64.join("NVIDIA Corporation").join("NvContainer"),
        pf64.join("NVIDIA Corporation").join("NVIDIA App"),
        pf64.join("NVIDIA Corporation").join("Control Panel Client"),
        pf64.join("NVIDIA Corporation").join("FrameViewSDK"),
        pfx86.join("NVIDIA Corporation").join("NvContainer"),
        common_app.join("NVIDIA Corporation").join("Downloader"),
        common_app.join("NVIDIA Corporation").join("NvTelemetry"),
    ] {
        let _ = ops.remove_dir_all(&dir);
    }

    if let Some(desktop) = ops.sh_folder_path(win32::CSIDL_COMMON_DESKTOPDIRECTORY) {
        ops.remove_matching_shortcuts(&desktop);
    }
    if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
        let nv_dir = programs.join("NVIDIA Corporation");
        ops.remove_matching_shortcuts(&nv_dir);
    }

    let _ = cleanup_official_arp_entries(ops, meta, true);
    ops.reg_delete_tree(r"HKLM\SOFTWARE\NVIDIA Corporation", RegView::Native64);
    ops.reg_delete_tree(r"HKLM\SOFTWARE\NVIDIA Corporation", RegView::Wow32);
    ops.reg_delete_tree(r"HKCU\SOFTWARE\NVIDIA Corporation", RegView::Native64);
}

pub(super) fn purge_old_nvidia_oems<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    pnputil: &Path,
    keep_new_oems: &[String],
    display_only: bool,
    on_crt: &mut G,
) -> bool {
    let old_oems = if display_only {
        ops.find_nvidia_display_oem_infs(windows_inf_dir)
    } else {
        ops.find_nvidia_oem_infs(windows_inf_dir)
    };
    let mut needs_reboot = false;
    for oem in old_oems {
        if keep_new_oems.iter().any(|k| k.eq_ignore_ascii_case(&oem)) {
            continue;
        }
        on_crt(&format!("PNP.DEL:{oem}"));
        match ops.run_hidden_timeout(pnputil, &["/delete-driver", &oem, "/uninstall", "/force"], 30_000) {
            Ok((3010, _, false)) => {
                ops.log_line(&format!("pnputil /delete-driver {oem} returned 3010 (reboot required)."));
                needs_reboot = true;
            }
            Ok((rc, out, false)) if rc != 0 => {
                ops.log_line(&format!("Warning: pnputil /delete-driver {oem} returned {rc}: {}", out.trim()));
            }
            Ok((_, _, true)) => {
                ops.log_line(&format!("Warning: pnputil /delete-driver {oem} timed out 30s"));
            }
            Err(e) => ops.log_line(&format!("Warning: pnputil /delete-driver {oem}: {e}")),
            _ => {}
        }
    }
    needs_reboot
}

pub(super) fn apply_wu_policy_snapshot(ops: &dyn SystemOps, prev_excl: Option<u32>, prev_search: Option<u32>) {
    let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";

    match prev_excl {
        Some(u32::MAX) | None => {
            ops.reg_delete_value(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64);
        }
        Some(prev) => {
            let _ = ops.reg_set_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", prev, RegView::Native64);
        }
    }

    match prev_search {
        Some(u32::MAX) => {
            ops.reg_delete_value(drv_search, "SearchOrderConfig", RegView::Native64);
        }
        Some(prev) => {
            let _ = ops.reg_set_dword(drv_search, "SearchOrderConfig", prev, RegView::Native64);
        }
        None => {
            let _ = ops.reg_set_dword(drv_search, "SearchOrderConfig", 1, RegView::Native64);
        }
    }
    ops.log_line("Restored prior Windows Update driver policy snapshot.");
}

/// Restore the user/GPO Windows Update driver policy snapshot saved at install time (or clean default if absent).
pub fn restore_wu_driver_policy_with_ops(ops: &dyn SystemOps) {
    let prev_excl = ops.reg_read_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", RegView::Native64);
    let prev_search = ops.reg_read_dword(ARP_KEY_PATH, "PrevSearchOrderConfig", RegView::Native64);
    apply_wu_policy_snapshot(ops, prev_excl, prev_search);
}

pub(super) fn apply_wu_driver_block(ops: &dyn SystemOps, warnings: &mut Vec<String>) -> (u32, u32) {
    let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";

    let already_applied = ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64) == Some(1);
    let (prev_excl, prev_search) = if already_applied {
        (
            ops.reg_read_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", RegView::Native64)
                .unwrap_or(u32::MAX),
            ops.reg_read_dword(ARP_KEY_PATH, "PrevSearchOrderConfig", RegView::Native64)
                .unwrap_or(u32::MAX),
        )
    } else {
        let cur_excl = ops
            .reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64)
            .unwrap_or(u32::MAX);
        let cur_search = ops
            .reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64)
            .unwrap_or(u32::MAX);
        let _ = ops.reg_set_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", cur_excl, RegView::Native64);
        let _ = ops.reg_set_dword(ARP_KEY_PATH, "PrevSearchOrderConfig", cur_search, RegView::Native64);
        (cur_excl, cur_search)
    };

    if let Err(e) = ops.reg_set_dword(
        wu_pol,
        "ExcludeWUDriversInQualityUpdate",
        1,
        RegView::Native64,
    ) {
        warnings.push(format!("ExcludeWUDriversInQualityUpdate: {e}"));
    }
    if let Err(e) = ops.reg_set_dword(drv_search, "SearchOrderConfig", 0, RegView::Native64) {
        warnings.push(format!("SearchOrderConfig: {e}"));
    }
    ops.log_line("Applied Windows Update driver overwrite protection (ExcludeWUDriversInQualityUpdate=1, SearchOrderConfig=0).");
    (prev_excl, prev_search)
}

pub(super) fn cleanup_legacy_and_caches(ops: &dyn SystemOps, clean_install: bool) {
    let sys32 = ops.system_directory();
    let syswow = ops.syswow_directory();
    let pf64 = ops.program_files_64();
    let pfx86 = ops.program_files_x86();
    let common_app = ops.program_data_dir();
    let local_app = ops.sh_folder_path(win32::CSIDL_LOCAL_APPDATA);
    let roam_app = ops.sh_folder_path(win32::CSIDL_APPDATA);

    let temp_nv = ops.temp_dir().join("NVIDIA Corporation").join("NV_Cache");
    let _ = ops.remove_dir_all(&temp_nv);
    let _ = ops.remove_dir_all(&common_app.join("NVIDIA Corporation").join("NV_Cache"));
    let _ = ops.remove_file(&sys32.join("nvmcumd.dll"));

    let drs_dir = pf64.join("NVIDIA Corporation").join("DRS");
    let _ = ops.remove_file(&drs_dir.join("dbInstaller.exe"));
    let _ = ops.remove_file(&drs_dir.join("nvdrsdb.bin"));
    let _ = ops.remove_dir_all(&drs_dir);

    for p in [
        sys32.join("nvinit.dll"),
        sys32.join("nvumdshim.dll"),
        sys32.join("nvinitx.dll"),
        sys32.join("nvumdshimx.dll"),
        sys32.join("nvoglshim32.dll"),
        sys32.join("nvoglshim64.dll"),
        syswow.join("nvinit.dll"),
        syswow.join("nvumdshim.dll"),
        syswow.join("nvoglshim32.dll"),
        sys32.join("nvopencl.dll"),
        syswow.join("nvopencl.dll"),
    ] {
        let _ = ops.remove_file(&p);
    }
    let _ = ops.remove_dir_all(&pf64.join("NVIDIA Corporation").join("coprocmanager"));
    let _ = ops.remove_dir_all(&pfx86.join("NVIDIA Corporation").join("coprocmanager"));
    let _ = ops.remove_dir_all(&pf64.join("NVIDIA Corporation").join("nvgsync"));
    let _ = ops.remove_dir_all(&pfx86.join("NVIDIA Corporation").join("nvgsync"));

    if let Some(ref la) = local_app {
        let _ = ops.remove_dir_all(&la.join("NVIDIA Corporation").join("NV_Cache"));
        let _ = ops.remove_dir_all(&la.join("NVIDIA").join("GLCache"));
        if let Some(parent) = la.parent() {
            let locallow = parent.join("LocalLow").join("NVIDIA");
            let _ = ops.remove_dir_all(&locallow.join("GLCache"));
            if clean_install {
                let _ = ops.remove_dir_all(&locallow.join("DXCache"));
                let _ = ops.remove_dir_all(&locallow.join("PerDriverVersion"));
            }
        }
        if clean_install {
            let _ = ops.remove_dir_all(&la.join("NVIDIA").join("DXCache"));
        }
    }
    if let Some(ref ra) = roam_app {
        let _ = ops.remove_dir_all(&ra.join("NVIDIA").join("GLCache"));
        if clean_install {
            let _ = ops.remove_dir_all(&ra.join("NVIDIA").join("ComputeCache"));
        }
    }
    if clean_install {
        let models = common_app.join("NVIDIA").join("NGX").join("models");
        for sub in [
            "sl_common_0", "sl_deepdvc_0", "sl_dlss_0", "sl_dlss_d_0",
            "sl_dlss_g_0", "sl_nis_0", "sl_nvperf_0", "sl_pcl_0",
            "sl_reflex_0", "sl_sdk_0",
        ] {
            let _ = ops.remove_dir_all(&models.join(sub));
        }
        let _ = ops.remove_file(&models.join("nvngx_config.txt"));
    }

    ops.reg_delete_tree(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\NVIDIA Drivers",
        RegView::Native64,
    );
    let _ = ops.remove_file(&sys32.join("nvdisp.nvu"));
    let _ = ops.remove_file(&sys32.join("nvdisp_ih.nvu"));

    for view in [RegView::Native64, RegView::Wow32] {
        let nv_vulkan = r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan";
        let uninst_vulkan = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\VulkanRT";
        if ops.reg_key_exists(nv_vulkan, view) || ops.reg_key_exists(uninst_vulkan, view) {
            if let Some(uninst) = ops
                .reg_read_string(nv_vulkan, "UninstallString", view)
                .or_else(|| ops.reg_read_string(uninst_vulkan, "UninstallString", view))
            {
                let trimmed = uninst.trim();
                let exe_part = if let Some(rest) = trimmed.strip_prefix('"') {
                    rest.split('"').next().unwrap_or("")
                } else if ops.path_is_file(Path::new(trimmed)) {
                    trimmed
                } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
                    &trimmed[..idx + 4]
                } else {
                    trimmed.split_whitespace().next().unwrap_or("")
                };
                let p = Path::new(exe_part);
                if ops.path_is_file(p) {
                    let _ = ops.run_hidden_timeout(p, &["/S"], 60_000);
                }
            }
            ops.reg_delete_tree(nv_vulkan, view);
        }
    }
}
