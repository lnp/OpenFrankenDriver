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
