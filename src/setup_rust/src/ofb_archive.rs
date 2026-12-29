//! Pure-Rust OFB1 chunked Brotli archive parser, verifier, and multi-threaded background extractor.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Cursor, Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use brotli_decompressor::BrotliDecompress;

use ofd_core::constants::{OFD_MAGIC_END, OFD_MAGIC_START, SFX_UNPACK_MARKER};
pub use ofd_core::fs_win::clear_readonly_if_exists;
use ofd_core::fs_win::{
    is_real_dir, is_reparse_point, prune_empty_nvidia_ancestors,
    remove_dir_tree_clearing_readonly,
};
use ofd_core::i18n::{is_ru, tr};
use ofd_core::retry::retry_io;
use ofd_core::win_types::to_wide;

pub const OFB1_MAGIC: &[u8; 4] = b"OFB1";
pub const OFB1_VERSION: u32 = 1;
pub const OFB1_HEADER_LEN: u64 = 24;
const MAX_TOC_LEN: usize = 64 * 1024 * 1024;
const MAX_CHUNK_UNCOMPRESSED: usize = 64 * 1024 * 1024;
const SPACE_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

pub const GROUP_BOOTSTRAP: u8 = 0;
pub const GROUP_CORE: u8 = 1;
pub const GROUP_PHYSX: u8 = 2;
pub const GROUP_VCPP: u8 = 3;

pub const CODEC_STORE: u8 = 0;
pub const CODEC_BROTLI: u8 = 1;

extern "system" {
    fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
}

#[derive(Clone, Debug)]
pub struct OfbOverlayMeta {
    pub version: String,
    pub install_dir: PathBuf,
    pub archive_offset: u64,
    pub archive_len: u64,
    pub toc_offset: u64,
    pub toc_len: usize,
    pub toc_crc32: u32,
    pub data_offset: u64,
}

#[derive(Clone, Debug)]
pub struct OfbFileEntry {
    pub rel_path: String,
    pub size: u64,
    pub group: u8,
}

#[derive(Clone, Debug)]
pub struct OfbSlice {
    pub file_id: usize,
    pub file_off: u64,
    pub chunk_off: usize,
    pub len: usize,
}

#[derive(Clone, Debug)]
pub struct OfbChunkMeta {
    pub offset: u64,
    pub clen: usize,
    pub ulen: usize,
    pub raw_crc32: u32,
    pub codec: u8,
    pub group: u8,
    pub slices: Vec<OfbSlice>,
}

#[derive(Clone, Debug)]
pub struct OfbToc {
    pub dirs: Vec<String>,
    pub files: Vec<OfbFileEntry>,
    pub chunks: Vec<OfbChunkMeta>,
}

#[derive(Clone, Debug)]
pub struct OfbVerifyReport {
    pub version: String,
    pub file_count: usize,
    pub chunk_count: usize,
    pub total_uncompressed_bytes: u64,
    pub elapsed_ms: u128,
}

pub struct UnpackShared {
    pub bytes_done: AtomicU64,
    pub group_bytes: [u64; 4],
    pub skip_physx: AtomicBool,
    pub skip_vcpp: AtomicBool,
    pub cancel: AtomicBool,
    pub boot_done: AtomicBool,
    pub core_done: AtomicBool,
    pub physx_done: AtomicBool,
    pub vcpp_done: AtomicBool,
    pub all_done: AtomicBool,
    pub boot_ms: AtomicU64,
    pub core_ms: AtomicU64,
    pub total_ms: AtomicU64,
    pub threads_used: AtomicUsize,
    pub group_errors: Mutex<[Option<String>; 4]>,
    pub timings_line: Mutex<Option<String>>,
    state_mu: Mutex<()>,
    state_cv: Condvar,
}

impl UnpackShared {
    pub fn from_toc(toc: &OfbToc) -> Arc<Self> {
        let mut gbytes = [0u64; 4];
        for f in &toc.files {
            if let Some(slot) = gbytes.get_mut(f.group as usize) {
                *slot = slot.saturating_add(f.size);
            }
        }
        Arc::new(Self {
            bytes_done: AtomicU64::new(0),
            group_bytes: gbytes,
            skip_physx: AtomicBool::new(false),
            skip_vcpp: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            boot_done: AtomicBool::new(false),
            core_done: AtomicBool::new(false),
            physx_done: AtomicBool::new(false),
            vcpp_done: AtomicBool::new(false),
            all_done: AtomicBool::new(false),
            boot_ms: AtomicU64::new(0),
            core_ms: AtomicU64::new(0),
            total_ms: AtomicU64::new(0),
            threads_used: AtomicUsize::new(0),
            group_errors: Mutex::new([None, None, None, None]),
            timings_line: Mutex::new(None),
            state_mu: Mutex::new(()),
            state_cv: Condvar::new(),
        })
    }

    pub fn active_total_bytes(&self) -> u64 {
        let mut tot = self.group_bytes[GROUP_BOOTSTRAP as usize]
            .saturating_add(self.group_bytes[GROUP_CORE as usize]);
        if !self.skip_physx.load(Ordering::Acquire) {
            tot = tot.saturating_add(self.group_bytes[GROUP_PHYSX as usize]);
        }
        if !self.skip_vcpp.load(Ordering::Acquire) {
            tot = tot.saturating_add(self.group_bytes[GROUP_VCPP as usize]);
        }
        tot.max(1)
    }

    pub fn progress_pct(&self) -> u32 {
        let tot = self.active_total_bytes();
        let done = self.bytes_done.load(Ordering::Relaxed).min(tot);
        ((done.saturating_mul(100)) / tot).min(100) as u32
    }

    pub fn set_error(&self, msg: String) {
        self.set_group_error(GROUP_CORE, msg);
    }

    pub fn set_group_error(&self, group: u8, msg: String) {
        if let Ok(mut g) = self.group_errors.lock() {
            let slot = (group as usize).min(3);
            if g[slot].is_none() {
                g[slot] = Some(msg);
            }
        }
        match group {
            GROUP_PHYSX => self.physx_done.store(true, Ordering::Release),
            GROUP_VCPP => self.vcpp_done.store(true, Ordering::Release),
            _ => {
                self.boot_done.store(true, Ordering::Release);
                self.core_done.store(true, Ordering::Release);
                self.physx_done.store(true, Ordering::Release);
                self.vcpp_done.store(true, Ordering::Release);
                self.all_done.store(true, Ordering::Release);
            }
        }
        self.state_cv.notify_all();
    }

    pub fn take_error_for(&self, want_physx: bool, want_vcpp: bool) -> Option<String> {
        self.group_errors.lock().ok().and_then(|g| {
            g[GROUP_BOOTSTRAP as usize]
                .clone()
                .or_else(|| g[GROUP_CORE as usize].clone())
                .or_else(|| if want_physx { g[GROUP_PHYSX as usize].clone() } else { None })
                .or_else(|| if want_vcpp { g[GROUP_VCPP as usize].clone() } else { None })
        })
    }

    pub fn take_error(&self) -> Option<String> {
        self.take_error_for(
            !self.skip_physx.load(Ordering::Acquire),
            !self.skip_vcpp.load(Ordering::Acquire),
        )
    }

    #[cfg(test)]
    pub fn notify_all(&self) {
        self.state_cv.notify_all();
    }

    fn wait_flag_with_cb<F>(&self, flag: &AtomicBool, mut on_tick: F) -> Result<(), String>
    where
        F: FnMut(u32, u64, u64),
    {
        let mut g = self.state_mu.lock().unwrap_or_else(|e| e.into_inner());
        while !flag.load(Ordering::Acquire) && !self.cancel.load(Ordering::Acquire) {
            on_tick(
                self.progress_pct(),
                self.bytes_done.load(Ordering::Relaxed),
                self.active_total_bytes(),
            );
            let (ng, _) = self
                .state_cv
                .wait_timeout(g, Duration::from_millis(80))
                .unwrap_or_else(|e| e.into_inner());
            g = ng;
        }
        drop(g);
        if let Some(err) = self.take_error() {
            return Err(err);
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(tr("Распаковка отменена пользователем.", "Unpacking cancelled by user.").to_string());
        }
        on_tick(
            self.progress_pct(),
            self.bytes_done.load(Ordering::Relaxed),
            self.active_total_bytes(),
        );
        Ok(())
    }

    pub fn wait_core<F>(&self, on_tick: F) -> Result<(), String>
    where
        F: FnMut(u32, u64, u64),
    {
        self.wait_flag_with_cb(&self.core_done, on_tick)
    }

    pub fn wait_physx(&self) -> Result<(), String> {
        self.wait_flag_with_cb(&self.physx_done, |_, _, _| {})
    }

    pub fn wait_vcpp(&self) -> Result<(), String> {
        self.wait_flag_with_cb(&self.vcpp_done, |_, _, _| {})
    }
}

pub fn expand_system_drive(raw: &str) -> String {
    let sys_drv = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    raw.replace("%SystemDrive%", &sys_drv).replace("%systemdrive%", &sys_drv)
}

pub fn find_pe_end(head: &[u8]) -> Result<usize, String> {
    if head.len() < 0x40 || head[0] != b'M' || head[1] != b'Z' {
        return Err(tr("Некорректный PE-заголовок MZ.", "Invalid PE MZ header.").to_string());
    }
    let e_lfanew = u32::from_le_bytes(head[0x3C..0x40].try_into().unwrap()) as usize;
    if e_lfanew + 24 > head.len() || &head[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return Err(tr("Некорректный PE-заголовок NT.", "Invalid PE NT header.").to_string());
    }
    let num_sections =
        u16::from_le_bytes(head[e_lfanew + 6..e_lfanew + 8].try_into().unwrap()) as usize;
    let opt_size =
        u16::from_le_bytes(head[e_lfanew + 20..e_lfanew + 22].try_into().unwrap()) as usize;
    let sec_table = e_lfanew + 24 + opt_size;
    let sec_end = sec_table + num_sections * 40;
    if sec_end > head.len() {
        return Err(tr(
            "Таблица секций PE выходит за буфер заголовка.",
            "PE section table exceeds header buffer.",
        )
        .to_string());
    }
    let mut max_raw = sec_end;
    for i in 0..num_sections {
        let off = sec_table + i * 40;
        let raw_size = u32::from_le_bytes(head[off + 16..off + 20].try_into().unwrap()) as usize;
        let raw_ptr = u32::from_le_bytes(head[off + 20..off + 24].try_into().unwrap()) as usize;
        if raw_ptr > 0 {
            max_raw = max_raw.max(raw_ptr.saturating_add(raw_size));
        }
    }
    Ok(max_raw)
}

pub fn parse_version_from_exe_name(exe_path: &Path) -> Option<String> {
    let stem = exe_path.file_stem()?.to_str()?;
    let b = stem.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        let major_len = i - start;
        if (major_len == 3 || major_len == 4)
            && i + 3 <= b.len()
            && b[i] == b'.'
            && b[i + 1].is_ascii_digit()
            && b[i + 2].is_ascii_digit()
            && (i + 3 == b.len() || !b[i + 3].is_ascii_digit())
        {
            let mut end = i + 3;
            if end + 1 < b.len() && b[end] == b'.' && b[end + 1].is_ascii_digit() {
                let mut h_end = end + 2;
                while h_end < b.len() && b[h_end].is_ascii_digit() {
                    h_end += 1;
                }
                end = h_end;
            }
            return Some(stem[start..end].to_string());
        }
    }
    None
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Inspect an executable to see whether it carries an `OFB1` overlay archive after its PE sections.
/// Returns `Ok(None)` when running as plain unpacked `setup.exe` or `uninstaller.exe` without `;!@OFD@!1`/`OFB1`.
pub fn inspect_ofb_exe(exe_path: &Path) -> Result<Option<OfbOverlayMeta>, String> {
    let mut f = File::open(exe_path)
        .map_err(|e| format!("{}: {e}", tr("Ошибка открытия EXE", "Failed to open EXE")))?;
    let file_len = f
        .metadata()
        .map_err(|e| format!("{}: {e}", tr("Ошибка чтения размера EXE", "Failed to read EXE size")))?
        .len();

    let head_len = (file_len as usize).min(128 * 1024);
    let mut head = vec![0u8; head_len];
    f.read_exact(&mut head)
        .map_err(|e| format!("{}: {e}", tr("Ошибка чтения PE", "Failed to read PE header")))?;
    let pe_end = find_pe_end(&head)? as u64;

    if pe_end >= file_len {
        return Ok(None);
    }

    let scan_len = (file_len - pe_end).min(256 * 1024) as usize;
    let mut overlay = vec![0u8; scan_len];
    f.seek(SeekFrom::Start(pe_end))
        .map_err(|e| format!("Seek PE end failed: {e}"))?;
    f.read_exact(&mut overlay)
        .map_err(|e| format!("Read overlay failed: {e}"))?;

    let Some(start_cfg) = find_bytes(&overlay, OFD_MAGIC_START) else {
        return Ok(None);
    };
    let end_cfg = overlay[start_cfg..]
        .windows(OFD_MAGIC_END.len())
        .position(|w| w == OFD_MAGIC_END)
        .map(|p| start_cfg + p)
        .ok_or_else(|| {
            tr(
                "Повреждён маркер ;!@OFD@!1 в оверлее установщика.",
                "Corrupted ;!@OFD@!1 config block in installer overlay.",
            )
            .to_string()
        })?;
    let search_from = end_cfg + OFD_MAGIC_END.len();
    let rel_ofb = overlay[search_from..]
        .windows(OFB1_MAGIC.len())
        .position(|w| w == OFB1_MAGIC)
        .map(|p| search_from + p)
        .ok_or_else(|| {
            tr(
                "Не найдена сигнатура OFB1 после конфигурации установщика.",
                "Missing OFB1 archive header after installer overlay config.",
            )
            .to_string()
        })?;

    let archive_offset = pe_end + rel_ofb as u64;
    if archive_offset + OFB1_HEADER_LEN > file_len {
        return Err(tr(
            "Заголовок OFB1 усечён в файле установщика.",
            "Truncated OFB1 header in installer executable.",
        )
        .to_string());
    }

    let mut hdr = [0u8; OFB1_HEADER_LEN as usize];
    f.seek(SeekFrom::Start(archive_offset))
        .map_err(|e| format!("Seek OFB1 header failed: {e}"))?;
    f.read_exact(&mut hdr)
        .map_err(|e| format!("Read OFB1 header failed: {e}"))?;

    if &hdr[0..4] != OFB1_MAGIC {
        return Err("Invalid OFB1 magic".to_string());
    }
    let fmt_ver = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
    if fmt_ver != OFB1_VERSION {
        return Err(format!("Unsupported OFB1 version: {fmt_ver}"));
    }
    let toc_crc32 = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
    let toc_len = u32::from_le_bytes(hdr[12..16].try_into().unwrap()) as usize;
    let archive_len = u64::from_le_bytes(hdr[16..24].try_into().unwrap());

    if toc_len == 0 || toc_len > MAX_TOC_LEN {
        return Err(format!("Invalid OFB1 TOC length: {toc_len}"));
    }
    let min_archive_len = OFB1_HEADER_LEN + (toc_len as u64);
    let max_avail = file_len - archive_offset;
    if archive_len < min_archive_len || archive_len > max_avail {
        return Err(tr(
            "Файл установщика повреждён или скачан не полностью (усечён OFB1-архив).",
            "Installer executable is corrupted or incomplete (truncated OFB1 archive).",
        )
        .to_string());
    }

    let meta_txt = String::from_utf8_lossy(&overlay[start_cfg..end_cfg]);
    let mut overlay_ver: Option<String> = None;
    let mut explicit_dir: Option<PathBuf> = None;
    for line in meta_txt.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("version=") {
            if !v.trim().is_empty() {
                overlay_ver = Some(v.trim().to_string());
            }
        } else if let Some(d) = line.strip_prefix("install_dir=") {
            let expanded = expand_system_drive(d.trim());
            if !expanded.is_empty() {
                explicit_dir = Some(PathBuf::from(expanded));
            }
        }
    }

    let version = overlay_ver
        .or_else(|| parse_version_from_exe_name(exe_path))
        .ok_or_else(|| {
            tr(
                "Не удалось определить версию драйвера из метаданных OFB1 или имени EXE.",
                "Failed to determine driver version from OFB1 metadata or EXE filename.",
            )
            .to_string()
        })?;
    let sys_drv = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    let install_dir = explicit_dir.unwrap_or_else(|| {
        PathBuf::from(format!(r"{}\NVIDIA\OpenFrankenDriver\{}", sys_drv, version))
    });

    Ok(Some(OfbOverlayMeta {
        version,
        install_dir,
        archive_offset,
        archive_len,
        toc_offset: archive_offset + OFB1_HEADER_LEN,
        toc_len,
        toc_crc32,
        data_offset: archive_offset + OFB1_HEADER_LEN + (toc_len as u64),
    }))
}

struct BinCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BinCursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn read_exact(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("TOC offset overflow")?;
        if end > self.buf.len() {
            return Err("Unexpected EOF inside OFB1 TOC".to_string());
        }
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.read_exact(2)?.try_into().unwrap()))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read_exact(4)?.try_into().unwrap()))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.read_exact(8)?.try_into().unwrap()))
    }

    fn read_str(&mut self) -> Result<String, String> {
        let n = self.read_u16()? as usize;
        let bytes = self.read_exact(n)?;
        String::from_utf8(bytes.to_vec()).map_err(|e| format!("Invalid UTF-8 in TOC: {e}"))
    }
}

pub fn load_toc(exe_path: &Path, meta: &OfbOverlayMeta) -> Result<OfbToc, String> {
    let mut f = File::open(exe_path).map_err(|e| format!("Open OFB1 EXE failed: {e}"))?;
    f.seek(SeekFrom::Start(meta.toc_offset))
        .map_err(|e| format!("Seek OFB1 TOC failed: {e}"))?;
    let mut toc_bytes = vec![0u8; meta.toc_len];
    f.read_exact(&mut toc_bytes)
        .map_err(|e| format!("Read OFB1 TOC failed: {e}"))?;

    let actual_crc = crc32fast::hash(&toc_bytes);
    if actual_crc != meta.toc_crc32 {
        return Err(format!(
            "{} (crc {:08x} != {:08x})",
            tr("Контрольная сумма OFB1 TOC не совпадает.", "OFB1 TOC CRC32 mismatch."),
            actual_crc,
            meta.toc_crc32
        ));
    }

    parse_toc_bytes(&toc_bytes, meta.archive_len - OFB1_HEADER_LEN - (meta.toc_len as u64))
}

pub fn parse_toc_bytes(toc_bytes: &[u8], max_data_len: u64) -> Result<OfbToc, String> {
    let mut c = BinCursor::new(toc_bytes);
    let dir_count = c.read_u32()? as usize;
    let mut dirs = Vec::with_capacity(dir_count.min(4096));
    for _ in 0..dir_count {
        dirs.push(c.read_str()?);
    }

    let file_count = c.read_u32()? as usize;
    let mut files = Vec::with_capacity(file_count.min(4096));
    for _ in 0..file_count {
        let rel_path = c.read_str()?;
        let size = c.read_u64()?;
        let group = c.read_u8()?;
        if group > GROUP_VCPP {
            return Err(format!("Invalid file group {group} for {rel_path}"));
        }
        files.push(OfbFileEntry {
            rel_path,
            size,
            group,
        });
    }

    let chunk_count = c.read_u32()? as usize;
    let mut chunks = Vec::with_capacity(chunk_count.min(4096));
    for _ in 0..chunk_count {
        let offset = c.read_u64()?;
        let clen = c.read_u32()? as usize;
        let ulen = c.read_u32()? as usize;
        let raw_crc32 = c.read_u32()?;
        let codec = c.read_u8()?;
        let group = c.read_u8()?;
        let slice_count = c.read_u32()? as usize;

        if group > GROUP_VCPP {
            return Err(format!("Unsupported OFB1 chunk group: {group}"));
        }
        if codec != CODEC_STORE && codec != CODEC_BROTLI {
            return Err(format!("Unsupported OFB1 chunk codec: {codec}"));
        }
        if codec == CODEC_STORE && clen != ulen {
            return Err(format!("Invalid STORE chunk lengths: {clen} != {ulen}"));
        }
        if ulen > MAX_CHUNK_UNCOMPRESSED || clen > MAX_CHUNK_UNCOMPRESSED {
            return Err(format!("OFB1 chunk exceeds bounds: clen={clen} ulen={ulen}"));
        }
        if offset.saturating_add(clen as u64) > max_data_len {
            return Err(format!(
                "OFB1 chunk range ({} + {}) exceeds payload bounds ({})",
                offset, clen, max_data_len
            ));
        }

        let mut slices = Vec::with_capacity(slice_count.min(4096));
        for _ in 0..slice_count {
            let file_id = c.read_u32()? as usize;
            let file_off = c.read_u64()?;
            let chunk_off = c.read_u32()? as usize;
            let len = c.read_u32()? as usize;
            if len == 0 {
                return Err("Zero-length OFB1 slice".to_string());
            }
            if file_id >= files.len() {
                return Err(format!("Slice file_id {file_id} out of range"));
            }
            if chunk_off.saturating_add(len) > ulen {
                return Err("Slice exceeds uncompressed chunk size".to_string());
            }
            if file_off.checked_add(len as u64).map_or(true, |end| end > files[file_id].size) {
                return Err("Slice exceeds target file size".to_string());
            }
            if files[file_id].group != group {
                return Err(format!("Slice file_id {file_id} group mismatch against chunk group {group}"));
            }
            slices.push(OfbSlice {
                file_id,
                file_off,
                chunk_off,
                len,
            });
        }

        chunks.push(OfbChunkMeta {
            offset,
            clen,
            ulen,
            raw_crc32,
            codec,
            group,
            slices,
        });
    }

    if c.pos != toc_bytes.len() {
        return Err("Trailing unparsed bytes inside OFB1 TOC".to_string());
    }

    let mut coverage: Vec<Vec<(u64, u64)>> = vec![Vec::new(); files.len()];
    for ch in &chunks {
        for sl in &ch.slices {
            coverage[sl.file_id].push((sl.file_off, sl.len as u64));
        }
    }
    for (fid, fe) in files.iter().enumerate() {
        if fe.size == 0 {
            continue;
        }
        let spans = &mut coverage[fid];
        spans.sort_unstable_by_key(|(off, _)| *off);
        let mut cursor = 0u64;
        for &(off, len) in spans.iter() {
            if off != cursor {
                return Err(format!(
                    "OFB1 file '{}' slice gap/overlap at offset {} (expected {})",
                    fe.rel_path, off, cursor
                ));
            }
            cursor = cursor.saturating_add(len);
        }
        if cursor != fe.size {
            return Err(format!(
                "OFB1 file '{}' truncated in TOC: covered {} of {} bytes",
                fe.rel_path, cursor, fe.size
            ));
        }
    }
    Ok(OfbToc {
        dirs,
        files,
        chunks,
    })
}

fn is_windows_reserved_component(part: &str) -> bool {
    if part.contains(':')
        || part.ends_with(' ')
        || part.ends_with('.')
        || part
            .chars()
            .any(|ch| (ch as u32) < 0x20 || matches!(ch, '<' | '>' | '|' | '?' | '*'))
    {
        return true;
    }
    let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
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
                    return Err(format!(
                        "{}: {entry_name}",
                        tr("Небезопасное имя файла в архиве", "Unsafe archive filename")
                    ));
                }
                out.push(p);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "{}: {entry_name}",
                    tr("Небезопасный путь в архиве", "Unsafe archive entry path")
                ));
            }
        }
    }
    if out == dest {
        return Err(format!(
            "{}: {entry_name}",
            tr("Пустое имя записи в архиве", "Empty archive entry name")
        ));
    }
    Ok(out)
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
    let ok =
        unsafe { GetDiskFreeSpaceExW(w_dir.as_ptr(), &mut avail, &mut total_bytes, &mut total_free) };
    if ok != 0 && avail < required_bytes {
        let need_mb = (required_bytes / (1024 * 1024)).max(1);
        let avail_mb = avail / (1024 * 1024);
        return Err(if is_ru() {
            format!(
                "Недостаточно свободного места на диске для распаковки {}.\nТребуется: ~{} МБ (с запасом), доступно: {} МБ.",
                probe.display(),
                need_mb,
                avail_mb
            )
        } else {
            format!(
                "Insufficient free disk space to extract into {}.\nRequired: ~{} MB (incl. headroom), Available: {} MB.",
                probe.display(),
                need_mb,
                avail_mb
            )
        });
    }
    Ok(())
}

fn open_sequential_source(path: &Path) -> io::Result<File> {
    const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_SEQUENTIAL_SCAN)
        .open(path)
}

fn read_exact_at(f: &File, mut offset: u64, mut buf: &mut [u8]) -> Result<(), String> {
    while !buf.is_empty() {
        let n = f
            .seek_read(buf, offset)
            .map_err(|e| format!("seek_read at {offset} failed: {e}"))?;
        if n == 0 {
            return Err(format!("Unexpected EOF reading OFB1 chunk at offset {offset}"));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

struct BoundedVecWriter<'a> {
    buf: &'a mut Vec<u8>,
    max_len: usize,
}

impl io::Write for BoundedVecWriter<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.buf.len().saturating_add(data.len()) > self.max_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "decompressed chunk exceeded declared OFB1 size",
            ));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn decode_chunk_into(
    src: &File,
    data_offset: u64,
    chunk: &OfbChunkMeta,
    comp_buf: &mut Vec<u8>,
    raw_buf: &mut Vec<u8>,
) -> Result<(), String> {
    comp_buf.resize(chunk.clen, 0);
    read_exact_at(src, data_offset + chunk.offset, comp_buf)?;

    if chunk.codec == CODEC_STORE {
        raw_buf.clear();
        raw_buf.extend_from_slice(comp_buf);
    } else {
        raw_buf.clear();
        raw_buf.reserve(chunk.ulen);
        let mut cur = Cursor::new(comp_buf.as_slice());
        let mut writer = BoundedVecWriter {
            buf: raw_buf,
            max_len: chunk.ulen,
        };
        BrotliDecompress(&mut cur, &mut writer)
            .map_err(|e| format!("Brotli decode failed at offset {}: {e}", chunk.offset))?;
        if raw_buf.len() != chunk.ulen {
            return Err(format!(
                "Decoded chunk length mismatch: got {} expected {}",
                raw_buf.len(),
                chunk.ulen
            ));
        }
    }

    let crc = crc32fast::hash(raw_buf);
    if crc != chunk.raw_crc32 {
        return Err(format!(
            "{} (offset={}, {:08x} != {:08x})",
            tr(
                "Ошибка контрольной суммы распакованного блока драйвера.",
                "Corrupted driver archive chunk checksum mismatch.",
            ),
            chunk.offset,
            crc,
            chunk.raw_crc32
        ));
    }
    Ok(())
}

fn ensure_safe_ancestor_and_dest(dest_dir: &Path) -> Result<(), String> {
    for ancestor in dest_dir.ancestors().take(4) {
        if is_reparse_point(ancestor) {
            return Err(format!(
                "Refusing to extract through NTFS junction/reparse point: {}",
                ancestor.display()
            ));
        }
    }
    Ok(())
}

pub fn prepare_unpack_root(dest_dir: &Path, total_bytes: u64) -> Result<(), String> {
    let required = total_bytes.saturating_add(SPACE_HEADROOM_BYTES);
    check_free_disk_space(dest_dir, required)?;
    ensure_safe_ancestor_and_dest(dest_dir)?;

    let existed_before = dest_dir.exists();
    let dir_empty = existed_before
        && fs::read_dir(dest_dir)
            .map(|mut it| it.next().is_none())
            .unwrap_or(false);
    let already_sfx_owned = dest_dir.join(SFX_UNPACK_MARKER).is_file();

    fs::create_dir_all(dest_dir).map_err(|e| {
        format!(
            "{} {}: {e}",
            tr("Не удалось создать папку", "Failed to create folder"),
            dest_dir.display()
        )
    })?;
    if !existed_before || dir_empty || already_sfx_owned {
        let _ = fs::write(dest_dir.join(SFX_UNPACK_MARKER), b"1\n");
    }
    Ok(())
}

fn ensure_safe_subdir(root: &Path, dir: &Path) -> Result<(), String> {
    let mut cur = root.to_path_buf();
    if let Ok(rel) = dir.strip_prefix(root) {
        for comp in rel.components() {
            cur.push(comp);
            if is_reparse_point(&cur) {
                return Err(format!(
                    "Refusing to traverse NTFS junction/reparse point: {}",
                    cur.display()
                ));
            }
        }
    }
    Ok(())
}

fn open_dest_file(path: &Path) -> Result<File, String> {
    let file = match OpenOptions::new().create_new(true).write(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if is_reparse_point(path) {
                return Err(format!("Refusing to overwrite symlink/reparse file: {}", path.display()));
            }
            clear_readonly_if_exists(path);
            retry_io(|| {
                OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .write(true)
                    .open(path)
            })
            .map_err(|e2| format!("Failed to open {}: {e2}", path.display()))?
        }
        Err(e) => return Err(format!("Failed to create {}: {e}", path.display())),
    };
    Ok(file)
}

struct SeqFileState {
    file: Option<File>,
    next_off: u64,
    total_size: u64,
    writing: bool,
    pending: BTreeMap<u64, Vec<u8>>,
}

enum FileSlot {
    /// Single-chunk file: created on demand, written sequentially, closed immediately.
    Direct(PathBuf),
    /// Multi-chunk file: slices arriving out-of-order wait briefly in `pending` so NTFS VDL stays strictly contiguous (no CcZeroData zero-fills).
    Multi {
        path: PathBuf,
        state: Mutex<SeqFileState>,
    },
}

fn write_slice_contiguous(f: &mut File, data: &[u8], shared: &UnpackShared) -> Result<(), String> {
    let mut written = 0usize;
    while written < data.len() {
        if shared.cancel.load(Ordering::Acquire) {
            return Ok(());
        }
        let n = retry_io(|| f.write(&data[written..]))
            .map_err(|e| format!("Write extracted chunk failed: {e}"))?;
        if n == 0 {
            return Err("File::write returned 0 bytes".to_string());
        }
        written += n;
        shared.bytes_done.fetch_add(n as u64, Ordering::Relaxed);
    }
    Ok(())
}

fn write_slot_slice(slot: &FileSlot, file_off: u64, slice_bytes: &[u8], shared: &UnpackShared) -> Result<(), String> {
    match slot {
        FileSlot::Direct(path) => {
            let mut f = open_dest_file(path)?;
            write_slice_contiguous(&mut f, slice_bytes, shared)?;
            Ok(())
        }
        FileSlot::Multi { path, state } => {
            let mut cur_len = slice_bytes.len();
            let mut cur_owned: Option<Vec<u8>> = None;
            let mut f_opt: Option<File>;
            {
                let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                if file_off < g.next_off {
                    return Err(format!(
                        "Overlapping OFB1 slice at offset {} (already wrote up to {}) for {}",
                        file_off,
                        g.next_off,
                        path.display()
                    ));
                }
                if file_off > g.next_off || g.writing {
                    if g.pending.insert(file_off, slice_bytes.to_vec()).is_some() {
                        return Err(format!(
                            "Duplicate OFB1 slice at offset {} for {}",
                            file_off,
                            path.display()
                        ));
                    }
                    return Ok(());
                }
                g.writing = true;
                f_opt = g.file.take();
            }

            let res: Result<(), String> = (|| {
                let mut first = true;
                loop {
                    if shared.cancel.load(Ordering::Acquire) {
                        break;
                    }
                    let f = match f_opt {
                        Some(ref mut existing) => existing,
                        None => {
                            let created = open_dest_file(path)?;
                            f_opt = Some(created);
                            f_opt.as_mut().unwrap()
                        }
                    };
                    if first {
                        first = false;
                        write_slice_contiguous(f, slice_bytes, shared)?;
                    } else if let Some(ref buf) = cur_owned {
                        write_slice_contiguous(f, buf, shared)?;
                    }
                    if shared.cancel.load(Ordering::Acquire) {
                        break;
                    }

                    let mut g = state.lock().unwrap_or_else(|e| e.into_inner());
                    g.next_off = g.next_off.saturating_add(cur_len as u64);
                    if g.next_off >= g.total_size {
                        g.writing = false;
                        drop(g);
                        drop(f_opt.take());
                        return Ok(());
                    }
                    let next_key = g.next_off;
                    if let Some(next_buf) = g.pending.remove(&next_key) {
                        cur_len = next_buf.len();
                        cur_owned = Some(next_buf);
                    } else {
                        g.file = f_opt.take();
                        g.writing = false;
                        return Ok(());
                    }
                }
                Ok(())
            })();

            if res.is_err() || shared.cancel.load(Ordering::Acquire) {
                if let Ok(mut g) = state.lock() {
                    g.writing = false;
                    g.pending.clear();
                }
            }
            res
        }
    }
}

fn prepare_group_slots(
    toc: &OfbToc,
    dest_dir: &Path,
    group: u8,
    chunk_indices: &[usize],
    created_dirs: &mut HashSet<PathBuf>,
) -> Result<Vec<Option<FileSlot>>, String> {
    if group == GROUP_CORE {
        for d in &toc.dirs {
            let low = d.replace('\\', "/").to_ascii_lowercase();
            if low == "physx"
                || low.starts_with("physx/")
                || low == "msvcrt"
                || low.starts_with("msvcrt/")
            {
                continue;
            }
            let dp = safe_join(dest_dir, d)?;
            if created_dirs.insert(dp.clone()) {
                ensure_safe_subdir(dest_dir, &dp)?;
                fs::create_dir_all(&dp)
                    .map_err(|e| format!("Failed to create directory {}: {e}", dp.display()))?;
            }
        }
    }

    let mut slice_counts = vec![0usize; toc.files.len()];
    for &ci in chunk_indices {
        for sl in &toc.chunks[ci].slices {
            slice_counts[sl.file_id] = slice_counts[sl.file_id].saturating_add(1);
        }
    }

    let mut slots: Vec<Option<FileSlot>> = std::iter::repeat_with(|| None).take(toc.files.len()).collect();
    for (fid, fe) in toc.files.iter().enumerate() {
        if fe.group != group {
            continue;
        }
        let dest_path = safe_join(dest_dir, &fe.rel_path)?;
        if let Some(parent) = dest_path.parent() {
            if created_dirs.insert(parent.to_path_buf()) {
                ensure_safe_subdir(dest_dir, parent)?;
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create parent {}: {e}", parent.display()))?;
            }
        }
        if fe.size == 0 {
            let _ = open_dest_file(&dest_path)?;
            continue;
        }
        if slice_counts[fid] == 0 {
            return Err(format!("OFB1 non-empty file '{}' has zero slices in group {group}", fe.rel_path));
        }
        if slice_counts[fid] == 1 {
            slots[fid] = Some(FileSlot::Direct(dest_path));
        } else {
            slots[fid] = Some(FileSlot::Multi {
                path: dest_path,
                state: Mutex::new(SeqFileState {
                    file: None,
                    next_off: 0,
                    total_size: fe.size,
                    writing: false,
                    pending: BTreeMap::new(),
                }),
            });
        }
    }
    Ok(slots)
}

fn extract_group_chunks(
    src_path: &Path,
    meta: &OfbOverlayMeta,
    toc: &OfbToc,
    dest_dir: &Path,
    group: u8,
    threads: usize,
    shared: &UnpackShared,
    created_dirs: &mut HashSet<PathBuf>,
) -> Result<(), String> {
    if shared.cancel.load(Ordering::Acquire) {
        return Err(tr("Распаковка отменена пользователем.", "Unpacking cancelled by user.").to_string());
    }
    let chunk_indices: Vec<usize> = toc
        .chunks
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (c.group == group).then_some(i))
        .collect();
    let slots = prepare_group_slots(toc, dest_dir, group, &chunk_indices, created_dirs)?;
    if chunk_indices.is_empty() {
        return Ok(());
    }

    let worker_count = threads.min(chunk_indices.len()).max(1);
    let next_pos = AtomicUsize::new(0);
    let first_err: Mutex<Option<String>> = Mutex::new(None);
    let chunk_idx_ref = &chunk_indices;
    let toc_ref = toc;
    let slots_ref = &slots;
    let next_ref = &next_pos;
    let err_ref = &first_err;

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            s.spawn(move || {
                let src = match open_sequential_source(src_path) {
                    Ok(f) => f,
                    Err(e) => {
                        if let Ok(mut g) = err_ref.lock() {
                            if g.is_none() {
                                *g = Some(format!("Open source for worker failed: {e}"));
                            }
                        }
                        return;
                    }
                };
                let mut comp_buf = Vec::with_capacity(4 * 1024 * 1024);
                let mut raw_buf = Vec::with_capacity(9 * 1024 * 1024);
                loop {
                    if shared.cancel.load(Ordering::Acquire) {
                        break;
                    }
                    if err_ref.lock().map(|g| g.is_some()).unwrap_or(false) {
                        break;
                    }
                    let pos = next_ref.fetch_add(1, Ordering::Relaxed);
                    if pos >= chunk_idx_ref.len() {
                        break;
                    }
                    let chunk = &toc_ref.chunks[chunk_idx_ref[pos]];
                    if let Err(e) = decode_chunk_into(&src, meta.data_offset, chunk, &mut comp_buf, &mut raw_buf) {
                        if let Ok(mut g) = err_ref.lock() {
                            if g.is_none() {
                                *g = Some(e);
                            }
                        }
                        break;
                    }
                    for sl in &chunk.slices {
                        let Some(ref slot) = slots_ref[sl.file_id] else {
                            continue;
                        };
                        let slice_bytes = &raw_buf[sl.chunk_off..sl.chunk_off + sl.len];
                        if let Err(e) = write_slot_slice(slot, sl.file_off, slice_bytes, shared) {
                            if let Ok(mut g) = err_ref.lock() {
                                if g.is_none() {
                                    *g = Some(e);
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner().ok().flatten() {
        return Err(err);
    }
    if shared.cancel.load(Ordering::Acquire) {
        return Err(tr("Распаковка отменена пользователем.", "Unpacking cancelled by user.").to_string());
    }
    for slot in &slots {
        if let Some(FileSlot::Multi { path, state }) = slot {
            let g = state.lock().unwrap_or_else(|e| e.into_inner());
            if g.next_off != g.total_size || !g.pending.is_empty() {
                return Err(format!(
                    "Incomplete OFB1 extraction for {}: wrote {} of {} bytes ({} pending slices)",
                    path.display(),
                    g.next_off,
                    g.total_size,
                    g.pending.len()
                ));
            }
        }
    }
    drop(slots);
    Ok(())
}

/// Phase A: Synchronously unpack Group 0 (bootstrap package metadata for pre-GUI render).
pub fn extract_bootstrap(
    exe_path: &Path,
    meta: &OfbOverlayMeta,
    toc: &OfbToc,
    dest_dir: &Path,
    shared: &Arc<UnpackShared>,
) -> Result<HashSet<PathBuf>, String> {
    let t0 = Instant::now();
    let skip_px = shared.skip_physx.load(Ordering::Acquire);
    let skip_vc = shared.skip_vcpp.load(Ordering::Acquire);
    let total_needed: u64 = toc
        .files
        .iter()
        .filter(|f| !(f.group == GROUP_PHYSX && skip_px) && !(f.group == GROUP_VCPP && skip_vc))
        .map(|f| f.size)
        .sum();
    prepare_unpack_root(dest_dir, total_needed)?;
    let mut created_dirs = HashSet::new();
    created_dirs.insert(dest_dir.to_path_buf());
    extract_group_chunks(
        exe_path,
        meta,
        toc,
        dest_dir,
        GROUP_BOOTSTRAP,
        1,
        shared,
        &mut created_dirs,
    )?;
    shared.boot_ms.store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
    shared.boot_done.store(true, Ordering::Release);
    shared.state_cv.notify_all();
    Ok(created_dirs)
}

/// Phase B: Multi-threaded priority extraction of Core -> optional PhysX -> optional VC++.
pub fn extract_remaining_groups(
    exe_path: &Path,
    meta: &OfbOverlayMeta,
    toc: &OfbToc,
    dest_dir: &Path,
    shared: &Arc<UnpackShared>,
    mut created_dirs: HashSet<PathBuf>,
) -> Result<(), String> {
    let t0 = Instant::now();
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8)
        .clamp(2, 16);
    shared.threads_used.store(threads, Ordering::Relaxed);

    if let Err(e) = extract_group_chunks(
        exe_path,
        meta,
        toc,
        dest_dir,
        GROUP_CORE,
        threads,
        shared,
        &mut created_dirs,
    ) {
        shared.set_error(e.clone());
        return Err(e);
    }
    let core_ms = t0.elapsed().as_millis() as u64;
    shared.core_ms.store(core_ms, Ordering::Relaxed);
    shared.core_done.store(true, Ordering::Release);
    shared.state_cv.notify_all();

    let skipped_physx = shared.skip_physx.load(Ordering::Acquire);
    if !skipped_physx {
        if let Err(e) = extract_group_chunks(
            exe_path,
            meta,
            toc,
            dest_dir,
            GROUP_PHYSX,
            threads,
            shared,
            &mut created_dirs,
        ) {
            shared.set_group_error(GROUP_PHYSX, e);
        }
    }
    shared.physx_done.store(true, Ordering::Release);
    shared.state_cv.notify_all();

    let skipped_vcpp = shared.skip_vcpp.load(Ordering::Acquire);
    if !skipped_vcpp {
        if let Err(e) = extract_group_chunks(
            exe_path,
            meta,
            toc,
            dest_dir,
            GROUP_VCPP,
            threads,
            shared,
            &mut created_dirs,
        ) {
            shared.set_group_error(GROUP_VCPP, e);
        }
    }
    shared.vcpp_done.store(true, Ordering::Release);

    let total_ms = shared
        .boot_ms
        .load(Ordering::Relaxed)
        .saturating_add(t0.elapsed().as_millis() as u64);
    shared.total_ms.store(total_ms, Ordering::Relaxed);
    let summary = format!(
        "[UNPACK] timings: threads={threads} boot={}ms core={}ms total={}ms skipped_physx={} skipped_vcpp={}",
        shared.boot_ms.load(Ordering::Relaxed),
        core_ms,
        total_ms,
        skipped_physx,
        skipped_vcpp
    );
    if let Ok(mut g) = shared.timings_line.lock() {
        *g = Some(summary);
    }
    shared.all_done.store(true, Ordering::Release);
    shared.state_cv.notify_all();
    if let Some(err) = shared.take_error() {
        return Err(err);
    }
    Ok(())
}

/// Extract the full OFB1 archive cleanly (all non-skipped groups), returning the shared timing summary.
pub fn extract_all_sync(
    exe_path: &Path,
    meta: &OfbOverlayMeta,
    toc: &OfbToc,
    dest_dir: &Path,
    skip_physx: bool,
    skip_vcpp: bool,
) -> Result<Arc<UnpackShared>, String> {
    let shared = UnpackShared::from_toc(toc);
    shared.skip_physx.store(skip_physx, Ordering::Release);
    shared.skip_vcpp.store(skip_vcpp, Ordering::Release);
    let created = extract_bootstrap(exe_path, meta, toc, dest_dir, &shared)?;
    extract_remaining_groups(exe_path, meta, toc, dest_dir, &shared, created)?;
    Ok(shared)
}

/// In-memory verification of every OFB1 chunk (Brotli decode + raw CRC32) without writing files.
pub fn verify_overlay(exe_path: &Path) -> Result<OfbVerifyReport, String> {
    let t0 = Instant::now();
    let meta = inspect_ofb_exe(exe_path)?
        .ok_or_else(|| tr("В файле отсутствует OFB1 архив.", "No OFB1 overlay archive present in executable.").to_string())?;
    let toc = load_toc(exe_path, &meta)?;

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(8)
        .clamp(2, 16)
        .min(toc.chunks.len().max(1));
    let next = AtomicUsize::new(0);
    let err_slot: Mutex<Option<String>> = Mutex::new(None);
    let toc_ref = &toc;
    let meta_ref = &meta;
    let next_ref = &next;
    let err_ref = &err_slot;

    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(move || {
                let src = match open_sequential_source(exe_path) {
                    Ok(f) => f,
                    Err(e) => {
                        if let Ok(mut g) = err_ref.lock() {
                            if g.is_none() {
                                *g = Some(format!("Open source failed: {e}"));
                            }
                        }
                        return;
                    }
                };
                let mut comp_buf = Vec::with_capacity(4 * 1024 * 1024);
                let mut raw_buf = Vec::with_capacity(9 * 1024 * 1024);
                loop {
                    if err_ref.lock().map(|g| g.is_some()).unwrap_or(false) {
                        break;
                    }
                    let i = next_ref.fetch_add(1, Ordering::Relaxed);
                    if i >= toc_ref.chunks.len() {
                        break;
                    }
                    if let Err(e) = decode_chunk_into(&src, meta_ref.data_offset, &toc_ref.chunks[i], &mut comp_buf, &mut raw_buf) {
                        if let Ok(mut g) = err_ref.lock() {
                            if g.is_none() {
                                *g = Some(e);
                            }
                        }
                        break;
                    }
                }
            });
        }
    });

    if let Some(err) = err_slot.into_inner().ok().flatten() {
        return Err(err);
    }

    let total_uncompressed_bytes: u64 = toc.files.iter().map(|f| f.size).sum();
    Ok(OfbVerifyReport {
        version: meta.version,
        file_count: toc.files.len(),
        chunk_count: toc.chunks.len(),
        total_uncompressed_bytes,
        elapsed_ms: t0.elapsed().as_millis(),
    })
}

/// Remove an SFX-owned temporary package directory (and empty parent) if cancelled, failed, or finished.
pub fn cleanup_partial_unpack_dir(dir: &Path) {
    let marker = dir.join(SFX_UNPACK_MARKER);
    if !is_real_dir(dir) || !marker.is_file() {
        return;
    }
    let all_ok = remove_dir_tree_clearing_readonly(dir, Some(&marker));
    if all_ok {
        clear_readonly_if_exists(&marker);
        if ofd_core::retry::retry_io(|| fs::remove_file(&marker)).is_ok()
            && ofd_core::retry::retry_io(|| fs::remove_dir(dir)).is_ok()
        {
            prune_empty_nvidia_ancestors(dir);
        } else {
            ofd_core::fs_win::schedule_dir_delete_on_reboot(dir, true, Some(&marker));
        }
    } else {
        ofd_core::fs_win::schedule_dir_delete_on_reboot(dir, true, Some(&marker));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ofd_core::constants::SFX_UNPACK_MARKER;
    use std::io::Write;

    fn write_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn write_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn write_u64(out: &mut Vec<u8>, v: u64) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn write_str(out: &mut Vec<u8>, s: &str) {
        let b = s.as_bytes();
        write_u16(out, b.len() as u16);
        out.extend_from_slice(b);
    }

    fn build_synthetic_ofb_payload(files: &[(&str, &[u8], u8)]) -> Vec<u8> {
        let mut dirs: Vec<String> = Vec::new();
        for (rel, _, _) in files {
            if let Some((parent, _)) = rel.rsplit_once('/') {
                if !dirs.iter().any(|d| d == parent) {
                    dirs.push(parent.to_string());
                }
            }
        }

        // Encode 1 chunk per group (testing Store and multi-slice)
        let mut chunk_blobs: Vec<Vec<u8>> = Vec::new();
        let mut chunk_meta: Vec<(u64, u32, u32, u32, u8, u8, Vec<(u32, u64, u32, u32)>)> = Vec::new();
        let mut data_off = 0u64;
        for grp in [GROUP_BOOTSTRAP, GROUP_CORE, GROUP_PHYSX, GROUP_VCPP] {
            let mut raw = Vec::new();
            let mut slices = Vec::new();
            for (fid, (_, data, fg)) in files.iter().enumerate() {
                if *fg != grp {
                    continue;
                }
                let coff = raw.len() as u32;
                raw.extend_from_slice(data);
                if !data.is_empty() {
                    slices.push((fid as u32, 0u64, coff, data.len() as u32));
                }
            }
            if !slices.is_empty() {
                let raw_crc = crc32fast::hash(&raw);
                let clen = raw.len() as u32;
                let ulen = raw.len() as u32;
                chunk_meta.push((data_off, clen, ulen, raw_crc, CODEC_STORE, grp, slices));
                data_off += clen as u64;
                chunk_blobs.push(raw);
            }
        }

        let mut toc = Vec::new();
        write_u32(&mut toc, dirs.len() as u32);
        for d in &dirs {
            write_str(&mut toc, d);
        }
        write_u32(&mut toc, files.len() as u32);
        for (rel, data, grp) in files {
            write_str(&mut toc, rel);
            write_u64(&mut toc, data.len() as u64);
            toc.push(*grp);
        }
        write_u32(&mut toc, chunk_meta.len() as u32);
        for (off, clen, ulen, crc, codec, grp, slices) in &chunk_meta {
            write_u64(&mut toc, *off);
            write_u32(&mut toc, *clen);
            write_u32(&mut toc, *ulen);
            write_u32(&mut toc, *crc);
            toc.push(*codec);
            toc.push(*grp);
            write_u32(&mut toc, slices.len() as u32);
            for (fid, foff, coff, slen) in slices {
                write_u32(&mut toc, *fid);
                write_u64(&mut toc, *foff);
                write_u32(&mut toc, *coff);
                write_u32(&mut toc, *slen);
            }
        }

        let toc_crc = crc32fast::hash(&toc);
        let total_len = OFB1_HEADER_LEN + (toc.len() as u64) + data_off;
        let mut out = Vec::with_capacity(total_len as usize);
        out.extend_from_slice(OFB1_MAGIC);
        write_u32(&mut out, OFB1_VERSION);
        write_u32(&mut out, toc_crc);
        write_u32(&mut out, toc.len() as u32);
        write_u64(&mut out, total_len);
        out.extend_from_slice(&toc);
        for blob in chunk_blobs {
            out.extend_from_slice(&blob);
        }
        out
    }

    fn build_fake_pe(raw_end: usize) -> Vec<u8> {
        let mut pe = vec![0u8; raw_end];
        pe[0..2].copy_from_slice(b"MZ");
        pe[0x3C..0x40].copy_from_slice(&64u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[64 + 6..64 + 8].copy_from_slice(&1u16.to_le_bytes());
        pe[64 + 20..64 + 22].copy_from_slice(&240u16.to_le_bytes());
        let sec = 64 + 24 + 240;
        pe[sec..sec + 6].copy_from_slice(b".rdata");
        pe[sec + 16..sec + 20].copy_from_slice(&((raw_end - 256) as u32).to_le_bytes());
        pe[sec + 20..sec + 24].copy_from_slice(&256u32.to_le_bytes());
        pe
    }

    #[test]
    fn safe_join_blocks_traversal_and_reserved_names() {
        let root = Path::new(r"C:\Temp\ofd_safe_join");
        assert!(safe_join(root, "../evil.exe").is_err());
        assert!(safe_join(root, r"C:\Windows\System32\cmd.exe").is_err());
        assert!(safe_join(root, "Display.Driver/CON.dll").is_err());
        assert!(safe_join(root, "Display.Driver/foo.txt:ads").is_err());
        assert!(safe_join(root, "").is_err());
        assert_eq!(
            safe_join(root, "Display.Driver/nv_dispi.inf").unwrap(),
            root.join("Display.Driver").join("nv_dispi.inf")
        );
    }

    #[test]
    fn inspect_and_extract_ofb_with_pe_isolation_and_optional_skip() {
        let dir = std::env::temp_dir().join("ofd_ofb_unit_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Plain PE without overlay returns Ok(None)
        let plain_pe = build_fake_pe(512);
        let plain_exe = dir.join("plain_setup.exe");
        fs::write(&plain_exe, &plain_pe).unwrap();
        assert!(inspect_ofb_exe(&plain_exe).unwrap().is_none());

        // Inject decoy markers inside PE .rdata to prove PE boundary isolation
        let mut pe = build_fake_pe(512);
        pe[260..264].copy_from_slice(OFB1_MAGIC);

        let cfg = b";!@OFD@!1\r\nversion=621.47\r\ninstall_dir=%SystemDrive%\\NVIDIA\\OpenFrankenDriver\\621.47\r\n;!@OFD_END@!\r\n";
        let payload = build_synthetic_ofb_payload(&[
            ("Showcase/package_meta.json", br#"{"driver_version":"621.47"}"#, GROUP_BOOTSTRAP),
            ("FrankenDriver/FrankenDriver.cer", b"CERT", GROUP_BOOTSTRAP),
            ("Display.Driver/nv_dispi.inf", b"[Version]\r\n", GROUP_CORE),
            ("PhysX/physx.dll", b"PHYSX_PAYLOAD", GROUP_PHYSX),
            ("MSVCRT/vc_redist.x64.exe", b"VCPP_PAYLOAD", GROUP_VCPP),
        ]);
        let fake_sig = vec![0xCCu8; 256];

        let exe = dir.join("mono_test.exe");
        {
            let mut f = File::create(&exe).unwrap();
            f.write_all(&pe).unwrap();
            f.write_all(cfg).unwrap();
            f.write_all(&payload).unwrap();
            f.write_all(&fake_sig).unwrap();
        }

        let rep = verify_overlay(&exe).unwrap();
        assert_eq!(rep.version, "621.47");
        assert_eq!(rep.file_count, 5);
        assert_eq!(rep.chunk_count, 4);

        let meta = inspect_ofb_exe(&exe).unwrap().unwrap();
        let toc = load_toc(&exe, &meta).unwrap();
        let out_dir = dir.join("unpacked");
        let shared = extract_all_sync(&exe, &meta, &toc, &out_dir, true, true).unwrap();
        assert!(shared.all_done.load(Ordering::Acquire));
        assert!(out_dir.join(SFX_UNPACK_MARKER).is_file());
        assert_eq!(
            fs::read(out_dir.join("Showcase").join("package_meta.json")).unwrap(),
            br#"{"driver_version":"621.47"}"#
        );
        assert_eq!(
            fs::read(out_dir.join("Display.Driver").join("nv_dispi.inf")).unwrap(),
            b"[Version]\r\n"
        );
        assert!(!out_dir.join("PhysX").join("physx.dll").exists());
        assert!(!out_dir.join("MSVCRT").exists());

        cleanup_partial_unpack_dir(&out_dir);
        assert!(!out_dir.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_real_brotli_chunk_and_rejects_corrupt_crc() {
        let raw_expected = b"HELLO BROTLI OFB1 ".repeat(8);
        let brotli_comp: &[u8] = &[
            27, 143, 0, 0, 196, 109, 108, 93, 199, 117, 92, 161, 40, 16, 132, 40, 34, 12, 10, 120,
            202, 14, 116, 121, 47, 210, 34, 10,
        ];
        let raw_crc = crc32fast::hash(&raw_expected);

        let mut toc = Vec::new();
        write_u32(&mut toc, 1);
        write_str(&mut toc, "Display.Driver");
        write_u32(&mut toc, 1);
        write_str(&mut toc, "Display.Driver/test_br.bin");
        write_u64(&mut toc, raw_expected.len() as u64);
        toc.push(GROUP_CORE);
        write_u32(&mut toc, 1);
        write_u64(&mut toc, 0);
        write_u32(&mut toc, brotli_comp.len() as u32);
        write_u32(&mut toc, raw_expected.len() as u32);
        write_u32(&mut toc, raw_crc);
        toc.push(CODEC_BROTLI);
        toc.push(GROUP_CORE);
        write_u32(&mut toc, 1);
        write_u32(&mut toc, 0);
        write_u64(&mut toc, 0);
        write_u32(&mut toc, 0);
        write_u32(&mut toc, raw_expected.len() as u32);

        let toc_crc = crc32fast::hash(&toc);
        let total_len = OFB1_HEADER_LEN + (toc.len() as u64) + (brotli_comp.len() as u64);
        let cfg = b";!@OFD@!1\r\nversion=621.47\r\n;!@OFD_END@!\r\n";

        let dir = std::env::temp_dir().join("ofd_ofb_brotli_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("br_test.exe");
        {
            let mut f = File::create(&exe).unwrap();
            f.write_all(&build_fake_pe(512)).unwrap();
            f.write_all(cfg).unwrap();
            f.write_all(OFB1_MAGIC).unwrap();
            f.write_all(&OFB1_VERSION.to_le_bytes()).unwrap();
            f.write_all(&toc_crc.to_le_bytes()).unwrap();
            f.write_all(&(toc.len() as u32).to_le_bytes()).unwrap();
            f.write_all(&total_len.to_le_bytes()).unwrap();
            f.write_all(&toc).unwrap();
            f.write_all(brotli_comp).unwrap();
        }

        let rep = verify_overlay(&exe).unwrap();
        assert_eq!(rep.total_uncompressed_bytes, raw_expected.len() as u64);

        let meta = inspect_ofb_exe(&exe).unwrap().unwrap();
        let toc_loaded = load_toc(&exe, &meta).unwrap();
        let out_dir = dir.join("out");
        extract_all_sync(&exe, &meta, &toc_loaded, &out_dir, false, false).unwrap();
        assert_eq!(
            fs::read(out_dir.join("Display.Driver").join("test_br.bin")).unwrap(),
            raw_expected
        );

        // Corrupt last payload byte -> verify_overlay must fail with CRC or Brotli error
        let mut bad = fs::read(&exe).unwrap();
        let last = bad.len() - 1;
        bad[last] ^= 0xFF;
        let bad_exe = dir.join("br_bad.exe");
        fs::write(&bad_exe, bad).unwrap();
        assert!(verify_overlay(&bad_exe).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpack_shared_isolates_group_errors_across_physx_and_vcpp() {
        let toc = OfbToc {
            dirs: vec![],
            files: vec![],
            chunks: vec![],
        };
        let shared = UnpackShared::from_toc(&toc);
        shared.set_group_error(GROUP_PHYSX, "physx corrupt".into());
        shared.set_group_error(GROUP_VCPP, "vcpp corrupt".into());
        assert_eq!(shared.take_error_for(false, true).as_deref(), Some("vcpp corrupt"));
        assert_eq!(shared.take_error_for(true, false).as_deref(), Some("physx corrupt"));
        assert_eq!(shared.take_error_for(false, false), None);
    }

    #[test]
    fn inspect_ofb_exe_rejects_missing_version_and_truncated_archive() {
        let dir = std::env::temp_dir().join(format!("ofd_ofb_reject_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let pe = build_fake_pe(512);
        let no_ver = b";!@OFD@!1\r\ninstall_dir=C:\\Temp\\x\r\n;!@OFD_END@!\r\nOFB1";
        let mut blob_nv = pe.clone();
        blob_nv.extend_from_slice(no_ver);
        blob_nv.extend_from_slice(&[0u8; 32]);
        let exe_nv = dir.join("nover.exe");
        fs::write(&exe_nv, blob_nv).unwrap();
        assert!(inspect_ofb_exe(&exe_nv).is_err());

        let cfg = b";!@OFD@!1\r\nversion=625.10\r\n;!@OFD_END@!\r\n";
        let mut trunc = pe;
        trunc.extend_from_slice(cfg);
        trunc.extend_from_slice(OFB1_MAGIC);
        trunc.extend_from_slice(&OFB1_VERSION.to_le_bytes());
        trunc.extend_from_slice(&0u32.to_le_bytes()); // toc_crc
        trunc.extend_from_slice(&500u32.to_le_bytes()); // toc_len larger than file
        trunc.extend_from_slice(&1000u64.to_le_bytes()); // total_len larger than file
        let exe_tr = dir.join("trunc.exe");
        fs::write(&exe_tr, trunc).unwrap();
        assert!(inspect_ofb_exe(&exe_tr).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_partial_unpack_dir_removes_nested_readonly_and_empty_nvidia_parents() {
        let parent = std::env::temp_dir().join(format!("ofd_ofb_ro_dir_{}", std::process::id()));
        let dir = parent.join("621.47");
        let sub = dir.join("Display.NVCPL");
        let _ = fs::remove_dir_all(&parent);
        fs::create_dir_all(&sub).unwrap();
        fs::write(dir.join(SFX_UNPACK_MARKER), b"1\n").unwrap();
        let eula = sub.join("EULA.txt");
        fs::write(&eula, b"eula").unwrap();
        let mut perms = fs::metadata(&eula).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&eula, perms).unwrap();

        cleanup_partial_unpack_dir(&dir);
        assert!(!dir.exists());
        assert!(!parent.exists());

        let gp = std::env::temp_dir().join(format!("ofd_ofb_gp_{}", std::process::id())).join("NVIDIA");
        let ofd_p = gp.join("OpenFrankenDriver");
        let vdir = ofd_p.join("621.47");
        let _ = fs::remove_dir_all(gp.parent().unwrap());
        fs::create_dir_all(&vdir).unwrap();
        fs::write(vdir.join(SFX_UNPACK_MARKER), b"1\n").unwrap();
        cleanup_partial_unpack_dir(&vdir);
        assert!(!gp.exists(), "empty NVIDIA grandparent folder must be removed");

        fs::create_dir_all(&vdir).unwrap();
        fs::write(vdir.join(SFX_UNPACK_MARKER), b"1\n").unwrap();
        let keep = gp.join("user_driver_backup.exe");
        fs::write(&keep, b"user").unwrap();
        cleanup_partial_unpack_dir(&vdir);
        assert!(!ofd_p.exists());
        assert!(keep.is_file(), "user file in NVIDIA root must be preserved");
        let _ = fs::remove_dir_all(gp.parent().unwrap());
    }

    #[test]
    fn seq_multi_writer_handles_out_of_order_chunks() {
        let dir = std::env::temp_dir().join(format!("ofd_seq_ooo_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("multi.bin");

        let p0 = b"PART0_AAAA".repeat(64);
        let p1 = b"PART1_BBBB".repeat(64);
        let p2 = b"PART2_CCCC".repeat(32);
        let total = (p0.len() + p1.len() + p2.len()) as u64;

        let toc = OfbToc {
            dirs: vec![],
            files: vec![OfbFileEntry {
                rel_path: "multi.bin".into(),
                size: total,
                group: GROUP_CORE,
            }],
            chunks: vec![],
        };
        let shared = UnpackShared::from_toc(&toc);
        let slot = FileSlot::Multi {
            path: file_path.clone(),
            state: Mutex::new(SeqFileState {
                file: None,
                next_off: 0,
                total_size: total,
                writing: false,
                pending: BTreeMap::new(),
            }),
        };

        // Deliver chunks intentionally out of order: p2 -> p1 -> p0
        write_slot_slice(&slot, (p0.len() + p1.len()) as u64, &p2, &shared).unwrap();
        assert!(!file_path.exists(), "must not create/seek_write past VDL before offset 0 arrives");
        write_slot_slice(&slot, p0.len() as u64, &p1, &shared).unwrap();
        assert!(!file_path.exists(), "still waiting for offset 0");
        write_slot_slice(&slot, 0, &p0, &shared).unwrap();

        let mut expected = Vec::new();
        expected.extend_from_slice(&p0);
        expected.extend_from_slice(&p1);
        expected.extend_from_slice(&p2);
        assert_eq!(fs::read(&file_path).unwrap(), expected);
        assert_eq!(shared.bytes_done.load(Ordering::Relaxed), total);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_toc_rejects_gaps_overlaps_zero_slices_and_prune_spares_non_nvidia_temp() {
        let make_toc = |slices: Vec<(u32, u64, u32, u32)>, file_size: u64, ulen: u32| {
            let mut toc = Vec::new();
            write_u32(&mut toc, 1);
            write_str(&mut toc, "Display.Driver");
            write_u32(&mut toc, 1);
            write_str(&mut toc, "Display.Driver/a.bin");
            write_u64(&mut toc, file_size);
            toc.push(GROUP_CORE);
            write_u32(&mut toc, 1); // 1 chunk
            write_u64(&mut toc, 0);
            write_u32(&mut toc, ulen);
            write_u32(&mut toc, ulen);
            write_u32(&mut toc, 0);
            toc.push(CODEC_STORE);
            toc.push(GROUP_CORE);
            write_u32(&mut toc, slices.len() as u32);
            for (fid, foff, coff, len) in slices {
                write_u32(&mut toc, fid);
                write_u64(&mut toc, foff);
                write_u32(&mut toc, coff);
                write_u32(&mut toc, len);
            }
            toc
        };

        // Valid contiguous coverage [0..60) + [60..100)
        assert!(parse_toc_bytes(&make_toc(vec![(0, 0, 0, 60), (0, 60, 60, 40)], 100, 100), 100).is_ok());
        // Gap at [50..60)
        assert!(parse_toc_bytes(&make_toc(vec![(0, 0, 0, 50), (0, 60, 60, 40)], 100, 100), 100).is_err());
        // Overlap [0..60) + [50..100)
        assert!(parse_toc_bytes(&make_toc(vec![(0, 0, 0, 60), (0, 50, 50, 50)], 100, 100), 100).is_err());
        // Zero-length slice
        assert!(parse_toc_bytes(&make_toc(vec![(0, 0, 0, 0)], 100, 100), 100).is_err());
        // Non-empty file with missing slices
        assert!(parse_toc_bytes(&make_toc(vec![], 100, 100), 100).is_err());

        // prune_empty_nvidia_ancestors must NEVER remove %TEMP% / Temp parent even when empty
        let temp_wrap = std::env::temp_dir()
            .join(format!("ofd_protected_temp_{}", std::process::id()))
            .join("Temp");
        let child = temp_wrap.join("ofd_cli_1");
        let _ = fs::remove_dir_all(temp_wrap.parent().unwrap());
        fs::create_dir_all(&child).unwrap();
        fs::remove_dir(&child).unwrap();
        ofd_core::fs_win::prune_empty_nvidia_ancestors(&child);
        assert!(temp_wrap.is_dir(), "protected Temp parent folder must not be deleted");
        let _ = fs::remove_dir_all(temp_wrap.parent().unwrap());
    }

    #[test]
    #[ignore]
    fn verify_real_monolithic_exe_extracts() {
        let exe = std::env::var_os("OFD_TEST_EXE")
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .unwrap_or_else(|| {
                let mut cands: Vec<PathBuf> = Vec::new();
                for dir in [Path::new(r"C:\drivers"), Path::new(".."), Path::new("../..")] {
                    if let Ok(rd) = fs::read_dir(dir) {
                        for ent in rd.flatten() {
                            let p = ent.path();
                            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                                if (name.starts_with("OpenFrankenDriver_v2_") || name.starts_with("OpenFrankenDriver_v2.")) && name.ends_with(".exe") {
                                    cands.push(p);
                                }
                            }
                        }
                    }
                }
                cands.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
                cands.pop().unwrap_or_else(|| PathBuf::from(r"C:\drivers\OpenFrankenDriver_v2_missing.exe"))
            });
        assert!(exe.is_file(), "Monolithic exe missing (pass OFD_TEST_EXE): {}", exe.display());

        let rep = verify_overlay(&exe).expect("verify_overlay failed on real monolithic exe");
        let meta = inspect_ofb_exe(&exe).expect("inspect_ofb_exe").expect("missing OFB1 overlay");
        let toc = load_toc(&exe, &meta).expect("load_toc failed");
        let out_dir = std::env::temp_dir().join("ofd_verify_ofb1_extract");
        cleanup_partial_unpack_dir(&out_dir);
        let _ = fs::remove_dir_all(&out_dir);

        let shared = UnpackShared::from_toc(&toc);
        let t0 = Instant::now();
        let created = extract_bootstrap(&exe, &meta, &toc, &out_dir, &shared).expect("extract_bootstrap failed");
        let boot_ms = shared.boot_ms.load(Ordering::Relaxed);
        extract_remaining_groups(&exe, &meta, &toc, &out_dir, &shared, created).expect("extract_remaining_groups failed");
        let elapsed = t0.elapsed().as_secs_f64();

        assert!(out_dir.join("uninstaller.exe").is_file(), "uninstaller.exe missing after extract");
        assert!(out_dir.join("PhysX").join("physx_manifest.json").is_file(), "physx_manifest.json missing");
        let pkg_meta = fs::read_to_string(out_dir.join("Showcase").join("package_meta.json")).expect("package_meta.json");
        assert!(pkg_meta.contains(&meta.version), "package_meta.json missing version {}: {pkg_meta}", meta.version);
        assert!(out_dir.join("Display.Driver").join("nv_dispi.inf").is_file(), "nv_dispi.inf missing");
        assert!(out_dir.join("Display.Driver").join("nv_disp.cat").is_file(), "nv_disp.cat missing");

        eprintln!(
            "REAL_MONOLITHIC_VERIFY_OK: version={}, boot_ms={}, core_ms={}, total={:.3}s, threads={}, files={}, chunks={}, bytes={}",
            rep.version,
            boot_ms,
            shared.core_ms.load(Ordering::Relaxed),
            elapsed,
            shared.threads_used.load(Ordering::Relaxed),
            rep.file_count,
            rep.chunk_count,
            rep.total_uncompressed_bytes
        );
        cleanup_partial_unpack_dir(&out_dir);
    }
}
