//! Pre-stage cleanup, OEM INF pruning/backup, ARP conflict removal, and Windows Update policy snapshots.

use std::path::Path;

use crate::gpu::PackageMeta;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, SystemOps};
use crate::win32::{self, RegView};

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

pub(crate) fn remove_subdirs(ops: &dyn SystemOps, base: &Path, subs: &[&str]) {
    for sub in subs {
        let _ = ops.remove_dir_all(&base.join(sub));
    }
}

pub(crate) fn stop_nv_user_tools(ops: &dyn SystemOps) {
    ops.terminate_processes_by_name("nvcplui.exe");
    ops.terminate_processes_by_name("NvGpuUtilization.exe");
    ops.terminate_processes_by_name("nvidiaProfileInspector.exe");
}

pub(crate) fn stop_nv_cpl_and_container_services(ops: &dyn SystemOps) {
    stop_nv_user_tools(ops);
    ops.stop_service("NVDisplay.ContainerLocalSystem", 18_000);
    ops.stop_service("nvsvc", 5_000);
    // Kill lingering container child processes so locked NVCPL DLLs cannot stall upgrade or uninstall.
    ops.terminate_processes_by_name("nvcontainer.exe");
}

pub(crate) fn stop_services_and_processes_from_meta(ops: &dyn SystemOps, meta: &PackageMeta) {
    stop_nv_user_tools(ops);
    if meta.clean_services.is_empty() {
        ops.stop_service("NVDisplay.ContainerLocalSystem", 18_000);
        ops.stop_service("nvsvc", 5_000);
    } else {
        for svc in &meta.clean_services {
            let tmo = if svc.eq_ignore_ascii_case("NVDisplay.ContainerLocalSystem") { 18_000 } else { 8_000 };
            ops.stop_service(svc, tmo);
        }
        if !meta.clean_services.iter().any(|s| s.eq_ignore_ascii_case("NVDisplay.ContainerLocalSystem")) {
            ops.stop_service("NVDisplay.ContainerLocalSystem", 18_000);
        }
    }
    if meta.clean_processes.is_empty() {
        ops.terminate_processes_by_name("nvcontainer.exe");
    } else {
        for proc_name in &meta.clean_processes {
            ops.terminate_processes_by_name(proc_name);
        }
        if !meta.clean_processes.iter().any(|p| p.eq_ignore_ascii_case("nvcontainer.exe")) {
            ops.terminate_processes_by_name("nvcontainer.exe");
        }
    }
}

pub(super) fn stop_processes_and_services_pre_stage<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    meta: &PackageMeta,
    clean_install: bool,
    on_crt: &mut G,
) {
    if clean_install {
        on_crt("CLEAN.MODE=ON");
        ops.log_line("Clean Install (pre-stage): stopping official NVIDIA services and processes...");
        // Stop SCM services first so Restart-on-failure does not immediately respawn nvcontainer.exe.
        stop_services_and_processes_from_meta(ops, meta);
    } else {
        on_crt("STOP:NVCPL+GPUUtil");
        on_crt("SVC.STOP:NVDisplay.ContainerLS");
        stop_nv_cpl_and_container_services(ops);
    }
}

fn reg_delete_key_if_no_subkeys(ops: &dyn SystemOps, full_path: &str, view: RegView) {
    if ops.reg_key_exists(full_path, view) && ops.reg_enum_subkeys(full_path, view).is_empty() {
        ops.reg_delete_tree(full_path, view);
    }
}

/// Remove NVIDIA driver / Control Panel / telemetry / DRS registry keys while preserving SDK keys like `CUDA` / `Nsight`.
pub(crate) fn cleanup_nvidia_driver_registry(ops: &dyn SystemOps) {
    for sub in [
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NvApp",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\CoProcManager",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters\Global\DrsPath",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvControlPanel2",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvCplApi",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvContainer",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Installer2",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvApp",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvTray",
        r"HKLM\SOFTWARE\NVIDIA Corporation\NVIDIA Control Panel",
    ] {
        ops.reg_delete_tree(sub, RegView::Native64);
        ops.reg_delete_tree(sub, RegView::Wow32);
    }

    for view in [RegView::Native64, RegView::Wow32] {
        reg_delete_key_if_no_subkeys(ops, r"HKLM\SOFTWARE\NVIDIA Corporation\Global", view);
        reg_delete_key_if_no_subkeys(ops, r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters\Global", view);
        reg_delete_key_if_no_subkeys(ops, r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters", view);
        reg_delete_key_if_no_subkeys(ops, r"HKLM\SOFTWARE\NVIDIA Corporation", view);
    }

    for sub in [
        r"HKCU\SOFTWARE\NVIDIA Corporation\Global\NVTweak",
        r"HKCU\SOFTWARE\NVIDIA Corporation\Global\CoProcManager",
        r"HKCU\SOFTWARE\NVIDIA Corporation\Global\NGXCore",
        r"HKCU\SOFTWARE\NVIDIA Corporation\Global\NvApp",
        r"HKCU\SOFTWARE\NVIDIA Corporation\Global",
        r"HKCU\SOFTWARE\NVIDIA Corporation\NvControlPanel2",
        r"HKCU\SOFTWARE\NVIDIA Corporation\NvCplApi",
        r"HKCU\SOFTWARE\NVIDIA Corporation\NVIDIA Control Panel",
        r"HKCU\SOFTWARE\NVIDIA Corporation\NvApp",
        r"HKCU\SOFTWARE\NVIDIA Corporation\NvTray",
    ] {
        ops.reg_delete_tree(sub, RegView::Native64);
    }
    reg_delete_key_if_no_subkeys(ops, r"HKCU\SOFTWARE\NVIDIA Corporation", RegView::Native64);
}

/// Remove driver-created `ProgramData` files/dirs (`NVIDIA`, `Drs`, `GameSessionTelemetry`) and empty root folders
/// while preserving non-empty user/SDK content (e.g. `CUDA Samples` or files placed by the user in `C:\NVIDIA`).
pub(crate) fn cleanup_nvidia_uninstall_leftovers(ops: &dyn SystemOps) {
    let common_app = ops.program_data_dir();
    let pd_nv = common_app.join("NVIDIA");
    for sub in ["NGX", "NvContainer", "NvTelemetry", "Downloader", "NV_Cache"] {
        let _ = ops.remove_dir_all(&pd_nv.join(sub));
    }
    for entry in ops.list_dir_paths(&pd_nv) {
        if ops.path_is_file(&entry) {
            let name_low = entry.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
            if name_low.contains(".log") {
                let _ = ops.remove_file(&entry);
            }
        }
    }
    let _ = ops.remove_dir(&pd_nv);

    let pd_nv_corp = common_app.join("NVIDIA Corporation");
    for sub in ["Drs", "GameSessionTelemetry", "NV_Cache", "Downloader", "NvTelemetry", "FrameViewSDK"] {
        let _ = ops.remove_dir_all(&pd_nv_corp.join(sub));
    }
    let _ = ops.remove_dir(&pd_nv_corp);

    let pf64_nv = ops.program_files_64().join("NVIDIA Corporation");
    remove_subdirs(ops, &pf64_nv, &["NvContainer", "NVIDIA App", "coprocmanager", "nvgsync", "DRS", "FrameViewSDK"]);
    let _ = ops.remove_dir(&pf64_nv);

    let pfx86_nv = ops.program_files_x86().join("NVIDIA Corporation");
    for sub in ["NvContainer", "coprocmanager", "nvgsync"] {
        let _ = ops.remove_dir_all(&pfx86_nv.join(sub));
    }
    let _ = ops.remove_dir(&pfx86_nv);

    if let Some(sys_drive) = ops.system_directory().parent().and_then(|w| w.parent()) {
        let nv_unpack_root = sys_drive.join("NVIDIA");
        let _ = ops.remove_dir(&nv_unpack_root.join(ofd_core::constants::APP_DIR_NAME));
        let _ = ops.remove_dir(&nv_unpack_root);
    }
}

pub(super) fn cleanup_existing_driver_after_stage<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    on_crt: &mut G,
) {
    ops.log_line("Clean Install (post-stage): purging old PhysX, NVCPL, shortcuts, ARP, and NVIDIA registry...");
    on_crt("Clean: removing old PhysX/NVCPL");
    physx_manifest::uninstall_with_ops(ops, Some(pkg_root));

    let pf64 = ops.program_files_64();
    let pfx86 = ops.program_files_x86();
    let common_app = ops.program_data_dir();
    remove_subdirs(
        ops,
        &pf64.join("NVIDIA Corporation"),
        &[
            "Installer2",
            "NvContainer",
            "NVIDIA App",
            "Control Panel Client",
            "Profile Inspector",
            "FrameViewSDK",
        ],
    );
    let _ = ops.remove_dir_all(&pfx86.join("NVIDIA Corporation").join("NvContainer"));
    remove_subdirs(ops, &common_app.join("NVIDIA Corporation"), &["Downloader", "NvTelemetry"]);

    if let Some(desktop) = ops.sh_folder_path(win32::CSIDL_COMMON_DESKTOPDIRECTORY) {
        ops.remove_matching_shortcuts(&desktop);
    }
    if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
        let nv_dir = programs.join("NVIDIA Corporation");
        ops.remove_matching_shortcuts(&nv_dir);
    }

    let _ = cleanup_official_arp_entries(ops, meta, true);
    cleanup_nvidia_driver_registry(ops);
}

pub(super) fn purge_old_nvidia_oems<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    pnputil: &Path,
    keep_new_oems: &[String],
    display_only: bool,
    inf_markers: &[String],
    on_crt: &mut G,
) -> bool {
    let old_oems = if display_only {
        ops.find_nvidia_display_oem_infs(windows_inf_dir, inf_markers)
    } else {
        ops.find_nvidia_oem_infs(windows_inf_dir, inf_markers)
    };
    let mut needs_reboot = false;
    for oem in old_oems {
        if keep_new_oems.iter().any(|k| k.eq_ignore_ascii_case(&oem)) {
            continue;
        }
        on_crt(&format!("PNP.DEL:{oem}"));
        match ops.run_hidden_timeout(pnputil, &["/delete-driver", &oem, "/uninstall", "/force"], 120_000) {
            Ok((3010, _, false)) => {
                ops.log_line(&format!("pnputil /delete-driver {oem} returned 3010 (reboot required)."));
                needs_reboot = true;
            }
            Ok((rc, out, false)) if rc != 0 => {
                ops.log_line(&format!("Warning: pnputil /delete-driver {oem} returned {rc}: {}", out.trim()));
            }
            Ok((_, _, true)) => {
                ops.log_line(&format!("Warning: pnputil /delete-driver {oem} timed out 120s"));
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

pub(crate) fn cleanup_shader_caches(
    ops: &dyn SystemOps,
    local_app: Option<&std::path::Path>,
    roam_app: Option<&std::path::Path>,
    purge_all: bool,
) {
    if let Some(la) = local_app {
        let _ = ops.remove_dir_all(&la.join("NVIDIA Corporation").join("NV_Cache"));
        let _ = ops.remove_dir_all(&la.join("NVIDIA").join("GLCache"));
        if let Some(parent) = la.parent() {
            let locallow = parent.join("LocalLow").join("NVIDIA");
            let _ = ops.remove_dir_all(&locallow.join("GLCache"));
            if purge_all {
                let _ = ops.remove_dir_all(&locallow.join("DXCache"));
                let _ = ops.remove_dir_all(&locallow.join("PerDriverVersion"));
            }
        }
        if purge_all {
            let _ = ops.remove_dir_all(&la.join("NVIDIA").join("DXCache"));
            let _ = ops.remove_dir(&la.join("NVIDIA"));
            let _ = ops.remove_dir(&la.join("NVIDIA Corporation"));
            if let Some(parent) = la.parent() {
                let _ = ops.remove_dir(&parent.join("LocalLow").join("NVIDIA"));
            }
        }
    }
    if let Some(ra) = roam_app {
        let _ = ops.remove_dir_all(&ra.join("NVIDIA").join("GLCache"));
        if purge_all {
            let _ = ops.remove_dir_all(&ra.join("NVIDIA").join("ComputeCache"));
            let _ = ops.remove_dir(&ra.join("NVIDIA"));
        }
    }
}

pub(super) fn uninstall_legacy_nvidia_vulkan_rt(ops: &dyn SystemOps) {
    for view in [RegView::Native64, RegView::Wow32] {
        let nv_vulkan = r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan";
        let uninst_vulkan = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\VulkanRT";
        let has_nv_vulkan = ops.reg_key_exists(nv_vulkan, view);
        let is_nv_publisher = ops
            .reg_read_string(uninst_vulkan, "Publisher", view)
            .map(|p| p.to_ascii_lowercase().contains("nvidia"))
            .unwrap_or(false);
        if has_nv_vulkan || is_nv_publisher {
            if let Some(uninst) = ops
                .reg_read_string(nv_vulkan, "UninstallString", view)
                .or_else(|| ops.reg_read_string(uninst_vulkan, "UninstallString", view))
            {
                let trimmed = uninst.trim();
                let lower = trimmed.to_ascii_lowercase();
                if !lower.contains("msiexec") {
                    let candidate = if ops.path_is_file(Path::new(trimmed)) {
                        Some(std::path::PathBuf::from(trimmed))
                    } else {
                        ofd_core::text::parse_exe_path_from_cmd(trimmed)
                    };
                    if let Some(p) = candidate.filter(|p| ops.path_is_file(p)) {
                        let _ = ops.run_hidden_timeout(&p, &["/S"], 60_000);
                    }
                }
            }
            if has_nv_vulkan {
                ops.reg_delete_tree(nv_vulkan, view);
            }
        }
    }
}

pub(super) fn cleanup_legacy_and_caches(ops: &dyn SystemOps, meta: &PackageMeta, clean_install: bool) {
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

    cleanup_shader_caches(ops, local_app.as_deref(), roam_app.as_deref(), clean_install);
    if clean_install {
        let models = common_app.join("NVIDIA").join("NGX").join("models");
        for entry in ops.list_dir_paths(&models) {
            if entry
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().starts_with("sl_"))
            {
                let _ = ops.remove_dir_all(&entry);
            }
        }
        for sub in &meta.ngx_model_subdirs {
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
}
