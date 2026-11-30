//! Multi-threaded sevenz-turbo extraction, Zip-slip / DOS-name guards, AV lock retry, and unpack cleanup.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, File, FileTimes};
use std::io::{self, Write};
use std::os::windows::fs::{FileExt, FileTimesExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use sevenz_turbo::{ArchiveEntry, ArchiveLimits, ArchiveReader, NtTime, Password, ReadAt};

use ofd_core::constants::SFX_UNPACK_MARKER;
use ofd_core::i18n::{is_ru, tr};
use ofd_core::retry::retry_io;
use ofd_core::win_types::to_wide;

use super::sfx_meta::SfxMeta;

extern "system" {
    fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
    fn SetFileAttributesW(lpFileName: *const u16, dwFileAttributes: u32) -> i32;
}

pub struct UiShared {
    pub current_file: Mutex<String>,
    pub recent_files: Mutex<VecDeque<String>>,
    pub error: Mutex<Option<String>>,
    pub bytes_done: AtomicU64,
    pub total_bytes: AtomicU64,
    pub cancel: AtomicBool,
    pub done: AtomicBool,
    pub succeeded: AtomicBool,
    pub window_alive: AtomicBool,
}

impl UiShared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            current_file: Mutex::new(String::new()),
            recent_files: Mutex::new(VecDeque::new()),
            error: Mutex::new(None),
            bytes_done: AtomicU64::new(0),
            total_bytes: AtomicU64::new(1),
            cancel: AtomicBool::new(false),
            done: AtomicBool::new(false),
            succeeded: AtomicBool::new(false),
            window_alive: AtomicBool::new(true),
        })
    }
}

/// Bounded positional ReadAt source isolating the embedded `.7z` stream from preceding PE bytes and trailing Authenticode signatures.
struct SliceReadAt {
    file: File,
    base: u64,
    len: u64,
}

impl SliceReadAt {
    fn open(path: &Path, base: u64, len: u64) -> io::Result<Self> {
        Ok(Self {
            file: File::open(path)?,
            base,
            len,
        })
    }
}

impl ReadAt for SliceReadAt {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<usize> {
        if offset >= self.len {
            return Ok(0);
        }
        let rem = (self.len - offset) as usize;
        let to_read = buf.len().min(rem);
        self.file.seek_read(&mut buf[..to_read], self.base + offset)
    }

    fn size(&self) -> io::Result<u64> {
        Ok(self.len)
    }
}

fn is_windows_reserved_component(part: &str) -> bool {
    if part.contains(':')
        || part.ends_with(' ')
        || part.ends_with('.')
        || part.chars().any(|ch| (ch as u32) < 0x20 || matches!(ch, '<' | '>' | '|' | '?' | '*'))
    {
        return true;
    }
    let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    )
}

pub fn safe_join(dest: &Path, entry_name: &str) -> Result<PathBuf, String> {
    let norm = entry_name.replace('\\', "/");
    let mut out = dest.to_path_buf();
    for c in Path::new(&norm).components() {
        match c {
            Component::Normal(p) => {
                let s = p.to_string_lossy();
                if is_windows_reserved_component(&s) {
                    return Err(format!("{}: {entry_name}", tr("Небезопасное имя файла в архиве", "Unsafe archive filename")));
                }
                out.push(p);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("{}: {entry_name}", tr("Небезопасный путь в архиве", "Unsafe archive entry path")));
            }
        }
    }
    if out == dest {
        return Err(format!("{}: {entry_name}", tr("Пустое имя записи в архиве", "Empty archive entry name")));
    }
    Ok(out)
}

pub fn clear_readonly_if_exists(path: &Path) {
    if path.exists() {
        const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
        let w = to_wide(&path.to_string_lossy());
        unsafe {
            let _ = SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL);
        }
        if let Ok(meta) = fs::metadata(path) {
            let mut perms = meta.permissions();
            if perms.readonly() {
                perms.set_readonly(false);
                let _ = fs::set_permissions(path, perms);
            }
        }
    }
}

fn write_all_retry(out: &mut File, buf: &[u8]) -> io::Result<()> {
    let mut written = 0usize;
    while written < buf.len() {
        match retry_io(|| out.write(&buf[written..])) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write whole buffer")),
            Ok(k) => written += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn nt_to_system_time(nt: NtTime) -> Option<std::time::SystemTime> {
    let raw: u64 = nt.into();
    if raw == 0 || raw >= (1u64 << 63) {
        return None;
    }
    Some(std::time::SystemTime::from(nt))
}

fn apply_entry_times(file: &File, entry: &ArchiveEntry) {
    let mut file_times = FileTimes::new();
    if let Some(time) = nt_to_system_time(entry.access_date()) {
        file_times = file_times.set_accessed(time);
    }
    if let Some(time) = nt_to_system_time(entry.last_modified_date()) {
        file_times = file_times.set_modified(time);
    }
    if let Some(time) = nt_to_system_time(entry.creation_date()) {
        file_times = file_times.set_created(time);
    }
    let _ = file.set_times(file_times);
}

fn check_free_disk_space(target_dir: &Path, required_bytes: u64) -> Result<(), String> {
    let mut probe = target_dir.to_path_buf();
    while !probe.exists() {
        let Some(parent) = probe.parent() else { break };
        probe = parent.to_path_buf();
    }
    let w_dir = to_wide(&probe.to_string_lossy());
    let mut avail = 0u64;
    let mut total_bytes = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe { GetDiskFreeSpaceExW(w_dir.as_ptr(), &mut avail, &mut total_bytes, &mut total_free) };
    if ok != 0 && avail < required_bytes {
        let need_mb = (required_bytes / (1024 * 1024)).max(1);
        let avail_mb = avail / (1024 * 1024);
        return Err(if is_ru() {
            format!(
                "Недостаточно свободного места на диске для распаковки {}.\nТребуется: ~{} МБ (с запасом), доступно: {} МБ.",
                probe.display(), need_mb, avail_mb
            )
        } else {
            format!(
                "Insufficient free disk space to extract into {}.\nRequired: ~{} MB (incl. headroom), Available: {} MB.",
                probe.display(), need_mb, avail_mb
            )
        });
    }
    Ok(())
}

pub fn extract_archive(
    exe_path: &Path,
    meta: &SfxMeta,
    shared: &Arc<UiShared>,
) -> Result<(), String> {
    let ra = SliceReadAt::open(exe_path, meta.archive_offset, meta.archive_len)
        .map_err(|e| format!("{}: {e}", tr("Ошибка открытия потока 7z", "Failed to open 7z stream")))?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(8)
        .clamp(1, 32);

    let mut ar = ArchiveReader::from_read_at(ra, Password::empty(), ArchiveLimits::unlimited())
        .map_err(|e| format!("{}: {e}", tr("Ошибка разбора 7z архива", "Failed to parse 7z archive")))?
        .with_threads(threads);
    ar.set_input_complete(true);

    let total: u64 = ar
        .archive()
        .files
        .iter()
        .filter(|f| !f.is_directory)
        .map(|f| f.size)
        .sum();
    shared.total_bytes.store(total.max(1), Ordering::Relaxed);

    // Pre-flight check: require archive uncompressed size + 256 MiB headroom before writing
    let required = total.saturating_add(256 * 1024 * 1024);
    check_free_disk_space(&meta.install_dir, required)?;

    let existed_before = meta.install_dir.exists();
    let dir_empty = existed_before
        && fs::read_dir(&meta.install_dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
    let already_sfx_owned = meta.install_dir.join(SFX_UNPACK_MARKER).is_file();
    fs::create_dir_all(&meta.install_dir).map_err(|e| {
        format!(
            "{} {}: {e}",
            tr("Не удалось создать папку", "Failed to create folder"),
            meta.install_dir.display()
        )
    })?;
    if !existed_before || dir_empty || already_sfx_owned {
        let _ = fs::write(meta.install_dir.join(SFX_UNPACK_MARKER), b"1\n");
    }

    let mut created_dirs: HashSet<PathBuf> = HashSet::new();
    created_dirs.insert(meta.install_dir.clone());
    let mut copy_buf = vec![0u8; 256 * 1024];
    let mut cancelled = false;

    ar.for_each_entries(|entry, reader| {
        if shared.cancel.load(Ordering::Relaxed) {
            cancelled = true;
            return Ok(false);
        }
        let dest_path = safe_join(&meta.install_dir, entry.name()).map_err(|msg| {
            sevenz_turbo::Error::Other(msg.into())
        })?;

        if entry.is_directory() {
            if created_dirs.insert(dest_path.clone()) {
                retry_io(|| fs::create_dir_all(&dest_path))?;
            }
            return Ok(true);
        }

        let norm_name = entry.name().replace('/', "\\");
        let prev_name = shared.current_file.lock().ok().map(|mut g| {
            let prev = g.clone();
            *g = norm_name.clone();
            prev
        });
        if let Some(prev) = prev_name {
            if !prev.is_empty() && prev != norm_name {
                if let Ok(mut rec) = shared.recent_files.lock() {
                    if rec.back().map(|s| s != &prev).unwrap_or(true) {
                        rec.push_back(prev);
                        while rec.len() > 2 {
                            rec.pop_front();
                        }
                    }
                }
            }
        }
        if let Some(parent) = dest_path.parent() {
            if created_dirs.insert(parent.to_path_buf()) {
                retry_io(|| fs::create_dir_all(parent))?;
            }
        }
        clear_readonly_if_exists(&dest_path);

        let mut out = retry_io(|| {
            clear_readonly_if_exists(&dest_path);
            File::create(&dest_path)
        })?;
        loop {
            if shared.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                return Ok(false);
            }
            let n = reader.read(&mut copy_buf)?;
            if n == 0 {
                break;
            }
            write_all_retry(&mut out, &copy_buf[..n])?;
            shared.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
        }
        out.flush()?;
        apply_entry_times(&out, entry);
        Ok(true)
    })
    .map_err(|e| format!("{}: {e}", tr("Ошибка распаковки", "Extraction error")))?;

    if cancelled || shared.cancel.load(Ordering::Relaxed) {
        return Err(tr("Распаковка отменена пользователем.", "Extraction cancelled by user.").to_string());
    }
    Ok(())
}

fn remove_dir_tree_clearing_readonly(dir: &Path, skip: Option<&Path>) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    let mut all_ok = true;
    for ent in entries.flatten() {
        let p = ent.path();
        if skip == Some(p.as_path()) {
            continue;
        }
        clear_readonly_if_exists(&p);
        if p.is_dir() {
            if !remove_dir_tree_clearing_readonly(&p, None) || fs::remove_dir(&p).is_err() {
                all_ok = false;
            }
        } else if fs::remove_file(&p).is_err() {
            all_ok = false;
        }
    }
    all_ok
}

/// Remove an SFX-owned temporary package directory (and empty parent) if cancelled, failed, or finished.
/// Deletes the `.ofd_sfx_unpack` marker LAST so a partial/locked cleanup never revokes ownership.
pub fn cleanup_partial_unpack_dir(dir: &Path) {
    let marker = dir.join(SFX_UNPACK_MARKER);
    if !dir.is_dir() || !marker.is_file() {
        return;
    }
    let all_ok = remove_dir_tree_clearing_readonly(dir, Some(&marker));
    if all_ok {
        clear_readonly_if_exists(&marker);
        if fs::remove_file(&marker).is_ok() && fs::remove_dir(dir).is_ok() {
            if let Some(parent) = dir.parent() {
                let _ = fs::remove_dir(parent);
            }
        }
    }
}
