//! Data-driven NVIDIA PhysX installer & uninstaller backed by `PhysX\physx_manifest.json`.
//! Handles BOTH 32-bit WOW6432Node and native 64-bit registry views exactly like PhysX.nvi + NVI2.

use std::path::{Path, PathBuf};

use crate::i18n::tr;
use crate::json_mini::{self, JsonValue};
use crate::package_meta::default_physx_upgrade_codes;
use crate::sys_ops::SystemOps;
use crate::win32::RegView;

#[derive(Debug, Clone)]
pub struct CopyItem {
    pub source: String,
    pub target: String,
}

#[derive(Debug, Clone)]
pub struct RegEntry {
    pub view: String,
    pub key: String,
    pub value_name: String,
    pub reg_type: String,
    pub value: String,
    pub split: String,
}

#[derive(Debug, Clone)]
pub struct PhysxManifest {
    pub version: String,
    pub upgrade_codes: Vec<String>,
    pub copy_files: Vec<CopyItem>,
    pub registries: Vec<RegEntry>,
    pub path_add: String,
    pub confirm_files: Vec<String>,
}

pub fn parse_manifest(json_text: &str) -> Result<PhysxManifest, String> {
    let root = json_mini::parse(json_text)?;
    let version = root
        .get_str("version")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "physx_manifest.json missing non-empty 'version'".to_string())?
        .to_string();
    let path_add = root.get_str("path_add").unwrap_or("").to_string();

    let upgrade_codes = root
        .get("upgrade_codes")
        .and_then(|v| v.as_arr())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();

    let mut copy_files = Vec::new();
    if let Some(arr) = root.get("copy_files").and_then(|v| v.as_arr()) {
        for item in arr {
            if let (Some(src), Some(dst)) = (item.get_str("source"), item.get_str("target")) {
                copy_files.push(CopyItem {
                    source: src.to_string(),
                    target: dst.to_string(),
                });
            }
        }
    }

    let mut registries = Vec::new();
    if let Some(arr) = root.get("registries").and_then(|v| v.as_arr()) {
        for item in arr {
            registries.push(parse_reg_entry(item));
        }
    }

    let confirm_files = if let Some(arr) = root.get("confirm_files").and_then(|v| v.as_arr()) {
        arr.iter()
            .filter_map(|x| x.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    } else if let Some(loader) = copy_files
        .iter()
        .find(|c| c.target.replace('/', "\\").eq_ignore_ascii_case(r"Common\PhysXLoader.dll"))
    {
        vec![loader.target.clone()]
    } else if let Some(dll) = copy_files
        .iter()
        .find(|c| c.target.to_ascii_lowercase().ends_with(".dll"))
        .or_else(|| copy_files.first())
    {
        vec![dll.target.clone()]
    } else {
        Vec::new()
    };

    Ok(PhysxManifest {
        version,
        upgrade_codes,
        copy_files,
        registries,
        path_add,
        confirm_files,
    })
}

fn parse_reg_entry(v: &JsonValue) -> RegEntry {
    RegEntry {
        view: v.get_str("view").unwrap_or("x86").to_string(),
        key: v.get_str("key").unwrap_or("").to_string(),
        value_name: v.get_str("value_name").unwrap_or("").to_string(),
        reg_type: v.get_str("type").unwrap_or("").to_string(),
        value: v.get_str("value").unwrap_or("").to_string(),
        split: v.get_str("split").unwrap_or("|").to_string(),
    }
}

pub fn physx_install_root_with_ops(ops: &dyn SystemOps) -> std::path::PathBuf {
    ops.program_files_x86().join("NVIDIA Corporation").join("PhysX")
}

pub fn expand_physx_placeholders(s: &str, install_loc: &Path) -> String {
    let loc = install_loc.to_string_lossy();
    s.replace("${InstallLocation}", &loc)
}

/// Uninstall any legacy PhysX MSI products listed in `physx_manifest.json` (`UpgradeCode`s).
pub(crate) fn uninstall_legacy_msi_with_ops(ops: &dyn SystemOps, pkg_root: &Path) -> Result<bool, String> {
    let manifest_path = pkg_root.join("PhysX").join("physx_manifest.json");
    let txt = ops
        .read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", tr("Не найден physx_manifest.json", "Missing physx_manifest.json")))?;
    let manifest = parse_manifest(&txt)?;
    let codes: Vec<&str> = manifest.upgrade_codes.iter().map(|s| s.as_str()).collect();
    Ok(!codes.is_empty() && ops.uninstall_msi_by_upgrade_codes(&codes))
}

/// Install PhysX files, dual WOW6432/Native64 registry keys, and System PATH from manifest,
/// returning `(staged_file_count, msi_reboot_required)`.
#[cfg(test)]
pub fn install_with_ops(ops: &dyn SystemOps, pkg_root: &Path) -> Result<(usize, bool), String> {
    install_with_ops_ex(ops, pkg_root, true, &[])
}

fn safe_rel_join(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    let norm = trimmed.replace('/', "\\");
    if norm.is_empty() || norm.starts_with('\\') || norm.ends_with('\\') {
        return Err(format!("Unsafe PhysX relative path: '{rel}'"));
    }
    let mut out = base.to_path_buf();
    for part in norm.split('\\') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err(format!("Unsafe PhysX relative path component in '{rel}'"));
        }
        out.push(part);
    }
    if out == base {
        return Err(format!("Empty PhysX relative path: '{rel}'"));
    }
    Ok(out)
}

pub(crate) fn install_with_ops_ex(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    run_msi_uninstall: bool,
    already_uninstalled_codes: &[&str],
) -> Result<(usize, bool), String> {
    let physx_dir = pkg_root.join("PhysX");
    let manifest_path = physx_dir.join("physx_manifest.json");
    let txt = ops
        .read_to_string(&manifest_path)
        .map_err(|e| format!("{}: {e}", tr("Не найден physx_manifest.json", "Missing physx_manifest.json")))?;
    let manifest = parse_manifest(&txt)?;

    let msi_reboot = if run_msi_uninstall {
        let codes: Vec<&str> = manifest
            .upgrade_codes
            .iter()
            .map(String::as_str)
            .filter(|c| !already_uninstalled_codes.iter().any(|done| done.eq_ignore_ascii_case(c)))
            .collect();
        if !codes.is_empty() {
            ops.uninstall_msi_by_upgrade_codes(&codes)
        } else {
            false
        }
    } else {
        false
    };

    let dst_root = physx_install_root_with_ops(ops);
    ops.create_dir_all(&dst_root)
        .map_err(|e| format!("{}: {e}", tr("Ошибка создания папки PhysX", "Failed to create PhysX folder")))?;

    for item in &manifest.copy_files {
        let src = safe_rel_join(&physx_dir, &item.source)?;
        let dst = safe_rel_join(&dst_root, &item.target)?;
        if let Some(parent) = dst.parent() {
            ops.create_dir_all(parent)
                .map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        if ops.path_is_file(&src) {
            ops.copy_file(&src, &dst)
                .map_err(|e| format!("{} {}: {e}", tr("Не удалось скопировать", "Failed to copy"), item.source))?;
        } else {
            ops.log_line(&format!("Warning: PhysX file missing in package: {}", src.display()));
        }
    }

    for entry in &manifest.registries {
        let view = if entry.view.eq_ignore_ascii_case("x64") {
            RegView::Native64
        } else {
            RegView::Wow32
        };
        let key = expand_physx_placeholders(&entry.key, &dst_root);
        if safe_physx_reg_root(&key).is_none() {
            return Err(format!("Unsafe PhysX registry key outside allowlist: {key}"));
        }
        if entry.reg_type.is_empty() {
            ops.reg_ensure_key(&key, view)?;
            continue;
        }
        let val = expand_physx_placeholders(&entry.value, &dst_root);
        let rtype = entry.reg_type.trim().to_ascii_uppercase();
        match rtype.as_str() {
            "REG_DWORD" => {
                let trim_v = val.trim();
                let num: u32 = if let Some(hex) = trim_v.strip_prefix("0x").or_else(|| trim_v.strip_prefix("0X")) {
                    u32::from_str_radix(hex, 16)
                        .map_err(|_| format!("Invalid PhysX REG_DWORD hex value '{trim_v}' for {}\\{}", entry.key, entry.value_name))?
                } else {
                    trim_v
                        .parse()
                        .map_err(|_| format!("Invalid PhysX REG_DWORD value '{trim_v}' for {}\\{}", entry.key, entry.value_name))?
                };
                ops.reg_set_dword(&key, &entry.value_name, num, view)?;
            }
            "REG_EXPAND_SZ" => {
                ops.reg_set_expand_string(&key, &entry.value_name, &val, view)?;
            }
            "REG_MULTI_SZ" => {
                let delim = if entry.split.is_empty() { "|" } else { &entry.split };
                let parts: Vec<&str> = val.split(delim).filter(|p| !p.is_empty()).collect();
                ops.reg_set_multi_sz(&key, &entry.value_name, &parts, view)?;
            }
            "REG_SZ" => {
                ops.reg_set_string(&key, &entry.value_name, &val, view)?;
            }
            other => {
                return Err(format!("Unsupported PhysX registry value type '{other}' for {}\\{}", entry.key, entry.value_name));
            }
        }
    }

    if !manifest.path_add.is_empty() {
        let target_dir = expand_physx_placeholders(&manifest.path_add, &dst_root);
        let mut path_changed = false;
        for seg in target_dir.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if append_system_path_quiet(ops, seg) {
                path_changed = true;
            }
        }
        if path_changed {
            ops.broadcast_env_change();
        }
    }

    for rel in &manifest.confirm_files {
        if !ops.path_is_file(&dst_root.join(rel)) {
            return Err(format!(
                "{}: {rel}",
                tr(
                    "Confirm-install PhysX не пройден: отсутствует файл",
                    "PhysX confirm-install failed: missing file",
                )
            ));
        }
    }

    ops.log_line(&format!("PhysX {} installed successfully ({} files).", manifest.version, manifest.copy_files.len()));
    Ok((manifest.copy_files.len(), msi_reboot))
}

fn safe_physx_reg_root(key: &str) -> Option<String> {
    let norm = key.trim().replace('/', "\\");
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() < 3 || !parts[0].eq_ignore_ascii_case("HKLM") || !parts[1].eq_ignore_ascii_case("SOFTWARE") {
        return None;
    }
    if parts[2].eq_ignore_ascii_case("AGEIA Technologies") {
        return Some(r"HKLM\SOFTWARE\AGEIA Technologies".to_string());
    }
    if parts.len() >= 4
        && parts[2].eq_ignore_ascii_case("NVIDIA Corporation")
        && parts[3].to_ascii_lowercase().starts_with("physx")
    {
        return Some(format!(r"HKLM\SOFTWARE\NVIDIA Corporation\{}", parts[3]));
    }
    None
}

pub fn uninstall_with_ops(ops: &dyn SystemOps, pkg_root: Option<&Path>) -> bool {
    uninstall_with_ops_ex(ops, pkg_root).0
}

pub(crate) fn uninstall_with_ops_ex(ops: &dyn SystemOps, pkg_root: Option<&Path>) -> (bool, Vec<String>) {
    let dst_root = physx_install_root_with_ops(ops);
    let mut path_entries = Vec::new();
    let mut parsed_manifest: Option<PhysxManifest> = None;
    let candidate_manifests = [
        pkg_root.map(|r| r.join("PhysX").join("physx_manifest.json")),
        Some(ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME).join("physx_manifest.json")),
    ];
    for mp in candidate_manifests.into_iter().flatten() {
        if let Ok(txt) = ops.read_to_string(&mp) {
            if let Ok(m) = parse_manifest(&txt) {
                let expanded = expand_physx_placeholders(&m.path_add, &dst_root);
                for seg in expanded.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                    if !path_entries.iter().any(|x: &String| x.eq_ignore_ascii_case(seg)) {
                        path_entries.push(seg.to_string());
                    }
                }
                parsed_manifest = Some(m);
                break;
            }
        }
    }
    if path_entries.is_empty() {
        path_entries.push(dst_root.join("Common").to_string_lossy().into_owned());
    }
    let mut path_changed = false;
    for entry in path_entries {
        if remove_from_system_path_quiet(ops, &entry) {
            path_changed = true;
        }
    }
    if path_changed {
        ops.broadcast_env_change();
    }

    let executed_codes: Vec<String> = match parsed_manifest.as_ref() {
        Some(m) if !m.upgrade_codes.is_empty() => m.upgrade_codes.clone(),
        _ => default_physx_upgrade_codes().to_vec(),
    };
    let code_refs: Vec<&str> = executed_codes.iter().map(String::as_str).collect();
    let msi_reboot = ops.uninstall_msi_by_upgrade_codes(&code_refs);

    let mut reg_roots: Vec<(String, RegView)> = Vec::new();
    for view in [RegView::Wow32, RegView::Native64] {
        for base in [
            r"HKLM\SOFTWARE\AGEIA Technologies",
            r"HKLM\SOFTWARE\NVIDIA Corporation\PhysX_SystemSoftware",
            r"HKLM\SOFTWARE\NVIDIA Corporation\PhysXUpdateLoader",
        ] {
            reg_roots.push((base.to_string(), view));
        }
    }
    if let Some(m) = parsed_manifest {
        for entry in &m.registries {
            if let Some(root) = safe_physx_reg_root(&entry.key) {
                let view = if entry.view.eq_ignore_ascii_case("x64") {
                    RegView::Native64
                } else {
                    RegView::Wow32
                };
                if !reg_roots
                    .iter()
                    .any(|(k, v)| *v == view && k.eq_ignore_ascii_case(&root))
                {
                    reg_roots.push((root, view));
                }
            }
        }
    }
    for (root, view) in reg_roots {
        ops.reg_delete_tree(&root, view);
    }

    if ops.path_is_dir(&dst_root) {
        let _ = ops.remove_dir_all(&dst_root);
    }
    ops.log_line("PhysX removed (files, x86/x64 registry, PATH).");
    (msi_reboot, executed_codes)
}

const ENV_KEY: &str = r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

fn append_system_path_quiet(ops: &dyn SystemOps, entry: &str) -> bool {
    match ops.reg_read_string_checked(ENV_KEY, "Path", RegView::Native64) {
        Ok(Some(current)) if !current.trim().is_empty() => {
            let updated = add_path_segment(&current, entry);
            if updated != current {
                if let Err(e) = ops.reg_set_expand_string(ENV_KEY, "Path", &updated, RegView::Native64) {
                    ops.log_line(&format!("WARNING: Failed to update System PATH for PhysX: {e}"));
                    return false;
                }
                return true;
            }
        }
        Ok(_) => {
            ops.log_line("WARNING: System PATH is missing or empty; refusing to overwrite PATH with PhysX entry.");
        }
        Err(rc) => {
            ops.log_line(&format!("WARNING: Failed to read System PATH safely (err={rc}); skipping PhysX PATH append."));
        }
    }
    false
}

fn remove_from_system_path_quiet(ops: &dyn SystemOps, entry: &str) -> bool {
    match ops.reg_read_string_checked(ENV_KEY, "Path", RegView::Native64) {
        Ok(Some(current)) if !current.trim().is_empty() => {
            let updated = remove_path_segment(&current, entry);
            if updated != current && !updated.trim().is_empty() {
                if let Err(e) = ops.reg_set_expand_string(ENV_KEY, "Path", &updated, RegView::Native64) {
                    ops.log_line(&format!("WARNING: Failed to clean System PATH for PhysX: {e}"));
                    return false;
                }
                return true;
            }
        }
        Ok(_) => {}
        Err(rc) => {
            ops.log_line(&format!("WARNING: Failed to read System PATH safely (err={rc}); skipping PhysX PATH removal."));
        }
    }
    false
}

pub fn add_path_segment(current: &str, seg: &str) -> String {
    let clean_seg = seg.trim().trim_end_matches('\\');
    let exists = current
        .split(';')
        .any(|p| p.trim().trim_end_matches('\\').eq_ignore_ascii_case(clean_seg));
    if exists || clean_seg.is_empty() {
        return current.to_string();
    }
    if current.trim().is_empty() {
        seg.to_string()
    } else if current.ends_with(';') {
        format!("{current}{seg}")
    } else {
        format!("{current};{seg}")
    }
}

pub fn remove_path_segment(current: &str, seg: &str) -> String {
    let clean_seg = seg.trim().trim_end_matches('\\');
    let kept: Vec<&str> = current
        .split(';')
        .filter(|p| {
            let t = p.trim();
            !t.is_empty() && !t.trim_end_matches('\\').eq_ignore_ascii_case(clean_seg)
        })
        .collect();
    kept.join(";")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_add_and_remove_are_idempotent() {
        let p = add_path_segment(r"C:\Windows;C:\Tools", r"C:\Program Files (x86)\NVIDIA Corporation\PhysX\Common");
        assert_eq!(p, r"C:\Windows;C:\Tools;C:\Program Files (x86)\NVIDIA Corporation\PhysX\Common");
        assert_eq!(
            add_path_segment(&p, r"C:\Program Files (x86)\NVIDIA Corporation\PhysX\Common\"),
            p
        );
        assert_eq!(
            remove_path_segment(&p, r"C:\Program Files (x86)\NVIDIA Corporation\PhysX\Common"),
            r"C:\Windows;C:\Tools"
        );
    }

    #[test]
    fn parses_physx_manifest_dual_views() {
        let sample = r#"{
          "version": "9.26.0904",
          "upgrade_codes": ["{C40CFCD4-C757-4139-A4DA-7CB51A8DBF80}"],
          "copy_files": [{"source": "files\\Common\\PhysXLoader.dll", "target": "Common\\PhysXLoader.dll"}],
          "registries": [
            {"view": "x86", "key": "HKLM\\SOFTWARE\\AGEIA Technologies", "value_name": "HwSelection", "type": "REG_SZ", "value": "GPU"},
            {"view": "x64", "key": "HKLM\\SOFTWARE\\AGEIA Technologies\\PhysX_A64_Engines", "value_name": "2.8.3", "type": "REG_DWORD", "value": "44"}
          ],
          "path_add": "${InstallLocation}\\Common"
        }"#;
        let m = parse_manifest(sample).unwrap();
        assert_eq!(m.registries[0].view, "x86");
        assert_eq!(m.registries[1].view, "x64");
        assert_eq!(m.upgrade_codes.len(), 1);
        assert_eq!(m.confirm_files, vec![r"Common\PhysXLoader.dll"]);

        assert!(parse_manifest(r#"{"copy_files":[]}"#).is_err());

        let ops = crate::sys_ops::VirtualOps::new_empty();
        ops.reg_set_expand_string(ENV_KEY, "Path", r"C:\Windows\system32", RegView::Native64).unwrap();
        let pkg = Path::new(r"C:\pkg");
        ops.seed_file(&pkg.join("PhysX").join("files").join("PhysX64.dll"), b"MZ");
        ops.seed_file(
            &pkg.join("PhysX").join("physx_manifest.json"),
            br#"{"version":"10.0.1","copy_files":[{"source":"files\\PhysX64.dll","target":"Engine64\\PhysX64.dll"}],"registries":[{"view":"x64","key":"HKLM\\SOFTWARE\\AGEIA Technologies","value_name":"ExpandDir","type":"REG_EXPAND_SZ","value":"%ProgramFiles(x86)%\\NVIDIA Corporation\\PhysX"}],"path_add":"${InstallLocation}\\Engine64;${InstallLocation}\\Common"}"#,
        );
        let (cnt, _) = install_with_ops(&ops, pkg).expect("64-bit-only PhysX without PhysXLoader.dll should succeed");
        assert_eq!(cnt, 1);
        let trace = ops.trace.borrow().join("\n");
        assert!(trace.contains("REG_SET_EXPAND[64] HKLM\\SOFTWARE\\AGEIA Technologies\\ExpandDir"), "expected REG_EXPAND_SZ call");
        let path_val = ops.reg_read_string(ENV_KEY, "Path", RegView::Native64).unwrap_or_default();
        assert!(path_val.contains(r"PhysX\Engine64") && path_val.contains(r"PhysX\Common"));
    }

    #[test]
    fn uninstall_cleans_safe_manifest_physx_registry_roots() {
        assert_eq!(
            safe_physx_reg_root(r"HKLM\Software\AGEIA Technologies\PhysX_A32_Engines"),
            Some(r"HKLM\SOFTWARE\AGEIA Technologies".to_string())
        );
        assert_eq!(
            safe_physx_reg_root(r"HKLM\SOFTWARE\NVIDIA Corporation\PhysXEngineX\v2"),
            Some(r"HKLM\SOFTWARE\NVIDIA Corporation\PhysXEngineX".to_string())
        );
        assert_eq!(safe_physx_reg_root(r"HKLM\SOFTWARE\NVIDIA Corporation"), None);
        assert_eq!(safe_physx_reg_root(r"HKLM\SOFTWARE\NVIDIA Corporation\Display"), None);

        let ops = crate::sys_ops::VirtualOps::new_empty();
        let pkg = Path::new(r"C:\pkg");
        ops.seed_file(
            &pkg.join("PhysX").join("physx_manifest.json"),
            br#"{"version":"9.26","upgrade_codes":["{7E7E6C55-733E-4642-B683-F881016454EC}"],"copy_files":[],"registries":[{"view":"x64","key":"HKLM\\SOFTWARE\\NVIDIA Corporation\\PhysXEngineX\\Sub","value_name":"Ver","type":"REG_SZ","value":"9"},{"view":"x64","key":"HKLM\\SOFTWARE\\NVIDIA Corporation\\Display","value_name":"Keep","type":"REG_SZ","value":"1"}],"path_add":"${InstallLocation}\\Engine64"}"#,
        );
        uninstall_with_ops(&ops, Some(pkg));
        let trace = ops.trace.borrow().join("\n");
        assert!(trace.contains(r#"UNINSTALL_MSI ["{7E7E6C55-733E-4642-B683-F881016454EC}"]"#), "{trace}");
        assert!(trace.contains(r"REG_DEL_TREE[64] HKLM\SOFTWARE\NVIDIA Corporation\PhysXEngineX"), "{trace}");
        assert!(!trace.contains(r"HKLM\SOFTWARE\NVIDIA Corporation\Display"), "{trace}");
    }

    #[test]
    fn rejects_unsafe_paths_bad_dword_and_unknown_reg_type() {
        let ops = crate::sys_ops::VirtualOps::new_empty();
        let pkg = Path::new(r"C:\pkg");

        ops.seed_file(
            &pkg.join("PhysX").join("physx_manifest.json"),
            br#"{"version":"9.26","copy_files":[{"source":"files\\a.dll","target":"..\\evil.dll"}],"registries":[]}"#,
        );
        assert!(install_with_ops_ex(&ops, pkg, false, &[]).is_err());

        ops.seed_file(
            &pkg.join("PhysX").join("physx_manifest.json"),
            br#"{"version":"9.26","copy_files":[{"source":"files\\a.dll","target":"Common\\a.dll"}],"registries":[{"view":"x64","key":"HKLM\\SOFTWARE\\AGEIA Technologies","value_name":"BadDword","type":"REG_DWORD","value":"not_a_number"}]}"#,
        );
        ops.seed_file(&pkg.join("PhysX").join("files").join("a.dll"), b"MZ");
        assert!(install_with_ops_ex(&ops, pkg, false, &[]).is_err());

        ops.seed_file(
            &pkg.join("PhysX").join("physx_manifest.json"),
            br#"{"version":"9.26","copy_files":[{"source":"files\\a.dll","target":"Common\\a.dll"}],"registries":[{"view":"x64","key":"HKLM\\SOFTWARE\\AGEIA Technologies","value_name":"Weird","type":"REG_BINARY","value":"01"}]}"#,
        );
        assert!(install_with_ops_ex(&ops, pkg, false, &[]).is_err());

        ops.seed_file(
            &pkg.join("PhysX").join("physx_manifest.json"),
            br#"{"version":"9.26","copy_files":[{"source":"files\\a.dll","target":"Common\\a.dll"}],"registries":[{"view":"x64","key":"HKLM\\SOFTWARE\\NVIDIA Corporation\\Display","value_name":"Evil","type":"REG_SZ","value":"1"}]}"#,
        );
        assert!(install_with_ops_ex(&ops, pkg, false, &[]).is_err());
    }
}
