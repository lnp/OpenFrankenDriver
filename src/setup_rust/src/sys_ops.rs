//! Abstraction layer for OS side-effects (Registry, SetupAPI, Processes, Services, Filesystem).
//! Enables `--dry-run` simulation and isolated unit tests of `installer` / `uninstaller` / `physx_manifest`.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::gpu::{self, PackageMeta};
use crate::shortcut;
use crate::win32::{self, RegView};

pub use ofd_core::constants::ARP_KEY_PATH;

/// Handle for a background child command (`Done` in `VirtualOps` / tests, `Live` thread on `LiveWin32Ops`).
pub enum BgCmd {
    Done(Result<(i32, String, bool), String>),
    Live(std::thread::JoinHandle<Result<(i32, String, bool), String>>),
}

impl BgCmd {
    pub fn wait(self) -> Result<(i32, String, bool), String> {
        match self {
            BgCmd::Done(res) => res,
            BgCmd::Live(handle) => handle
                .join()
                .map_err(|_| "background command thread panicked".to_string())?,
        }
    }
}

pub trait SystemOps {
    fn reg_key_exists(&self, full_path: &str, view: RegView) -> bool;
    fn reg_value_exists(&self, full_path: &str, value_name: &str, view: RegView) -> bool;
    fn reg_read_string(&self, full_path: &str, value_name: &str, view: RegView) -> Option<String>;
    fn reg_read_string_checked(&self, full_path: &str, value_name: &str, view: RegView) -> Result<Option<String>, i32>;
    fn reg_read_dword(&self, full_path: &str, value_name: &str, view: RegView) -> Option<u32>;
    fn reg_set_dword(&self, full_path: &str, value_name: &str, val: u32, view: RegView) -> Result<(), String>;
    fn reg_ensure_key(&self, full_path: &str, view: RegView) -> Result<(), String>;
    fn reg_set_string(&self, full_path: &str, value_name: &str, val: &str, view: RegView) -> Result<(), String>;
    fn reg_set_expand_string(&self, full_path: &str, value_name: &str, val: &str, view: RegView) -> Result<(), String>;
    fn reg_set_multi_sz(&self, full_path: &str, value_name: &str, items: &[&str], view: RegView) -> Result<(), String>;
    fn reg_delete_value(&self, full_path: &str, value_name: &str, view: RegView);
    fn reg_delete_tree(&self, full_path: &str, view: RegView);
    fn reg_enum_subkeys(&self, full_path: &str, view: RegView) -> Vec<String>;
    fn broadcast_env_change(&self);

    fn is_safe_mode(&self) -> bool;
    fn read_windows_diag_info(&self) -> (String, String, Option<u32>);
    fn run_hidden_timeout_with_ticks(
        &self,
        exe: &Path,
        args: &[&str],
        timeout_ms: u32,
        on_tick: &mut dyn FnMut(u64),
    ) -> Result<(i32, String, bool), String>;
    fn run_hidden_timeout(&self, exe: &Path, args: &[&str], timeout_ms: u32) -> Result<(i32, String, bool), String> {
        self.run_hidden_timeout_with_ticks(exe, args, timeout_ms, &mut |_| {})
    }
    fn spawn_hidden_timeout(&self, exe: &Path, args: &[&str], timeout_ms: u32) -> BgCmd {
        BgCmd::Done(self.run_hidden_timeout(exe, args, timeout_ms))
    }
    fn terminate_processes_by_name(&self, exe_name: &str);
    fn terminate_processes_by_names(&self, exe_names: &[&str]) {
        for exe_name in exe_names {
            self.terminate_processes_by_name(exe_name);
        }
    }
    fn stop_service(&self, service_name: &str, timeout_ms: u64);
    fn start_service(&self, service_name: &str, timeout_ms: u64) -> bool;
    fn is_service_running(&self, service_name: &str) -> bool;
    fn delete_service(&self, service_name: &str) -> bool;

    fn check_nvidia_gpu_devnode_status(&self) -> Vec<(String, u32, u32)>;
    fn enum_pci_nvidia_devices(&self, present_only: bool) -> Vec<win32::EnumDevice>;
    fn active_nvidia_display_state(&self) -> (bool, Vec<String>);
    fn check_and_fix_msi_interrupt_mode(&self) -> bool;
    fn remove_phantom_nvidia_devices(&self) -> usize;
    fn remove_dangling_root_devices(&self, prefixes: &[&str]) -> usize;
    fn resolve_driver_store_location(&self, inf_path: &str) -> Option<PathBuf>;
    fn resolve_driver_store_inf_path(&self, inf_path: &str) -> Option<PathBuf>;
    fn uninstall_msi_by_upgrade_codes(&self, codes: &[&str]) -> bool;
    fn verify_package_cert(&self, cer: &Path, catalog: &Path) -> Result<Option<String>, String>;
    /// Import X.509 cert into a LocalMachine certificate store; returns `Ok(true)` iff newly added (not pre-existing).
    fn import_cert_to_store(&self, store: &str, cer: &Path, thumbprint: Option<&str>) -> Result<bool, String>;
    /// Delete certificate(s) matching `thumbprint` from a LocalMachine certificate store.
    fn delete_cert_from_store(&self, store: &str, thumbprint: &str) -> Result<(), String>;
    /// Register a Microsoft WHQL catalog into `CatRoot` under `base_name`, returning the installed basename.
    fn register_whql_catalog(&self, cat_path: &Path, base_name: &str) -> Result<String, String>;
    /// Remove a previously registered catalog basename from `CatRoot`.
    fn remove_whql_catalog(&self, cat_file_name: &str) -> Result<(), String>;

    fn select_display_inf(
        &self,
        display_dir: &Path,
        hwids: &[String],
        mutant_hwids: &[String],
        primary_inf: &str,
        catalog_file: &str,
        bypass_markers: &[String],
    ) -> PathBuf;
    fn snapshot_oem_infs(&self, windows_inf_dir: &Path) -> BTreeSet<String>;
    fn find_nvidia_oem_infs(&self, windows_inf_dir: &Path, markers: &[String]) -> Vec<String>;
    fn find_nvidia_display_oem_infs(&self, windows_inf_dir: &Path, markers: &[String]) -> Vec<String>;

    fn sh_folder_path(&self, csidl: i32) -> Option<PathBuf>;
    fn program_files_64(&self) -> PathBuf;
    fn program_files_x86(&self) -> PathBuf;
    fn program_data_dir(&self) -> PathBuf;
    fn system_directory(&self) -> PathBuf;
    fn syswow_directory(&self) -> PathBuf;
    fn windows_inf_dir(&self) -> PathBuf;
    fn temp_dir(&self) -> PathBuf;
    fn current_exe_path(&self) -> Option<PathBuf>;

    fn path_is_file(&self, p: &Path) -> bool;
    fn path_is_dir(&self, p: &Path) -> bool;
    fn create_dir_all(&self, p: &Path) -> Result<(), String>;
    fn copy_file(&self, src: &Path, dst: &Path) -> Result<u64, String>;
    fn read_bytes(&self, p: &Path) -> Result<Vec<u8>, String>;
    fn read_to_string(&self, p: &Path) -> Result<String, String>;
    fn remove_file(&self, p: &Path) -> Result<(), String>;
    fn remove_dir(&self, p: &Path) -> Result<(), String>;
    fn remove_dir_all(&self, p: &Path) -> Result<(), String>;
    fn list_dir_paths(&self, p: &Path) -> Vec<PathBuf>;
    fn dir_entries_mtime(&self, p: &Path) -> Vec<(PathBuf, std::time::SystemTime)>;

    fn create_shortcut(&self, lnk: &Path, target: &Path, work: &Path, icon: &Path, desc: &str) -> Result<(), String>;
    fn remove_matching_shortcuts(&self, dir: &Path);
    fn remove_nvcpl_shortcuts(&self, dir: &Path);
    fn sh_notify_assoc_changed(&self);
    fn log_line(&self, msg: &str);
    fn log_file_path(&self) -> PathBuf;
    fn pid(&self) -> u32;
}

pub struct LiveWin32Ops;

impl SystemOps for LiveWin32Ops {
    fn reg_key_exists(&self, full_path: &str, view: RegView) -> bool {
        win32::reg_key_exists(full_path, view)
    }
    fn reg_value_exists(&self, full_path: &str, value_name: &str, view: RegView) -> bool {
        win32::reg_value_exists(full_path, value_name, view)
    }
    fn reg_read_string(&self, full_path: &str, value_name: &str, view: RegView) -> Option<String> {
        win32::reg_read_string(full_path, value_name, view)
    }
    fn reg_read_string_checked(&self, full_path: &str, value_name: &str, view: RegView) -> Result<Option<String>, i32> {
        win32::reg_read_string_checked(full_path, value_name, view)
    }
    fn reg_read_dword(&self, full_path: &str, value_name: &str, view: RegView) -> Option<u32> {
        win32::reg_read_dword(full_path, value_name, view)
    }
    fn reg_set_dword(&self, full_path: &str, value_name: &str, val: u32, view: RegView) -> Result<(), String> {
        win32::reg_set_dword(full_path, value_name, val, view)
    }
    fn reg_ensure_key(&self, full_path: &str, view: RegView) -> Result<(), String> {
        win32::reg_ensure_key(full_path, view)
    }
    fn reg_set_string(&self, full_path: &str, value_name: &str, val: &str, view: RegView) -> Result<(), String> {
        win32::reg_set_string(full_path, value_name, val, view)
    }
    fn reg_set_expand_string(&self, full_path: &str, value_name: &str, val: &str, view: RegView) -> Result<(), String> {
        win32::reg_set_expand_string(full_path, value_name, val, view)
    }
    fn reg_set_multi_sz(&self, full_path: &str, value_name: &str, items: &[&str], view: RegView) -> Result<(), String> {
        win32::reg_set_multi_sz(full_path, value_name, items, view)
    }
    fn reg_delete_value(&self, full_path: &str, value_name: &str, view: RegView) {
        win32::reg_delete_value(full_path, value_name, view);
    }
    fn reg_delete_tree(&self, full_path: &str, view: RegView) {
        win32::reg_delete_tree(full_path, view);
    }
    fn reg_enum_subkeys(&self, full_path: &str, view: RegView) -> Vec<String> {
        win32::reg_enum_subkeys(full_path, view)
    }
    fn broadcast_env_change(&self) {
        win32::broadcast_env_change();
    }

    fn is_safe_mode(&self) -> bool {
        win32::is_safe_mode()
    }
    fn read_windows_diag_info(&self) -> (String, String, Option<u32>) {
        win32::read_windows_diag_info()
    }
    fn run_hidden_timeout_with_ticks(
        &self,
        exe: &Path,
        args: &[&str],
        timeout_ms: u32,
        on_tick: &mut dyn FnMut(u64),
    ) -> Result<(i32, String, bool), String> {
        win32::run_hidden_timeout_with_ticks(exe, args, timeout_ms, on_tick)
    }
    fn spawn_hidden_timeout(&self, exe: &Path, args: &[&str], timeout_ms: u32) -> BgCmd {
        let exe_owned = exe.to_path_buf();
        let args_owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        BgCmd::Live(std::thread::spawn(move || {
            let arg_refs: Vec<&str> = args_owned.iter().map(String::as_str).collect();
            win32::run_hidden_timeout_with_ticks(&exe_owned, &arg_refs, timeout_ms, &mut |_| {})
        }))
    }
    fn terminate_processes_by_name(&self, exe_name: &str) {
        win32::terminate_processes_by_name(exe_name);
    }
    fn terminate_processes_by_names(&self, exe_names: &[&str]) {
        win32::terminate_processes_by_names(exe_names);
    }
    fn stop_service(&self, service_name: &str, timeout_ms: u64) {
        win32::stop_service(service_name, timeout_ms);
    }
    fn start_service(&self, service_name: &str, timeout_ms: u64) -> bool {
        win32::start_service(service_name, timeout_ms)
    }
    fn is_service_running(&self, service_name: &str) -> bool {
        win32::is_service_running(service_name)
    }
    fn delete_service(&self, service_name: &str) -> bool {
        win32::delete_service(service_name)
    }

    fn check_nvidia_gpu_devnode_status(&self) -> Vec<(String, u32, u32)> {
        win32::check_nvidia_gpu_devnode_status()
    }
    fn active_nvidia_display_state(&self) -> (bool, Vec<String>) {
        win32::active_nvidia_display_state()
    }
    fn check_and_fix_msi_interrupt_mode(&self) -> bool {
        win32::check_and_fix_msi_interrupt_mode()
    }
    fn remove_phantom_nvidia_devices(&self) -> usize {
        win32::remove_phantom_nvidia_devices()
    }
    fn remove_dangling_root_devices(&self, prefixes: &[&str]) -> usize {
        win32::remove_dangling_root_devices(prefixes)
    }
    fn resolve_driver_store_location(&self, inf_path: &str) -> Option<PathBuf> {
        win32::resolve_driver_store_location(inf_path)
    }
    fn resolve_driver_store_inf_path(&self, inf_path: &str) -> Option<PathBuf> {
        win32::resolve_driver_store_inf_path(inf_path)
    }
    fn uninstall_msi_by_upgrade_codes(&self, codes: &[&str]) -> bool {
        win32::uninstall_msi_by_upgrade_codes(codes)
    }
    fn verify_package_cert(&self, cer: &Path, catalog: &Path) -> Result<Option<String>, String> {
        win32::verify_package_cer_and_thumbprint(cer, catalog)
    }
    fn import_cert_to_store(&self, store: &str, cer: &Path, thumbprint: Option<&str>) -> Result<bool, String> {
        win32::import_cert_to_machine_store(store, cer, thumbprint)
    }
    fn delete_cert_from_store(&self, store: &str, thumbprint: &str) -> Result<(), String> {
        let _ = win32::delete_cert_from_machine_store(store, thumbprint)?;
        Ok(())
    }
    fn register_whql_catalog(&self, cat_path: &Path, base_name: &str) -> Result<String, String> {
        win32::register_whql_catalog(cat_path, base_name)
    }
    fn remove_whql_catalog(&self, cat_file_name: &str) -> Result<(), String> {
        win32::remove_whql_catalog(cat_file_name)
    }

    fn enum_pci_nvidia_devices(&self, present_only: bool) -> Vec<win32::EnumDevice> {
        win32::enum_pci_nvidia_devices(present_only)
    }
    fn select_display_inf(
        &self,
        display_dir: &Path,
        hwids: &[String],
        mutant_hwids: &[String],
        primary_inf: &str,
        catalog_file: &str,
        bypass_markers: &[String],
    ) -> PathBuf {
        gpu::select_display_inf_with_ops(self, display_dir, hwids, mutant_hwids, primary_inf, catalog_file, bypass_markers)
    }
    fn snapshot_oem_infs(&self, windows_inf_dir: &Path) -> BTreeSet<String> {
        gpu::snapshot_oem_infs(windows_inf_dir)
    }
    fn find_nvidia_oem_infs(&self, windows_inf_dir: &Path, markers: &[String]) -> Vec<String> {
        gpu::find_nvidia_oem_infs(windows_inf_dir, markers)
    }
    fn find_nvidia_display_oem_infs(&self, windows_inf_dir: &Path, markers: &[String]) -> Vec<String> {
        gpu::find_nvidia_display_oem_infs(windows_inf_dir, markers)
    }

    fn sh_folder_path(&self, csidl: i32) -> Option<PathBuf> {
        win32::sh_folder_path(csidl)
    }
    fn program_files_64(&self) -> PathBuf {
        win32::program_files_64()
    }
    fn program_files_x86(&self) -> PathBuf {
        win32::program_files_x86()
    }
    fn program_data_dir(&self) -> PathBuf {
        win32::program_data_dir()
    }
    fn system_directory(&self) -> PathBuf {
        win32::system_directory()
    }
    fn syswow_directory(&self) -> PathBuf {
        win32::syswow_directory()
    }
    fn windows_inf_dir(&self) -> PathBuf {
        PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())).join("INF")
    }
    fn temp_dir(&self) -> PathBuf {
        std::env::temp_dir()
    }
    fn current_exe_path(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()
    }

    fn path_is_file(&self, p: &Path) -> bool {
        p.is_file()
    }
    fn path_is_dir(&self, p: &Path) -> bool {
        p.is_dir()
    }
    fn create_dir_all(&self, p: &Path) -> Result<(), String> {
        fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn copy_file(&self, src: &Path, dst: &Path) -> Result<u64, String> {
        if let Ok(meta) = fs::metadata(dst) {
            let mut perms = meta.permissions();
            if perms.readonly() {
                perms.set_readonly(false);
                let _ = fs::set_permissions(dst, perms);
            }
        }
        ofd_core::retry::retry_io(|| fs::copy(src, dst))
            .map_err(|e| format!("{} -> {}: {e}", src.display(), dst.display()))
    }
    fn read_bytes(&self, p: &Path) -> Result<Vec<u8>, String> {
        fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn read_to_string(&self, p: &Path) -> Result<String, String> {
        fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn remove_file(&self, p: &Path) -> Result<(), String> {
        ofd_core::fs_win::remove_file_clearing_readonly(p).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn remove_dir(&self, p: &Path) -> Result<(), String> {
        ofd_core::retry::retry_io(|| fs::remove_dir(p)).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn remove_dir_all(&self, p: &Path) -> Result<(), String> {
        ofd_core::fs_win::remove_dir_all_clearing_readonly(p).map_err(|e| format!("{}: {e}", p.display()))
    }
    fn list_dir_paths(&self, p: &Path) -> Vec<PathBuf> {
        fs::read_dir(p)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    }
    fn dir_entries_mtime(&self, p: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
        fs::read_dir(p)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let mt = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                (e.path(), mt)
            })
            .collect()
    }

    fn create_shortcut(&self, lnk: &Path, target: &Path, work: &Path, icon: &Path, desc: &str) -> Result<(), String> {
        shortcut::create_shortcut(lnk, target, work, icon, desc)
    }
    fn remove_matching_shortcuts(&self, dir: &Path) {
        shortcut::remove_matching_shortcuts(dir);
    }
    fn remove_nvcpl_shortcuts(&self, dir: &Path) {
        shortcut::remove_nvcpl_shortcuts(dir);
    }
    fn sh_notify_assoc_changed(&self) {
        win32::sh_notify_assoc_changed();
    }
    fn log_line(&self, msg: &str) {
        win32::log_line(msg);
    }
    fn log_file_path(&self) -> PathBuf {
        win32::log_file_path()
    }
    fn pid(&self) -> u32 {
        std::process::id()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegVal {
    Dword(u32),
    Str(String),
    Expand(String),
    Multi(Vec<String>),
}

fn norm_path(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase()
}

fn reg_view_tag(v: RegView) -> &'static str {
    match v {
        RegView::Native64 => "64",
        RegView::Wow32 => "32",
    }
}

/// Virtual SystemOps used for `--dry-run` simulation and `#[cfg(test)]` installer/uninstaller tests.
pub struct VirtualOps {
    pub read_through_root: Option<PathBuf>,
    pub safe_mode: bool,
    pub diag_info: (String, String, Option<u32>),
    pub reg: RefCell<BTreeMap<(String, String, &'static str), RegVal>>,
    pub ensured_keys: RefCell<BTreeSet<(String, &'static str)>>,
    pub files: RefCell<BTreeMap<String, Vec<u8>>>,
    pub dirs: RefCell<BTreeSet<String>>,
    pub removed_read_through: RefCell<BTreeSet<String>>,
    pub devnodes: RefCell<Vec<(String, u32, u32)>>,
    pub pci_devices: RefCell<Vec<win32::EnumDevice>>,
    pub active_nv_display: Cell<bool>,
    pub active_nv_version: RefCell<Option<String>>,
    pub active_nv_versions: RefCell<Vec<String>>,
    pub oem_infs: RefCell<BTreeSet<String>>,
    pub nv_oem_infs: RefCell<Vec<String>>,
    pub nv_display_oems: RefCell<Vec<String>>,
    pub driver_store_dirs: RefCell<BTreeMap<String, PathBuf>>,
    pub driver_store_infs: RefCell<BTreeMap<String, PathBuf>>,
    pub msi_interrupt_reboot: Cell<bool>,
    pub running_services: RefCell<BTreeSet<String>>,
    pub start_service_fail: Cell<bool>,
    pub cert_stores: RefCell<BTreeSet<(String, String)>>,
    pub cert_preexisting: Cell<bool>,
    pub cert_fail_store: RefCell<Option<(String, String)>>,
    pub whql_catalogs: RefCell<BTreeSet<String>>,
    pub trace: RefCell<Vec<String>>,
    pub cmd_hook: RefCell<Box<dyn FnMut(&Path, &[&str], &VirtualOps) -> Result<(i32, String, bool), String>>>,
    pub cur_exe: PathBuf,
}

impl VirtualOps {
    pub fn new_empty() -> Self {
        let mut dirs = BTreeSet::new();
        for d in [
            r"c:\windows\system32",
            r"c:\windows\syswow64",
            r"c:\windows\inf",
            r"c:\program files",
            r"c:\program files (x86)",
            r"c:\programdata",
            r"c:\temp",
            r"c:\users\default\appdata\local",
            r"c:\users\default\appdata\roaming",
        ] {
            dirs.insert(d.to_string());
        }
        let mut files = BTreeMap::new();
        for tool in [
            r"c:\windows\system32\pnputil.exe",
            r"c:\windows\system32\windowspowershell\v1.0\powershell.exe",
        ] {
            files.insert(tool.to_string(), b"MZ".to_vec());
        }
        Self {
            read_through_root: None,
            safe_mode: false,
            diag_info: ("26300.1".to_string(), "26H2".to_string(), Some(0)),
            reg: RefCell::new(BTreeMap::new()),
            ensured_keys: RefCell::new(BTreeSet::new()),
            files: RefCell::new(files),
            dirs: RefCell::new(dirs),
            removed_read_through: RefCell::new(BTreeSet::new()),
            devnodes: RefCell::new(vec![(r"PCI\VEN_10DE&DEV_249D\1".to_string(), 0x0180_200A, 0)]),
            pci_devices: RefCell::new(Vec::new()),
            active_nv_display: Cell::new(true),
            active_nv_version: RefCell::new(None),
            active_nv_versions: RefCell::new(Vec::new()),
            oem_infs: RefCell::new(BTreeSet::new()),
            nv_oem_infs: RefCell::new(Vec::new()),
            nv_display_oems: RefCell::new(Vec::new()),
            driver_store_dirs: RefCell::new(BTreeMap::new()),
            driver_store_infs: RefCell::new(BTreeMap::new()),
            msi_interrupt_reboot: Cell::new(false),
            running_services: RefCell::new(BTreeSet::new()),
            start_service_fail: Cell::new(false),
            cert_stores: RefCell::new(BTreeSet::new()),
            cert_preexisting: Cell::new(true),
            cert_fail_store: RefCell::new(None),
            whql_catalogs: RefCell::new(BTreeSet::new()),
            trace: RefCell::new(Vec::new()),
            cmd_hook: RefCell::new(Box::new(|exe, args, v| {
                let exe_l = exe.to_string_lossy().to_ascii_lowercase();
                if exe_l.ends_with("pnputil.exe") && args.iter().any(|a| *a == "/add-driver") {
                    let is_install = args.iter().any(|a| *a == "/install");
                    let is_display_inf = args.iter().any(|a| a.to_ascii_lowercase().contains("nv_disp"));
                    if is_install {
                        v.seed_file(Path::new(r"C:\Windows\System32\nvinfo.pb"), b"pb");
                        v.seed_file(Path::new(r"C:\Windows\System32\nvapi64.dll"), b"dll");
                    }
                    if !is_install || (is_display_inf && !v.oem_infs.borrow().contains("oem99.inf")) {
                        v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                        if !v.nv_display_oems.borrow().iter().any(|o| o.eq_ignore_ascii_case("oem99.inf")) {
                            v.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
                        }
                        if !v.nv_oem_infs.borrow().iter().any(|o| o.eq_ignore_ascii_case("oem99.inf")) {
                            v.nv_oem_infs.borrow_mut().push("oem99.inf".to_string());
                        }
                        v.driver_store_dirs.borrow_mut().insert(
                            r"c:\windows\inf\oem99.inf".to_string(),
                            PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                        );
                        return Ok((0, "Published Name: oem99.inf".to_string(), false));
                    }
                }
                Ok((0, String::new(), false))
            })),
            cur_exe: PathBuf::from(r"C:\Temp\setup.exe"),
        }
    }

    pub fn for_dry_run(pkg_root: &Path, meta: &PackageMeta) -> Self {
        let mut ops = Self::new_empty();
        ops.read_through_root = Some(pkg_root.to_path_buf());
        let (_b, _d, sb) = win32::read_windows_diag_info();
        ops.safe_mode = win32::is_safe_mode();
        ops.diag_info = (_b, _d, sb);
        ops.cur_exe = pkg_root.join("setup.exe");
        ops.seed_file(&ops.cur_exe.clone(), b"MZ");
        let meta_p = pkg_root.join("Showcase").join("package_meta.json");
        if !meta_p.is_file() {
            ops.seed_file(
                &meta_p,
                format!(r#"{{"driver_version":"{}"}}"#, meta.driver_version).as_bytes(),
            );
        }
        let verify_files = if meta.display_verify_files.is_empty() {
            vec!["nvinfo.pb".to_string(), "nvapi64.dll".to_string()]
        } else {
            meta.display_verify_files.clone()
        };
        let sys_dir = ops.system_directory();
        *ops.cmd_hook.borrow_mut() = Box::new(move |exe, args, v| {
            let exe_l = exe.to_string_lossy().to_ascii_lowercase();
            if exe_l.ends_with("pnputil.exe") && args.iter().any(|a| *a == "/add-driver") {
                let is_install = args.iter().any(|a| *a == "/install");
                let is_display_inf = args.iter().any(|a| a.to_ascii_lowercase().contains("nv_disp"));
                if is_install {
                    for f in &verify_files {
                        v.seed_file(&sys_dir.join(f), b"verified");
                    }
                }
                if !is_install || (is_display_inf && !v.oem_infs.borrow().contains("oem99.inf")) {
                    v.oem_infs.borrow_mut().insert("oem99.inf".to_string());
                    if !v.nv_display_oems.borrow().iter().any(|o| o.eq_ignore_ascii_case("oem99.inf")) {
                        v.nv_display_oems.borrow_mut().push("oem99.inf".to_string());
                    }
                    if !v.nv_oem_infs.borrow().iter().any(|o| o.eq_ignore_ascii_case("oem99.inf")) {
                        v.nv_oem_infs.borrow_mut().push("oem99.inf".to_string());
                    }
                    v.driver_store_dirs.borrow_mut().insert(
                        r"c:\windows\inf\oem99.inf".to_string(),
                        PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository\nv_dispi.inf_amd64_sim"),
                    );
                    return Ok((0, "Published Name: oem99.inf".to_string(), false));
                }
            }
            Ok((0, String::new(), false))
        });
        ops
    }

    pub fn seed_file(&self, p: &Path, data: &[u8]) {
        let key = norm_path(p);
        self.removed_read_through.borrow_mut().remove(&key);
        if let Some(parent) = p.parent() {
            self.seed_dir(parent);
        }
        self.files.borrow_mut().insert(key, data.to_vec());
    }

    pub fn seed_dir(&self, p: &Path) {
        let mut cur = Some(p);
        while let Some(d) = cur {
            let np = norm_path(d);
            if np.is_empty() || np.ends_with(':') {
                break;
            }
            if self.removed_read_through.borrow_mut().remove(&np) && self.is_under_read_through(d) {
                if let Ok(rd) = fs::read_dir(d) {
                    let mut rem = self.removed_read_through.borrow_mut();
                    for ent in rd.flatten() {
                        rem.insert(norm_path(&ent.path()));
                    }
                }
            }
            self.dirs.borrow_mut().insert(np);
            cur = d.parent();
        }
    }

    fn is_under_read_through(&self, p: &Path) -> bool {
        let Some(ref root) = self.read_through_root else {
            return false;
        };
        let np = norm_path(p);
        let nr = norm_path(root);
        np == nr || np.starts_with(&format!("{nr}\\"))
    }
}

impl SystemOps for VirtualOps {
    fn reg_key_exists(&self, full_path: &str, view: RegView) -> bool {
        let kp = full_path.to_ascii_lowercase();
        let vw = reg_view_tag(view);
        self.ensured_keys
            .borrow()
            .iter()
            .any(|(k, v)| *v == vw && (*k == kp || k.starts_with(&format!("{kp}\\"))))
            || self
                .reg
                .borrow()
                .keys()
                .any(|(k, _, v)| *v == vw && (*k == kp || k.starts_with(&format!("{kp}\\"))))
    }
    fn reg_value_exists(&self, full_path: &str, value_name: &str, view: RegView) -> bool {
        self.reg
            .borrow()
            .contains_key(&(full_path.to_ascii_lowercase(), value_name.to_ascii_lowercase(), reg_view_tag(view)))
    }
    fn reg_read_string(&self, full_path: &str, value_name: &str, view: RegView) -> Option<String> {
        match self.reg.borrow().get(&(
            full_path.to_ascii_lowercase(),
            value_name.to_ascii_lowercase(),
            reg_view_tag(view),
        )) {
            Some(RegVal::Str(s)) | Some(RegVal::Expand(s)) => Some(s.clone()),
            _ => None,
        }
    }
    fn reg_read_string_checked(&self, full_path: &str, value_name: &str, view: RegView) -> Result<Option<String>, i32> {
        Ok(self.reg_read_string(full_path, value_name, view))
    }
    fn reg_read_dword(&self, full_path: &str, value_name: &str, view: RegView) -> Option<u32> {
        match self.reg.borrow().get(&(
            full_path.to_ascii_lowercase(),
            value_name.to_ascii_lowercase(),
            reg_view_tag(view),
        )) {
            Some(RegVal::Dword(d)) => Some(*d),
            _ => None,
        }
    }
    fn reg_set_dword(&self, full_path: &str, value_name: &str, val: u32, view: RegView) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("REG_SET_DWORD[{}] {}\\{} = {}", reg_view_tag(view), full_path, value_name, val));
        self.reg.borrow_mut().insert(
            (full_path.to_ascii_lowercase(), value_name.to_ascii_lowercase(), reg_view_tag(view)),
            RegVal::Dword(val),
        );
        Ok(())
    }
    fn reg_ensure_key(&self, full_path: &str, view: RegView) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("REG_ENSURE[{}] {}", reg_view_tag(view), full_path));
        self.ensured_keys
            .borrow_mut()
            .insert((full_path.to_ascii_lowercase(), reg_view_tag(view)));
        Ok(())
    }
    fn reg_set_string(&self, full_path: &str, value_name: &str, val: &str, view: RegView) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("REG_SET_SZ[{}] {}\\{} = {}", reg_view_tag(view), full_path, value_name, val));
        self.reg.borrow_mut().insert(
            (full_path.to_ascii_lowercase(), value_name.to_ascii_lowercase(), reg_view_tag(view)),
            RegVal::Str(val.to_string()),
        );
        Ok(())
    }
    fn reg_set_expand_string(&self, full_path: &str, value_name: &str, val: &str, view: RegView) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("REG_SET_EXPAND[{}] {}\\{} = {}", reg_view_tag(view), full_path, value_name, val));
        self.reg.borrow_mut().insert(
            (full_path.to_ascii_lowercase(), value_name.to_ascii_lowercase(), reg_view_tag(view)),
            RegVal::Expand(val.to_string()),
        );
        Ok(())
    }
    fn reg_set_multi_sz(&self, full_path: &str, value_name: &str, items: &[&str], view: RegView) -> Result<(), String> {
        let vec_s: Vec<String> = items.iter().map(|s| (*s).to_string()).collect();
        self.trace.borrow_mut().push(format!("REG_SET_MULTI[{}] {}\\{} = {:?}", reg_view_tag(view), full_path, value_name, vec_s));
        self.reg.borrow_mut().insert(
            (full_path.to_ascii_lowercase(), value_name.to_ascii_lowercase(), reg_view_tag(view)),
            RegVal::Multi(vec_s),
        );
        Ok(())
    }
    fn reg_delete_value(&self, full_path: &str, value_name: &str, view: RegView) {
        self.trace.borrow_mut().push(format!("REG_DEL_VAL[{}] {}\\{}", reg_view_tag(view), full_path, value_name));
        self.reg.borrow_mut().remove(&(
            full_path.to_ascii_lowercase(),
            value_name.to_ascii_lowercase(),
            reg_view_tag(view),
        ));
    }
    fn reg_delete_tree(&self, full_path: &str, view: RegView) {
        self.trace.borrow_mut().push(format!("REG_DEL_TREE[{}] {}", reg_view_tag(view), full_path));
        let prefix = full_path.to_ascii_lowercase();
        let pref = format!("{prefix}\\");
        let vw = reg_view_tag(view);
        self.reg.borrow_mut().retain(|(k, _, v), _| {
            !(*v == vw && (*k == prefix || k.starts_with(&pref)))
        });
        self.ensured_keys.borrow_mut().retain(|(k, v)| {
            !(*v == vw && (*k == prefix || k.starts_with(&pref)))
        });
    }
    fn reg_enum_subkeys(&self, full_path: &str, view: RegView) -> Vec<String> {
        let prefix = format!("{}\\", full_path.to_ascii_lowercase());
        let vw = reg_view_tag(view);
        let mut out = BTreeSet::new();
        for (k, _, v) in self.reg.borrow().keys() {
            if *v == vw && k.starts_with(&prefix) {
                if let Some(sub) = k[prefix.len()..].split('\\').next() {
                    if !sub.is_empty() {
                        out.insert(sub.to_string());
                    }
                }
            }
        }
        for (k, v) in self.ensured_keys.borrow().iter() {
            if *v == vw && k.starts_with(&prefix) {
                if let Some(sub) = k[prefix.len()..].split('\\').next() {
                    if !sub.is_empty() {
                        out.insert(sub.to_string());
                    }
                }
            }
        }
        out.into_iter().collect()
    }
    fn broadcast_env_change(&self) {
        self.trace.borrow_mut().push("BROADCAST_ENV_CHANGE".to_string());
    }

    fn is_safe_mode(&self) -> bool {
        self.safe_mode
    }
    fn read_windows_diag_info(&self) -> (String, String, Option<u32>) {
        self.diag_info.clone()
    }
    fn run_hidden_timeout_with_ticks(
        &self,
        exe: &Path,
        args: &[&str],
        _timeout_ms: u32,
        _on_tick: &mut dyn FnMut(u64),
    ) -> Result<(i32, String, bool), String> {
        self.trace.borrow_mut().push(format!("RUN {} {:?}", exe.display(), args));
        let mut hook = self.cmd_hook.borrow_mut();
        hook(exe, args, self)
    }
    fn terminate_processes_by_name(&self, exe_name: &str) {
        self.trace.borrow_mut().push(format!("KILL_PROC {exe_name}"));
    }
    fn stop_service(&self, service_name: &str, _timeout_ms: u64) {
        self.running_services.borrow_mut().remove(&service_name.to_ascii_lowercase());
        self.trace.borrow_mut().push(format!("SVC_STOP {service_name}"));
    }
    fn start_service(&self, service_name: &str, _timeout_ms: u64) -> bool {
        self.trace.borrow_mut().push(format!("SVC_START {service_name}"));
        if self.start_service_fail.get() {
            return false;
        }
        self.running_services.borrow_mut().insert(service_name.to_ascii_lowercase());
        true
    }
    fn is_service_running(&self, service_name: &str) -> bool {
        self.running_services.borrow().contains(&service_name.to_ascii_lowercase())
    }
    fn delete_service(&self, service_name: &str) -> bool {
        self.running_services.borrow_mut().remove(&service_name.to_ascii_lowercase());
        self.trace.borrow_mut().push(format!("SVC_DEL {service_name}"));
        true
    }

    fn check_nvidia_gpu_devnode_status(&self) -> Vec<(String, u32, u32)> {
        self.devnodes.borrow().clone()
    }
    fn enum_pci_nvidia_devices(&self, _present_only: bool) -> Vec<win32::EnumDevice> {
        self.pci_devices.borrow().clone()
    }
    fn active_nvidia_display_state(&self) -> (bool, Vec<String>) {
        let vers = self.active_nv_versions.borrow();
        if !vers.is_empty() {
            (self.active_nv_display.get(), vers.clone())
        } else {
            (
                self.active_nv_display.get(),
                self.active_nv_version.borrow().iter().cloned().collect(),
            )
        }
    }
    fn check_and_fix_msi_interrupt_mode(&self) -> bool {
        self.trace.borrow_mut().push("MSI_CHECK_FIX".to_string());
        self.msi_interrupt_reboot.get()
    }
    fn remove_phantom_nvidia_devices(&self) -> usize {
        self.trace.borrow_mut().push("RM_PHANTOMS".to_string());
        0
    }
    fn remove_dangling_root_devices(&self, prefixes: &[&str]) -> usize {
        self.trace.borrow_mut().push(format!("RM_ROOT_DEVS {:?}", prefixes));
        0
    }
    fn resolve_driver_store_location(&self, inf_path: &str) -> Option<PathBuf> {
        self.driver_store_dirs.borrow().get(&inf_path.to_ascii_lowercase()).cloned()
    }
    fn resolve_driver_store_inf_path(&self, inf_path: &str) -> Option<PathBuf> {
        self.driver_store_infs.borrow().get(&inf_path.to_ascii_lowercase()).cloned()
    }
    fn uninstall_msi_by_upgrade_codes(&self, codes: &[&str]) -> bool {
        self.trace.borrow_mut().push(format!("UNINSTALL_MSI {:?}", codes));
        false
    }
    fn verify_package_cert(&self, cer: &Path, _catalog: &Path) -> Result<Option<String>, String> {
        if self.path_is_file(cer) {
            Ok(Some("0000000000000000000000000000000000000000".to_string()))
        } else {
            Err(format!("Certificate not found: {}", cer.display()))
        }
    }
    fn import_cert_to_store(&self, store: &str, cer: &Path, thumbprint: Option<&str>) -> Result<bool, String> {
        self.trace.borrow_mut().push(format!("CERT_ADD {store} {}", cer.display()));
        if let Some((fail_store, err)) = self.cert_fail_store.borrow().as_ref() {
            if fail_store.eq_ignore_ascii_case(store) {
                return Err(err.clone());
            }
        }
        let store_lc = store.to_ascii_lowercase();
        let thumb = thumbprint.unwrap_or("").trim().to_ascii_uppercase();
        let key = (store_lc, thumb.clone());
        let mut stores = self.cert_stores.borrow_mut();
        if !thumb.is_empty() && stores.contains(&key) {
            return Ok(false);
        }
        if self.cert_preexisting.get() {
            if !thumb.is_empty() {
                stores.insert(key);
            }
            return Ok(false);
        }
        if !thumb.is_empty() {
            stores.insert(key);
        }
        Ok(true)
    }
    fn delete_cert_from_store(&self, store: &str, thumbprint: &str) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("CERT_DEL {store} {thumbprint}"));
        let store_lc = store.to_ascii_lowercase();
        let thumb = thumbprint.trim().to_ascii_uppercase();
        self.cert_stores.borrow_mut().remove(&(store_lc, thumb));
        Ok(())
    }
    fn register_whql_catalog(&self, cat_path: &Path, base_name: &str) -> Result<String, String> {
        if !self.path_is_file(cat_path) {
            return Err(format!("WHQL catalog not found: {}", cat_path.display()));
        }
        let clean = base_name.trim().to_string();
        self.trace.borrow_mut().push(format!("WHQL_CAT_ADD {clean} {}", cat_path.display()));
        self.whql_catalogs.borrow_mut().insert(clean.to_ascii_lowercase());
        Ok(clean)
    }
    fn remove_whql_catalog(&self, cat_file_name: &str) -> Result<(), String> {
        let clean = cat_file_name.trim().to_string();
        self.trace.borrow_mut().push(format!("WHQL_CAT_DEL {clean}"));
        self.whql_catalogs.borrow_mut().remove(&clean.to_ascii_lowercase());
        Ok(())
    }

    fn select_display_inf(
        &self,
        display_dir: &Path,
        hwids: &[String],
        mutant_hwids: &[String],
        primary_inf: &str,
        catalog_file: &str,
        bypass_markers: &[String],
    ) -> PathBuf {
        let fallback_name = if primary_inf.trim().is_empty() { "nv_dispi.inf" } else { primary_inf.trim() };
        gpu::select_display_inf_with_ops(self, display_dir, hwids, mutant_hwids, fallback_name, catalog_file, bypass_markers)
    }
    fn snapshot_oem_infs(&self, _windows_inf_dir: &Path) -> BTreeSet<String> {
        self.oem_infs.borrow().clone()
    }
    fn find_nvidia_oem_infs(&self, _windows_inf_dir: &Path, _markers: &[String]) -> Vec<String> {
        self.nv_oem_infs.borrow().clone()
    }
    fn find_nvidia_display_oem_infs(&self, _windows_inf_dir: &Path, _markers: &[String]) -> Vec<String> {
        self.nv_display_oems.borrow().clone()
    }

    fn sh_folder_path(&self, csidl: i32) -> Option<PathBuf> {
        match csidl {
            win32::CSIDL_COMMON_DESKTOPDIRECTORY => Some(PathBuf::from(r"C:\Users\Public\Desktop")),
            win32::CSIDL_COMMON_PROGRAMS => Some(PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs")),
            win32::CSIDL_LOCAL_APPDATA => Some(PathBuf::from(r"C:\Users\Default\AppData\Local")),
            win32::CSIDL_APPDATA => Some(PathBuf::from(r"C:\Users\Default\AppData\Roaming")),
            win32::CSIDL_DESKTOPDIRECTORY => Some(PathBuf::from(r"C:\Users\Default\Desktop")),
            win32::CSIDL_PROGRAMS => Some(PathBuf::from(r"C:\Users\Default\AppData\Roaming\Microsoft\Windows\Start Menu\Programs")),
            _ => None,
        }
    }
    fn program_files_64(&self) -> PathBuf {
        PathBuf::from(r"C:\Program Files")
    }
    fn program_files_x86(&self) -> PathBuf {
        PathBuf::from(r"C:\Program Files (x86)")
    }
    fn program_data_dir(&self) -> PathBuf {
        PathBuf::from(r"C:\ProgramData")
    }
    fn system_directory(&self) -> PathBuf {
        PathBuf::from(r"C:\Windows\System32")
    }
    fn syswow_directory(&self) -> PathBuf {
        PathBuf::from(r"C:\Windows\SysWOW64")
    }
    fn windows_inf_dir(&self) -> PathBuf {
        PathBuf::from(r"C:\Windows\INF")
    }
    fn temp_dir(&self) -> PathBuf {
        PathBuf::from(r"C:\Temp")
    }
    fn current_exe_path(&self) -> Option<PathBuf> {
        Some(self.cur_exe.clone())
    }

    fn path_is_file(&self, p: &Path) -> bool {
        let np = norm_path(p);
        if self.files.borrow().contains_key(&np) {
            return true;
        }
        if self.dirs.borrow().contains(&np) {
            return false;
        }
        if self.removed_read_through.borrow().iter().any(|r| np == *r || np.starts_with(&format!("{r}\\"))) {
            return false;
        }
        self.is_under_read_through(p) && p.is_file()
    }
    fn path_is_dir(&self, p: &Path) -> bool {
        let np = norm_path(p);
        if self.dirs.borrow().contains(&np) {
            return true;
        }
        if self.files.borrow().contains_key(&np) {
            return false;
        }
        if self.removed_read_through.borrow().iter().any(|r| np == *r || np.starts_with(&format!("{r}\\"))) {
            return false;
        }
        self.is_under_read_through(p) && p.is_dir()
    }
    fn create_dir_all(&self, p: &Path) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("MKDIR {}", p.display()));
        self.seed_dir(p);
        Ok(())
    }
    fn copy_file(&self, src: &Path, dst: &Path) -> Result<u64, String> {
        self.trace.borrow_mut().push(format!("COPY {} -> {}", src.display(), dst.display()));
        let data = if let Some(b) = self.files.borrow().get(&norm_path(src)) {
            b.clone()
        } else if self.path_is_file(src) && self.is_under_read_through(src) {
            fs::read(src).map_err(|e| format!("{}: {e}", src.display()))?
        } else {
            return Err(format!("Virtual source missing: {}", src.display()));
        };
        let len = data.len() as u64;
        self.seed_file(dst, &data);
        Ok(len)
    }
    fn read_bytes(&self, p: &Path) -> Result<Vec<u8>, String> {
        if let Some(b) = self.files.borrow().get(&norm_path(p)) {
            return Ok(b.clone());
        }
        if self.path_is_file(p) && self.is_under_read_through(p) {
            return fs::read(p).map_err(|e| format!("{}: {e}", p.display()));
        }
        Err(format!("Virtual file missing: {}", p.display()))
    }
    fn read_to_string(&self, p: &Path) -> Result<String, String> {
        self.read_bytes(p)
            .and_then(|b| String::from_utf8(b).map_err(|e| e.to_string()))
    }
    fn remove_file(&self, p: &Path) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("RM_FILE {}", p.display()));
        let np = norm_path(p);
        self.files.borrow_mut().remove(&np);
        if self.is_under_read_through(p) {
            self.removed_read_through.borrow_mut().insert(np);
        }
        Ok(())
    }
    fn remove_dir(&self, p: &Path) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("RMDIR {}", p.display()));
        let np = norm_path(p);
        if !self.list_dir_paths(p).is_empty() {
            return Err(format!("Directory not empty: {}", p.display()));
        }
        self.dirs.borrow_mut().remove(&np);
        if self.is_under_read_through(p) {
            self.removed_read_through.borrow_mut().insert(np);
        }
        Ok(())
    }
    fn remove_dir_all(&self, p: &Path) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("RM_TREE {}", p.display()));
        let np = norm_path(p);
        let pref = format!("{np}\\");
        self.files.borrow_mut().retain(|k, _| *k != np && !k.starts_with(&pref));
        self.dirs.borrow_mut().retain(|k| *k != np && !k.starts_with(&pref));
        if self.is_under_read_through(p) {
            self.removed_read_through.borrow_mut().insert(np);
        }
        Ok(())
    }
    fn list_dir_paths(&self, p: &Path) -> Vec<PathBuf> {
        let np = norm_path(p);
        let pref = format!("{np}\\");
        let mut out: BTreeMap<String, PathBuf> = BTreeMap::new();
        for k in self.files.borrow().keys() {
            if let Some(rest) = k.strip_prefix(&pref) {
                if let Some(name) = rest.split('\\').next() {
                    let cand = p.join(name);
                    out.entry(norm_path(&cand)).or_insert(cand);
                }
            }
        }
        for d in self.dirs.borrow().iter() {
            if let Some(rest) = d.strip_prefix(&pref) {
                if let Some(name) = rest.split('\\').next() {
                    let cand = p.join(name);
                    out.entry(norm_path(&cand)).or_insert(cand);
                }
            }
        }
        if self.is_under_read_through(p) {
            let removed = self.removed_read_through.borrow();
            if !removed.iter().any(|r| np == *r || np.starts_with(&format!("{r}\\"))) {
                if let Ok(rd) = fs::read_dir(p) {
                    for ent in rd.flatten() {
                        let ep = ent.path();
                        let enp = norm_path(&ep);
                        if !removed.iter().any(|r| enp == *r || enp.starts_with(&format!("{r}\\"))) {
                            out.entry(enp).or_insert(ep);
                        }
                    }
                }
            }
        }
        out.into_values().collect()
    }
    fn dir_entries_mtime(&self, p: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
        self.list_dir_paths(p)
            .into_iter()
            .map(|x| (x, std::time::SystemTime::UNIX_EPOCH))
            .collect()
    }

    fn create_shortcut(&self, lnk: &Path, target: &Path, _work: &Path, _icon: &Path, _desc: &str) -> Result<(), String> {
        self.trace.borrow_mut().push(format!("LNK {} -> {}", lnk.display(), target.display()));
        self.seed_file(lnk, b"LNK");
        Ok(())
    }
    fn remove_matching_shortcuts(&self, dir: &Path) {
        self.trace.borrow_mut().push(format!("RM_LNKS_ALL {}", dir.display()));
    }
    fn remove_nvcpl_shortcuts(&self, dir: &Path) {
        self.trace.borrow_mut().push(format!("RM_LNKS_NVCPL {}", dir.display()));
    }
    fn sh_notify_assoc_changed(&self) {
        self.trace.borrow_mut().push("SH_NOTIFY_ASSOC".to_string());
    }
    fn log_line(&self, msg: &str) {
        self.trace.borrow_mut().push(format!("LOG: {msg}"));
    }
    fn log_file_path(&self) -> PathBuf {
        PathBuf::from(r"C:\ProgramData\OpenFrankenDriver\setup.log")
    }
    fn pid(&self) -> u32 {
        9999
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_ops_enum_subkeys_includes_ensured_and_list_dir_respects_removals() {
        let td = std::env::temp_dir().join(format!("ofd_vops_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&td);
        fs::create_dir_all(td.join("sub")).unwrap();
        fs::write(td.join("keep.txt"), b"1").unwrap();
        fs::write(td.join("drop.txt"), b"2").unwrap();

        let ops = VirtualOps::for_dry_run(&td, &PackageMeta::default());
        ops.reg_ensure_key(r"HKLM\SOFTWARE\TestRoot\OnlyEnsured", RegView::Native64).unwrap();
        ops.reg_set_dword(r"HKLM\SOFTWARE\TestRoot\WithVal", "X", 1, RegView::Native64).unwrap();
        let subkeys = ops.reg_enum_subkeys(r"HKLM\SOFTWARE\TestRoot", RegView::Native64);
        assert_eq!(subkeys, vec!["onlyensured".to_string(), "withval".to_string()]);

        ops.remove_file(&td.join("drop.txt")).unwrap();
        // Seed a mixed-case duplicate read-through file & ensure zero duplicate entries
        ops.seed_file(&td.join("Keep.txt"), b"1");
        let names: Vec<String> = ops
            .list_dir_paths(&td)
            .into_iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names.iter().filter(|n| n.eq_ignore_ascii_case("keep.txt")).count(), 1);
        assert!(!names.contains(&"drop.txt".to_string()));

        // Deleting a real subdir then recreating it must NOT resurrect deleted on-disk children
        fs::write(td.join("sub").join("old_file.dll"), b"OLD").unwrap();
        ops.remove_dir_all(&td.join("sub")).unwrap();
        assert!(!ops.path_is_file(&td.join("sub").join("old_file.dll")));
        ops.create_dir_all(&td.join("sub")).unwrap();
        assert!(!ops.path_is_file(&td.join("sub").join("old_file.dll")));

        let _ = fs::remove_dir_all(&td);
    }
}
