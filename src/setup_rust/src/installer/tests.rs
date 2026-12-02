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
fn install_options_default_enables_nvpi() {
    let opts = InstallOptions::default();
    assert!(opts.install_nvpi, "NVPI checkbox must be enabled by default");
    assert!(opts.install_nvcpl && opts.install_hdaudio && opts.install_physx && opts.install_vcpp && opts.block_wu);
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
    assert!(!ops.reg_key_exists(
        r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\RemoveControlPanelClient",
        RegView::Native64
    ));
    assert_eq!(
        ops.reg_read_dword(r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate", "ExcludeWUDriversInQualityUpdate", RegView::Native64),
        None
    );
}

#[test]
fn step4_stage_failure_rolls_back_step3_policies_and_ppc_reports_when_installed() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.remove_file(&root.join("Display.Driver").join("nv_dispi.inf")).unwrap();
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
        .expect_err("missing Display INF in Step 4 must roll back Step 3 keys");
    assert!(err.contains("INF"));
    assert!(!ops.reg_key_exists(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_nvtopps",
        RegView::Native64
    ));
    assert!(!ops.reg_key_exists(
        r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\RemoveControlPanelClient",
        RegView::Native64
    ));

    let ops2 = VirtualOps::new_empty();
    let (root2, meta2, mut sys2) = make_pkg(&ops2);
    sys2.has_ppc_hw = true;
    ops2.seed_file(&root2.join("PPC").join("nvppc.inf"), b"[Version]\n");
    for f in &meta2.display_verify_files {
        ops2.seed_file(&ops2.system_directory().join(f), b"verified");
    }
    let mut opts2 = InstallOptions::default();
    opts2.install_physx = false;
    opts2.install_hdaudio = false;
    let rep = run_install_with_ops(&ops2, &root2, &meta2, &sys2, &opts2, |_, _| {}, |_| {})
        .expect("PPC install should succeed");
    assert!(rep.installed_components.iter().any(|c| c.contains("USB-C PPC")));
}

#[test]
fn late_rollback_preserves_custom_wu_policy_and_removes_nvpi_and_arp() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";
    ops.reg_set_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", 1, RegView::Native64).unwrap();
    ops.reg_set_dword(drv_search, "SearchOrderConfig", 2, RegView::Native64).unwrap();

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
    ops.reg_set_dword(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceSetup\InstalledPfns",
        &meta.nvcpl_store_pfn,
        1,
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

#[test]
fn exit_259_with_stale_nvidia_version_rolls_back_cleanly() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, sys) = make_pkg(&ops);
    meta.driver_version = "625.10".to_string();
    *ops.active_nv_version.borrow_mut() = Some("566.36".to_string());
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") && args.contains(&"/add-driver") {
            if args.contains(&"/install") {
                return Ok((259, String::new(), false));
            }
            v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
            return Ok((0, "Published Name: oem99.inf".to_string(), false));
        }
        Ok((0, String::new(), false))
    });

    let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
        .expect_err("exit 259 leaving older NVIDIA version active must roll back");
    assert!(err.contains("566.36") && err.contains("625.10"));
    assert!(ops.trace.borrow().join("\n").contains("oem99.inf"));
}

#[test]
fn display_failure_defers_clean_purge_so_existing_physx_and_hdaudio_survive() {
    let ops = VirtualOps::new_empty();
    *ops.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 10)];
    ops.nv_oem_infs.borrow_mut().extend(["oem5.inf".to_string(), "oem8.inf".to_string()]);
    ops.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    ops.seed_file(Path::new(r"C:\Program Files (x86)\NVIDIA Corporation\PhysX\Common\PhysXLoader.dll"), b"old");
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\OldKey",
        "Keep",
        "yes",
        RegView::Native64,
    ).unwrap();
    ops.reg_set_string(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_nvtopps",
        "OtherVal",
        "stay",
        RegView::Native64,
    ).unwrap();

    let (root, meta, sys) = make_pkg(&ops);
    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("devnode problem 10 must roll back");
    assert!(err.contains("Code 10"));

    assert!(ops.path_is_file(Path::new(r"C:\Program Files (x86)\NVIDIA Corporation\PhysX\Common\PhysXLoader.dll")));
    assert_eq!(ops.reg_read_string(r"HKLM\SOFTWARE\NVIDIA Corporation\OldKey", "Keep", RegView::Native64).as_deref(), Some("yes"));
    assert!(!ops.trace.borrow().iter().any(|t| t.contains("/delete-driver oem8.inf")));
    assert_eq!(
        ops.reg_read_string(
            r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_nvtopps",
            "OtherVal",
            RegView::Native64,
        ).as_deref(),
        Some("stay")
    );
    assert!(!ops.reg_value_exists(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_nvtopps",
        "DisableLoad",
        RegView::Native64,
    ));
}

#[test]
fn wu_block_upgrade_rollback_restores_original_arp_snapshot() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";
    ops.reg_set_dword(ARP_KEY_PATH, "BlockWuApplied", 1, RegView::Native64).unwrap();
    ops.reg_set_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", u32::MAX, RegView::Native64).unwrap();
    ops.reg_set_dword(ARP_KEY_PATH, "PrevSearchOrderConfig", 2, RegView::Native64).unwrap();
    ops.reg_set_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", 1, RegView::Native64).unwrap();
    ops.reg_set_dword(drv_search, "SearchOrderConfig", 0, RegView::Native64).unwrap();

    ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;

    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("late NVCPL failure should restore original pre-OFD WU snapshot");
    assert_eq!(ops.reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64), None);
    assert_eq!(ops.reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64), Some(2));
}

#[test]
fn pnputil_exit_0_with_devnode_code_14_succeeds_and_requests_reboot() {
    let ops = VirtualOps::new_empty();
    *ops.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 14)];
    let (root, meta, sys) = make_pkg(&ops);
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let rep = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("pnputil rc=0 with Code 14 should succeed and ask for reboot");
    assert!(rep.reboot_required);
}

#[test]
fn upgrade_rollback_preserves_existing_arp_uninstaller_and_restores_no_wu_block() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
    let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";
    ops.seed_file(Path::new(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe"), b"OLD_UNINST");
    ops.reg_set_dword(ARP_KEY_PATH, "BlockWuApplied", 1, RegView::Native64).unwrap();
    ops.reg_set_string(ARP_KEY_PATH, "DisplayVersion", "620.00", RegView::Native64).unwrap();
    ops.reg_set_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", 1, RegView::Native64).unwrap();
    ops.reg_set_dword(drv_search, "SearchOrderConfig", 0, RegView::Native64).unwrap();

    // Force Step 10 failure by removing required NVCPL DLL
    ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    opts.block_wu = false;

    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("NVCPL failure should roll back");
    assert!(err.contains("nvcpluir.dll"));
    assert_eq!(
        ops.files
            .borrow()
            .get(r"c:\program files\openfrankendriver\uninstaller.exe")
            .map(|b| b.as_slice()),
        Some(b"OLD_UNINST".as_slice())
    );
    assert_eq!(ops.reg_read_string(ARP_KEY_PATH, "DisplayVersion", RegView::Native64).as_deref(), Some("620.00"));
    assert_eq!(ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64), Some(1));
    assert_eq!(ops.reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64), Some(1));
    assert_eq!(ops.reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64), Some(0));
}

#[test]
fn disabled_secondary_gpu_code_22_does_not_fail_install() {
    let ops = VirtualOps::new_empty();
    *ops.devnodes.borrow_mut() = vec![
        (r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 0),
        (r"PCI\VEN_10DE&DEV_249D\2".to_string(), 0, 22),
    ];
    let (root, meta, sys) = make_pkg(&ops);
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let rep = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("Code 22 on disabled GPU should not abort install");
    assert!(rep.warnings.iter().all(|w| !w.contains("22")));
}

#[test]
fn rollback_deletes_newly_imported_cert_preserves_upgrade_nvcpl_and_clean_preserves_cuda() {
    // 1. Newly imported cert is deleted via certutil -delstore when Step 4 staging fails
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, _| {
        let name = exe.to_string_lossy().to_ascii_lowercase();
        if name.ends_with("certutil.exe") && args.first() == Some(&"-verifystore") {
            return Ok((1, "not found".to_string(), false));
        }
        if name.ends_with("pnputil.exe") && args.contains(&"/add-driver") {
            return Ok((2, "stage failure".to_string(), false));
        }
        Ok((0, String::new(), false))
    });
    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
        .expect_err("Step 4 stage failure must trigger rollback");
    let tr = ops.trace.borrow().join("\n");
    assert!(tr.contains(r#""-delstore", "Root""#), "{tr}");
    assert!(tr.contains(r#""-delstore", "TrustedPublisher""#), "{tr}");

    // 2. Late Step 9 NVCPL failure on upgrade preserves existing Control Panel Client and ARP Prev* WU snapshot
    let ops_upg = VirtualOps::new_empty();
    let (root2, meta2, sys2) = make_pkg(&ops_upg);
    let existing_cpl = Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcplui.exe");
    ops_upg.seed_file(existing_cpl, b"EXISTING_CPL");
    ops_upg.reg_set_dword(ARP_KEY_PATH, "BlockWuApplied", 0, RegView::Native64).unwrap();
    ops_upg.reg_set_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", 9, RegView::Native64).unwrap();
    ops_upg.remove_file(&root2.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();
    let mut upg_opts = InstallOptions::default();
    upg_opts.install_physx = false;
    upg_opts.install_hdaudio = false;
    let _ = run_install_with_ops(&ops_upg, &root2, &meta2, &sys2, &upg_opts, |_, _| {}, |_| {})
        .expect_err("Missing NVCPL DLL should roll back");
    assert!(ops_upg.path_is_file(existing_cpl), "Existing Control Panel Client must survive failed upgrade");
    assert_eq!(ops_upg.reg_read_dword(ARP_KEY_PATH, "PrevExcludeWUDrivers", RegView::Native64), Some(9));

    // 3. Clean Install deletes NvTelemetry / NvContainer keys while preserving CUDA GPU Computing Toolkit
    let ops_clean = VirtualOps::new_empty();
    ops_clean.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\GPU Computing Toolkit\CUDA\v12.8", "Version", "12.8", RegView::Native64).unwrap();
    ops_clean.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry", "OptIn", "1", RegView::Native64).unwrap();
    ops_clean.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\NvContainer", "Ver", "1", RegView::Native64).unwrap();
    let (root3, meta3, sys3) = make_pkg(&ops_clean);
    for f in &meta3.display_verify_files {
        ops_clean.seed_file(&ops_clean.system_directory().join(f), b"ok");
    }
    let mut clean_opts = InstallOptions::default();
    clean_opts.clean_install = true;
    clean_opts.install_physx = false;
    clean_opts.install_hdaudio = false;
    run_install_with_ops(&ops_clean, &root3, &meta3, &sys3, &clean_opts, |_, _| {}, |_| {})
        .expect("Clean install should succeed");
    assert!(ops_clean.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\GPU Computing Toolkit\CUDA\v12.8", RegView::Native64));
    assert!(!ops_clean.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry", RegView::Native64));
    assert!(!ops_clean.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\NvContainer", RegView::Native64));
}

#[test]
fn multi_oem_backup_isolates_directories_without_overwriting() {
    let ops = VirtualOps::new_empty();
    *ops.nv_display_oems.borrow_mut() = vec!["oem10.inf".to_string(), "oem11.inf".to_string()];
    let (root, meta, sys) = make_pkg(&ops);
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        let name = exe.to_string_lossy().to_ascii_lowercase();
        if name.ends_with("pnputil.exe") {
            if args.first() == Some(&"/export-driver") && args.len() >= 3 {
                let oem = args[1];
                let dst_dir = Path::new(args[2]);
                v.seed_file(&dst_dir.join("nv_disp.cat"), format!("cat-for-{oem}").as_bytes());
                v.seed_file(&dst_dir.join(oem), format!("inf-for-{oem}").as_bytes());
                return Ok((0, String::new(), false));
            }
            if args.iter().any(|a| *a == "/install") && args.iter().any(|a| a.contains("nv_dispi.inf")) {
                return Ok((0, String::new(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    // Fail confirm_display_install by leaving System32 empty -> triggers rollback restore from backup dirs
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Missing System32 verify files must trigger rollback");
    let tr = ops.trace.borrow().join("\n");
    assert!(tr.contains("oem10\\oem10.inf") || tr.contains("oem10/oem10.inf"), "{tr}");
    assert!(tr.contains("oem11\\oem11.inf") || tr.contains("oem11/oem11.inf"), "{tr}");
}

#[test]
fn clean_install_prevalidates_nvcpl_before_wiping_existing_components() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"ok");
    }
    let old_physx = Path::new(r"C:\Program Files (x86)\NVIDIA Corporation\PhysX\Engine\PhysXCore.dll");
    let old_nvcpl = Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcplui.exe");
    ops.seed_file(old_physx, b"OLD_PHYSX");
    ops.seed_file(old_nvcpl, b"OLD_NVCPL");
    ops.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry", "OptIn", "1", RegView::Native64).unwrap();
    ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Missing NVCPL DLL should fail before --clean purge");
    assert!(err.contains("nvcpluir.dll"), "{err}");
    assert!(ops.path_is_file(old_physx), "Existing PhysX must survive pre-clean validation failure");
    assert!(ops.path_is_file(old_nvcpl), "Existing NVCPL must survive pre-clean validation failure");
    assert!(ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry", RegView::Native64));
}

#[test]
fn upgrade_nvcpl_rollback_restores_previous_binaries_when_step10_fails() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    let nvcpl_exe = Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcplui.exe");
    ops.seed_file(nvcpl_exe, b"OLD_NVCPL_EXE");
    ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"NEW_NVCPL_EXE");
    // Cause Step 10 register_arp_and_uninstaller copy failure after Step 9 overwrote nvcplui.exe
    ops.remove_file(&ops.cur_exe).unwrap();

    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Step 10 failure should roll back Step 9 NVCPL overwrite");
    let restored = ops.files.borrow().get(r"c:\program files\nvidia corporation\control panel client\nvcplui.exe").cloned();
    assert_eq!(restored.as_deref(), Some(b"OLD_NVCPL_EXE".as_slice()));
}

#[test]
fn confirm_display_install_rejects_basic_display_adapter_and_accepts_code14_without_sys32() {
    // 1. pnputil rc=0 with active_nv_display == false (Basic Display Adapter) must fail and roll back
    let ops_basic = VirtualOps::new_empty();
    ops_basic.active_nv_display.set(false);
    let (root1, meta1, sys1) = make_pkg(&ops_basic);
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let err = run_install_with_ops(&ops_basic, &root1, &meta1, &sys1, &opts, |_, _| {}, |_| {})
        .expect_err("Basic Display Adapter remaining active must fail confirm_display_install");
    assert!(err.contains("Basic Display Adapter") || err.contains("базовый драйвер"), "{err}");

    // 2. pnputil rc=0 + devnode Code 14 with NO System32 verify files yet must succeed with reboot_required=true
    let ops_c14 = VirtualOps::new_empty();
    *ops_c14.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 14)];
    let (root2, meta2, sys2) = make_pkg(&ops_c14);
    *ops_c14.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe")
            && args.iter().any(|a| *a == "/add-driver")
            && !args.iter().any(|a| *a == "/install")
        {
            v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
            return Ok((0, "Published Name: oem99.inf".to_string(), false));
        }
        Ok((0, String::new(), false))
    });
    let rep = run_install_with_ops(&ops_c14, &root2, &meta2, &sys2, &opts, |_, _| {}, |_| {})
        .expect("Code 14 pending reboot with pnputil rc=0 should not require System32 files yet");
    assert!(rep.reboot_required);
}

#[test]
fn stage2_data_driven_cleanup_and_arch_agnostic_driverstore() {
    let ops = VirtualOps::new_empty();
    let arm64_store = PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_arm64_sim");
    ops.seed_dir(&arm64_store);
    ops.seed_file(&arm64_store.join("nvngx_update.exe"), b"MZ");
    let mut crt = Vec::new();
    post_install::configure_ngx_core(&ops, &[], Path::new(r"C:\Windows\INF"), "nv_dispi.inf", "nv_dispi.inf", &mut |t| {
        crt.push(t.to_string());
    })
    .expect("DriverStore lookup must work without _amd64_ hardcode");
    let ngx_path = ops
        .reg_read_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath", RegView::Native64)
        .unwrap();
    assert_eq!(ngx_path, r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_arm64_sim");

    let (root, mut meta, sys) = make_pkg(&ops);
    meta.clean_processes = vec!["CustomNvProc.exe".to_string()];
    meta.clean_services = vec!["CustomNvSvc".to_string()];
    meta.ngx_model_subdirs = vec!["custom_ngx_dir".to_string()];
    meta.dangling_root_devices = vec![r"ROOT\CUSTOM_DEV".to_string()];

    let ngx_sub = Path::new(r"C:\ProgramData\NVIDIA\NGX\models\custom_ngx_dir\model.bin");
    ops.seed_file(ngx_sub, b"BIN");

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("Clean install with data-driven PackageMeta cleanup lists should succeed");

    let trace_joined = ops.trace.borrow().join("\n");
    assert!(trace_joined.contains("KILL_PROC CustomNvProc.exe"), "{trace_joined}");
    assert!(trace_joined.contains("SVC_STOP CustomNvSvc"), "{trace_joined}");
    assert!(trace_joined.contains(r#"RM_ROOT_DEVS ["ROOT\\CUSTOM_DEV"]"#), "{trace_joined}");
    assert!(!ops.path_is_file(ngx_sub), "custom NGX subdir from PackageMeta must be cleaned");
}

#[test]
fn exit_259_handles_code14_and_all_code22_without_spurious_rollback() {
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;

    // 1. pnputil rc=259 + devnode Code 14 (pending reboot) with missing System32 verify files succeeds with reboot_required=true
    let ops_14 = VirtualOps::new_empty();
    ops_14.active_nv_display.set(false);
    *ops_14.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 14)];
    let (root1, meta1, sys1) = make_pkg(&ops_14);
    *ops_14.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.contains(&"/install") {
                return Ok((259, String::new(), false));
            }
            if args.contains(&"/add-driver") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let rep14 = run_install_with_ops(&ops_14, &root1, &meta1, &sys1, &opts, |_, _| {}, |_| {})
        .expect("pnputil 259 with devnode Code 14 must succeed and request reboot");
    assert!(rep14.reboot_required);

    // 2. pnputil rc=259 + all devnodes disabled (Code 22) succeeds without failing active binding check
    let ops_22 = VirtualOps::new_empty();
    ops_22.active_nv_display.set(false);
    *ops_22.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 22)];
    let (root2, meta2, sys2) = make_pkg(&ops_22);
    for f in &meta2.display_verify_files {
        ops_22.seed_file(&ops_22.system_directory().join(f), b"ok");
    }
    *ops_22.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.contains(&"/install") {
                return Ok((259, String::new(), false));
            }
            if args.contains(&"/add-driver") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let rep22 = run_install_with_ops(&ops_22, &root2, &meta2, &sys2, &opts, |_, _| {}, |_| {})
        .expect("pnputil 259 with all GPUs disabled (Code 22) must succeed");
    assert!(!rep22.reboot_required);
}

#[test]
fn clean_install_preserves_sdk_subkeys_under_global_and_ngx_on_miss() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\CUDA", "ToolkitVersion", "12.6", RegView::Native64)
        .unwrap();
    ops.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan", "Driver", "old", RegView::Native64)
        .unwrap();

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("clean install should succeed");
    assert!(ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\CUDA", RegView::Native64));
    assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan", RegView::Native64));

    // When DriverStore lookup misses in configure_ngx_core, existing NGXCore must NOT be deleted beforehand.
    let ops_miss = VirtualOps::new_empty();
    let ds_default = PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository");
    let _ = ops_miss.remove_dir_all(&ds_default);
    ops_miss
        .reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath", r"C:\Old\NGX", RegView::Native64)
        .unwrap();
    let mut crt = Vec::new();
    let res = post_install::configure_ngx_core(&ops_miss, &[], Path::new(r"C:\Windows\INF"), "nv_dispi.inf", "nv_dispi.inf", &mut |s| {
        crt.push(s.to_string());
    });
    assert!(res.is_err(), "missing DriverStore must return Err");
    assert_eq!(
        ops_miss.reg_read_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath", RegView::Native64).as_deref(),
        Some(r"C:\Old\NGX"),
        "existing NGXCore must survive DriverStore lookup miss"
    );
}

#[test]
fn nvcpl_skips_powershell_without_appx_traces_and_reenables_disabled_container() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }
    ops.reg_set_dword(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem",
        "Start",
        4,
        RegView::Native64,
    )
    .unwrap();

    let ps_calls: std::rc::Rc<std::cell::RefCell<usize>> = std::rc::Rc::new(std::cell::RefCell::new(0));
    let ps_ref = ps_calls.clone();
    *ops.cmd_hook.borrow_mut() = Box::new(move |exe, args, v| {
        let exe_s = exe.to_string_lossy().to_ascii_lowercase();
        if exe_s.ends_with("powershell.exe") {
            *ps_ref.borrow_mut() += 1;
        }
        if exe_s.ends_with("pnputil.exe") && args.contains(&"/add-driver") && !args.contains(&"/install") {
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
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("clean LTSC NVCPL install must succeed without spawning PowerShell");
    assert_eq!(*ps_calls.borrow(), 0, "PowerShell must not be spawned without AppX registry traces");
    assert_eq!(
        ops.reg_read_dword(
            r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem",
            "Start",
            RegView::Native64,
        ),
        Some(2),
        "disabled NVDisplay.ContainerLocalSystem must be reset to Start=2 before start"
    );
}

#[test]
fn stage2_oem_rollback_ignores_unrelated_inf_and_nvcpl_restore_clears_new_files() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, sys) = make_pkg(&ops);
    meta.nvcpl_files.push("nv_new_extra.dll".to_string());
    let nvcpl_dst = ops.program_files_64().join("NVIDIA Corporation").join("Control Panel Client");
    ops.seed_file(&nvcpl_dst.join("nvcplui.exe"), b"old_cpl");
    ops.seed_file(&nvcpl_dst.join("old_only.dll"), b"old_dll");
    // Step 9 package deploys a new helper file not present in old NVCPL
    ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"new_cpl");
    ops.seed_file(&root.join("Display.NVCPL").join("nv_new_extra.dll"), b"new_dll");

    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        let exe_s = exe.to_string_lossy().to_ascii_lowercase();
        if exe_s.ends_with("pnputil.exe") && args.contains(&"/add-driver") {
            if args.contains(&"/install") {
                v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
                v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
                // Simulate concurrent third-party Windows Update INF appearing during /install
                v.oem_infs.borrow_mut().insert("oem77.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
            v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
            v.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
            v.nv_oem_infs.borrow_mut().push("oem99.inf".to_string());
            v.driver_store_dirs.borrow_mut().insert(
                r"c:\windows\inf\oem99.inf".to_string(),
                PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
            );
            return Ok((0, "Published Name: oem99.inf".to_string(), false));
        }
        Ok((0, String::new(), false))
    });
    // Force Step 10 failure after Step 9 finishes NVCPL deployment
    ops.remove_file(&ops.cur_exe).unwrap();

    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let res = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {});
    assert!(res.is_err(), "missing current_exe copy in Step 10 must force rollback");

    let traces = ops.trace.borrow();
    assert!(
        traces.iter().any(|t| t.contains("pnputil.exe") && t.contains("/delete-driver") && t.contains("oem99.inf")),
        "NVIDIA oem99.inf must be rolled back: {traces:?}"
    );
    assert!(
        !traces.iter().any(|t| t.contains("/delete-driver") && t.contains("oem77.inf")),
        "unrelated concurrent oem77.inf must NOT be deleted: {traces:?}"
    );
    assert_eq!(ops.read_to_string(&nvcpl_dst.join("nvcplui.exe")).unwrap(), "old_cpl");
    assert!(!ops.path_is_file(&nvcpl_dst.join("nv_new_extra.dll")), "new failed-upgrade NVCPL file must be removed on restore");
}
