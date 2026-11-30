//! Full driver installation pipeline reproducing all verified NVIDIA NVI / Ext phases.
//! Decoupled from Win32 side-effects via `SystemOps` with transactional `InstallTxn` rollback.

use std::path::{Path, PathBuf};

use crate::gpu::{PackageMeta, SystemSummary};
use crate::i18n::tr;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, LiveWin32Ops, SystemOps};
use crate::win32::{self, RegView};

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
            install_nvpi: false,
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
    DeleteRegTree(String, RegView),
    DeleteRegValue(String, String, RegView),
    RemoveDirAll(PathBuf),
    UninstallPhysx,
    RestoreWuPolicySnapshot { prev_excl: u32, prev_search: u32 },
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
                UndoOp::RestoreWuPolicySnapshot { prev_excl, prev_search } => {
                    apply_wu_policy_snapshot(ops, Some(prev_excl), Some(prev_search));
                }
                UndoOp::DeleteRegTree(k, v) => ops.reg_delete_tree(&k, v),
                UndoOp::DeleteRegValue(k, val, v) => ops.reg_delete_value(&k, &val, v),
                UndoOp::UninstallPhysx => physx_manifest::uninstall_with_ops(ops),
                UndoOp::RemoveDirAll(d) => {
                    let _ = ops.remove_dir_all(&d);
                }
            }
        }
        if !self.new_oems.is_empty() || self.backup_dir.is_some() {
            rollback_new_oems_with_ops(ops, pnputil, &self.new_oems, self.backup_dir.as_deref());
            self.backup_dir = None;
            self.new_oems.clear();
        }
    }

    fn commit(&mut self, ops: &dyn SystemOps) {
        self.committed = true;
        cleanup_backup_dir_with_ops(ops, self.backup_dir.as_deref());
        self.backup_dir = None;
    }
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
    stop_processes_and_services_pre_stage(ops, opts.clean_install, &mut on_crt);

    // Step 2: Import FrankenDriver certificate into Root, CA, TrustedPublisher
    on_progress(12, tr("[2/10] Импорт сертификата подписи каталога...", "[2/10] Importing catalog signing certificate..."));
    let cer = pkg_root.join("FrankenDriver").join("FrankenDriver.cer");
    if !ops.path_is_file(&cer) {
        on_crt("CERT:MISSING");
        return Err(tr(
            "Сертификат FrankenDriver.cer не найден в пакете установки.",
            "FrankenDriver.cer was not found inside the installer package.",
        ).to_string());
    }
    let certutil = sys32.join("certutil.exe");
    let cer_str = cer.to_string_lossy().into_owned();
    for store in ["Root", "CA", "TrustedPublisher"] {
        let required = store != "CA";
        match ops.run_hidden_timeout(&certutil, &["-addstore", "-f", store, &cer_str], 15_000) {
            Ok((0, _, false)) => on_crt(&format!("CERT[{store}]=0x0")),
            Ok((_, _, true)) => {
                on_crt(&format!("CERT[{store}]=TIMEOUT"));
                let msg = format!("{}: certutil ({store}) timeout 15s", tr("Не удалось импортировать сертификат", "Certificate import failed"));
                if required { return Err(msg); }
                warnings.push(msg);
            }
            Ok((rc, out, false)) => {
                on_crt(&format!("CERT[{store}]=ERR({rc})"));
                let msg = format!("{} ({store}, rc={rc}): {}", tr("Не удалось импортировать сертификат", "Certificate import failed"), out.trim());
                if required { return Err(msg); }
                warnings.push(msg);
            }
            Err(e) => {
                on_crt(&format!("CERT[{store}]=FAIL"));
                let msg = format!("certutil ({store}): {e}");
                if required { return Err(msg); }
                warnings.push(msg);
            }
        }
    }

    // Step 3: Pre-configure telemetry container plugin DisableLoad=1 and optional NVCPL flags
    on_progress(18, tr("[3/10] Отключение телеметрии контейнера и настройка политик...", "[3/10] Disabling telemetry plugins & applying policies..."));
    for svc_sub in &meta.disable_load_services {
        let _ = ops.reg_set_dword(svc_sub, "DisableLoad", 1, RegView::Native64);
        txn.undo_ops.push(UndoOp::DeleteRegTree(svc_sub.clone(), RegView::Native64));
    }
    on_crt("REG:PLUGINS.DisableLoad=1");
    if opts.install_nvcpl {
        let _ = apply_nvcpl_policy_flags_with_ops(ops, &meta.nvcpl_reg_startup_flags);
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
        on_crt("REG:NVTweak.DCH_UI=1");
    }

    // Step 4: Verify/stage new driver package first BEFORE any destructive cleanup
    on_progress(24, tr("[4/10] Проверка и подготовка пакета видеодрайвера (stage)...", "[4/10] Verifying & staging display driver package..."));
    let display_dir = pkg_root.join("Display.Driver");
    let target_inf = ops.select_display_inf(&display_dir, &sys.hwids, &meta.mutant_hwids);
    if !ops.path_is_file(&target_inf) {
        return Err(format!("{}: {}", tr("Не найден INF-файл видеодрайвера", "Display INF not found"), target_inf.display()));
    }
    let inf_name = target_inf.file_name().and_then(|n| n.to_str()).unwrap_or("nv_dispi.inf");
    on_crt(&format!("MATCH.INF=>{inf_name}"));

    let before_infs = ops.snapshot_oem_infs(&windows_inf_dir);
    let inf_arg = target_inf.to_string_lossy().into_owned();
    let (stage_rc, stage_out, stage_timed_out) = match ops.run_hidden_timeout(&pnputil, &["/add-driver", &inf_arg], 120_000) {
        Ok(res) => res,
        Err(e) => {
            on_crt("PNP.STAGE_ERR");
            return Err(e);
        }
    };
    if stage_timed_out {
        on_crt("PNP.STAGE_TIMEOUT");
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
            return Err(format!(
                "{} {} (rc={other}):\n{}",
                tr("pnputil отклонил пакет", "pnputil rejected driver package"),
                target_inf.display(),
                stage_out.trim()
            ));
        }
    }
    let after_stage_infs = ops.snapshot_oem_infs(&windows_inf_dir);
    let newly_staged_only: Vec<String> = after_stage_infs.difference(&before_infs).cloned().collect();
    let mut keep_staged_infs = newly_staged_only.clone();
    for published in crate::gpu::extract_oem_infs_from_output(&stage_out) {
        if !keep_staged_infs.iter().any(|x| x.eq_ignore_ascii_case(&published)) {
            keep_staged_infs.push(published);
        }
    }
    txn.new_oems = newly_staged_only;

    // Export existing Display OEM(s) to a temporary rollback backup BEFORE purging old OEMs (kept until Step 10 finishes)
    txn.backup_dir = backup_existing_display_oems(ops, &windows_inf_dir, &pnputil, &keep_staged_infs);
    if txn.backup_dir.is_some() {
        on_crt("BACKUP:OLD_DRV[OK]");
    }

    // Step 5: Purge old OEMs / clean old caches now that new package staged cleanly, then /install
    on_progress(32, tr("[5/10] Установка видеодрайвера NVIDIA (pnputil)...", "[5/10] Installing NVIDIA Display Driver (pnputil)..."));
    cleanup_legacy_and_caches(ops, opts.clean_install);
    on_crt("CACHE.PURGE:NV+GL+DRS");
    if purge_old_nvidia_oems(ops, &windows_inf_dir, &pnputil, &keep_staged_infs, !opts.clean_install, &mut on_crt) {
        reboot_required = true;
    }
    if opts.clean_install {
        cleanup_existing_driver_after_stage(ops, meta, &mut on_crt);
        let _ = ops.remove_phantom_nvidia_devices();
    } else {
        let _ = cleanup_conflicting_official_arp(ops, meta);
        on_crt("ARP.CLEAN:CONFLICTS");
    }

    on_crt("PNP.ADD:/install");
    let mut next_tick_ms = 2_000u64;
    let mut next_disk_log_ms = 12_000u64;
    let mut phase_idx = 0usize;
    let pnp_phases = [
        "STORE.STAGE", "CAT.VERIFY", "INF.PARSE", "DRV.COPY", "SYS.REG", "DEV.BIND",
    ];
    let mut tick_fn = |elapsed_ms: u64| {
        if elapsed_ms >= next_tick_ms {
            let secs = elapsed_ms / 1000;
            let tag = pnp_phases[phase_idx % pnp_phases.len()];
            phase_idx += 1;
            on_crt(&format!("{tag}[{secs}s]"));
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
            txn.new_oems = ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_infs).cloned().collect();
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
    };
    txn.new_oems = ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_infs).cloned().collect();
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
            if !sys.hwids.is_empty() && !ops.has_active_nvidia_display_driver() {
                txn.rollback(ops, &pnputil);
                return Err(tr(
                    "pnputil сообщил, что подходящий драйвер не был установлен для найденного GPU (код 259).",
                    "pnputil reported no driver update was applied to the detected GPU (exit 259).",
                ).to_string());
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
        active_oems = keep_staged_infs;
    }
    let oem_label = active_oems.first().map(|s| s.as_str()).unwrap_or("nv_dispi");
    on_crt(&format!("PNP.MOUNT:+{oem_label}[0x0]"));
    installed.push(format!("{} {}", tr("Видеодрайвер NVIDIA", "NVIDIA Display Driver"), meta.driver_version));

    // Step 6: Verify driver installation first, then configure NGXCore, MSI interrupts & root devices
    on_progress(52, tr("[6/10] Проверка установки, DLSS / NGXCore и прерываний...", "[6/10] Verifying install, DLSS / NGXCore & interrupts..."));
    if let Err(e) = confirm_display_install(ops, &sys32, &meta.display_verify_files, !sys.hwids.is_empty(), reboot_required, install_step_reboot_pending, sb) {
        on_crt("VERIFY:FAIL");
        txn.rollback(ops, &pnputil);
        return Err(e);
    }
    on_crt("VERIFY:nvinfo+devnode[OK]");

    ops.reg_delete_tree(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", RegView::Native64);
    on_crt("REG.DEL:NGXCore");
    txn.undo_ops.push(UndoOp::DeleteRegTree(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore".to_string(),
        RegView::Native64,
    ));
    if let Err(e) = configure_ngx_core(ops, &active_oems, &windows_inf_dir, inf_name, &mut on_crt) {
        warnings.push(e);
    }

    if ops.check_and_fix_msi_interrupt_mode() {
        reboot_required = true;
        on_crt("MSI.FIX:REBOOT_REQ");
    } else {
        on_crt("MSI.CHK:VEN_10DE[OK]");
    }
    let removed_root = ops.remove_dangling_root_devices(&["ROOT\\NVMODULETRACKER", "ROOT\\NVVHCI"]);
    on_crt(&format!("DEV.PRUNE:ROOT={removed_root}"));

    // Optional USB Type-C Policy Controller for Turing RTX 20xx VirtualLink GPUs
    let ppc_inf_name = if meta.ppc_inf.is_empty() { "nvppc.inf" } else { meta.ppc_inf.as_str() };
    let ppc_inf = pkg_root.join("PPC").join(ppc_inf_name);
    if sys.has_ppc_hw && ops.path_is_file(&ppc_inf) {
        on_crt(&format!("PPC.PNP:{ppc_inf_name}"));
        let before_ppc = ops.snapshot_oem_infs(&windows_inf_dir);
        let ppc_str = ppc_inf.to_string_lossy().into_owned();
        match ops.run_hidden_timeout(&pnputil, &["/add-driver", &ppc_str, "/install"], 60_000) {
            Ok((0 | 259, _, false)) => {
                for oem in ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_ppc) {
                    if !txn.new_oems.contains(oem) { txn.new_oems.push(oem.clone()); }
                }
                installed.push("NVIDIA USB-C PPC (VirtualLink)".to_string());
                on_crt("PPC.OK");
            }
            Ok((3010, _, false)) => {
                for oem in ops.snapshot_oem_infs(&windows_inf_dir).difference(&before_ppc) {
                    if !txn.new_oems.contains(oem) { txn.new_oems.push(oem.clone()); }
                }
                reboot_required = true;
                installed.push("NVIDIA USB-C PPC (VirtualLink)".to_string());
                on_crt("PPC.OK[REBOOT]");
            }
            Ok((_, _, true)) => warnings.push(format!("PPC {ppc_inf_name}: timeout 60s")),
            Ok((rc, out, false)) => warnings.push(format!("PPC {ppc_inf_name} rc={rc}: {}", out.trim())),
            Err(e) => warnings.push(format!("PPC {ppc_inf_name}: {e}")),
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
        let phx_cnt = match physx_manifest::install_with_ops(ops, pkg_root) {
            Ok(c) => c,
            Err(e) => {
                physx_manifest::uninstall_with_ops(ops);
                txn.rollback(ops, &pnputil);
                return Err(e);
            }
        };
        txn.undo_ops.push(UndoOp::UninstallPhysx);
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
        if install_vcpp_runtimes(ops, pkg_root, meta, sys, &mut warnings) {
            reboot_required = true;
        }
        on_crt("VC++.DONE[OK]");
    }

    // Register ARP cleanup BEFORE apply_wu_driver_block (which writes PrevExcludeWUDrivers into ARP_KEY_PATH),
    // and push RestoreWuPolicySnapshot AFTER DeleteRegTree so LIFO restores WU policy cleanly in memory.
    txn.undo_ops.push(UndoOp::RemoveDirAll(ops.program_files_64().join("OpenFrankenDriver")));
    txn.undo_ops.push(UndoOp::DeleteRegTree(ARP_KEY_PATH.to_string(), RegView::Native64));

    let was_wu_blocked = ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64) == Some(1);
    if opts.block_wu {
        let (prev_excl, prev_search) = apply_wu_driver_block(ops, &mut warnings);
        txn.undo_ops.push(UndoOp::RestoreWuPolicySnapshot { prev_excl, prev_search });
        on_crt("POLICY:WU_DRV_BLOCK=1");
    } else if was_wu_blocked {
        restore_wu_driver_policy_with_ops(ops);
        on_crt("POLICY:WU_DRV_BLOCK=0");
    }

    if let Err(e) = register_arp_and_uninstaller(ops, pkg_root, meta, opts) {
        txn.rollback(ops, &pnputil);
        return Err(e);
    }
    on_crt("UNINST.COPY:uninstaller.exe");
    on_crt("ARP.REG:OpenFrankenDriver");

    // Step 10: Remove Store NVCPL AppX (after checking Win32 payload!) and deploy Classic Win32 NVIDIA Control Panel strictly LAST.
    if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
        on_progress(94, tr("[10/10] Установка классической Панели управления NVIDIA...", "[10/10] Installing classic NVIDIA Control Panel..."));
        let nvcpl_src = pkg_root.join("Display.NVCPL");
        let missing_req: Vec<&str> = meta
            .nvcpl_required_files
            .iter()
            .map(String::as_str)
            .filter(|f| !ops.path_is_file(&nvcpl_src.join(f)))
            .collect();
        if !missing_req.is_empty() {
            txn.rollback(ops, &pnputil);
            return Err(format!(
                "{}: {}",
                tr("В пакете Display.NVCPL отсутствуют обязательные файлы", "Required files missing in Display.NVCPL"),
                missing_req.join(", ")
            ));
        }
        on_crt("APPX.SCAN:NVIDIAControlPanel");
        let appx_msg = remove_store_nvcpl_if_present(ops, &sys32, &meta.nvcpl_store_pfn);
        on_crt(appx_msg);
        txn.undo_ops.push(UndoOp::RemoveDirAll(
            ops.program_files_64().join("NVIDIA Corporation").join("Control Panel Client"),
        ));
        txn.undo_ops.push(UndoOp::DeleteRegTree(
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe".to_string(),
            RegView::Native64,
        ));
        txn.undo_ops.push(UndoOp::DeleteRegTree(
            r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel".to_string(),
            RegView::Native64,
        ));
        if let Err(e) = install_win32_nvcpl_with_ops(ops, pkg_root, meta, &mut on_crt) {
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
        installed.push(tr("Панель управления NVIDIA (Win32)", "NVIDIA Control Panel (Win32)").to_string());
    }

    // All steps succeeded — finalize transaction & discard backup dir!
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
            } else if *prob != 0 {
                warnings.push(format!(
                    "{} {inst} -> Windows Error {prob}",
                    tr("Устройство вернуло код состояния", "Device reported status")
                ));
            }
        }
        let max_prob = gpu_stats.iter().map(|(_, _, p)| *p).max().unwrap_or(0);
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

fn cleanup_conflicting_official_arp(ops: &dyn SystemOps, meta: &PackageMeta) -> usize {
    cleanup_official_arp_entries(ops, meta, false)
}

fn cleanup_official_arp_entries(ops: &dyn SystemOps, meta: &PackageMeta, clean_all: bool) -> usize {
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

fn stop_processes_and_services_pre_stage<G: FnMut(&str)>(ops: &dyn SystemOps, clean_install: bool, on_crt: &mut G) {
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

fn cleanup_existing_driver_after_stage<G: FnMut(&str)>(ops: &dyn SystemOps, meta: &PackageMeta, on_crt: &mut G) {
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

fn purge_old_nvidia_oems<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    pnputil: &Path,
    keep_new_oems: &[String],
    display_only: bool,
    on_crt: &mut G,
) -> bool {
    let mut needs_reboot = false;
    let found = if display_only {
        ops.find_nvidia_display_oem_infs(windows_inf_dir)
    } else {
        ops.find_nvidia_oem_infs(windows_inf_dir)
    };
    let old_oems: Vec<String> = found
        .into_iter()
        .filter(|oem| !keep_new_oems.iter().any(|k| k.eq_ignore_ascii_case(oem)))
        .collect();
    if !old_oems.is_empty() {
        let tag = if display_only { "Upgrade: replacing" } else { "Clean: purging" };
        on_crt(&format!("{tag} {} old INF", old_oems.len()));
    }
    for oem in old_oems {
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

fn apply_wu_policy_snapshot(ops: &dyn SystemOps, prev_excl: Option<u32>, prev_search: Option<u32>) {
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

fn apply_wu_driver_block(ops: &dyn SystemOps, warnings: &mut Vec<String>) -> (u32, u32) {
    let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";

    let prev_excl = ops.reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64)
        .unwrap_or(u32::MAX);
    let prev_search = ops.reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64)
        .unwrap_or(u32::MAX);

    if ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64) != Some(1) {
        let _ = ops.reg_set_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", prev_excl, RegView::Native64);
        let _ = ops.reg_set_dword(ARP_KEY_PATH, "PrevSearchOrderConfig", prev_search, RegView::Native64);
    }

    if let Err(e) = ops.reg_set_dword(
        wu_pol,
        "ExcludeWUDriversInQualityUpdate",
        1,
        RegView::Native64,
    ) {
        warnings.push(format!("ExcludeWUDriversInQualityUpdate: {e}"));
    }
    if let Err(e) = ops.reg_set_dword(
        drv_search,
        "SearchOrderConfig",
        0,
        RegView::Native64,
    ) {
        warnings.push(format!("SearchOrderConfig: {e}"));
    }
    ops.log_line("Applied Windows Update driver overwrite protection (ExcludeWUDriversInQualityUpdate=1, SearchOrderConfig=0).");
    (prev_excl, prev_search)
}

fn cleanup_legacy_and_caches(ops: &dyn SystemOps, clean_install: bool) {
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
            if let Some(uninst) = ops.reg_read_string(nv_vulkan, "UninstallString", view)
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

fn remove_store_nvcpl_if_present(ops: &dyn SystemOps, sys32: &Path, store_pfn: &str) -> &'static str {
    let pfn_key = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceSetup\InstalledPfns";
    let pfn_name = if store_pfn.is_empty() {
        "NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj"
    } else {
        store_pfn
    };
    let pkg_prefix: String = pfn_name
        .split('_')
        .next()
        .unwrap_or("NVIDIACorp.NVIDIAControlPanel")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let has_pfn = ops.reg_value_exists(pfn_key, pfn_name, RegView::Native64);
    if has_pfn {
        ops.reg_delete_value(pfn_key, pfn_name, RegView::Native64);
    }
    let ps = sys32.join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    if ops.path_is_file(&ps) && !pkg_prefix.is_empty() {
        let ps_cmd = format!(
            "$pkgs = @(Get-AppxPackage -AllUsers -Name '*{pkg_prefix}*'); if ($pkgs.Count -gt 0) {{ $pkgs | Remove-AppxPackage -AllUsers; Write-Output 'REMOVED' }}"
        );
        match ops.run_hidden_timeout(
            &ps,
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &ps_cmd,
            ],
            15_000,
        ) {
            Ok((0, out, false)) if out.contains("REMOVED") => return "AppX NVCPL: removed",
            Ok((_, _, true)) => return "AppX NVCPL: timeout 15s",
            Ok((rc, _, false)) if rc != 0 => return "AppX NVCPL: warn",
            _ => {}
        }
    }
    if has_pfn { "AppX NVCPL: pfn cleared" } else { "AppX NVCPL: none" }
}

fn configure_ngx_core<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    newly_added_infs: &[String],
    windows_inf_dir: &Path,
    selected_inf_name: &str,
    on_crt: &mut G,
) -> Result<(), String> {
    let selected_low = selected_inf_name.to_ascii_lowercase();
    let mut store_dir: Option<PathBuf> = None;
    for oem in newly_added_infs {
        let full = windows_inf_dir.join(oem);
        if let Some(d) = ops.resolve_driver_store_location(&full.to_string_lossy()) {
            let dir_low = d.to_string_lossy().to_ascii_lowercase();
            if ops.path_is_file(&d.join(selected_inf_name))
                || ops.path_is_file(&d.join("nv_dispi.inf"))
                || dir_low.contains(&selected_low)
                || dir_low.contains("nv_")
            {
                store_dir = Some(d);
                break;
            }
        }
    }
    if store_dir.is_none() {
        store_dir = find_latest_nv_driverstore(ops, &selected_low);
    }
    let Some(dir) = store_dir else {
        on_crt("Store: NGX dir not found");
        return Err(format!(
            "{} {selected_inf_name}.",
            tr("NGXCore: не удалось определить папку DriverStore для", "NGXCore: failed to locate DriverStore folder for")
        ));
    };

    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("nv_dispi");
    let ch_count = dir_name.chars().count();
    let short_dir: String = if ch_count > 16 {
        let head: String = dir_name.chars().take(7).collect();
        let tail: String = dir_name.chars().skip(ch_count - 6).collect();
        format!("{head}..{tail}")
    } else {
        dir_name.to_string()
    };
    on_crt(&format!("Store: {short_dir}"));

    let updater = dir.join("nvngx_update.exe");
    if ops.path_is_file(&updater) {
        match ops.run_hidden_timeout(&updater, &["-forced_update"], 4_000) {
            Ok((0, _, false)) => on_crt("NGX: nvngx_update OK"),
            Ok((_, _, true)) => on_crt("NGX: timeout 4s (offln)"),
            Ok((rc, _, false)) => {
                ops.log_line(&format!("nvngx_update.exe returned non-zero {rc} (non-fatal per NVI onError=ignore)"));
                on_crt(&format!("NGX: skipped (rc={rc})"));
            }
            Err(e) => {
                ops.log_line(&format!("nvngx_update.exe launch warning: {e}"));
                on_crt("NGX: skipped (err)");
            }
        }
    } else {
        on_crt("NGX: no updater (builtin)");
    }

    let ngx_key = r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore";
    ops.reg_set_string(ngx_key, "FullPath", &dir.to_string_lossy(), RegView::Native64)?;
    ops.reg_set_dword(ngx_key, "Installed", 1, RegView::Native64)?;
    ops.log_line(&format!("NGXCore configured: FullPath={}", dir.display()));
    on_crt("NGXCore reg FullPath OK");
    Ok(())
}

fn find_latest_nv_driverstore(ops: &dyn SystemOps, selected_inf_low: &str) -> Option<PathBuf> {
    let repo = ops.system_directory().join("DriverStore").join("FileRepository");
    let entries = ops.dir_entries_mtime(&repo);
    let prefix = format!("{selected_inf_low}_amd64_");
    let mut cands: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for (p, mtime) in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        if (name.starts_with(&prefix) || name.starts_with("nv_dispi.inf_amd64_")) && ops.path_is_dir(&p) {
            cands.push((mtime, p));
        }
    }
    cands.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    cands.into_iter().next().map(|(_, p)| p)
}

fn confirm_display_install(
    ops: &dyn SystemOps,
    sys32: &Path,
    verify_files: &[String],
    gpu_present: bool,
    reboot_pending: bool,
    install_step_reboot_pending: bool,
    secure_boot: Option<u32>,
) -> Result<(), String> {
    if !gpu_present {
        ops.log_line("Confirm-install: no NVIDIA PCI GPU detected; staged INF without active hardware binding.");
        return Ok(());
    }
    if install_step_reboot_pending {
        ops.log_line("Confirm-install: pnputil /install returned 3010; deferring System32 binary check until reboot.");
    } else {
        for f in verify_files {
            let p = sys32.join(f);
            if !ops.path_is_file(&p) {
                return Err(format!(
                    "{}: {f}",
                    tr("Confirm-install не пройден: в System32 отсутствует файл", "Confirm-install failed: missing in System32")
                ));
            }
        }
    }
    for (inst, st, prob) in ops.check_nvidia_gpu_devnode_status() {
        ops.log_line(&format!("Confirm-install devnode: {inst} -> Status=0x{st:08X}, Problem={prob}"));
        if prob == 14 && reboot_pending {
            ops.log_line(&format!("Confirm-install: {inst} reported Code 14 (CM_PROB_NEED_RESTART) as expected while reboot is pending."));
            continue;
        }
        if prob == 52 {
            let sb_note = if secure_boot == Some(1) {
                tr(
                    " В BIOS/UEFI активен Secure Boot — он может блокировать самоподписанный каталог nv_disp.cat.",
                    " UEFI Secure Boot is enabled — it can block self-signed nv_disp.cat.",
                )
            } else {
                ""
            };
            return Err(format!(
                "{} ({inst}).{sb_note} {}",
                tr("Подпись драйвера отклонена Windows (Code 52)", "Windows rejected the driver signature (Code 52)"),
                tr("Проверьте установку FrankenDriver.cer в Root/TrustedPublisher. Установка откачена.", "Verify FrankenDriver.cer in Root/TrustedPublisher. Setup rolled back.")
            ));
        }
        if prob == 43 {
            return Err(format!(
                "{} ({inst}). {}",
                tr("Видеокарта сообщила Ошибку 43 (Code 43) сразу после установки драйвера", "GPU reported Code 43 immediately after driver install"),
                tr("Проверьте Hardware ID вашей видеокарты или очистите систему через DDU в Безопасном режиме. Установка откачена.", "Verify your GPU Hardware ID or run DDU in Safe Mode. Setup rolled back.")
            ));
        }
    }
    Ok(())
}

fn backup_existing_display_oems(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    pnputil: &Path,
    keep_new_oems: &[String],
) -> Option<PathBuf> {
    let existing = ops.find_nvidia_display_oem_infs(windows_inf_dir);
    let to_backup: Vec<String> = existing
        .into_iter()
        .filter(|oem| !keep_new_oems.iter().any(|k| k.eq_ignore_ascii_case(oem)))
        .collect();
    if to_backup.is_empty() {
        return None;
    }
    let dir = ops.temp_dir().join(format!("ofd_rollback_backup_{}", ops.pid()));
    let _ = ops.remove_dir_all(&dir);
    if ops.create_dir_all(&dir).is_err() {
        return None;
    }
    let dir_str = dir.to_string_lossy().into_owned();
    let mut exported = 0usize;
    for oem in to_backup {
        match ops.run_hidden_timeout(pnputil, &["/export-driver", &oem, &dir_str], 45_000) {
            Ok((0, _, false)) => {
                ops.log_line(&format!("Backed up prior display OEM {oem} to {}", dir.display()));
                exported += 1;
            }
            Ok((rc, out, to)) => {
                ops.log_line(&format!("Backup /export-driver {oem} non-zero (rc={rc}, timeout={to}): {}", out.trim()));
            }
            Err(e) => {
                ops.log_line(&format!("Backup /export-driver {oem} error: {e}"));
            }
        }
    }
    if exported > 0 {
        Some(dir)
    } else {
        let _ = ops.remove_dir_all(&dir);
        None
    }
}

fn collect_inf_files_recursive(ops: &dyn SystemOps, dir: &Path, out: &mut Vec<PathBuf>) {
    for p in ops.list_dir_paths(dir) {
        if ops.path_is_dir(&p) {
            collect_inf_files_recursive(ops, &p, out);
        } else if p.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("inf")).unwrap_or(false) {
            out.push(p);
        }
    }
}

fn cleanup_backup_dir_with_ops(ops: &dyn SystemOps, backup_dir: Option<&Path>) {
    if let Some(dir) = backup_dir {
        let _ = ops.remove_dir_all(dir);
    }
}

fn rollback_new_oems_with_ops(ops: &dyn SystemOps, pnputil: &Path, oems: &[String], backup_dir: Option<&Path>) {
    for oem in oems {
        ops.log_line(&format!("Rolling back newly staged INF: {oem}"));
        let _ = ops.run_hidden_timeout(pnputil, &["/delete-driver", oem, "/uninstall", "/force"], 30_000);
    }
    if let Some(bdir) = backup_dir {
        let mut infs = Vec::new();
        collect_inf_files_recursive(ops, bdir, &mut infs);
        infs.sort();
        for inf in infs {
            let inf_str = inf.to_string_lossy().into_owned();
            ops.log_line(&format!("Restoring previous NVIDIA driver from backup: {inf_str}"));
            match ops.run_hidden_timeout(pnputil, &["/add-driver", &inf_str, "/install"], 120_000) {
                Ok((rc, _, to)) => ops.log_line(&format!("Rollback restore {inf_str}: rc={rc}, timeout={to}")),
                Err(e) => ops.log_line(&format!("Rollback restore {inf_str} error: {e}")),
            }
        }
        cleanup_backup_dir_with_ops(ops, Some(bdir));
    }
}

fn apply_nvcpl_policy_flags_with_ops(ops: &dyn SystemOps, startup_flags: &[String]) -> Result<(), String> {
    for tweak in [
        r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\NVTweak",
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak",
    ] {
        ops.reg_set_dword(tweak, "EnableNvcplUIOnDCH", 1, RegView::Native64)?;
    }
    let startup_root = r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup";
    for flag in startup_flags {
        ops.reg_set_dword(&format!(r"{startup_root}\{flag}"), "", 1, RegView::Native64)?;
    }
    ops.log_line("NVCPL policy applied: EnableNvcplUIOnDCH=1, Startup\\RemoveControlPanelClient*=1");
    Ok(())
}

fn deploy_nvcpl_files(
    ops: &dyn SystemOps,
    src_dir: &Path,
    dst_dir: &Path,
    names: &[&str],
    required_files: &[String],
    tag: &str,
) -> Result<(), String> {
    for &f in names {
        let src = src_dir.join(f);
        let dst = dst_dir.join(f);
        if ops.path_is_file(&src) {
            let bytes = ops
                .copy_file(&src, &dst)
                .map_err(|e| format!("{} {f}: {e}", tr("Не удалось скопировать", "Failed to copy")))?;
            ops.log_line(&format!("NVCPL {tag} {f} ({bytes} bytes)"));
        } else if required_files.iter().any(|r| r.eq_ignore_ascii_case(f)) {
            return Err(format!(
                "{}: {}",
                tr("В пакете Display.NVCPL отсутствует обязательный файл", "Required file missing in Display.NVCPL"),
                f
            ));
        } else {
            ops.log_line(&format!("WARNING: NVCPL source missing: {}", src.display()));
        }
    }
    Ok(())
}

#[allow(dead_code)]
pub fn install_win32_nvcpl<G: FnMut(&str)>(pkg_root: &Path, meta: &PackageMeta, on_crt: &mut G) -> Result<(), String> {
    install_win32_nvcpl_with_ops(&LiveWin32Ops, pkg_root, meta, on_crt)
}

pub fn install_win32_nvcpl_with_ops<G: FnMut(&str)>(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, on_crt: &mut G) -> Result<(), String> {
    let src_dir = pkg_root.join("Display.NVCPL");
    let dst_dir = ops.program_files_64()
        .join("NVIDIA Corporation")
        .join("Control Panel Client");
    ops.log_line(&format!("Installing Win32 NVCPL: {} -> {}", src_dir.display(), dst_dir.display()));

    ops.terminate_processes_by_name("nvcplui.exe");
    ops.terminate_processes_by_name("NvGpuUtilization.exe");
    ops.stop_service("NVDisplay.ContainerLocalSystem", 8_000);

    ops.create_dir_all(&dst_dir).map_err(|e| format!("{} {}: {e}", tr("Не удалось создать", "Failed to create"), dst_dir.display()))?;
    apply_nvcpl_policy_flags_with_ops(ops, &meta.nvcpl_reg_startup_flags)?;
    let nvcpl_refs: Vec<&str> = meta.nvcpl_files.iter().map(|s| s.as_str()).collect();
    deploy_nvcpl_files(ops, &src_dir, &dst_dir, &nvcpl_refs, &meta.nvcpl_required_files, "copied")?;
    on_crt(&format!("NVCPL.CPY:{}_FILES", nvcpl_refs.len()));

    let exe_path = dst_dir.join("nvcplui.exe");
    let exe_str = exe_path.to_string_lossy().into_owned();
    let dst_str = dst_dir.to_string_lossy().into_owned();

    let app_paths = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe";
    ops.reg_set_string(app_paths, "", &exe_str, RegView::Native64)?;
    ops.reg_set_string(app_paths, "Path", &dst_str, RegView::Native64)?;

    let ctx_key = r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel";
    ops.reg_set_string(ctx_key, "", "NVIDIA Control Panel", RegView::Native64)?;
    ops.reg_set_string(ctx_key, "Icon", &format!("{exe_str},0"), RegView::Native64)?;
    ops.reg_set_string(&format!(r"{ctx_key}\command"), "", &format!("\"{exe_str}\""), RegView::Native64)?;
    on_crt("NVCPL.REG:AppPaths+CtxMenu");

    let mut svc_ok = ops.start_service("NVDisplay.ContainerLocalSystem", 25_000);
    if !svc_ok {
        ops.log_line("NVDisplay.ContainerLocalSystem not yet running; retrying...");
        std::thread::sleep(std::time::Duration::from_millis(1_500));
        svc_ok = ops.start_service("NVDisplay.ContainerLocalSystem", 15_000);
    }
    ops.log_line(&format!("SVC.START NVDisplay.ContainerLocalSystem running={svc_ok}"));
    on_crt(if svc_ok { "SVC.START:NVDisplayContainer[OK]" } else { "SVC.START:NVDisplayContainer[WARN]" });

    if ops.path_is_file(&exe_path) {
        if let Some(desktop) = ops.sh_folder_path(win32::CSIDL_COMMON_DESKTOPDIRECTORY) {
            ops.remove_nvcpl_shortcuts(&desktop);
            let lnk = desktop.join("NVIDIA Control Panel.lnk");
            match ops.create_shortcut(&lnk, &exe_path, &dst_dir, &exe_path, "NVIDIA Control Panel") {
                Ok(_) => ops.log_line(&format!("Created Desktop shortcut: {}", lnk.display())),
                Err(e) => ops.log_line(&format!("Desktop shortcut failed: {e}")),
            }
        }
        if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
            let nv_dir = programs.join("NVIDIA Corporation");
            let _ = ops.create_dir_all(&nv_dir);
            ops.remove_nvcpl_shortcuts(&nv_dir);
            let lnk = nv_dir.join("NVIDIA Control Panel.lnk");
            match ops.create_shortcut(&lnk, &exe_path, &dst_dir, &exe_path, "NVIDIA Control Panel") {
                Ok(_) => ops.log_line(&format!("Created StartMenu shortcut: {}", lnk.display())),
                Err(e) => ops.log_line(&format!("StartMenu shortcut failed: {e}")),
            }
        }
        ops.sh_notify_assoc_changed();
        on_crt("NVCPL.LNK:Desktop+StartMenu");
    }

    ops.log_line(&format!("NVCPL post-verify nvcplui.exe present={}", ops.path_is_file(&exe_path)));
    on_crt(if ops.path_is_file(&exe_path) { "NVCPL.VERIFY[OK]" } else { "NVCPL.VERIFY[MISSING]" });
    Ok(())
}

#[allow(dead_code)]
pub fn install_nvpi_tool<G: FnMut(&str)>(pkg_root: &Path, meta: &PackageMeta, on_crt: &mut G) -> Result<(), String> {
    install_nvpi_tool_with_ops(&LiveWin32Ops, pkg_root, meta, on_crt)
}

pub fn install_nvpi_tool_with_ops<G: FnMut(&str)>(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, on_crt: &mut G) -> Result<(), String> {
    let src_dir = pkg_root.join("NVProfileInspector");
    let dst_dir = ops.program_files_64()
        .join("NVIDIA Corporation")
        .join("Profile Inspector");
    ops.log_line(&format!("Installing NVIDIA Profile Inspector: {} -> {}", src_dir.display(), dst_dir.display()));
    ops.create_dir_all(&dst_dir).map_err(|e| format!("{} {}: {e}", tr("Не удалось создать", "Failed to create"), dst_dir.display()))?;

    for f in &meta.nvpi_files {
        let src = src_dir.join(f);
        let dst = dst_dir.join(f);
        if ops.path_is_file(&src) {
            let bytes = ops
                .copy_file(&src, &dst)
                .map_err(|e| format!("{} {f}: {e}", tr("Не удалось скопировать", "Failed to copy")))?;
            ops.log_line(&format!("NVPI copied {f} ({bytes} bytes)"));
        }
    }

    let exe_path = dst_dir.join("nvidiaProfileInspector.exe");
    if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
        let nv_dir = programs.join("NVIDIA Corporation");
        let _ = ops.create_dir_all(&nv_dir);
        let lnk = nv_dir.join("NVIDIA Profile Inspector.lnk");
        let _ = ops.remove_file(&lnk);
        match ops.create_shortcut(&lnk, &exe_path, &dst_dir, &exe_path, "NVIDIA Profile Inspector") {
            Ok(_) => ops.log_line(&format!("Created StartMenu NVPI shortcut: {}", lnk.display())),
            Err(e) => ops.log_line(&format!("StartMenu NVPI shortcut failed: {e}")),
        }
    }
    ops.sh_notify_assoc_changed();
    on_crt("NVPI.LNK:StartMenu[OK]");
    Ok(())
}

fn install_vcpp_runtimes(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, sys: &SystemSummary, warnings: &mut Vec<String>) -> bool {
    let mut reboot = false;
    let msvcrt = pkg_root.join("MSVCRT");
    let items = [
        (meta.vcpp_x64_exe.as_str(), sys.vc_x64_ok),
        (meta.vcpp_x86_exe.as_str(), sys.vc_x86_ok),
    ];
    for (exe_name, already_ok) in items {
        if already_ok {
            ops.log_line(&format!("{exe_name} already present (>= {}.{}), skipping.", meta.vcpp_version, meta.vcpp_min_build));
            continue;
        }
        let exe = msvcrt.join(exe_name);
        if !ops.path_is_file(&exe) {
            continue;
        }
        match ops.run_hidden_timeout(&exe, &["/q", "/norestart"], 180_000) {
            Ok((0 | 1638, _, false)) => {}
            Ok((3010, _, false)) => reboot = true,
            Ok((_, _, true)) => warnings.push(format!(
                "{exe_name} {}",
                tr("превысил таймаут 180с", "exceeded 180s timeout")
            )),
            Ok((rc, out, false)) => warnings.push(format!("{exe_name} rc={rc}: {}", out.trim())),
            Err(e) => warnings.push(format!("{exe_name}: {e}")),
        }
    }
    reboot
}

fn register_arp_and_uninstaller(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, opts: &InstallOptions) -> Result<(), String> {
    let app_dir = ops.program_files_64().join("OpenFrankenDriver");
    ops.create_dir_all(&app_dir).map_err(|e| format!("{} {}: {e}", tr("Не удалось создать", "Failed to create"), app_dir.display()))?;

    let uninst_exe = app_dir.join("uninstaller.exe");
    if let Some(cur_exe) = ops.current_exe_path() {
        if !cur_exe.to_string_lossy().eq_ignore_ascii_case(&uninst_exe.to_string_lossy()) {
            ops.copy_file(&cur_exe, &uninst_exe)
                .map_err(|e| format!("{} uninstaller.exe: {e}", tr("Не удалось скопировать", "Failed to copy")))?;
        }
    }

    let physx_manifest = pkg_root.join("PhysX").join("physx_manifest.json");
    if ops.path_is_file(&physx_manifest) {
        let _ = ops.copy_file(&physx_manifest, &app_dir.join("physx_manifest.json"));
    }

    let pkg_meta_src = pkg_root.join("Showcase").join("package_meta.json");
    if ops.path_is_file(&pkg_meta_src) {
        let _ = ops.copy_file(&pkg_meta_src, &app_dir.join("package_meta.json"));
    }

    let uninst_str = uninst_exe.to_string_lossy().into_owned();
    let est_kb = (meta.estimated_mb.saturating_mul(1024)).min(u32::MAX as u64) as u32;
    ops.reg_set_string(ARP_KEY_PATH, "DisplayName", &format!("OpenFrankenDriver {}", meta.driver_version), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "DisplayVersion", &meta.driver_version, RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "Publisher", "OpenFrankenDriver", RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "DisplayIcon", &format!("{uninst_str},0"), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "InstallLocation", &app_dir.to_string_lossy(), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "UninstallString", &format!("\"{uninst_str}\" --uninstall"), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "QuietUninstallString", &format!("\"{uninst_str}\" --uninstall --silent"), RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "EstimatedSize", est_kb, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "NoModify", 1, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "NoRepair", 1, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "BlockWuApplied", opts.block_wu as u32, RegView::Native64)?;
    Ok(())
}

/// Schedule deletion of an SFX-created unpack directory (and empty parent) on setup.exe exit.
/// Strictly requires `.ofd_sfx_unpack` marker so user-extracted folders are never wiped!
pub fn schedule_temp_unpack_cleanup_if_sfx(pkg_root: &Path, on_reboot: bool) {
    if !pkg_root.join(".ofd_sfx_unpack").is_file() {
        return;
    }
    if on_reboot {
        win32::schedule_dir_delete_on_reboot(pkg_root, true);
    } else {
        win32::schedule_dir_self_cleanup(pkg_root, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys_ops::VirtualOps;

    fn make_pkg(ops: &VirtualOps) -> (PathBuf, PackageMeta, SystemSummary) {
        let root = PathBuf::from(r"C:\Pkg");
        ops.seed_file(&root.join("FrankenDriver").join("FrankenDriver.cer"), b"CER");
        ops.seed_file(&root.join("Display.Driver").join("nv_dispi.inf"), b"[Version]\nCatalogFile=nv_disp.cat\n");
        ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"MZ");
        ops.seed_file(&root.join("Display.NVCPL").join("nvcpluir.dll"), b"MZ");
        ops.seed_file(&root.join("Display.NVCPL").join("NvGpuUtilization.exe"), b"MZ");
        ops.seed_file(&root.join("Display.NVCPL").join("nvImage.dll"), b"MZ");
        ops.seed_file(&root.join("Display.NVCPL").join("EULA.txt"), b"EULA");
        ops.seed_file(&root.join("Showcase").join("package_meta.json"), br#"{"driver_version":"621.40"}"#);
        ops.seed_file(ops.cur_exe.as_path(), b"SETUP");
        let meta = PackageMeta::default();
        let sys = SystemSummary {
            gpu_names: vec!["RTX 3070m".to_string()],
            hwids: vec![r"PCI\VEN_10DE&DEV_249D&SUBSYS_000010DE".to_string()],
            has_ppc_hw: false,
            current_driver_version: None,
            openfranken_installed_version: None,
            vc_x64_ok: true,
            vc_x86_ok: true,
        };
        (root, meta, sys)
    }

    #[test]
    fn aborts_in_safe_mode_without_side_effects() {
        let mut ops = VirtualOps::new_empty();
        ops.safe_mode = true;
        let (root, meta, sys) = make_pkg(&ops);
        let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
            .expect_err("must reject safe mode");
        assert!(err.to_lowercase().contains("safe mode") || err.contains("безопасном режиме"));
        assert!(ops.trace.borrow().is_empty());
    }

    #[test]
    fn certutil_root_failure_aborts_before_stage() {
        let ops = VirtualOps::new_empty();
        let (root, meta, sys) = make_pkg(&ops);
        *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, _| {
            if exe.to_string_lossy().ends_with("certutil.exe") && args.contains(&"Root") {
                return Ok((5, "Denied".to_string(), false));
            }
            Ok((0, String::new(), false))
        });
        let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
            .expect_err("certutil failure must abort");
        assert!(err.contains("rc=5"));
        assert!(!ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64));
    }

    #[test]
    fn exit_259_without_active_nvidia_driver_rolls_back_and_restores_wu() {
        let ops = VirtualOps::new_empty();
        ops.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
        ops.active_nv_display.set(false);
        let (root, meta, sys) = make_pkg(&ops);
        *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
            let exel = exe.to_string_lossy().to_ascii_lowercase();
            if exel.ends_with("pnputil.exe") {
                if args.contains(&"/add-driver") && args.contains(&"/install") {
                    return Ok((259, String::new(), false));
                }
                if args.contains(&"/add-driver") {
                    v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                    return Ok((0, "Published Name: oem99.inf".to_string(), false));
                }
                if args.contains(&"/export-driver") {
                    v.seed_file(&Path::new(args[2]).join("oem5.inf"), b"[Version]\n");
                    return Ok((0, String::new(), false));
                }
            }
            Ok((0, String::new(), false))
        });
        let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
            .expect_err("exit 259 without active driver must fail");
        assert!(err.contains("259"));
        let tr = ops.trace.borrow().join("\n");
        assert!(tr.contains("oem99.inf") && tr.contains("/delete-driver"), "expected oem99 rollback in trace");
        assert!(tr.contains("oem5.inf"), "expected old oem5 restore in trace");
        assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate", RegView::Native64));
    }

    #[test]
    fn code_52_with_secure_boot_rolls_back_cleanly() {
        let mut ops = VirtualOps::new_empty();
        ops.diag_info.2 = Some(1);
        *ops.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 52)];
        let (root, meta, sys) = make_pkg(&ops);
        let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
            .expect_err("code 52 must fail");
        assert!(err.contains("52") && err.to_lowercase().contains("secure boot"));
        assert!(!ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64));
    }

    #[test]
    fn reboot_3010_and_devnode_code_14_succeeds_without_system32_check() {
        let ops = VirtualOps::new_empty();
        *ops.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 14)];
        let (root, meta, sys) = make_pkg(&ops);
        *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
            if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") && args.contains(&"/add-driver") {
                if args.contains(&"/install") {
                    return Ok((3010, String::new(), false));
                }
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                v.driver_store_dirs.borrow_mut().insert(
                    r"c:\windows\inf\oem99.inf".to_string(),
                    PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                );
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
            Ok((0, String::new(), false))
        });

        let mut opts = InstallOptions::default();
        opts.install_physx = false;
        opts.install_hdaudio = false;
        let rep = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
            .expect("3010 + code 14 should succeed");
        assert!(rep.reboot_required);
        assert_eq!(ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64), Some(1));
        assert!(ops.path_is_file(Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcplui.exe")));
        assert!(ops.path_is_file(Path::new(r"C:\Program Files\OpenFrankenDriver\package_meta.json")));
    }

    #[test]
    fn late_nvcpl_failure_rolls_back_arp_wu_and_ngx_transactionally() {
        let ops = VirtualOps::new_empty();
        let (root, meta, sys) = make_pkg(&ops);
        ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();
        let mut opts = InstallOptions::default();
        opts.install_physx = false;
        opts.install_hdaudio = false;

        let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
            .expect_err("missing nvcpluir.dll must trigger transactional rollback");
        assert!(err.contains("nvcpluir.dll"));
        assert!(!ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64));
        assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", RegView::Native64));
        assert_eq!(
            ops.reg_read_dword(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate", "ExcludeWUDriversInQualityUpdate", RegView::Native64),
            None
        );
    }

    #[test]
    fn late_rollback_preserves_custom_wu_policy_and_removes_nvpi_and_arp() {
        let ops = VirtualOps::new_empty();
        let (root, meta, sys) = make_pkg(&ops);
        // Pre-existing custom WU policy before install
        let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
        let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";
        ops.reg_set_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", 1, RegView::Native64).unwrap();
        ops.reg_set_dword(drv_search, "SearchOrderConfig", 2, RegView::Native64).unwrap();

        // Seed NVPI so Step 8b installs it, then remove nvcpluir.dll to fail late in Step 10
        ops.seed_file(&root.join("NVProfileInspector").join("nvidiaProfileInspector.exe"), b"nvpi");
        ops.seed_file(&root.join("NVProfileInspector").join("nvidiaProfileInspector.exe.config"), b"cfg");
        ops.seed_file(&root.join("NVProfileInspector").join("Reference.xml"), b"<xml/>");
        ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();

        let mut opts = InstallOptions::default();
        opts.install_physx = false;
        opts.install_hdaudio = false;
        opts.install_nvpi = true;

        let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
            .expect_err("missing nvcpluir.dll must fail");
        assert!(err.contains("nvcpluir.dll"));
        assert!(!ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64));
        assert!(!ops.path_is_dir(&ops.program_files_64().join("NVIDIA Corporation").join("Profile Inspector")));
        assert_eq!(ops.reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64), Some(1));
        assert_eq!(ops.reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64), Some(2));
    }

    #[test]
    fn virtual_dry_run_completes_without_self_inflicted_copy_error() {
        let tmp = std::env::temp_dir().join("ofd_dryrun_test_pkg");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("Display.Driver")).unwrap();
        std::fs::create_dir_all(tmp.join("Display.NVCPL")).unwrap();
        std::fs::create_dir_all(tmp.join("FrankenDriver")).unwrap();
        std::fs::create_dir_all(tmp.join("Showcase")).unwrap();
        std::fs::write(tmp.join("Display.Driver").join("nv_dispi.inf"), "[Version]\nCatalogFile=nv_disp.cat\n").unwrap();
        for f in ["nvcplui.exe", "nvcpluir.dll", "NvGpuUtilization.exe", "nvImage.dll", "EULA.txt"] {
            std::fs::write(tmp.join("Display.NVCPL").join(f), b"stub").unwrap();
        }
        std::fs::write(tmp.join("FrankenDriver").join("FrankenDriver.cer"), b"cer").unwrap();

        let meta = PackageMeta::default();
        let sys = crate::gpu::detect_system_summary(&meta);
        let ops = VirtualOps::for_dry_run(&tmp, &meta);
        let mut opts = InstallOptions::default();
        opts.install_physx = false;
        opts.install_hdaudio = false;
        opts.install_vcpp = false;

        let res = run_install_with_ops(&ops, &tmp, &meta, &sys, &opts, |_, _| {}, |_| {});
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(res.is_ok(), "dry-run failed: {res:?}");
    }

    #[test]
    fn installer_honors_custom_declarative_package_meta_contracts() {
        let ops = VirtualOps::new_empty();
        let (root, mut meta, sys) = make_pkg(&ops);

        meta.hdaudio_infs = vec!["nvhda.inf".to_string(), "nvhda_ext.inf".to_string()];
        meta.nvcpl_required_files = vec!["nvcplui.exe".to_string(), "nvcpl_extra.dll".to_string()];
        meta.nvcpl_files = vec!["nvcplui.exe".to_string(), "nvcpl_extra.dll".to_string()];
        meta.nvcpl_reg_startup_flags = vec!["CustomStartupFlag".to_string()];
        meta.nvcpl_store_pfn = "CustomCorp.Panel_12345".to_string();
        meta.official_arp_prefix = "{CUSTOM-ARP-}_".to_string();
        meta.official_arp_conflict_suffixes = vec!["Display.Custom".to_string()];

        ops.seed_file(&root.join("HDAudio").join("nvhda.inf"), b"[Version]\n");
        ops.seed_file(&root.join("HDAudio").join("nvhda_ext.inf"), b"[Version]\n");
        ops.seed_file(&root.join("Display.NVCPL").join("nvcpl_extra.dll"), b"MZ");
        for f in &meta.display_verify_files {
            ops.seed_file(&ops.system_directory().join(f), b"verified");
        }
        ops.reg_set_string(
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{CUSTOM-ARP-}_Display.Custom",
            "DisplayName",
            "NVIDIA Custom",
            RegView::Native64,
        ).unwrap();

        let pnp_calls: std::rc::Rc<std::cell::RefCell<Vec<String>>> = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let ps_calls: std::rc::Rc<std::cell::RefCell<Vec<String>>> = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let pnp_ref = pnp_calls.clone();
        let ps_ref = ps_calls.clone();
        *ops.cmd_hook.borrow_mut() = Box::new(move |exe, args, v| {
            let exe_s = exe.to_string_lossy().to_ascii_lowercase();
            let joined = args.join(" ");
            if exe_s.ends_with("pnputil.exe") {
                pnp_ref.borrow_mut().push(joined.clone());
                if args.contains(&"/add-driver") && !args.contains(&"/install") {
                    v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                    v.driver_store_dirs.borrow_mut().insert(
                        r"c:\windows\inf\oem99.inf".to_string(),
                        PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                    );
                    return Ok((0, "Published Name: oem99.inf".to_string(), false));
                }
                return Ok((0, String::new(), false));
            }
            if exe_s.ends_with("powershell.exe") {
                ps_ref.borrow_mut().push(joined);
                return Ok((0, String::new(), false));
            }
            Ok((0, String::new(), false))
        });

        let mut opts = InstallOptions::default();
        opts.install_physx = false;
        opts.install_hdaudio = true;
        run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
            .expect("custom declarative contract install should succeed");

        let pnp_joined = pnp_calls.borrow().join("\n");
        assert!(pnp_joined.contains("nvhda.inf"));
        assert!(pnp_joined.contains("nvhda_ext.inf"));
        assert!(ps_calls.borrow().iter().any(|c| c.contains("CustomCorp.Panel")));
        assert!(!ops.reg_key_exists(
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{CUSTOM-ARP-}_Display.Custom",
            RegView::Native64,
        ));
        assert_eq!(
            ops.reg_read_dword(
                r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\CustomStartupFlag",
                "",
                RegView::Native64,
            ),
            Some(1)
        );
        assert!(ops.path_is_file(Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcpl_extra.dll")));
    }
}
