//! Full driver installation pipeline reproducing all verified NVIDIA NVI / Ext phases.
//! Decoupled from Win32 side-effects via `SystemOps` with transactional `InstallTxn` rollback.

pub(crate) mod cleanup;
mod nvcpl;
mod post_install;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::gpu::{PackageMeta, SystemSummary};
use crate::i18n::tr;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, LiveWin32Ops, SystemOps};
use crate::win32::{self, RegView};

pub use cleanup::restore_wu_driver_policy_with_ops;
pub use nvcpl::install_win32_nvcpl_with_ops;
pub use post_install::install_nvpi_tool_with_ops;

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub install_nvcpl: bool,
    pub install_hdaudio: bool,
    pub install_physx: bool,
    pub install_vcpp: bool,
    pub install_nvpi: bool,
    pub clean_install: bool,
    pub block_wu: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            install_nvcpl: true,
            install_hdaudio: true,
            install_physx: true,
            install_vcpp: true,
            install_nvpi: true,
            clean_install: false,
            block_wu: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub reboot_required: bool,
    pub installed_components: Vec<String>,
    pub warnings: Vec<String>,
    pub log_path: PathBuf,
}

enum UndoOp {
    DeleteCert {
        certutil: PathBuf,
        store: String,
        thumbprint: String,
    },
    DeleteRegTree(String, RegView),
    DeleteRegValue(String, String, RegView),
    RestoreRegDword {
        key: String,
        value_name: String,
        prev: Option<u32>,
        view: RegView,
    },
    RemoveDirAll(PathBuf),
    RestoreDirBackup {
        bak_dir: PathBuf,
        dst_dir: PathBuf,
    },
    UninstallPhysx(Option<PathBuf>),
    RestoreWuPolicySnapshot { prev_excl: u32, prev_search: u32 },
}

fn validate_nvcpl_required_files(ops: &dyn SystemOps, nvcpl_src: &Path, meta: &PackageMeta) -> Result<(), String> {
    let missing_req: Vec<&str> = meta
        .nvcpl_required_files
        .iter()
        .map(String::as_str)
        .filter(|f| !ops.path_is_file(&nvcpl_src.join(f)))
        .collect();
    if !missing_req.is_empty() {
        return Err(format!(
            "{}: {}",
            tr("В пакете Display.NVCPL отсутствуют обязательные файлы", "Required files missing in Display.NVCPL"),
            missing_req.join(", ")
        ));
    }
    Ok(())
}

struct InstallTxn {
    backup_dir: Option<PathBuf>,
    new_oems: Vec<String>,
    undo_ops: Vec<UndoOp>,
    committed: bool,
}

impl InstallTxn {
    fn new() -> Self {
        Self {
            backup_dir: None,
            new_oems: Vec::new(),
            undo_ops: Vec::new(),
            committed: false,
        }
    }

    fn rollback(&mut self, ops: &dyn SystemOps, pnputil: &Path) {
        if self.committed {
            return;
        }
        ops.log_line("=== Transaction Rollback Started ===");
        while let Some(op) = self.undo_ops.pop() {
            match op {
                UndoOp::DeleteCert { certutil, store, thumbprint } => {
                    let _ = ops.run_hidden_timeout(&certutil, &["-delstore", &store, &thumbprint], 15_000);
                }
                UndoOp::RestoreWuPolicySnapshot { prev_excl, prev_search } => {
                    cleanup::apply_wu_policy_snapshot(ops, Some(prev_excl), Some(prev_search));
                }
                UndoOp::DeleteRegTree(k, v) => ops.reg_delete_tree(&k, v),
                UndoOp::DeleteRegValue(k, val, v) => ops.reg_delete_value(&k, &val, v),
                UndoOp::RestoreRegDword { key, value_name, prev, view } => match prev {
                    Some(val) => {
                        let _ = ops.reg_set_dword(&key, &value_name, val, view);
                    }
                    None => ops.reg_delete_value(&key, &value_name, view),
                },
                UndoOp::UninstallPhysx(root) => physx_manifest::uninstall_with_ops(ops, root.as_deref()),
                UndoOp::RemoveDirAll(d) => {
                    let _ = ops.remove_dir_all(&d);
                }
                UndoOp::RestoreDirBackup { bak_dir, dst_dir } => {
                    for existing in ops.list_dir_paths(&dst_dir) {
                        if ops.path_is_file(&existing) {
                            let _ = ops.remove_file(&existing);
                        }
                    }
                    let _ = ops.create_dir_all(&dst_dir);
                    for p in ops.list_dir_paths(&bak_dir) {
                        if ops.path_is_file(&p) {
                            if let Some(name) = p.file_name() {
                                let _ = ops.copy_file(&p, &dst_dir.join(name));
                            }
                        }
                    }
                    let _ = ops.remove_dir_all(&bak_dir);
                }
            }
        }
        if !self.new_oems.is_empty() || self.backup_dir.is_some() {
            post_install::rollback_new_oems_with_ops(ops, pnputil, &self.new_oems, self.backup_dir.as_deref());
            self.backup_dir = None;
            self.new_oems.clear();
        }
    }

    fn commit(&mut self, ops: &dyn SystemOps) {
        self.committed = true;
        for op in self.undo_ops.drain(..) {
            if let UndoOp::RestoreDirBackup { bak_dir, .. } = op {
                let _ = ops.remove_dir_all(&bak_dir);
            }
        }
        post_install::cleanup_backup_dir_with_ops(ops, self.backup_dir.as_deref());
        self.backup_dir = None;
    }
}

fn newly_added_nvidia_oems(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    before_infs: &std::collections::BTreeSet<String>,
    pnp_out: &str,
    meta: &PackageMeta,
) -> Vec<String> {
    let diff: std::collections::BTreeSet<String> = ops
        .snapshot_oem_infs(windows_inf_dir)
        .difference(before_infs)
        .cloned()
        .collect();
    if diff.is_empty() {
        return Vec::new();
    }
    let published = crate::gpu::extract_oem_infs_from_output(pnp_out);
    let nv_all = ops.find_nvidia_oem_infs(windows_inf_dir, &meta.inf_markers_all);
    diff.into_iter()
        .filter(|oem| {
            published.iter().any(|p| p.eq_ignore_ascii_case(oem))
                || nv_all.iter().any(|nv| nv.eq_ignore_ascii_case(oem))
        })
        .collect()
}

pub fn run_install<F, G>(
    pkg_root: &Path,
    meta: &PackageMeta,
    sys: &SystemSummary,
    opts: &InstallOptions,
    on_progress: F,
    on_crt: G,
) -> Result<InstallReport, String>
where
    F: FnMut(u32, &str),
    G: FnMut(&str),
{
    run_install_with_ops(&LiveWin32Ops, pkg_root, meta, sys, opts, on_progress, on_crt)
}

pub fn run_install_with_ops<F, G>(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    sys: &SystemSummary,
    opts: &InstallOptions,
    mut on_progress: F,
    mut on_crt: G,
) -> Result<InstallReport, String>
where
    F: FnMut(u32, &str),
    G: FnMut(&str),
{
    if ops.is_safe_mode() {
        return Err(tr(
            "Установка видеодрайвера в безопасном режиме (Safe Mode) не поддерживается.",
            "GPU driver installation in Windows Safe Mode is not supported.",
        ).to_string());
    }

    let mut reboot_required = false;
    let mut installed = Vec::new();
    let mut warnings = Vec::new();
    let mut txn = InstallTxn::new();
    let sys32 = ops.system_directory();
    let windows_inf_dir = ops.windows_inf_dir();
    let pnputil = sys32.join("pnputil.exe");

    ops.log_line(&format!(
        "=== Starting OpenFrankenDriver {} install (nvcpl={}, hdaudio={}, physx={}, vcpp={}, nvpi={}, clean={}, block_wu={}) ===",
        meta.driver_version, opts.install_nvcpl, opts.install_hdaudio, opts.install_physx, opts.install_vcpp, opts.install_nvpi, opts.clean_install, opts.block_wu
    ));
    let (os_build, _, sb) = ops.read_windows_diag_info();
    let sb_s = sb.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
    on_crt(&format!("SYS.INIT[{os_build}] SB={sb_s} SAFE=0"));
    on_crt(&format!("PKG.VER={} VC64={} VC86={}", meta.driver_version, sys.vc_x64_ok as u8, sys.vc_x86_ok as u8));
    for h in sys.hwids.iter().take(4) {
        on_crt(&format!("ENUM:{h}"));
    }

    // Step 1: Stop active tray/CPL/container processes & services (non-destructive until package stage succeeds!)
    on_progress(5, tr("[1/10] Подготовка системы и остановка служб...", "[1/10] Preparing system & stopping active services..."));
    cleanup::stop_processes_and_services_pre_stage(ops, meta, opts.clean_install, &mut on_crt);

    // Step 2: Verify FrankenDriver.cer matches signer and import into Root, CA, TrustedPublisher
    on_progress(12, tr("[2/10] Импорт сертификата подписи каталога...", "[2/10] Importing catalog signing certificate..."));
    let cer = pkg_root.join("FrankenDriver").join("FrankenDriver.cer");
    if !ops.path_is_file(&cer) {
        on_crt("CERT:MISSING");
        return Err(tr(
            "Сертификат FrankenDriver.cer не найден в пакете установки.",
            "FrankenDriver.cer was not found inside the installer package.",
        ).to_string());
    }
    let catalog_path = pkg_root.join("Display.Driver").join(&meta.catalog_file);
    let cert_thumbprint = match ops.verify_package_cert(&cer, &catalog_path) {
        Ok(thumb) => thumb,
        Err(e) => {
            on_crt("CERT:MISMATCH");
            return Err(format!(
                "{}: {e}",
                tr("Проверка сертификата FrankenDriver.cer не пройдена", "FrankenDriver.cer verification failed")
            ));
        }
    };
    let certutil = sys32.join("certutil.exe");
    let cer_str = cer.to_string_lossy().into_owned();
    let thumb_opt = cert_thumbprint.as_deref().filter(|t| !t.is_empty());
    for store in ["Root", "CA", "TrustedPublisher"] {
        let required = store != "CA";
        let already_present = match thumb_opt {
            Some(thumb) => matches!(
                ops.run_hidden_timeout(&certutil, &["-verifystore", store, thumb], 10_000),
                Ok((0, _, false))
            ),
            None => true,
        };
        match ops.run_hidden_timeout(&certutil, &["-addstore", "-f", store, &cer_str], 15_000) {
            Ok((0, _, false)) => {
                on_crt(&format!("CERT[{store}]=0x0"));
                if !already_present {
                    if let Some(thumb) = thumb_opt {
                        txn.undo_ops.push(UndoOp::DeleteCert {
                            certutil: certutil.clone(),
                            store: store.to_string(),
                            thumbprint: thumb.to_string(),
                        });
                    }
                }
            }
            Ok((_, _, true)) => {
                on_crt(&format!("CERT[{store}]=TIMEOUT"));
                let msg = format!("{}: certutil ({store}) timeout 15s", tr("Не удалось импортировать сертификат", "Certificate import failed"));
                if required {
                    txn.rollback(ops, &pnputil);
                    return Err(msg);
                }
                warnings.push(msg);
            }
            Ok((rc, out, false)) => {
                on_crt(&format!("CERT[{store}]=ERR({rc})"));
                let msg = format!("{} ({store}, rc={rc}): {}", tr("Не удалось импортировать сертификат", "Certificate import failed"), out.trim());
                if required {
                    txn.rollback(ops, &pnputil);
                    return Err(msg);
                }
                warnings.push(msg);
            }
            Err(e) => {
                on_crt(&format!("CERT[{store}]=FAIL"));
                let msg = format!("certutil ({store}): {e}");
                if required {
                    txn.rollback(ops, &pnputil);
                    return Err(msg);
                }
                warnings.push(msg);
            }
        }
    }

    // Step 3: Pre-configure telemetry container plugin DisableLoad=1 (restoring only DisableLoad on rollback)
    on_progress(18, tr("[3/10] Отключение телеметрии контейнера и настройка политик...", "[3/10] Disabling telemetry plugins & applying policies..."));
    for svc_sub in &meta.disable_load_services {
        let prev = ops.reg_read_dword(svc_sub, "DisableLoad", RegView::Native64);
        let _ = ops.reg_set_dword(svc_sub, "DisableLoad", 1, RegView::Native64);
        txn.undo_ops.push(UndoOp::RestoreRegDword {
            key: svc_sub.clone(),
            value_name: "DisableLoad".to_string(),
            prev,
            view: RegView::Native64,
        });
    }
    on_crt("REG:PLUGINS.DisableLoad=1");

    // Step 4: Verify/stage new driver package first BEFORE any destructive cleanup
    on_progress(24, tr("[4/10] Проверка и подготовка пакета видеодрайвера (stage)...", "[4/10] Verifying & staging display driver package..."));
    let display_dir = pkg_root.join("Display.Driver");
    let target_inf = ops.select_display_inf(
        &display_dir,
        &sys.hwids,
        &meta.mutant_hwids,
        &meta.display_inf,
        &meta.catalog_file,
    );
    if !ops.path_is_file(&target_inf) {
        txn.rollback(ops, &pnputil);
        return Err(format!("{}: {}", tr("Не найден INF-файл видеодрайвера", "Display INF not found"), target_inf.display()));
    }
    let inf_name = target_inf.file_name().and_then(|n| n.to_str()).unwrap_or(&meta.display_inf);
    on_crt(&format!("MATCH.INF=>{inf_name}"));

    let before_infs = ops.snapshot_oem_infs(&windows_inf_dir);
    let inf_arg = target_inf.to_string_lossy().into_owned();
    let (stage_rc, stage_out, stage_timed_out) = match ops.run_hidden_timeout(&pnputil, &["/add-driver", &inf_arg], 120_000) {
        Ok(res) => res,
        Err(e) => {
            on_crt("PNP.STAGE_ERR");
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
    };
    if stage_timed_out {
        on_crt("PNP.STAGE_TIMEOUT");
        txn.rollback(ops, &pnputil);
        return Err(tr(
            "pnputil /add-driver (stage) превысил таймаут 120с.",
            "pnputil exceeded the 120s timeout while staging the driver package.",
        ).to_string());
    }
    match stage_rc {
        0 | 259 => {}
        3010 => reboot_required = true,
        other => {
            on_crt(&format!("PNP.STAGE_ERR[{other}]"));
            txn.rollback(ops, &pnputil);
            return Err(format!(
                "{} {} (rc={other}):\n{}",
                tr("pnputil отклонил пакет", "pnputil rejected driver package"),
                target_inf.display(),
                stage_out.trim()
            ));
        }
    }
    let newly_staged_only = newly_added_nvidia_oems(ops, &windows_inf_dir, &before_infs, &stage_out, meta);
    let mut keep_staged_infs = newly_staged_only.clone();
    for published in crate::gpu::extract_oem_infs_from_output(&stage_out) {
        if !keep_staged_infs.iter().any(|x| x.eq_ignore_ascii_case(&published)) {
            keep_staged_infs.push(published);
        }
    }
    txn.new_oems = newly_staged_only;

    // Export existing Display OEM(s) to a temporary rollback backup BEFORE replacing Display OEMs
    txn.backup_dir = post_install::backup_existing_display_oems(
        ops,
        &windows_inf_dir,
        &pnputil,
        &keep_staged_infs,
        &meta.inf_markers_display,
    );
    if txn.backup_dir.is_some() {
        on_crt("BACKUP:OLD_DRV[OK]");
    }

    // Step 5: Replace Display OEM only (backed up above) and run /install; defer destructive cleanup until display confirm succeeds!
    on_progress(32, tr("[5/10] Установка видеодрайвера NVIDIA (pnputil)...", "[5/10] Installing NVIDIA Display Driver (pnputil)..."));
    if cleanup::purge_old_nvidia_oems(ops, &windows_inf_dir, &pnputil, &keep_staged_infs, true, &meta.inf_markers_display, &mut on_crt) {
        reboot_required = true;
    }

    on_crt("PNP.ADD:/install");
    let mut next_tick_ms = 2_000u64;
    let mut next_disk_log_ms = 12_000u64;
    let mut tick_fn = |elapsed_ms: u64| {
        if elapsed_ms >= next_tick_ms {
            let secs = elapsed_ms / 1000;
            on_crt(&format!("PNP.INSTALL[{secs}s]"));
            next_tick_ms += 2_000;
        }
        if elapsed_ms >= next_disk_log_ms {
            ops.log_line(&format!("pnputil heartbeat [{}s] still running...", elapsed_ms / 1000));
            next_disk_log_ms += 12_000;
        }
    };
    let (pnp_rc, pnp_out, pnp_timed_out) = match ops.run_hidden_timeout_with_ticks(
        &pnputil,
        &["/add-driver", &inf_arg, "/install"],
        600_000,
        &mut tick_fn,
    ) {
        Ok(res) => res,
        Err(e) => {
            on_crt("PNP.ERR[SPAWN]");
            txn.new_oems = newly_added_nvidia_oems(ops, &windows_inf_dir, &before_infs, &stage_out, meta);
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
    };
    let combined_pnp_out = format!("{stage_out}\n{pnp_out}");
    txn.new_oems = newly_added_nvidia_oems(ops, &windows_inf_dir, &before_infs, &combined_pnp_out, meta);
    if pnp_timed_out {
        on_crt("PNP.ERR[TIMEOUT]");
        txn.rollback(ops, &pnputil);
        return Err(tr(
            "pnputil /install превысил защитный таймаут (600с). Установка отменена.",
            "pnputil /install exceeded the 600s safety timeout. Setup was rolled back.",
        ).to_string());
    }
    let install_step_reboot_pending = pnp_rc == 3010;
    match pnp_rc {
        0 => {}
        259 => {
            ops.log_line("Warning: pnputil /add-driver /install returned 259 (ERROR_NO_MORE_ITEMS).");
            if !sys.hwids.is_empty() {
                let devs = ops.check_nvidia_gpu_devnode_status();
                let has_code14 = devs.iter().any(|(_, _, prob)| *prob == 14);
                let all_disabled = !devs.is_empty() && devs.iter().all(|(_, _, prob)| *prob == 22);
                if has_code14 {
                    reboot_required = true;
                }
                if !ops.has_active_nvidia_display_driver() && !has_code14 && !all_disabled {
                    txn.rollback(ops, &pnputil);
                    return Err(tr(
                        "pnputil сообщил, что подходящий драйвер не был установлен для найденного GPU (код 259).",
                        "pnputil reported no driver update was applied to the detected GPU (exit 259).",
                    ).to_string());
                }
                if !has_code14 && !all_disabled {
                    if let Some(active_ver) = ops.active_nvidia_display_version() {
                        if !crate::gpu::nvidia_versions_match(&active_ver, &meta.driver_version) {
                            txn.rollback(ops, &pnputil);
                            return Err(format!(
                                "{} ({active_ver} != {}).",
                                tr(
                                    "pnputil завершил установку с кодом 259, но в системе осталась прежняя версия драйвера",
                                    "pnputil exited 259 and left a mismatched driver version active"
                                ),
                                meta.driver_version
                            ));
                        }
                    }
                }
            }
        }
        3010 => reboot_required = true,
        other => {
            on_crt(&format!("PNP.ERR[{other}]"));
            txn.rollback(ops, &pnputil);
            return Err(format!(
                "{} {other} ({}):\n{}",
                tr("pnputil вернул ошибку", "pnputil failed with code"),
                target_inf.display(),
                pnp_out.trim()
            ));
        }
    }
    let newly_added_infs = txn.new_oems.clone();
    ops.log_line(&format!("New oem*.inf after Display install: {:?}", newly_added_infs));
    let mut active_oems = newly_added_infs.clone();
    if active_oems.is_empty() {
        active_oems = keep_staged_infs.clone();
    }
    let oem_label = active_oems.first().map(|s| s.as_str()).unwrap_or("nv_dispi");
    on_crt(&format!("PNP.MOUNT:+{oem_label}[0x0]"));
    installed.push(format!("{} {}", tr("Видеодрайвер NVIDIA", "NVIDIA Display Driver"), meta.driver_version));

    // Step 6: Verify display installation FIRST, then safely run destructive legacy/clean purge + configure NGXCore, NVCPL policies, MSI interrupts
    on_progress(52, tr("[6/10] Проверка установки, DLSS / NGXCore и прерываний...", "[6/10] Verifying install, DLSS / NGXCore & interrupts..."));
    match post_install::confirm_display_install(
        ops,
        &sys32,
        &meta.display_verify_files,
        !sys.hwids.is_empty(),
        install_step_reboot_pending || reboot_required,
        sb,
        &meta.catalog_file,
    ) {
        Ok(saw_code14) => {
            if saw_code14 {
                reboot_required = true;
            }
        }
        Err(e) => {
            on_crt("VERIFY:FAIL");
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
    }
    on_crt("VERIFY:nvinfo+devnode[OK]");

    // Now that the display driver is confirmed healthy, perform deferred cache/legacy/clean cleanup safely
    if opts.clean_install {
        // Pre-validate downstream NVCPL inputs before destructive --clean purge so a bad package cannot wipe existing components.
        if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
            if let Err(e) = validate_nvcpl_required_files(ops, &pkg_root.join("Display.NVCPL"), meta) {
                txn.rollback(ops, &pnputil);
                return Err(e);
            }
        }
        cleanup::cleanup_legacy_and_caches(ops, meta, true);
        on_crt("CACHE.PURGE:NV+GL+DRS");
        let mut keep_after_install = keep_staged_infs.clone();
        for o in &active_oems {
            if !keep_after_install.iter().any(|x| x.eq_ignore_ascii_case(o)) {
                keep_after_install.push(o.clone());
            }
        }
        if cleanup::purge_old_nvidia_oems(ops, &windows_inf_dir, &pnputil, &keep_after_install, false, &meta.inf_markers_all, &mut on_crt) {
            reboot_required = true;
        }
        cleanup::cleanup_existing_driver_after_stage(ops, meta, &mut on_crt);
        let _ = ops.remove_phantom_nvidia_devices();
    } else {
        cleanup::cleanup_legacy_and_caches(ops, meta, false);
        on_crt("CACHE.PURGE:NV+GL");
        let _ = cleanup::cleanup_official_arp_entries(ops, meta, false);
        on_crt("ARP.CLEAN:CONFLICTS");
    }

    if opts.install_nvcpl {
        let _ = nvcpl::apply_nvcpl_policy_flags_with_ops(ops, &meta.nvcpl_reg_startup_flags);
        txn.undo_ops.push(UndoOp::DeleteRegValue(
            r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\NVTweak".to_string(),
            "EnableNvcplUIOnDCH".to_string(),
            RegView::Native64,
        ));
        txn.undo_ops.push(UndoOp::DeleteRegValue(
            r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak".to_string(),
            "EnableNvcplUIOnDCH".to_string(),
            RegView::Native64,
        ));
        for flag in &meta.nvcpl_reg_startup_flags {
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                format!(r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\{flag}"),
                RegView::Native64,
            ));
        }
        on_crt("REG:NVTweak.DCH_UI=1");
    }

    match post_install::configure_ngx_core(
        ops,
        &active_oems,
        &windows_inf_dir,
        inf_name,
        &meta.display_inf,
        &mut on_crt,
    ) {
        Ok(()) => txn.undo_ops.push(UndoOp::DeleteRegTree(
            r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore".to_string(),
            RegView::Native64,
        )),
        Err(e) => warnings.push(e),
    }

    if ops.check_and_fix_msi_interrupt_mode() {
        reboot_required = true;
        on_crt("MSI.FIX:REBOOT_REQ");
    } else {
        on_crt("MSI.CHK:VEN_10DE[OK]");
    }
    let dangling_refs: Vec<&str> = meta.dangling_root_devices.iter().map(String::as_str).collect();
    let removed_root = if dangling_refs.is_empty() {
        0
    } else {
        ops.remove_dangling_root_devices(&dangling_refs)
    };
    on_crt(&format!("DEV.PRUNE:ROOT={removed_root}"));

    // Optional USB Type-C Policy Controller for Turing RTX 20xx VirtualLink GPUs
    if sys.has_ppc_hw {
        let mut ppc_installed_any = false;
        for ppc_inf_name in &meta.ppc_infs {
            let ppc_inf = pkg_root.join("PPC").join(ppc_inf_name);
            if !ops.path_is_file(&ppc_inf) {
                continue;
            }
            on_crt(&format!("PPC.PNP:{ppc_inf_name}"));
            let before_ppc = ops.snapshot_oem_infs(&windows_inf_dir);
            let ppc_str = ppc_inf.to_string_lossy().into_owned();
            match ops.run_hidden_timeout(&pnputil, &["/add-driver", &ppc_str, "/install"], 60_000) {
                Ok((0 | 259, _, false)) => {
                    for oem in ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_ppc) {
                        if !txn.new_oems.contains(oem) { txn.new_oems.push(oem.clone()); }
                    }
                    ppc_installed_any = true;
                    on_crt("PPC.OK");
                }
                Ok((3010, _, false)) => {
                    for oem in ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_ppc) {
                        if !txn.new_oems.contains(oem) { txn.new_oems.push(oem.clone()); }
                    }
                    reboot_required = true;
                    ppc_installed_any = true;
                    on_crt("PPC.OK[REBOOT]");
                }
                Ok((_, _, true)) => warnings.push(format!("{ppc_inf_name}: {}", tr("pnputil превысил таймаут 60с", "pnputil exceeded 60s timeout"))),
                Ok((rc, out, false)) => warnings.push(format!("PPC {ppc_inf_name} rc={rc}: {}", out.trim())),
                Err(e) => warnings.push(format!("PPC {ppc_inf_name}: {e}")),
            }
        }
        if ppc_installed_any {
            installed.push("NVIDIA USB-C PPC (VirtualLink)".to_string());
        }
    }

    // Step 7: HDAudio driver + extension INFs (if selected and folder exists)
    if opts.install_hdaudio {
        on_progress(64, tr("[7/10] Установка аудиодрайвера NVIDIA HD Audio...", "[7/10] Installing NVIDIA HD Audio driver..."));
        let default_hda = ["nvhda.inf".to_string()];
        let hda_infs = if meta.hdaudio_infs.is_empty() { &default_hda[..] } else { meta.hdaudio_infs.as_slice() };
        let mut hda_installed_any = false;
        let mut hda_phantom_done = false;
        for hda_name in hda_infs {
            let hda_inf = pkg_root.join("HDAudio").join(hda_name);
            if !ops.path_is_file(&hda_inf) {
                continue;
            }
            if !hda_phantom_done {
                let ph = ops.remove_phantom_nvidia_devices();
                on_crt(&format!("HDA.PHANTOM={ph}"));
                hda_phantom_done = true;
            }
            on_crt(&format!("HDA.PNP:{hda_name}"));
            let before_hda = ops.snapshot_oem_infs(&windows_inf_dir);
            let hda_str = hda_inf.to_string_lossy().into_owned();
            match ops.run_hidden_timeout(&pnputil, &["/add-driver", &hda_str, "/install"], 60_000) {
                Ok((0 | 259, _, false)) => {
                    for oem in ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_hda) {
                        if !txn.new_oems.contains(oem) { txn.new_oems.push(oem.clone()); }
                    }
                    hda_installed_any = true;
                    on_crt(&format!("HDA.OK[{}]", meta.hdaudio_version));
                }
                Ok((3010, _, false)) => {
                    for oem in ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_hda) {
                        if !txn.new_oems.contains(oem) { txn.new_oems.push(oem.clone()); }
                    }
                    reboot_required = true;
                    hda_installed_any = true;
                    on_crt("HDA.OK[REBOOT]");
                }
                Ok((_, _, true)) => {
                    warnings.push(format!("{hda_name}: {}", tr("pnputil превысил таймаут 60с", "pnputil exceeded 60s timeout")));
                    on_crt("HDA.TIMEOUT[60s]");
                }
                Ok((rc, out, false)) => {
                    warnings.push(format!("HDAudio {hda_name} pnputil rc={rc}: {}", out.trim()));
                    on_crt(&format!("HDA.WARN[{rc}]"));
                }
                Err(e) => warnings.push(format!("HDAudio {hda_name}: {e}")),
            }
        }
        if hda_installed_any {
            installed.push(format!("NVIDIA HD Audio {}", meta.hdaudio_version));
        }
    }

    // Step 8: NVIDIA PhysX (files + WOW6432Node & Native64 registry + PATH)
    if opts.install_physx && ops.path_is_file(&pkg_root.join("PhysX").join("physx_manifest.json")) {
        on_progress(75, tr("[8/10] Установка NVIDIA PhysX (32+64 реестр)...", "[8/10] Installing NVIDIA PhysX (x86+x64 registry)..."));
        on_crt("PHX.UNINST:OLD_MSI");
        let (phx_cnt, phx_msi_reboot) = match physx_manifest::install_with_ops(ops, pkg_root) {
            Ok(c) => c,
            Err(e) => {
                physx_manifest::uninstall_with_ops(ops, Some(pkg_root));
                txn.rollback(ops, &pnputil);
                return Err(e);
            }
        };
        if phx_msi_reboot {
            reboot_required = true;
        }
        txn.undo_ops.push(UndoOp::UninstallPhysx(Some(pkg_root.to_path_buf())));
        on_crt(&format!("PHX.STAGE:{phx_cnt}_FILES"));
        installed.push(format!("NVIDIA PhysX {}", meta.physx_version));
        on_crt(&format!("PHX.REG:x86+x64+PATH[{}]", meta.physx_version));
    }

    // Optional: NVIDIA Profile Inspector + Start Menu shortcut under NVIDIA Corporation
    if opts.install_nvpi && ops.path_is_file(&pkg_root.join("NVProfileInspector").join("nvidiaProfileInspector.exe")) {
        on_progress(83, tr("Установка NVIDIA Profile Inspector...", "Installing NVIDIA Profile Inspector..."));
        txn.undo_ops.push(UndoOp::RemoveDirAll(
            ops.program_files_64().join("NVIDIA Corporation").join("Profile Inspector"),
        ));
        if let Err(e) = install_nvpi_tool_with_ops(ops, pkg_root, meta, &mut on_crt) {
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
        installed.push(format!("NVIDIA Profile Inspector v{}", meta.nvpi_version));
    }

    // Step 9: Visual C++ Runtime + Windows Update driver policy + ARP registration
    on_progress(88, tr("[9/10] Проверка VC++ Runtime и регистрация в Windows...", "[9/10] Checking VC++ Runtime & registering uninstaller..."));
    if opts.install_vcpp {
        on_crt(&format!("VC++.CHK:{}", meta.vcpp_version));
        if post_install::install_vcpp_runtimes(ops, pkg_root, meta, sys, &mut warnings) {
            reboot_required = true;
        }
        on_crt("VC++.DONE[OK]");
    }

    let app_dir = ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME);
    let had_existing_ofd = ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64)
        || ops.path_is_file(&app_dir.join(ofd_core::constants::UNINSTALLER_EXE));
    let prev_arp_wu_applied = ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64);
    if !had_existing_ofd {
        txn.undo_ops.push(UndoOp::RemoveDirAll(app_dir));
        txn.undo_ops.push(UndoOp::DeleteRegTree(ARP_KEY_PATH.to_string(), RegView::Native64));
    } else {
        txn.undo_ops.push(UndoOp::RestoreRegDword {
            key: ARP_KEY_PATH.to_string(),
            value_name: "BlockWuApplied".to_string(),
            prev: prev_arp_wu_applied,
            view: RegView::Native64,
        });
    }

    let was_wu_blocked = ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64) == Some(1);
    if opts.block_wu {
        if had_existing_ofd {
            for val_name in ["PrevExcludeWUDrivers", "PrevSearchOrderConfig"] {
                let prev_snap = ops.reg_read_dword(ARP_KEY_PATH, val_name, RegView::Native64);
                txn.undo_ops.push(UndoOp::RestoreRegDword {
                    key: ARP_KEY_PATH.to_string(),
                    value_name: val_name.to_string(),
                    prev: prev_snap,
                    view: RegView::Native64,
                });
            }
        }
        let (prev_excl, prev_search) = cleanup::apply_wu_driver_block(ops, &mut warnings);
        txn.undo_ops.push(UndoOp::RestoreWuPolicySnapshot { prev_excl, prev_search });
        on_crt("POLICY:WU_DRV_BLOCK=1");
    } else if was_wu_blocked {
        let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
        let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";
        let cur_excl = ops.reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64).unwrap_or(u32::MAX);
        let cur_search = ops.reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64).unwrap_or(u32::MAX);
        txn.undo_ops.push(UndoOp::RestoreWuPolicySnapshot { prev_excl: cur_excl, prev_search: cur_search });
        restore_wu_driver_policy_with_ops(ops);
        on_crt("POLICY:WU_DRV_BLOCK=0");
    }

    // Step 9: Deploy Classic Win32 NVIDIA Control Panel strictly before finalizing ARP / uninstaller.exe
    // so an NVCPL failure rolls back cleanly without clobbering an existing installation's uninstaller/ARP.
    if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
        on_progress(90, tr("[9/10] Установка классической Панели управления NVIDIA...", "[9/10] Installing classic NVIDIA Control Panel..."));
        let nvcpl_src = pkg_root.join("Display.NVCPL");
        if let Err(e) = validate_nvcpl_required_files(ops, &nvcpl_src, meta) {
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
        let nvcpl_dst = ops.program_files_64().join("NVIDIA Corporation").join("Control Panel Client");
        if !ops.path_is_file(&nvcpl_dst.join("nvcplui.exe")) {
            txn.undo_ops.push(UndoOp::RemoveDirAll(nvcpl_dst));
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe".to_string(),
                RegView::Native64,
            ));
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel".to_string(),
                RegView::Native64,
            ));
        } else {
            let bak_dir = ops.temp_dir().join(format!("ofd_nvcpl_bak_{}", ops.pid()));
            let _ = ops.remove_dir_all(&bak_dir);
            if ops.create_dir_all(&bak_dir).is_ok() {
                let mut backed_any = false;
                for p in ops.list_dir_paths(&nvcpl_dst) {
                    if ops.path_is_file(&p) {
                        if let Some(name) = p.file_name() {
                            if ops.copy_file(&p, &bak_dir.join(name)).is_ok() {
                                backed_any = true;
                            }
                        }
                    }
                }
                if backed_any {
                    txn.undo_ops.push(UndoOp::RestoreDirBackup { bak_dir, dst_dir: nvcpl_dst });
                } else {
                    let _ = ops.remove_dir_all(&bak_dir);
                }
            }
        }
        if let Err(e) = install_win32_nvcpl_with_ops(ops, pkg_root, meta, &mut on_crt) {
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
        installed.push(tr("Панель управления NVIDIA (Win32)", "NVIDIA Control Panel (Win32)").to_string());
    }

    on_progress(97, tr("[10/10] Регистрация OpenFrankenDriver...", "[10/10] Registering OpenFrankenDriver..."));
    if let Err(e) = post_install::register_arp_and_uninstaller(ops, pkg_root, meta, opts, cert_thumbprint.as_deref()) {
        txn.rollback(ops, &pnputil);
        return Err(e);
    }
    on_crt("UNINST.COPY:uninstaller.exe");
    on_crt("ARP.REG:OpenFrankenDriver");

    txn.commit(ops);

    let gpu_stats = ops.check_nvidia_gpu_devnode_status();
    if gpu_stats.is_empty() {
        ops.log_line("Post-install GPU check: no active PCI\\VEN_10DE Display devnode found (offline/no-GPU).");
        on_crt("DEV_STATUS:OFFLINE[0x0]");
    } else {
        for (inst, st, prob) in &gpu_stats {
            ops.log_line(&format!("Post-install GPU check: {inst} -> Status=0x{st:08X}, Problem={prob}"));
            if *prob == 14 {
                reboot_required = true;
            } else if *prob == 22 {
                // Intentionally disabled GPU (CM_PROB_DISABLED) is non-fatal.
            } else if *prob != 0 {
                warnings.push(format!(
                    "{} {inst} -> Windows Error {prob}",
                    tr("Устройство вернуло код состояния", "Device reported status")
                ));
            }
        }
        let max_prob = gpu_stats.iter().map(|(_, _, p)| if *p == 22 { 0 } else { *p }).max().unwrap_or(0);
        let tag = if max_prob == 0 { "RUNNING" } else if max_prob == 14 { "REBOOT" } else { "WARN" };
        on_crt(&format!("DEV_STATUS=0x{max_prob:X}[{tag}]"));
    }

    on_progress(100, tr("Установка завершена.", "Installation complete."));

    Ok(InstallReport {
        reboot_required,
        installed_components: installed,
        warnings,
        log_path: ops.log_file_path(),
    })
}

/// Schedule deletion of an SFX-created unpack directory (and empty parent) on setup.exe exit.
/// Strictly requires `.ofd_sfx_unpack` marker so user-extracted folders are never wiped!
pub fn schedule_temp_unpack_cleanup_if_sfx(pkg_root: &Path, on_reboot: bool) {
    if !pkg_root.join(ofd_core::constants::SFX_UNPACK_MARKER).is_file() {
        return;
    }
    if on_reboot {
        win32::schedule_dir_delete_on_reboot(pkg_root, true);
    } else {
        win32::schedule_dir_self_cleanup(pkg_root, true);
    }
}
