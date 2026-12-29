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
        foreign_nvidia_detected: false,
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
fn native_cert_root_failure_aborts_before_stage() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    *ops.cert_fail_store.borrow_mut() = Some(("Root".to_string(), "CertOpenStore failed err=5".to_string()));
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
        .expect_err("Root cert import failure must abort");
    assert!(err.contains("err=5"));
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
    ops.reg_ensure_key(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications\CustomCorp.Panel_1.0.0.0_x64__12345",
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
            v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
            if args.contains(&"/install") {
                return Ok((259, "Published Name: oem99.inf".to_string(), false));
            }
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

    let root_for_hook = root.clone();
    *ops.cmd_hook.borrow_mut() = Box::new(move |exe, args, v| {
        let exe_l = exe.to_string_lossy().to_ascii_lowercase();
        if exe_l.ends_with("pnputil.exe") && args.iter().any(|a| *a == "/add-driver") && args.iter().any(|a| *a == "/install") {
            let _ = v.remove_file(&root_for_hook.join("Display.NVCPL").join("nvcpluir.dll"));
            v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
            v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
        }
        Ok((0, String::new(), false))
    });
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
    // 1. Newly imported cert is deleted natively when Step 4 staging fails
    let ops = VirtualOps::new_empty();
    ops.cert_preexisting.set(false);
    let (root, meta, sys) = make_pkg(&ops);
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, _| {
        let name = exe.to_string_lossy().to_ascii_lowercase();
        if name.ends_with("pnputil.exe") && args.contains(&"/add-driver") {
            return Ok((2, "stage failure".to_string(), false));
        }
        Ok((0, String::new(), false))
    });
    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &InstallOptions::default(), |_, _| {}, |_| {})
        .expect_err("Step 4 stage failure must trigger rollback");
    let tr = ops.trace.borrow().join("\n");
    assert!(tr.contains("CERT_DEL Root 0000000000000000000000000000000000000000"), "{tr}");
    assert!(tr.contains("CERT_DEL TrustedPublisher 0000000000000000000000000000000000000000"), "{tr}");
    assert!(ops.cert_stores.borrow().is_empty());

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
    let ngx_sl_prefix = Path::new(r"C:\ProgramData\NVIDIA\NGX\models\sl_future_625_0\model.bin");
    ops.seed_file(ngx_sub, b"BIN");
    ops.seed_file(ngx_sl_prefix, b"SL_BIN");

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
    assert!(!ops.path_is_file(ngx_sl_prefix), "any sl_* NGX model subdir must be cleaned automatically");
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

    // 2. pnputil rc=259 + all devnodes disabled (Code 22) succeeds even WITHOUT System32 verify files
    let ops_22 = VirtualOps::new_empty();
    ops_22.active_nv_display.set(false);
    *ops_22.devnodes.borrow_mut() = vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0, 22)];
    let (root2, meta2, sys2) = make_pkg(&ops_22);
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
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                v.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
                v.nv_oem_infs.borrow_mut().push("oem99.inf".to_string());
                v.driver_store_dirs.borrow_mut().insert(
                    r"c:\windows\inf\oem99.inf".to_string(),
                    PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                );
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

#[test]
fn clean_system_skips_stage_only_pnputil_while_upgrade_runs_two_step_and_checks_confirm() {
    // 1. Clean system (no prior display OEMs): exactly 1 pnputil /add-driver ... /install call
    let ops_clean = VirtualOps::new_empty();
    let (root1, meta1, sys1) = make_pkg(&ops_clean);
    let mut opts1 = InstallOptions::default();
    opts1.install_physx = false;
    opts1.install_hdaudio = false;
    run_install_with_ops(&ops_clean, &root1, &meta1, &sys1, &opts1, |_, _| {}, |_| {})
        .expect("clean install should succeed");
    let clean_pnp_adds: Vec<String> = ops_clean
        .trace
        .borrow()
        .iter()
        .filter(|t| t.contains("pnputil.exe") && t.contains("/add-driver"))
        .cloned()
        .collect();
    assert_eq!(clean_pnp_adds.len(), 1, "expected single /add-driver /install on clean system: {clean_pnp_adds:?}");
    assert!(clean_pnp_adds[0].contains("/install"));

    // 2. Upgrade with old OEM whose /delete-driver returns 3010 must NOT disable confirm_display_install check
    let ops_upg = VirtualOps::new_empty();
    ops_upg.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    ops_upg.active_nv_display.set(false);
    let (root2, meta2, sys2) = make_pkg(&ops_upg);
    *ops_upg.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        let exel = exe.to_string_lossy().to_ascii_lowercase();
        if exel.ends_with("pnputil.exe") {
            if args.contains(&"/delete-driver") && args.contains(&"oem5.inf") {
                return Ok((3010, String::new(), false));
            }
            if args.contains(&"/export-driver") {
                v.seed_file(&Path::new(args[2]).join("oem5.inf"), b"[Version]\n");
                return Ok((0, String::new(), false));
            }
            if args.contains(&"/add-driver") && !args.contains(&"/install") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
            if args.contains(&"/install") {
                v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
                v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
                return Ok((0, String::new(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let err = run_install_with_ops(&ops_upg, &root2, &meta2, &sys2, &opts1, |_, _| {}, |_| {})
        .expect_err("purge 3010 must not bypass Basic Display Adapter check when pnputil /install exited 0");
    assert!(err.contains("Basic Display Adapter") || err.contains("базовый драйвер"), "{err}");
}

#[test]
fn no_nvcpl_starts_container_service_and_upgrade_rollback_restores_ngx_and_pretrusted_cert() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.reg_set_dword(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem",
        "Start",
        4,
        RegView::Native64,
    )
    .unwrap();
    // Simulate pre-existing certificate in Root/CA/TrustedPublisher (-verifystore returns 0)
    // and existing NGXCore from previous driver
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore",
        "FullPath",
        r"C:\Old\DriverStore\nv_dispi",
        RegView::Native64,
    )
    .unwrap();
    ops.reg_set_dword(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore",
        "Installed",
        1,
        RegView::Native64,
    )
    .unwrap();

    // 1. --no-nvcpl re-enables and starts NVDisplay.ContainerLocalSystem and stores CertAddedMask=0
    let mut opts = InstallOptions::default();
    opts.install_nvcpl = false;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("--no-nvcpl install should succeed");
    assert_eq!(
        ops.reg_read_dword(
            r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem",
            "Start",
            RegView::Native64,
        ),
        Some(2)
    );
    assert!(ops.trace.borrow().iter().any(|t| t == "SVC_START NVDisplay.ContainerLocalSystem"));
    assert_eq!(ops.reg_read_dword(ARP_KEY_PATH, "CertAddedMask", RegView::Native64), Some(0));

    // 2. Rollback after Step 6 restores previous NGXCore FullPath instead of deleting NGXCore
    let ops_rb = VirtualOps::new_empty();
    let (root2, meta2, sys2) = make_pkg(&ops_rb);
    ops_rb
        .reg_set_string(
            r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore",
            "FullPath",
            r"C:\Old\DriverStore\nv_dispi",
            RegView::Native64,
        )
        .unwrap();
    ops_rb
        .reg_set_dword(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", "Installed", 1, RegView::Native64)
        .unwrap();
    ops_rb.remove_file(&root2.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();
    let mut opts_rb = InstallOptions::default();
    opts_rb.install_physx = false;
    opts_rb.install_hdaudio = false;
    let _ = run_install_with_ops(&ops_rb, &root2, &meta2, &sys2, &opts_rb, |_, _| {}, |_| {})
        .expect_err("Step 9 NVCPL failure should trigger rollback");
    assert_eq!(
        ops_rb
            .reg_read_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore", "FullPath", RegView::Native64)
            .as_deref(),
        Some(r"C:\Old\DriverStore\nv_dispi")
    );
}

#[test]
fn clean_install_runs_vulkanrt_before_display_install_and_prevalidates_physx() {
    // 1. VulkanRT uninstall runs strictly BEFORE pnputil /add-driver ... /install
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.seed_file(Path::new(r"C:\Temp\nv_vulkan_uninst.exe"), b"MZ");
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan",
        "UninstallString",
        r"C:\Temp\nv_vulkan_uninst.exe",
        RegView::Native64,
    )
    .unwrap();
    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("clean install with VulkanRT should succeed");
    let tr = ops.trace.borrow();
    let v_idx = tr
        .iter()
        .position(|t| t.contains("nv_vulkan_uninst.exe"))
        .expect("expected VulkanRT uninstall in trace");
    let p_idx = tr
        .iter()
        .position(|t| t.contains("pnputil.exe") && t.contains("/install"))
        .expect("expected pnputil /install in trace");
    assert!(v_idx < p_idx, "VulkanRT uninstall must run BEFORE pnputil /install (v={v_idx}, p={p_idx})");

    // 2. Broken PhysX manifest must abort BEFORE --clean deletes existing components
    let ops2 = VirtualOps::new_empty();
    let (root2, meta2, sys2) = make_pkg(&ops2);
    for f in &meta2.display_verify_files {
        ops2.seed_file(&ops2.system_directory().join(f), b"ok");
    }
    ops2.seed_file(&root2.join("PhysX").join("physx_manifest.json"), b"{bad json");
    let old_nvcpl = Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcplui.exe");
    ops2.seed_file(old_nvcpl, b"OLD_NVCPL");
    let mut opts2 = InstallOptions::default();
    opts2.clean_install = true;
    let err = run_install_with_ops(&ops2, &root2, &meta2, &sys2, &opts2, |_, _| {}, |_| {})
        .expect_err("corrupt physx_manifest.json must fail before --clean purge");
    assert!(!err.is_empty());
    assert!(ops2.path_is_file(old_nvcpl), "existing NVCPL must survive pre-clean PhysX validation failure");
}

#[test]
fn stage1_clean_ordering_purge3010_259_and_upgrade_nvpi_cert_rotation() {
    // 1a. Broken PhysX manifest under --clean aborts BEFORE stopping services/processes or deleting VulkanRT
    let ops1 = VirtualOps::new_empty();
    let (root1, mut meta1, sys1) = make_pkg(&ops1);
    meta1.clean_services = vec!["NVDisplay.ContainerLocalSystem".to_string()];
    meta1.clean_processes = vec!["nvcontainer.exe".to_string()];
    ops1.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan", "UninstallString", r"C:\Temp\v.exe", RegView::Native64).unwrap();
    ops1.seed_file(&root1.join("PhysX").join("physx_manifest.json"), b"{bad");
    let mut opts1 = InstallOptions::default();
    opts1.clean_install = true;
    assert!(run_install_with_ops(&ops1, &root1, &meta1, &sys1, &opts1, |_, _| {}, |_| {}).is_err());
    let tr1 = ops1.trace.borrow();
    assert!(!tr1.iter().any(|t| t.starts_with("SVC_STOP ")), "read-only pre-validation must abort before SVC_STOP: {tr1:?}");
    assert!(!tr1.iter().any(|t| t.starts_with("KILL_PROC ")), "read-only pre-validation must abort before KILL_PROC: {tr1:?}");
    assert!(ops1.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\Vulkan", RegView::Native64));

    // 1b. Valid clean install stops services BEFORE killing processes, and --clean --no-nvpi cleans Profile Inspector dir
    let ops1b = VirtualOps::new_empty();
    let (root1b, mut meta1b, sys1b) = make_pkg(&ops1b);
    meta1b.clean_services = vec!["NVDisplay.ContainerLocalSystem".to_string()];
    meta1b.clean_processes = vec!["nvcontainer.exe".to_string()];
    let old_nvpi_dir = ops1b.program_files_64().join("NVIDIA Corporation").join("Profile Inspector");
    ops1b.seed_file(&old_nvpi_dir.join("nvidiaProfileInspector.exe"), b"OLD_NVPI");
    let mut opts1b = InstallOptions::default();
    opts1b.clean_install = true;
    opts1b.install_nvpi = false;
    opts1b.install_physx = false;
    opts1b.install_hdaudio = false;
    run_install_with_ops(&ops1b, &root1b, &meta1b, &sys1b, &opts1b, |_, _| {}, |_| {})
        .expect("valid clean install should succeed");
    let tr1b = ops1b.trace.borrow();
    let svc_idx = tr1b.iter().position(|t| t == "SVC_STOP NVDisplay.ContainerLocalSystem").unwrap();
    let kill_idx = tr1b.iter().position(|t| t == "KILL_PROC nvcontainer.exe").unwrap();
    assert!(svc_idx < kill_idx, "clean services must stop before killing nvcontainer.exe: {tr1b:?}");
    assert!(!ops1b.path_is_file(&old_nvpi_dir.join("nvidiaProfileInspector.exe")));

    // 2. Purge returning 3010 followed by pnputil /install returning 259 defers active binding check until reboot
    let ops2 = VirtualOps::new_empty();
    ops2.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    ops2.active_nv_display.set(true);
    *ops2.active_nv_version.borrow_mut() = Some("620.00".to_string());
    let (root2, meta2, sys2) = make_pkg(&ops2);
    *ops2.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        let exel = exe.to_string_lossy().to_ascii_lowercase();
        if exel.ends_with("pnputil.exe") {
            if args.contains(&"/delete-driver") && args.contains(&"oem5.inf") {
                return Ok((3010, String::new(), false));
            }
            if args.contains(&"/export-driver") {
                v.seed_file(&Path::new(args[2]).join("oem5.inf"), b"[Version]\n");
                return Ok((0, String::new(), false));
            }
            if args.contains(&"/add-driver") && !args.contains(&"/install") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
            if args.contains(&"/install") {
                return Ok((259, String::new(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let mut opts2 = InstallOptions::default();
    opts2.install_physx = false;
    opts2.install_hdaudio = false;
    let rep2 = run_install_with_ops(&ops2, &root2, &meta2, &sys2, &opts2, |_, _| {}, |_| {})
        .expect("purge 3010 + pnputil 259 should complete with reboot_required=true");
    assert!(rep2.reboot_required);

    // 3. Upgrade rollback preserves existing NVPI files + user config
    let ops3 = VirtualOps::new_empty();
    let (root3, meta3, sys3) = make_pkg(&ops3);
    let nvpi_dst = ops3.program_files_64().join("NVIDIA Corporation").join("Profile Inspector");
    ops3.seed_file(&nvpi_dst.join("nvidiaProfileInspector.exe"), b"OLD_NVPI");
    ops3.seed_file(&nvpi_dst.join("CustomSettingNames.xml"), b"<old/>");
    ops3.seed_file(&root3.join("NVProfileInspector").join("nvidiaProfileInspector.exe"), b"NEW_NVPI");
    ops3.remove_file(&root3.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();
    let mut opts3 = InstallOptions::default();
    opts3.install_physx = false;
    opts3.install_hdaudio = false;
    opts3.install_nvpi = true;
    assert!(run_install_with_ops(&ops3, &root3, &meta3, &sys3, &opts3, |_, _| {}, |_| {}).is_err());
    assert_eq!(ops3.read_to_string(&nvpi_dst.join("nvidiaProfileInspector.exe")).unwrap(), "OLD_NVPI");
    assert_eq!(ops3.read_to_string(&nvpi_dst.join("CustomSettingNames.xml")).unwrap(), "<old/>");

    // 4. Committed upgrade with new cert thumbprint cleans previous thumbprint according to prev_cert_mask
    let ops4 = VirtualOps::new_empty();
    let (root4, meta4, sys4) = make_pkg(&ops4);
    ops4.reg_set_string(ARP_KEY_PATH, "CertThumbprint", "OLDTHUMB123", RegView::Native64).unwrap();
    ops4.reg_set_dword(ARP_KEY_PATH, "CertAddedMask", 5 /* Root | TrustedPublisher */, RegView::Native64).unwrap();
    *ops4.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        let exel = exe.to_string_lossy().to_ascii_lowercase();
        if exel.ends_with("pnputil.exe") && args.contains(&"/install") {
            v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
            v.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
            v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
            v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
        }
        Ok((0, String::new(), false))
    });
    let mut opts4 = InstallOptions::default();
    opts4.install_physx = false;
    opts4.install_hdaudio = false;
    run_install_with_ops(&ops4, &root4, &meta4, &sys4, &opts4, |_, _| {}, |_| {}).unwrap();
    let tr4 = ops4.trace.borrow();
    assert!(tr4.iter().any(|t| t == "CERT_DEL Root OLDTHUMB123"));
    assert!(tr4.iter().any(|t| t == "CERT_DEL TrustedPublisher OLDTHUMB123"));
    assert!(!tr4.iter().any(|t| t.contains("CERT_DEL CA OLDTHUMB123")));
}

#[test]
fn stage1_259_code52_diagnostic_standalone_physx_uninstall_and_nvpi_shortcut_guard() {
    // 1. pnputil exit 259 with devnode Problem=52 + Secure Boot surfaces Code 52 diagnostic instead of generic exit 259
    let mut ops52 = VirtualOps::new_empty();
    ops52.active_nv_display.set(false);
    ops52.diag_info.2 = Some(1);
    ops52.devnodes.borrow_mut().push((r"PCI\VEN_10DE&DEV_2684\1".to_string(), 0, 52));
    let (root52, meta52, sys52) = make_pkg(&ops52);
    *ops52.cmd_hook.borrow_mut() = Box::new(|exe, args, _v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") && args.contains(&"/install") {
            return Ok((259, String::new(), false));
        }
        Ok((0, String::new(), false))
    });
    let err52 = run_install_with_ops(&ops52, &root52, &meta52, &sys52, &InstallOptions::default(), |_, _| {}, |_| {})
        .expect_err("pnputil 259 + devnode Code 52 must report Code 52");
    assert!(err52.contains("52") && err52.to_lowercase().contains("secure boot"), "{err52}");

    // 2. Standalone --uninstall from package folder loads <exe_dir>\PhysX\physx_manifest.json when Program Files manifest is absent
    let mut ops_un = VirtualOps::new_empty();
    let pkg_root = PathBuf::from(r"C:\Temp\PkgUninst");
    ops_un.cur_exe = pkg_root.join("setup.exe");
    ops_un.seed_file(
        &pkg_root.join("PhysX").join("physx_manifest.json"),
        br#"{"version":"9.26","copy_files":[],"path_add":"${InstallLocation}\\Common","registries":[{"view":"x64","key":"HKLM\\SOFTWARE\\NVIDIA Corporation\\PhysX_Custom_Engines","value_name":"Version","type":"REG_SZ","value":"9.26"}]}"#,
    );
    ops_un
        .reg_set_string(
            r"HKLM\SOFTWARE\NVIDIA Corporation\PhysX_Custom_Engines",
            "Version",
            "9.26",
            RegView::Native64,
        )
        .unwrap();
    crate::uninstaller::run_uninstall_with_ops(&ops_un, |_, _| {}).unwrap();
    assert!(!ops_un.reg_key_exists(
        r"HKLM\SOFTWARE\NVIDIA Corporation\PhysX_Custom_Engines",
        RegView::Native64,
    ));

    // 3. install_nvpi_tool_with_ops skips StartMenu shortcut when nvidiaProfileInspector.exe is absent
    let ops_nvpi = VirtualOps::new_empty();
    let mut meta_nvpi = PackageMeta::default();
    meta_nvpi.nvpi_files.clear();
    post_install::install_nvpi_tool_with_ops(&ops_nvpi, &pkg_root, &meta_nvpi, &mut |_| {}).unwrap();
    let lnk = ops_nvpi
        .sh_folder_path(crate::win32::CSIDL_COMMON_PROGRAMS)
        .unwrap()
        .join("NVIDIA Corporation")
        .join("NVIDIA Profile Inspector.lnk");
    assert!(!ops_nvpi.path_is_file(&lnk));
}

#[test]
fn upgrade_prevalidates_nvcpl_before_svc_stop_and_creates_nested_subdirs() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();

    let opts = InstallOptions::default(); // clean_install = false (Upgrade mode)
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Upgrade mode must pre-validate NVCPL before SVC_STOP");
    assert!(err.contains("nvcpluir.dll"), "{err}");
    assert!(!ops.trace.borrow().iter().any(|t| t.starts_with("SVC_STOP ")), "{:?}", ops.trace.borrow());

    // Nested subdirectory relative paths in NVCPL & NVPI create parent folders safely
    let ops2 = VirtualOps::new_empty();
    let (root2, mut meta2, sys2) = make_pkg(&ops2);
    for f in &meta2.display_verify_files {
        ops2.seed_file(&ops2.system_directory().join(f), b"verified");
    }
    meta2.nvcpl_files.push(r"en-US\nvcplui.exe.mui".to_string());
    ops2.seed_file(&root2.join("Display.NVCPL").join("en-US").join("nvcplui.exe.mui"), b"MUI");
    meta2.nvpi_files.clear();
    meta2.nvpi_files.push("nvidiaProfileInspector.exe".to_string());
    meta2.nvpi_files.push(r"profiles\Default.nip".to_string());
    ops2.seed_file(&root2.join("NVProfileInspector").join("nvidiaProfileInspector.exe"), b"MZ");
    ops2.seed_file(&root2.join("NVProfileInspector").join("profiles").join("Default.nip"), b"NIP");

    let mut opts2 = InstallOptions::default();
    opts2.install_physx = false;
    opts2.install_hdaudio = false;
    run_install_with_ops(&ops2, &root2, &meta2, &sys2, &opts2, |_, _| {}, |_| {})
        .expect("Upgrade install with nested NVCPL/NVPI paths should succeed");
    assert!(ops2.path_is_file(Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client\en-US\nvcplui.exe.mui")));
    assert!(ops2.path_is_file(Path::new(r"C:\Program Files\NVIDIA Corporation\Profile Inspector\profiles\Default.nip")));
}

#[test]
fn vcpp_overlap_runs_x64_before_nvcpl_x86_and_computes_partial_cert_mask() {
    let ops = VirtualOps::new_empty();
    ops.cert_preexisting.set(false);
    ops.cert_stores
        .borrow_mut()
        .insert(("root".to_string(), "0000000000000000000000000000000000000000".to_string()));
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.vcpp_x64_exe = "VC_redist.x64.exe".to_string();
    meta.vcpp_x86_exe = "VC_redist.x86.exe".to_string();
    sys.vc_x64_ok = false;
    sys.vc_x86_ok = false;
    ops.seed_file(&root.join("MSVCRT").join(&meta.vcpp_x64_exe), b"MZ");
    ops.seed_file(&root.join("MSVCRT").join(&meta.vcpp_x86_exe), b"MZ");
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }

    *ops.cmd_hook.borrow_mut() = Box::new(|exe, _args, _| {
        let name = exe.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.eq_ignore_ascii_case("VC_redist.x86.exe") {
            return Ok((3010, String::new(), false));
        }
        Ok((0, String::new(), false))
    });

    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let rep = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("install with missing VC++ x64 & x86 should succeed");
    assert!(rep.reboot_required, "x86 rc=3010 must propagate reboot_required");
    // Root was already present -> CertAddedMask keeps CA (bit 1) | TrustedPublisher (bit 2) = 0b110 (6)
    assert_eq!(ops.reg_read_dword(ARP_KEY_PATH, "CertAddedMask", RegView::Native64), Some(6));

    let tr = ops.trace.borrow();
    let idx_x64 = tr.iter().position(|t| t.contains("VC_redist.x64.exe")).expect("x64 ran");
    let idx_nvcpl = tr.iter().position(|t| t.contains("Control Panel Client\\nvcplui.exe")).expect("nvcpl copied");
    let idx_x86 = tr.iter().position(|t| t.contains("VC_redist.x86.exe")).expect("x86 ran");
    assert!(idx_x64 < idx_nvcpl, "VC++ x64 must spawn/complete before NVCPL starts container");
    assert!(idx_x64 < idx_x86, "VC++ x64 must finish before VC++ x86 spawns");

    // 2. When VC++ x64 is already present and only x86 is missing, VC_redist.x86.exe spawns early before HDAudio/NVPI
    let ops_x86 = VirtualOps::new_empty();
    let (root_x86, mut meta_x86, mut sys_x86) = make_pkg(&ops_x86);
    meta_x86.vcpp_x64_exe = "VC_redist.x64.exe".to_string();
    meta_x86.vcpp_x86_exe = "VC_redist.x86.exe".to_string();
    sys_x86.vc_x64_ok = true;
    sys_x86.vc_x86_ok = false;
    ops_x86.seed_file(&root_x86.join("MSVCRT").join(&meta_x86.vcpp_x86_exe), b"MZ");
    ops_x86.seed_file(&root_x86.join("HDAudio").join("nvhda.inf"), b"[Version]\n");
    for f in &meta_x86.display_verify_files {
        ops_x86.seed_file(&ops_x86.system_directory().join(f), b"verified");
    }
    let mut opts_x86 = InstallOptions::default();
    opts_x86.install_physx = false;
    opts_x86.install_hdaudio = true;
    run_install_with_ops(&ops_x86, &root_x86, &meta_x86, &sys_x86, &opts_x86, |_, _| {}, |_| {})
        .expect("x86-only VC++ overlap install should succeed");
    let tr_x86 = ops_x86.trace.borrow();
    let idx_vcpp86 = tr_x86.iter().position(|t| t.contains("VC_redist.x86.exe")).expect("x86 ran");
    let idx_hda = tr_x86.iter().position(|t| t.contains("nvhda.inf")).expect("hda ran");
    assert!(idx_vcpp86 < idx_hda, "when x64 is ok, VC++ x86 must spawn early before HDAudio: {tr_x86:?}");
}

#[test]
fn upgrade_skips_export_and_pre_purge_downgrade_aborts_on_export_err_and_pfn_skips_ps() {
    // 1. Standard upgrade (621.40 > 566.36) skips /export-driver and pre-delete, purges old OEM AFTER confirm
    let ops = VirtualOps::new_empty();
    ops.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.driver_version = "621.40".to_string();
    sys.current_driver_version = Some("566.36".to_string());
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("direct upgrade from older driver must succeed");
    let tr = ops.trace.borrow();
    assert!(!tr.iter().any(|t| t.contains("/export-driver")), "upgrade must skip /export-driver: {tr:?}");
    let add_calls: Vec<&String> = tr.iter().filter(|t| t.contains("/add-driver")).collect();
    assert_eq!(add_calls.len(), 1, "upgrade must run single /add-driver /install: {add_calls:?}");
    let inst_idx = tr.iter().position(|t| t.contains("/add-driver") && t.contains("/install")).unwrap();
    let del_idx = tr
        .iter()
        .position(|t| t.contains("/delete-driver") && t.contains("oem5.inf"))
        .expect("old OEM purged post-confirm");
    assert!(inst_idx < del_idx, "old OEM must be purged strictly AFTER /install+confirm");

    // 2. Downgrade (621.40 < 625.10) aborts cleanly BEFORE deleting active oem5.inf when /export-driver fails
    let ops_dg = VirtualOps::new_empty();
    ops_dg.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    let (root_dg, mut meta_dg, mut sys_dg) = make_pkg(&ops_dg);
    meta_dg.driver_version = "621.40".to_string();
    sys_dg.current_driver_version = Some("625.10".to_string());
    *ops_dg.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.contains(&"/export-driver") {
                return Ok((1, "export failed".to_string(), false));
            }
            if args.contains(&"/add-driver") && !args.contains(&"/install") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let err_dg = run_install_with_ops(&ops_dg, &root_dg, &meta_dg, &sys_dg, &opts, |_, _| {}, |_| {})
        .expect_err("downgrade must abort when /export-driver fails");
    assert!(err_dg.contains("export-driver"), "{err_dg}");
    let tr_dg = ops_dg.trace.borrow();
    assert!(
        !tr_dg.iter().any(|t| t.contains("/delete-driver") && t.contains("oem5.inf")),
        "must not delete working oem5.inf when backup failed: {tr_dg:?}"
    );
    assert!(
        tr_dg.iter().any(|t| t.contains("/delete-driver") && t.contains("oem99.inf")),
        "must roll back staged oem99.inf: {tr_dg:?}"
    );

    // 2b. Direct upgrade failing in Step 9 (NVCPL) must NOT purge prior active oem5.inf prematurely
    let ops_late_fail = VirtualOps::new_empty();
    ops_late_fail.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    let (root_lf, mut meta_lf, mut sys_lf) = make_pkg(&ops_late_fail);
    meta_lf.driver_version = "621.40".to_string();
    sys_lf.current_driver_version = Some("566.36".to_string());
    let nvcpl_exe_lf = root_lf.join("Display.NVCPL").join("nvcplui.exe");
    *ops_late_fail.cmd_hook.borrow_mut() = Box::new(move |exe, args, v| {
        let exe_l = exe.to_string_lossy().to_ascii_lowercase();
        if exe_l.ends_with("pnputil.exe") && args.contains(&"/add-driver") && args.contains(&"/install") {
            v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
            v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
            v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
            v.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
            v.driver_store_dirs.borrow_mut().insert(
                r"c:\windows\inf\oem99.inf".to_string(),
                PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
            );
            let _ = v.remove_file(&nvcpl_exe_lf);
            return Ok((0, "Published Name: oem99.inf".to_string(), false));
        }
        Ok((0, String::new(), false))
    });
    let err_lf = run_install_with_ops(&ops_late_fail, &root_lf, &meta_lf, &sys_lf, &opts, |_, _| {}, |_| {})
        .expect_err("missing NVCPL file at Step 9 must fail install");
    assert!(err_lf.contains("nvcplui.exe") || err_lf.contains("Display.NVCPL"), "{err_lf}");
    let tr_lf = ops_late_fail.trace.borrow();
    assert!(
        !tr_lf.iter().any(|t| t.contains("/delete-driver") && t.contains("oem5.inf")),
        "direct upgrade failing in Step 9 must leave prior oem5.inf intact: {tr_lf:?}"
    );
    assert!(
        tr_lf.iter().any(|t| t.contains("/delete-driver") && t.contains("oem99.inf")),
        "direct upgrade failing in Step 9 must roll back staged oem99.inf: {tr_lf:?}"
    );

    // 3. Stale InstalledPfns without AppxAllUserStore skips powershell.exe AND Step 9 NVCPL skips container stop
    let ops_pfn = VirtualOps::new_empty();
    let (root_pfn, meta_pfn, sys_pfn) = make_pkg(&ops_pfn);
    for f in &meta_pfn.display_verify_files {
        ops_pfn.seed_file(&ops_pfn.system_directory().join(f), b"verified");
    }
    ops_pfn.reg_set_dword(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceSetup\InstalledPfns",
        &meta_pfn.nvcpl_store_pfn,
        1,
        RegView::Native64,
    ).unwrap();
    run_install_with_ops(&ops_pfn, &root_pfn, &meta_pfn, &sys_pfn, &opts, |_, _| {}, |_| {})
        .expect("PFN-only cleanup must succeed without powershell");
    let tr_pfn = ops_pfn.trace.borrow();
    assert!(!tr_pfn.iter().any(|t| t.to_ascii_lowercase().contains("powershell.exe")), "must skip PowerShell when no Appx reg exists: {tr_pfn:?}");
    let nvcpl_start = tr_pfn.iter().position(|t| t.contains("Installing Win32 NVCPL:")).unwrap();
    assert!(!tr_pfn[nvcpl_start..].iter().any(|t| t == "SVC_STOP NVDisplay.ContainerLocalSystem"), "Step 9 NVCPL must not stop container service: {tr_pfn:?}");
    assert!(!ops_pfn.reg_value_exists(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceSetup\InstalledPfns",
        &meta_pfn.nvcpl_store_pfn,
        RegView::Native64,
    ));
}

#[test]
fn clean_install_skips_export_driver_and_splits_step4_step5_progress() {
    let ops = VirtualOps::new_empty();
    ops.nv_display_oems.borrow_mut().push("oem3.inf".to_string());
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.driver_version = "621.47".to_string();
    sys.current_driver_version = Some("617.14".to_string());
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.contains(&"/add-driver") && !args.contains(&"/install") {
                v.oem_infs.borrow_mut().insert("oem6.inf".to_string());
                return Ok((0, "Published Name: oem6.inf".to_string(), false));
            }
            if args.contains(&"/delete-driver") && args.contains(&"oem3.inf") {
                v.oem_infs.borrow_mut().remove("oem3.inf");
                return Ok((0, String::new(), false));
            }
            if args.contains(&"/install") {
                v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
                v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
                return Ok((259, String::new(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let mut pcts = Vec::new();
    let mut crt = Vec::new();
    run_install_with_ops(
        &ops,
        &root,
        &meta,
        &sys,
        &opts,
        |pct, _| pcts.push(pct),
        |tok| crt.push(tok.to_string()),
    )
    .expect("clean install over prior foreign OEM should succeed without export-driver");
    {
        let tr = ops.trace.borrow();
        assert!(
            !tr.iter().any(|t| t.starts_with("RUN ") && t.contains("/export-driver")),
            "clean install must skip /export-driver command: {tr:?}"
        );
    }
    assert!(crt.iter().any(|c| c == "BACKUP:SKIP_CLEAN"), "expected BACKUP:SKIP_CLEAN in CRT: {crt:?}");
    assert!(!pcts.contains(&28), "clean install must not show 28% rollback backup progress: {pcts:?}");
    for expected in [24u32, 32, 40] {
        assert!(pcts.contains(&expected), "expected progress step {expected}% in {pcts:?}");
    }

    // Non-clean downgrade still exports prior OEM backup at 28%
    let ops_dg = VirtualOps::new_empty();
    ops_dg.nv_display_oems.borrow_mut().push("oem5.inf".to_string());
    let (root_dg, mut meta_dg, mut sys_dg) = make_pkg(&ops_dg);
    meta_dg.driver_version = "621.47".to_string();
    sys_dg.current_driver_version = Some("625.10".to_string());
    *ops_dg.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.contains(&"/export-driver") {
                v.seed_file(&Path::new(args[2]).join("oem5.inf"), b"[Version]\n");
                return Ok((0, String::new(), false));
            }
            if args.contains(&"/add-driver") && !args.contains(&"/install") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                return Ok((0, "Published Name: oem99.inf".to_string(), false));
            }
            if args.contains(&"/install") {
                v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
                v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
                return Ok((0, String::new(), false));
            }
        }
        Ok((0, String::new(), false))
    });
    let mut opts_dg = InstallOptions::default();
    opts_dg.clean_install = false;
    opts_dg.install_physx = false;
    opts_dg.install_hdaudio = false;
    let mut pcts_dg = Vec::new();
    run_install_with_ops(&ops_dg, &root_dg, &meta_dg, &sys_dg, &opts_dg, |pct, _| pcts_dg.push(pct), |_| {})
        .expect("non-clean downgrade with working backup should succeed");
    assert!(ops_dg.trace.borrow().iter().any(|t| t.contains("/export-driver")));
    assert!(pcts_dg.contains(&28), "non-clean backup should report 28%: {pcts_dg:?}");
    assert!(pcts_dg.contains(&40), "non-clean pre-purge + install should report 40%: {pcts_dg:?}");
}

#[test]
fn clean_install_removes_nv_app_x86_telemetry_shortcuts_and_non_display_services() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);

    let seed_paths = [
        r"C:\Users\Public\Desktop\NVIDIA App.lnk",
        r"C:\Users\Public\Desktop\Steam.lnk",
        r"C:\Users\Default\Desktop\NVIDIA App.lnk",
        r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\NVIDIA Corporation\NVIDIA App.lnk",
        r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\NVIDIA Corporation\NVIDIA Control Panel.lnk",
        r"C:\Program Files\NVIDIA Corporation\NvTelemetry\NvTelemetry64.dll",
        r"C:\Program Files\NVIDIA Corporation\CUDA Samples\keep.txt",
        r"C:\Program Files (x86)\NVIDIA Corporation\NVIDIA App\cef.pak",
        r"C:\Program Files (x86)\NVIDIA Corporation\NvTelemetry\NvTelemetry.dll",
        r"C:\ProgramData\NVIDIA Corporation\NVIDIA App\app.json",
        r"C:\ProgramData\NVIDIA Corporation\FrameViewSDK\fv.cfg",
        r"C:\ProgramData\NVIDIA Corporation\GameSessionTelemetry\gst.bin",
        r"C:\ProgramData\NVIDIA Corporation\NvProfileUpdaterPlugin\state.dat",
        r"C:\ProgramData\NVIDIA Corporation\ShadowPlay\sp.log",
        r"C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin",
        r"C:\ProgramData\NVIDIA Corporation\nvtopps\nvtopps.db3",
        r"C:\ProgramData\NVIDIA\DisplaySessionContainer1.log",
        r"C:\ProgramData\NVIDIA\NGX\models\dlss\custom.bin",
    ];
    for p in seed_paths {
        ops.seed_file(Path::new(p), b"data");
    }

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    opts.install_nvpi = false;

    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("clean install should purge NVIDIA App / telemetry leftovers and succeed");

    for removed in [
        r"C:\Program Files\NVIDIA Corporation\NvTelemetry\NvTelemetry64.dll",
        r"C:\Program Files (x86)\NVIDIA Corporation\NVIDIA App\cef.pak",
        r"C:\Program Files (x86)\NVIDIA Corporation\NvTelemetry\NvTelemetry.dll",
        r"C:\ProgramData\NVIDIA Corporation\NVIDIA App\app.json",
        r"C:\ProgramData\NVIDIA Corporation\FrameViewSDK\fv.cfg",
        r"C:\ProgramData\NVIDIA Corporation\GameSessionTelemetry\gst.bin",
        r"C:\ProgramData\NVIDIA Corporation\NvProfileUpdaterPlugin\state.dat",
        r"C:\ProgramData\NVIDIA Corporation\ShadowPlay\sp.log",
        r"C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin",
        r"C:\ProgramData\NVIDIA Corporation\nvtopps\nvtopps.db3",
        r"C:\ProgramData\NVIDIA\DisplaySessionContainer1.log",
    ] {
        assert!(!ops.path_is_file(Path::new(removed)), "leftover file survived clean install: {removed}");
    }
    assert!(ops.path_is_file(Path::new(r"C:\Program Files\NVIDIA Corporation\CUDA Samples\keep.txt")));
    assert!(ops.path_is_file(Path::new(r"C:\ProgramData\NVIDIA\NGX\models\dlss\custom.bin")));

    let tr = ops.trace.borrow();
    assert!(tr.iter().any(|t| t == r"RM_LNKS_ALL C:\Users\Public\Desktop"));
    assert!(tr.iter().any(|t| t == r"RM_LNKS_ALL C:\Users\Default\Desktop"));
    assert!(tr.iter().any(|t| t == r"RM_LNKS_ALL C:\ProgramData\Microsoft\Windows\Start Menu\Programs\NVIDIA Corporation"));
    assert!(tr.iter().any(|t| t == r"RM_LNKS_ALL C:\Users\Default\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\NVIDIA Corporation"));
    for svc in ["FvSvc", "NvTelemetryContainer", "NvContainerLocalSystem", "NvContainerNetworkService"] {
        assert!(tr.iter().any(|t| t == &format!("SVC_DEL {svc}")), "expected SVC_DEL {svc}: {tr:?}");
    }
    assert!(!tr.iter().any(|t| t == "SVC_DEL NVDisplay.ContainerLocalSystem"), "must never delete NVDisplay.ContainerLocalSystem during install");
}

#[test]
fn step10_prefers_pkg_root_uninstaller_over_current_exe() {
    let ops = VirtualOps::new_empty();
    let root = PathBuf::from(r"C:\NVIDIA\OpenFrankenDriver\621.47");
    ops.seed_file(&root.join("uninstaller.exe"), b"CLEAN_SIGNED_UNINSTALLER");
    ops.seed_file(&root.join("Showcase").join("package_meta.json"), b"{}");
    ops.seed_file(&root.join("PhysX").join("physx_manifest.json"), b"{}");

    let meta = PackageMeta::default();
    let opts = InstallOptions::default();
    post_install::register_arp_and_uninstaller(&ops, &root, &meta, &opts, false, None, None, None)
        .expect("register_arp_and_uninstaller failed");

    let installed = ops
        .files
        .borrow()
        .get(r"c:\program files\openfrankendriver\uninstaller.exe")
        .cloned()
        .expect("missing installed uninstaller.exe");
    assert_eq!(installed, b"CLEAN_SIGNED_UNINSTALLER");
}

#[test]
fn unpack_barrier_waits_core_skips_optional_and_logs_timings() {
    use crate::ofb_archive::{OfbFileEntry, OfbToc, UnpackShared};
    use std::sync::atomic::Ordering;

    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);

    let toc = OfbToc {
        dirs: vec![],
        files: vec![
            OfbFileEntry { rel_path: "Display.Driver/nv_dispi.inf".into(), size: 1024 * 1024, group: 1 },
            OfbFileEntry { rel_path: "PhysX/PhysX.msi".into(), size: 512 * 1024, group: 2 },
        ],
        chunks: vec![],
    };

    // Case 1: Error during wait_core aborts BEFORE Step 1 without touching services/registry
    let shared_err = UnpackShared::from_toc(&toc);
    shared_err.set_error("synthetic corrupt core chunk".to_string());
    let mut opts_err = InstallOptions::default();
    opts_err.install_physx = false;
    opts_err.install_hdaudio = false;
    let err = run_install_with_ops_and_unpack(
        &ops,
        &root,
        &meta,
        &sys,
        &opts_err,
        Some(Arc::clone(&shared_err)),
        |_, _| {},
        |_| {},
    )
    .expect_err("wait_core error must abort before Step 1");
    assert!(err.contains("synthetic corrupt core chunk"), "got: {err}");
    assert!(
        !ops.trace.borrow().iter().any(|t| t.starts_with("pnputil")),
        "must abort before pnputil when core unpack fails"
    );

    // Case 2: Happy path waits on core barrier, skips optional PhysX/VC++, and emits [UNPACK] timings
    let shared_ok = UnpackShared::from_toc(&toc);
    let bg_shared = Arc::clone(&shared_ok);
    let bg = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(25));
        bg_shared.bytes_done.store(1024 * 1024, Ordering::Relaxed);
        if let Ok(mut g) = bg_shared.timings_line.lock() {
            *g = Some("[UNPACK] timings: threads=4 boot=5ms core=20ms total=25ms skipped_physx=true skipped_vcpp=true".to_string());
        }
        bg_shared.core_done.store(true, Ordering::Release);
        bg_shared.physx_done.store(true, Ordering::Release);
        bg_shared.vcpp_done.store(true, Ordering::Release);
        bg_shared.all_done.store(true, Ordering::Release);
        bg_shared.notify_all();
    });

    let mut crt = Vec::new();
    let mut opts_ok = InstallOptions::default();
    opts_ok.install_physx = false;
    opts_ok.install_hdaudio = false;
    opts_ok.install_vcpp = false;
    let rep = run_install_with_ops_and_unpack(
        &ops,
        &root,
        &meta,
        &sys,
        &opts_ok,
        Some(Arc::clone(&shared_ok)),
        |_, _| {},
        |line| crt.push(line.to_string()),
    )
    .expect("install with UnpackShared barrier should succeed");
    let _ = bg.join();

    assert!(shared_ok.skip_physx.load(Ordering::Acquire));
    assert!(shared_ok.skip_vcpp.load(Ordering::Acquire));
    assert!(crt.iter().any(|l| l == "UNPACK.CORE:WAIT"), "missing UNPACK.CORE:WAIT in {crt:?}");
    assert!(crt.iter().any(|l| l == "UNPACK.CORE:OK"), "missing UNPACK.CORE:OK in {crt:?}");
    assert!(rep.installed_components.iter().any(|c| c.contains("GeForce") || c.contains("NVIDIA")), "{rep:?}");
    assert!(
        ops.trace.borrow().iter().any(|l| l.starts_with("LOG: [UNPACK] timings:")),
        "missing [UNPACK] timings log line: {:?}",
        ops.trace.borrow()
    );
}

#[test]
fn clean_install_preserves_cuda_nsight_arp_keys() {
    let ops = VirtualOps::new_empty();
    let mut meta = PackageMeta::default();
    meta.official_arp_prefix = "{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}_".to_string();
    meta.official_arp_conflict_suffixes = vec!["Display.Driver".to_string()];
    let uninst = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    let pfx = &meta.official_arp_prefix;
    for suffix in ["Display.Driver", "NvTelemetry", "CUDA_Runtime_12.6", "NsightCompute_2024", "cuDNN_9"] {
        ops.reg_ensure_key(&format!(r"{uninst}\{pfx}{suffix}"), RegView::Native64).unwrap();
    }

    let removed = cleanup::cleanup_official_arp_entries(&ops, &meta, true);
    assert_eq!(removed, 2);
    assert!(!ops.reg_key_exists(&format!(r"{uninst}\{pfx}Display.Driver"), RegView::Native64));
    assert!(!ops.reg_key_exists(&format!(r"{uninst}\{pfx}NvTelemetry"), RegView::Native64));
    assert!(ops.reg_key_exists(&format!(r"{uninst}\{pfx}CUDA_Runtime_12.6"), RegView::Native64));
    assert!(ops.reg_key_exists(&format!(r"{uninst}\{pfx}NsightCompute_2024"), RegView::Native64));
    assert!(ops.reg_key_exists(&format!(r"{uninst}\{pfx}cuDNN_9"), RegView::Native64));
}

#[test]
fn upgrade_rollback_restores_nested_nvcpl_subdirs_and_removes_new_nvpi_shortcut() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, sys) = make_pkg(&ops);
    let nvcpl_dst = Path::new(r"C:\Program Files\NVIDIA Corporation\Control Panel Client");
    ops.seed_file(&nvcpl_dst.join("nvcplui.exe"), b"OLD_NVCPL_EXE");
    ops.seed_file(&nvcpl_dst.join("en-US").join("nvcplui.exe.mui"), b"OLD_MUI");
    ops.seed_file(&nvcpl_dst.join("legacy_only.dll"), b"LEGACY_TO_REMOVE");

    meta.nvcpl_files.push(r"en-US\nvcplui.exe.mui".to_string());
    ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"NEW_NVCPL_EXE");
    ops.seed_file(&root.join("Display.NVCPL").join("en-US").join("nvcplui.exe.mui"), b"NEW_MUI");

    meta.nvpi_files.push("nvidiaProfileInspector.exe".to_string());
    ops.seed_file(&root.join("NVProfileInspector").join("nvidiaProfileInspector.exe"), b"MZ");
    // Fail at Step 10 ARP copy so both NVPI shortcut and nested NVCPL backup rollback execute.
    ops.remove_file(&ops.cur_exe).unwrap();

    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Step 10 failure should trigger rollback");

    let files = ops.files.borrow();
    assert_eq!(files.get(r"c:\program files\nvidia corporation\control panel client\nvcplui.exe").map(|v| v.as_slice()), Some(b"OLD_NVCPL_EXE".as_slice()));
    assert_eq!(files.get(r"c:\program files\nvidia corporation\control panel client\en-us\nvcplui.exe.mui").map(|v| v.as_slice()), Some(b"OLD_MUI".as_slice()));
    assert!(files.contains_key(r"c:\program files\nvidia corporation\control panel client\legacy_only.dll"));
    drop(files);
    assert!(!ops.path_is_file(Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\NVIDIA Corporation\NVIDIA Profile Inspector.lnk")));
}

#[test]
fn hotfix_downgrade_non_clean_triggers_prestage_and_3010_defers_old_oem_purge() {
    // 1. Hotfix downgrade: 625.14.1 over OFD 625.14.2 (where registry DriverVersion only shows 625.14) must NOT skip pre-stage.
    let mut meta = PackageMeta::default();
    meta.driver_version = "625.14.1".to_string();
    let mut sys = SystemSummary::default();
    sys.current_driver_version = Some("625.14".to_string());
    sys.openfranken_installed_version = Some("625.14.2".to_string());
    sys.foreign_nvidia_detected = false;
    assert!(!is_direct_upgrade_install(&meta, &sys, &InstallOptions::default()));

    // Same-branch OFD upgrade: 625.14.3 over 625.14.2 remains a fast direct upgrade.
    meta.driver_version = "625.14.3".to_string();
    assert!(is_direct_upgrade_install(&meta, &sys, &InstallOptions::default()));

    // 2. Direct upgrade where pnputil /install returns 3010 must keep prior OEM until reboot AND skip extra SVC_STOP when policy flags already match.
    let ops = VirtualOps::new_empty();
    let (root, mut meta2, mut sys2) = make_pkg(&ops);
    meta2.driver_version = "625.14.3".to_string();
    sys2.current_driver_version = Some("625.14".to_string());
    sys2.openfranken_installed_version = Some("625.14.2".to_string());
    ops.nv_display_oems.borrow_mut().push("oem3.inf".to_string());
    ops.reg_set_dword(r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\NVTweak", "EnableNvcplUIOnDCH", 1, RegView::Native64).unwrap();
    ops.reg_set_dword(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak", "EnableNvcplUIOnDCH", 1, RegView::Native64).unwrap();
    for flag in &meta2.nvcpl_reg_startup_flags {
        ops.reg_set_dword(&format!(r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\{flag}"), "", 1, RegView::Native64).unwrap();
    }
    ops.running_services.borrow_mut().insert("nvdisplay.containerlocalsystem".to_string());
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") && args.contains(&"/install") {
            v.oem_infs.borrow_mut().insert("oem8.inf".to_string());
            return Ok((3010, "Published Name: oem8.inf".to_string(), false));
        }
        Ok((0, String::new(), false))
    });

    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let rep = run_install_with_ops(&ops, &root, &meta2, &sys2, &opts, |_, _| {}, |_| {})
        .expect("3010 upgrade should succeed");
    assert!(rep.reboot_required);
    let tr = ops.trace.borrow();
    // Should NOT have run /delete-driver on oem3.inf while 3010 reboot is pending
    assert!(!tr.iter().any(|l| l.contains("/delete-driver") && l.contains("oem3.inf")), "{tr:?}");
    // Only pre-stage SVC_STOP (no duplicate Step 6 SVC_STOP when policy flags already equalled 1)
    assert_eq!(tr.iter().filter(|l| *l == "SVC_STOP NVDisplay.ContainerLocalSystem").count(), 1, "{tr:?}");
    drop(tr);

    // 3. Positive branch: if policy flags were missing when container was running (e.g. PnP auto-started container on official->OFD upgrade), Step 6 MUST stop container before applying flags.
    let ops_pol = VirtualOps::new_empty();
    let (root3, mut meta3, mut sys3) = make_pkg(&ops_pol);
    meta3.driver_version = "625.14.3".to_string();
    sys3.current_driver_version = Some("625.14".to_string());
    sys3.openfranken_installed_version = Some("625.14.2".to_string());
    ops_pol.nv_display_oems.borrow_mut().push("oem3.inf".to_string());
    for f in &meta3.display_verify_files {
        ops_pol.seed_file(&ops_pol.system_directory().join(f), b"verified");
    }
    *ops_pol.active_nv_version.borrow_mut() = Some("625.14.3".to_string());
    *ops_pol.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") && args.contains(&"/install") {
            v.running_services.borrow_mut().insert("nvdisplay.containerlocalsystem".to_string());
        }
        Ok((0, String::new(), false))
    });
    run_install_with_ops(&ops_pol, &root3, &meta3, &sys3, &opts, |_, _| {}, |_| {})
        .expect("upgrade with PnP auto-started container should succeed");
    assert_eq!(
        ops_pol.trace.borrow().iter().filter(|l| *l == "SVC_STOP NVDisplay.ContainerLocalSystem").count(),
        2,
        "expected Step 1 + Step 6 SVC_STOP when policy changed while PnP restarted container: {:?}",
        ops_pol.trace.borrow()
    );
}

#[test]
fn direct_upgrade_rollback_rebinds_prior_oem_and_removes_nvcpl_shortcuts() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.driver_version = "625.14".to_string();
    sys.current_driver_version = Some("621.40".to_string());
    sys.openfranken_installed_version = Some("621.40".to_string());
    sys.foreign_nvidia_detected = false;

    let prior_inf = Path::new(r"C:\Windows\INF\oem3.inf");
    let prior_store_inf = Path::new(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_prior\nv_dispi.inf");
    ops.seed_file(prior_inf, b"[Version]\r\nProvider=NVIDIA\r\n");
    ops.seed_file(prior_store_inf, b"[Version]\r\nProvider=NVIDIA\r\n");
    ops.driver_store_infs
        .borrow_mut()
        .insert(r"c:\windows\inf\oem3.inf".to_string(), prior_store_inf.to_path_buf());
    ops.nv_display_oems.borrow_mut().push("oem3.inf".to_string());
    ops.oem_infs.borrow_mut().insert("oem3.inf".to_string());
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }
    *ops.active_nv_version.borrow_mut() = Some("621.40".to_string());

    ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"NEW_NVCPL_EXE");
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe")
            && args.contains(&"/add-driver")
            && args.contains(&"/install")
            && !args.iter().any(|a| a.to_ascii_lowercase().contains("filerepository"))
            && args.iter().any(|a| a.contains("nv_dispi.inf"))
        {
            v.oem_infs.borrow_mut().insert("oem9.inf".to_string());
            *v.active_nv_version.borrow_mut() = Some("625.14".to_string());
            return Ok((0, "Published Name: oem9.inf".to_string(), false));
        }
        Ok((0, String::new(), false))
    });
    // Fail Step 10 ARP copy (remove cur_exe) so direct-upgrade + NVCPL shortcuts roll back cleanly.
    ops.remove_file(&ops.cur_exe).unwrap();

    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Step 10 failure should roll back direct upgrade");

    let desktop_lnk = Path::new(r"C:\Users\Public\Desktop\NVIDIA Control Panel.lnk");
    let start_lnk = Path::new(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\NVIDIA Corporation\NVIDIA Control Panel.lnk");
    assert!(!ops.path_is_file(desktop_lnk), "new NVCPL Desktop shortcut must be removed on rollback");
    assert!(!ops.path_is_file(start_lnk), "new NVCPL Start Menu shortcut must be removed on rollback");

    let tr = ops.trace.borrow();
    assert!(
        tr.iter().any(|l| l.contains("/delete-driver") && l.contains("oem9.inf")),
        "expected new staged INF oem9.inf rollback delete: {tr:?}"
    );
    assert!(
        tr.iter().any(|l| {
            l.contains("/add-driver")
                && l.contains("nv_dispi.inf_amd64_prior")
                && l.contains("/install")
        }),
        "expected prior DriverStore FileRepository INF to be re-bound on direct-upgrade rollback: {tr:?}"
    );
}

#[test]
fn physx_early_vcpp_prevalidates_before_legacy_msi_uninstall_and_preserves_hkcu_cuda() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.official_arp_prefix = "{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}_".to_string();
    sys.vc_x64_ok = false;

    // Seed HKCU CUDA + TensorRT ARP + fake legacy PhysX MSI that must stay untouched if PhysX payload is invalid.
    ops.reg_ensure_key(r"HKCU\SOFTWARE\NVIDIA Corporation\Global\CUDA\v12.8", RegView::Native64).unwrap();
    ops.reg_ensure_key(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}_TensorRT_10",
        RegView::Native64,
    ).unwrap();
    ops.reg_set_string(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{C40CFCD4-C757-4139-A4DA-7CB51A8DBF80}",
        "DisplayName",
        "NVIDIA PhysX System Software",
        RegView::Wow32,
    ).unwrap();
    ops.seed_file(
        &root.join("PhysX").join("physx_manifest.json"),
        br#"{"version":"9.23","upgrade_codes":["{C40CFCD4-C757-4139-A4DA-7CB51A8DBF80}"],"copy_files":[{"source":"PhysXCore.dll","target":"PhysXCore.dll"}],"confirm_files":["PhysXCore.dll"],"registries":[],"path_add":""}"#,
    );
    // Intentionally omit PhysXCore.dll so validate_physx_inputs fails BEFORE legacy MSI uninstall.

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_hdaudio = false;
    opts.install_nvcpl = false;
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("missing PhysXCore.dll must abort install");
    assert!(err.contains("PhysXCore.dll"), "unexpected error: {err}");

    let tr = ops.trace.borrow();
    assert!(
        !tr.iter().any(|l| l.contains("msiexec.exe")),
        "legacy PhysX MSI must NOT be uninstalled when PhysX payload validation fails: {tr:?}"
    );
    assert!(ops.reg_key_exists(r"HKCU\SOFTWARE\NVIDIA Corporation\Global\CUDA\v12.8", RegView::Native64));
    assert!(ops.reg_key_exists(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}_TensorRT_10",
        RegView::Native64
    ));
}

#[test]
fn clean_late_component_failure_preserves_verified_display_driver() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.nv_display_oems.borrow_mut().push("oem3.inf".to_string());
    ops.oem_infs.borrow_mut().insert("oem3.inf".to_string());
    ops.seed_file(&ops.windows_inf_dir().join("oem3.inf"), b"nv_dispi");
    ops.seed_file(&root.join("Display.NVCPL").join("nvcplui.exe"), b"NEW_CPL");
    // Fail Step 10 ARP copy AFTER --clean already purged old oem3.inf with no backup.
    ops.remove_file(&ops.cur_exe).unwrap();

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("Step 10 failure must still return Err");
    assert!(!err.is_empty());

    let tr = ops.trace.borrow();
    assert!(
        tr.iter().any(|l| l.contains("/delete-driver") && l.contains("oem3.inf")),
        "expected prior oem3.inf to be deleted during --clean purge: {tr:?}"
    );
    assert!(
        !tr.iter().any(|l| l.contains("/delete-driver") && l.contains("oem99.inf")),
        "newly confirmed display INF oem99.inf must NOT be deleted after --clean purge: {tr:?}"
    );
    assert!(ops.cert_stores.borrow().contains(&("root".to_string(), "0000000000000000000000000000000000000000".to_string())));
}

#[test]
fn clean_no_physx_uninstalls_legacy_msi_and_clean_with_physx_runs_once() {
    let ops_no_phx = VirtualOps::new_empty();
    let (root1, meta1, sys1) = make_pkg(&ops_no_phx);
    let mut opts1 = InstallOptions::default();
    opts1.clean_install = true;
    opts1.install_physx = false;
    opts1.install_hdaudio = false;
    opts1.install_nvcpl = false;
    run_install_with_ops(&ops_no_phx, &root1, &meta1, &sys1, &opts1, |_, _| {}, |_| {})
        .expect("--clean --no-physx should succeed");
    let msi_calls_1 = ops_no_phx
        .trace
        .borrow()
        .iter()
        .filter(|l| l.starts_with("UNINSTALL_MSI "))
        .count();
    assert_eq!(msi_calls_1, 1, "--clean --no-physx must still run default PhysX MSI uninstall once");

    let ops_with_phx = VirtualOps::new_empty();
    let (root2, meta2, mut sys2) = make_pkg(&ops_with_phx);
    sys2.vc_x64_ok = false;
    ops_with_phx.seed_file(&root2.join("PhysX").join("PhysXCore.dll"), b"MZ");
    ops_with_phx.seed_file(
        &root2.join("PhysX").join("physx_manifest.json"),
        br#"{"version":"9.23","upgrade_codes":["{C40CFCD4-C757-4139-A4DA-7CB51A8DBF80}"],"copy_files":[{"source":"PhysXCore.dll","target":"Common\\PhysXCore.dll"}],"confirm_files":["Common\\PhysXCore.dll"],"registries":[],"path_add":""}"#,
    );
    let mut opts2 = InstallOptions::default();
    opts2.clean_install = true;
    opts2.install_physx = true;
    opts2.install_hdaudio = false;
    opts2.install_nvcpl = false;
    run_install_with_ops(&ops_with_phx, &root2, &meta2, &sys2, &opts2, |_, _| {}, |_| {})
        .expect("--clean with PhysX should succeed");
    let msi_calls_2 = ops_with_phx
        .trace
        .borrow()
        .iter()
        .filter(|l| l.starts_with("UNINSTALL_MSI "))
        .count();
    assert_eq!(msi_calls_2, 1, "--clean + PhysX must NOT invoke UNINSTALL_MSI more than once");
}

#[test]
fn nvcpl_container_start_failure_emits_warning() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.active_nv_display.set(true);
    ops.start_service_fail.set(true);
    let mut opts = InstallOptions::default();
    opts.install_physx = false;
    opts.install_hdaudio = false;
    opts.install_nvpi = false;
    let rep = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("container start warning must not abort install");
    assert!(
        rep.warnings.iter().any(|w| w.contains("NVDisplay.ContainerLocalSystem")),
        "expected container start warning in InstallReport: {:?}",
        rep.warnings
    );
}

#[test]
fn clean_install_with_hdaudio_scans_phantoms_once_and_nvcpl_empty_list_requires_nvcplui() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, sys) = make_pkg(&ops);
    ops.active_nv_display.set(true);
    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_nvpi = false;
    opts.install_hdaudio = true;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("--clean + HDAudio should succeed");
    let phantom_calls = ops.trace.borrow().iter().filter(|l| l.as_str() == "RM_PHANTOMS").count();
    assert_eq!(phantom_calls, 1, "--clean + HDAudio must NOT call RM_PHANTOMS twice");

    meta.nvcpl_required_files.clear();
    let ops_miss = VirtualOps::new_empty();
    let (root_m, _, _) = make_pkg(&ops_miss);
    let _ = ops_miss.remove_file(&root_m.join("Display.NVCPL").join("nvcplui.exe"));
    let err = validate_nvcpl_required_files(&ops_miss, &root_m.join("Display.NVCPL"), &meta)
        .expect_err("empty nvcpl_required_files must still require nvcplui.exe");
    assert!(err.contains("nvcplui.exe"), "unexpected error: {err}");
}

#[test]
fn clean_install_preserves_inf_addreg_keys_while_removing_bloat() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\CoProcManager",
        "Keep",
        "1",
        RegView::Native64,
    )
    .unwrap();
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters\Global\DrsPath",
        "NVDRS_PATH",
        r"C:\ProgramData\NVIDIA Corporation\Drs",
        RegView::Native64,
    )
    .unwrap();
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvCplApi",
        "Api",
        "1",
        RegView::Native64,
    )
    .unwrap();
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry",
        "OptIn",
        "1",
        RegView::Native64,
    )
    .unwrap();
    ops.reg_set_string(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Installer2",
        "Old",
        "1",
        RegView::Native64,
    )
    .unwrap();

    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    opts.install_nvpi = false;
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("--clean should succeed");

    assert!(ops.reg_key_exists(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\CoProcManager",
        RegView::Native64
    ));
    assert!(ops.reg_key_exists(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters\Global\DrsPath",
        RegView::Native64
    ));
    assert!(ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\NvCplApi", RegView::Native64));
    assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\NvTelemetry", RegView::Native64));
    assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Installer2", RegView::Native64));
}

#[test]
fn upgrade_rollback_restarts_container_and_preserves_existing_physx_and_arp() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.running_services
        .borrow_mut()
        .insert("nvdisplay.containerlocalsystem".to_string());
    let existing_physx = ops
        .program_files_x86()
        .join("NVIDIA Corporation")
        .join("PhysX")
        .join("Common")
        .join("PhysXLoader.dll");
    ops.seed_file(&existing_physx, b"EXISTING_PHYSX");
    let official_arp = format!(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{}Display.Driver",
        meta.official_arp_prefix
    );
    ops.reg_set_string(&official_arp, "DisplayName", "NVIDIA Graphics Driver", RegView::Native64)
        .unwrap();

    // Seed package PhysX so Step 8 executes before Step 9 fails
    ops.seed_file(&root.join("PhysX").join("files").join("PhysXNew.dll"), b"NEW_PHX");
    ops.seed_file(
        &root.join("PhysX").join("physx_manifest.json"),
        br#"{"version":"9.26","copy_files":[{"source":"files\\PhysXNew.dll","target":"Common\\PhysXNew.dll"}],"registries":[]}"#,
    );

    // Force failure at Step 9 after PhysX step completed
    ops.remove_file(&root.join("Display.NVCPL").join("nvcpluir.dll")).unwrap();

    let mut opts = InstallOptions::default();
    opts.clean_install = false;
    opts.install_hdaudio = false;
    opts.install_nvpi = false;
    opts.install_physx = true;
    opts.install_nvcpl = true;

    let _ = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("missing NVCPL DLL should roll back");

    assert!(
        ops.is_service_running("NVDisplay.ContainerLocalSystem"),
        "NVDisplay.ContainerLocalSystem must be restarted after rollback"
    );
    assert!(
        ops.path_is_file(&existing_physx),
        "pre-existing PhysX must survive non-clean upgrade rollback"
    );
    assert!(
        ops.reg_key_exists(&official_arp, RegView::Native64),
        "official ARP entry must not be deleted before Step 10 succeeds"
    );
}

#[test]
fn confirm_display_install_accepts_mixed_branch_multi_gpu() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.active_nv_display.set(true);
    *ops.active_nv_versions.borrow_mut() = vec!["474.89".to_string(), meta.driver_version.clone()];

    let mut opts = InstallOptions::default();
    opts.clean_install = false;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    opts.install_nvpi = false;

    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("mixed-branch multi-GPU where one healthy NVIDIA GPU matches target version should succeed");
}

#[test]
fn clean_post_stage_physx_uninstall_ignores_pkg_root_manifest() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.seed_file(
        &root.join("PhysX").join("physx_manifest.json"),
        br#"{"version":"9.99","upgrade_codes":["{DEADBEEF-0000-0000-0000-000000000001}"],"copy_files":[],"registries":[]}"#,
    );
    let mut opts = InstallOptions::default();
    opts.clean_install = true;
    opts.install_physx = false;
    opts.install_hdaudio = false;
    opts.install_nvpi = false;

    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("--clean --no-physx should succeed");

    let trace = ops.trace.borrow().join("\n");
    assert!(
        !trace.contains("{DEADBEEF-0000-0000-0000-000000000001}"),
        "Step 6 cleanup must not read pkg_root PhysX manifest before wait_physx(): {trace}"
    );
}

#[test]
fn hdaudio_3010_defers_reboot_without_forcing_system_reboot() {
    let ops = VirtualOps::new_empty();
    let (root, meta, sys) = make_pkg(&ops);
    ops.seed_file(&root.join("HDAudio").join("nvhda.inf"), b"[Version]\n");
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.iter().any(|a| a.to_ascii_lowercase().ends_with("nvhda.inf")) {
                v.oem_infs.borrow_mut().insert("oem4.inf".to_string());
                return Ok((3010, "Published Name: oem4.inf\n".to_string(), false));
            }
            if args.contains(&"/add-driver") {
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                v.driver_store_dirs.borrow_mut().insert(
                    r"c:\windows\inf\oem99.inf".to_string(),
                    PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                );
                return Ok((0, "Published Name: oem99.inf\n".to_string(), false));
            }
        }
        Ok((0, String::new(), false))
    });

    let mut opts = InstallOptions::default();
    opts.clean_install = false;
    opts.install_hdaudio = true;
    opts.install_physx = false;
    opts.install_nvpi = false;

    let mut crt_msgs = Vec::new();
    let rep = run_install_with_ops(
        &ops,
        &root,
        &meta,
        &sys,
        &opts,
        |_, _| {},
        |s| crt_msgs.push(s.to_string()),
    )
    .expect("HDAudio 3010 must not abort install");

    assert!(
        !rep.reboot_required,
        "HDAudio 3010 alone must not force system reboot_required when display GPU is healthy"
    );
    assert!(
        crt_msgs.iter().any(|m| m == "HDA.OK[DEFER_REBOOT]"),
        "expected HDA.OK[DEFER_REBOOT] in CRT stream: {crt_msgs:?}"
    );
    assert!(
        rep.warnings.iter().any(|w| w.contains("nvhda.inf")),
        "expected deferred activation warning mentioning nvhda.inf: {:?}",
        rep.warnings
    );
}

#[test]
fn eac_compat_forces_pre_purge_swaps_cat_registers_whql_and_uninstalls_cleanly() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.driver_version = "621.47".to_string();
    meta.eac_whql_catalog_file = "nv_disp_whql_orig.cat".to_string();
    meta.eac_display_catalog_file = "nv_disp_eac.cat".to_string();
    let full_cat = root.join("Display.Driver").join(&meta.catalog_file);
    let eac_cat = root.join("FrankenDriver").join(&meta.eac_display_catalog_file);
    let whql_cat = root.join("FrankenDriver").join(&meta.eac_whql_catalog_file);
    ops.seed_file(&full_cat, b"FULL_CAT_BYTES");
    ops.seed_file(&eac_cat, b"EAC_CAT_BYTES");
    ops.seed_file(&whql_cat, b"ORIG_WHQL_CAT_BYTES");
    ops.seed_file(&root.join("Display.Driver").join("nv_dispi.inf"), b"[Version]\n");
    for f in &meta.display_verify_files {
        ops.seed_file(&ops.system_directory().join(f), b"verified");
    }
    // Simulate existing normal 621.47 installation (same version!) -> EAC mode must STILL pre-purge oem4.inf
    sys.current_driver_version = Some("621.47".to_string());
    sys.openfranken_installed_version = Some("621.47".to_string());
    ops.oem_infs.borrow_mut().insert("oem4.inf".to_string());
    ops.nv_display_oems.borrow_mut().push("oem4.inf".to_string());
    ops.nv_oem_infs.borrow_mut().push("oem4.inf".to_string());
    let saw_eac_cat_in_stage = std::rc::Rc::new(std::cell::Cell::new(false));
    let saw_flag = saw_eac_cat_in_stage.clone();
    let cat_key = full_cat.to_string_lossy().to_ascii_lowercase();
    let cat_key_hook = cat_key.clone();
    *ops.cmd_hook.borrow_mut() = Box::new(move |exe, args, v| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") {
            if args.contains(&"/add-driver") && !args.contains(&"/install") {
                if v.files.borrow().get(&cat_key_hook).map(|b| b.as_slice()) == Some(b"EAC_CAT_BYTES") {
                    saw_flag.set(true);
                }
                v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                v.driver_store_dirs.borrow_mut().insert(
                    r"c:\windows\inf\oem99.inf".to_string(),
                    PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                );
                return Ok((0, "Published Name: oem99.inf\n".to_string(), false));
            }
            if args.contains(&"/delete-driver") {
                if let Some(o) = args.get(1) {
                    v.oem_infs.borrow_mut().remove(*o);
                    v.nv_display_oems.borrow_mut().retain(|x| !x.eq_ignore_ascii_case(o));
                    v.nv_oem_infs.borrow_mut().retain(|x| !x.eq_ignore_ascii_case(o));
                }
                return Ok((0, String::new(), false));
            }
        }
        Ok((0, String::new(), false))
    });

    let mut opts = InstallOptions::default();
    opts.clean_install = false;
    opts.eac_compat = true;
    opts.install_hdaudio = false;
    opts.install_physx = false;
    opts.install_nvpi = false;

    let mut crt = Vec::new();
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |s| crt.push(s.to_string()))
        .expect("EAC install should succeed");

    assert!(saw_eac_cat_in_stage.get(), "pnputil stage must see swapped non-PE EAC catalog");
    assert_eq!(
        ops.files.borrow().get(&cat_key).map(|b| b.as_slice()),
        Some(b"FULL_CAT_BYTES".as_slice()),
        "RAII guard must restore original Display.Driver catalog after install"
    );
    assert!(ops.whql_catalogs.borrow().contains("ofd_whql_62147.cat"));
    assert_eq!(
        ops.reg_read_string(ARP_KEY_PATH, "EacWhqlCatalogName", RegView::Native64).as_deref(),
        Some("ofd_whql_62147.cat")
    );
    assert!(crt.iter().any(|m| m == "EAC.MODE=ON"));
    assert!(crt.iter().any(|m| m == "EAC.HINT:CLICK_INSTALL_ANYWAY"));
    assert!(!ops.oem_infs.borrow().contains("oem4.inf"), "prior full oem4.inf must be purged when switching to EAC mode");

    // Switching back to normal mode (eac_compat = false) removes old WHQL catalog and clears ARP value
    let mut normal_opts = opts.clone();
    normal_opts.eac_compat = false;
    let mut normal_sys = sys.clone();
    normal_sys.current_driver_version = Some("621.47".to_string());
    run_install_with_ops(&ops, &root, &meta, &normal_sys, &normal_opts, |_, _| {}, |_| {})
        .expect("switching EAC -> normal should succeed");
    assert!(!ops.whql_catalogs.borrow().contains("ofd_whql_62147.cat"));
    assert_eq!(ops.reg_read_string(ARP_KEY_PATH, "EacWhqlCatalogName", RegView::Native64), None);

    // Re-install EAC and verify uninstaller removes EacWhqlCatalogName from CatRoot
    run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect("re-install EAC should succeed");
    assert!(ops.whql_catalogs.borrow().contains("ofd_whql_62147.cat"));
    crate::uninstaller::run_uninstall_with_meta_ops(&ops, &meta, |_, _| {})
        .expect("uninstall should succeed");
    assert!(!ops.whql_catalogs.borrow().contains("ofd_whql_62147.cat"));
}

#[test]
fn eac_compat_stage_cancel_rolls_back_whql_catalog_and_restores_display_cat() {
    let ops = VirtualOps::new_empty();
    let (root, mut meta, mut sys) = make_pkg(&ops);
    meta.driver_version = "621.47".to_string();
    meta.eac_whql_catalog_file = "nv_disp_whql_orig.cat".to_string();
    meta.eac_display_catalog_file = "nv_disp_eac.cat".to_string();
    let full_cat = root.join("Display.Driver").join(&meta.catalog_file);
    ops.seed_file(&full_cat, b"FULL_CAT_BYTES");
    ops.seed_file(&root.join("FrankenDriver").join(&meta.eac_display_catalog_file), b"EAC_CAT_BYTES");
    ops.seed_file(&root.join("FrankenDriver").join(&meta.eac_whql_catalog_file), b"ORIG_WHQL_CAT_BYTES");
    sys.current_driver_version = Some("621.47".to_string());
    ops.oem_infs.borrow_mut().insert("oem4.inf".to_string());
    ops.nv_display_oems.borrow_mut().push("oem4.inf".to_string());
    // Simulate real rejection code (0xE000024B / non-zero) on red dialog cancel
    *ops.cmd_hook.borrow_mut() = Box::new(|exe, args, _| {
        if exe.to_string_lossy().to_ascii_lowercase().ends_with("pnputil.exe") && args.contains(&"/add-driver") {
            return Ok((-536870325, "0xE000024B cancelled".to_string(), false));
        }
        Ok((0, String::new(), false))
    });

    let mut opts = InstallOptions::default();
    opts.eac_compat = true;
    opts.install_hdaudio = false;
    opts.install_physx = false;
    opts.install_nvpi = false;

    let err = run_install_with_ops(&ops, &root, &meta, &sys, &opts, |_, _| {}, |_| {})
        .expect_err("declining stage must abort install");
    assert!(err.contains("pnputil"), "unexpected err: {err}");
    assert!(ops.whql_catalogs.borrow().is_empty(), "rollback must remove newly registered WHQL catalog");
    assert!(ops.oem_infs.borrow().contains("oem4.inf"), "prior driver must remain untouched on stage cancel");
    let cat_key = full_cat.to_string_lossy().to_ascii_lowercase();
    assert_eq!(
        ops.files.borrow().get(&cat_key).map(|b| b.as_slice()),
        Some(b"FULL_CAT_BYTES".as_slice()),
        "RAII guard must restore Display.Driver catalog after stage cancel"
    );
}
