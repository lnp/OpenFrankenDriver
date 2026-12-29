#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use super::gdi::hash2_u32;
use super::win_ffi::*;
use crate::gpu::{PackageMeta, SystemSummary};
use crate::installer::{InstallOptions, InstallReport};
use crate::slides::SlideItem;

/// Shared desktop/tower/monitor coordinates shared between mascot physics and GDI+ rendering.
#[derive(Clone, Copy)]
pub(super) struct DeskGeometry {
    pub(super) right_edge: f64,
    pub(super) floor_y: f64,
    pub(super) tw_w: f64,
    pub(super) tw_h: f64,
    pub(super) tw_dx: f64,
    pub(super) tw_dy: f64,
    pub(super) tw_x: f64,
    pub(super) tw_y: f64,
    pub(super) mon_x: f64,
    pub(super) sleep_x: f64,
    pub(super) sleep_y: f64,
}

impl DeskGeometry {
    pub(super) fn for_sidebar(sb_w: i32, ch: i32, dpi: i32, margin_r: i32, margin_b: i32) -> Self {
        let scale = (dpi as f64) / 96.0;
        let right_edge = (sb_w - margin_r) as f64;
        let floor_y = (ch - margin_b) as f64;
        let tw_w = 28.0 * scale;
        let tw_h = 58.0 * scale;
        let tw_dx = 10.0 * scale;
        let tw_dy = 6.0 * scale;
        let tw_x = right_edge - tw_w - tw_dx - 2.0 * scale;
        let tw_y = floor_y - tw_h;
        let mon_x = right_edge - 109.0 * scale;
        let sleep_x = tw_x + tw_w * 0.5 + tw_dx * 0.45;
        let sleep_y = tw_y + tw_dy * 0.45;
        Self { right_edge, floor_y, tw_w, tw_h, tw_dx, tw_dy, tw_x, tw_y, mon_x, sleep_x, sleep_y }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Screen {
    Components,
    Installing,
    Done,
    UninstallConfirm,
    Uninstalling,
    UninstallDone,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum HitId {
    None,
    BtnCopyLog,
    BtnGitHub,
    BtnWinMin,
    BtnWinClose,
    DisabledClose,
    TabCrtSys,
    TabCrtLog,
    ChkNvcpl,
    ChkHdaudio,
    ChkPhysx,
    ChkVcpp,
    ChkNvpi,
    ChkClean,
    ChkBlockWu,
    ChkEacCompat,
    BtnInstall,
    BtnCancel,
    ShowcaseArea,
    DotTrack,
    BtnDonePrimary,
    BtnDoneClose,
    BtnUninstallConfirm,
    BtnUninstallBack,
    BtnBoosty,
}

pub(super) struct HitRect {
    pub(super) id: HitId,
    pub(super) rect: RECT,
}

pub(super) struct WorkerProgress {
    pub(super) percent: u32,
    pub(super) status: String,
    pub(super) crt_lines: Vec<String>,
    pub(super) install_res: Option<Result<InstallReport, String>>,
    pub(super) uninstall_res: Option<Result<bool, String>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CatBehavior {
    SleepPc,
    PcBelly,
    WakePc,
    HopOffPc,
    PrepJumpPc,
    JumpToPc,
    BellyBliss,
    PlayCaught,
    RecoverBelly,
    AmbushDrop,
    AmbushCursor,
    PounceCatch,
    PounceCursor,
    SwatCursor,
    ChaseRun,
    SidePounce,
    SitWatchUp,
    WallReach,
    HopGrab,
    RearBatLog,
    Walk,
    Loaf,
    Groom,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CatchPlayMode {
    BunnyKicks = 0,
    PawJuggle = 1,
    MouthShake = 2,
    FloorRoll = 3,
    HighToss = 4,
    OrbitSpin = 5,
    PounceSlam = 6,
}

#[derive(Clone, Copy)]
pub(super) struct LogShard {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) tx: f64,
    pub(super) ty: f64,
    pub(super) vx: f64,
    pub(super) vy: f64,
    pub(super) life: f64,
    pub(super) max_life: f64,
    pub(super) is_bright: bool,
}

#[derive(Clone, Copy)]
pub(super) struct HeartParticle {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) vx: f64,
    pub(super) vy: f64,
    pub(super) life: f64,
    pub(super) tint_idx: usize,
}

#[derive(Clone, Copy)]
pub(super) struct ShatterSlot {
    pub(super) row: usize,
    pub(super) col: usize,
    pub(super) life: f64,
}

pub(super) struct CaughtRibbon {
    pub(super) glyph_idx: usize,
    pub(super) is_red: bool,
    pub(super) mode: CatchPlayMode,
    pub(super) vx: f64,
    pub(super) vy: f64,
    pub(super) nodes_x: [f64; 6],
    pub(super) nodes_y: [f64; 6],
}

pub(super) struct CatState {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) on_pc: bool,
    pub(super) target_x: f64,
    pub(super) dir: f64,
    pub(super) behavior: CatBehavior,
    pub(super) timer: f64,
    pub(super) phase: f64,
    pub(super) sleep_timer: f64,
    pub(super) hop_from_x: f64,
    pub(super) hop_from_y: f64,
    pub(super) hop_p: f64,
    pub(super) rear_amt: f64,
    pub(super) belly_roll: f64,
    pub(super) pending_belly_t: f64,
    pub(super) belly_t: f64,
    pub(super) hind_step_phase: f64,
    pub(super) step_vel: f64,
    pub(super) walk_cycle: f64,
    pub(super) hip_sway: f64,
    pub(super) active_paw: i32,
    pub(super) paw_extend: f64,
    pub(super) poke_flick: f64,
    pub(super) poke_wait: f64,
    pub(super) jump_y: f64,
    pub(super) jump_v: f64,
    pub(super) jump_vx: f64,
    pub(super) hop_cooldown: f64,
    pub(super) pc_return_cooldown: f64,
    pub(super) wants_pc_jump: bool,
    pub(super) low_cycle_t: f64,
    pub(super) low_play_budget: f64,
    pub(super) low_rest_t: f64,
    pub(super) tease_time: f64,
    pub(super) target_col_idx: usize,
    pub(super) next_play_mode: usize,
    pub(super) interesting_seq: u32,
    pub(super) caught: Option<CaughtRibbon>,
    pub(super) poke_times_ms: Vec<u64>,
    pub(super) boosty_banner_t: f64,
    pub(super) blink_t: f64,
    pub(super) rng_state: u32,
    pub(super) mouse_active: bool,
    pub(super) mouse_x: f64,
    pub(super) mouse_y: f64,
    pub(super) mouse_speed: f64,
    pub(super) last_move_ms: u64,
    pub(super) bored_timeout_ms: u64,
    pub(super) cursor_bored: bool,
    pub(super) last_tick_ms: u64,
    pub(super) paw_tip_x: f64,
    pub(super) paw_tip_y: f64,
    pub(super) paw_touching: bool,
    pub(super) rain_init: bool,
    pub(super) rain_y: [f64; 40],
    pub(super) rain_speed: [f64; 40],
    pub(super) rain_red: [bool; 40],
    pub(super) rain_interesting: [bool; 40],
    pub(super) rain_sway_x: [f64; 40],
    pub(super) rain_sway_v: [f64; 40],
    pub(super) rain_flash: [f64; 40],
    pub(super) shards: Vec<LogShard>,
    pub(super) shattered: Vec<ShatterSlot>,
    pub(super) hearts: Vec<HeartParticle>,
}

impl CatState {
    pub(super) fn new(now_ms: u64) -> Self {
        let dg = DeskGeometry::for_sidebar(284, 580, 96, 22, 10);
        let mut s = Self {
            x: dg.sleep_x,
            y: dg.sleep_y,
            on_pc: true,
            target_x: 110.0,
            dir: -1.0,
            behavior: CatBehavior::SleepPc,
            timer: 7.5,
            phase: 0.0,
            sleep_timer: 7.5,
            hop_from_x: dg.sleep_x,
            hop_from_y: dg.sleep_y,
            hop_p: 0.0,
            rear_amt: 0.0,
            belly_roll: 0.0,
            pending_belly_t: 0.0,
            belly_t: 0.0,
            hind_step_phase: 0.0,
            step_vel: 0.0,
            walk_cycle: 0.0,
            hip_sway: 0.0,
            active_paw: 1,
            paw_extend: 0.0,
            poke_flick: 0.0,
            poke_wait: 0.4,
            jump_y: 0.0,
            jump_v: 0.0,
            jump_vx: 0.0,
            hop_cooldown: 0.0,
            pc_return_cooldown: 14.0,
            wants_pc_jump: false,
            low_cycle_t: 0.0,
            low_play_budget: 4.8,
            low_rest_t: 0.0,
            tease_time: 0.0,
            target_col_idx: 8,
            next_play_mode: 0,
            interesting_seq: 1,
            caught: None,
            poke_times_ms: Vec::new(),
            boosty_banner_t: 0.0,
            blink_t: 2.2,
            rng_state: 0x9E37_79B9,
            mouse_active: false,
            mouse_x: 0.0,
            mouse_y: 0.0,
            mouse_speed: 0.0,
            last_move_ms: now_ms,
            bored_timeout_ms: 11_400,
            cursor_bored: false,
            last_tick_ms: now_ms,
            paw_tip_x: 118.0,
            paw_tip_y: 500.0,
            paw_touching: false,
            rain_init: false,
            rain_y: [0.0; 40],
            rain_speed: [34.0; 40],
            rain_red: [false; 40],
            rain_interesting: [false; 40],
            rain_sway_x: [0.0; 40],
            rain_sway_v: [0.0; 40],
            rain_flash: [0.0; 40],
            shards: Vec::new(),
            shattered: Vec::new(),
            hearts: Vec::new(),
        };
        for gx in 0..40 {
            s.rain_speed[gx] = 32.0 + hash2_u32(gx as i32, 77) * 26.0;
            s.rain_red[gx] = hash2_u32(gx as i32 + 5, 37) < 0.14;
            s.rain_interesting[gx] = gx % 7 == 2;
        }
        s
    }

    pub(super) fn next_rand(&mut self) -> f64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x as f64) / (u32::MAX as f64)
    }
}

/// Package-present optional components matching installer directory checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ComponentAvailability {
    pub(crate) nvcpl: bool,
    pub(crate) hdaudio: bool,
    pub(crate) physx: bool,
    pub(crate) nvpi: bool,
    pub(crate) vcpp: bool,
    pub(crate) eac_compat: bool,
}

impl Default for ComponentAvailability {
    fn default() -> Self {
        Self { nvcpl: true, hdaudio: true, physx: true, nvpi: true, vcpp: true, eac_compat: false }
    }
}

impl ComponentAvailability {
    #[cfg(test)]
    pub(crate) fn detect(pkg_root: &std::path::Path) -> Self {
        Self::detect_with_ops(&crate::sys_ops::LiveWin32Ops, pkg_root)
    }

    pub(crate) fn detect_with_ops(ops: &dyn crate::sys_ops::SystemOps, pkg_root: &std::path::Path) -> Self {
        let franken = pkg_root.join("FrankenDriver");
        Self {
            nvcpl: ops.path_is_dir(&pkg_root.join("Display.NVCPL")),
            hdaudio: ops.path_is_dir(&pkg_root.join("HDAudio")),
            physx: ops.path_is_file(&pkg_root.join("PhysX").join("physx_manifest.json")),
            nvpi: ops.path_is_file(&pkg_root.join("NVProfileInspector").join("nvidiaProfileInspector.exe")),
            vcpp: ops.path_is_dir(&pkg_root.join("MSVCRT")),
            eac_compat: ops.path_is_file(&franken.join("nv_disp_whql_orig.cat"))
                && ops.path_is_file(&franken.join("nv_disp_eac.cat")),
        }
    }

    pub(crate) fn detect_with_ofb_toc(toc: &crate::ofb_archive::OfbToc) -> Self {
        let mut avail = Self {
            nvcpl: false,
            hdaudio: false,
            physx: false,
            nvpi: false,
            vcpp: false,
            eac_compat: false,
        };
        let mut has_eac_whql = false;
        let mut has_eac_disp = false;
        for f in &toc.files {
            let low = f.rel_path.replace('\\', "/").to_ascii_lowercase();
            if low.starts_with("display.nvcpl/") {
                avail.nvcpl = true;
            } else if low.starts_with("hdaudio/") {
                avail.hdaudio = true;
            } else if low == "physx/physx_manifest.json" {
                avail.physx = true;
            } else if low == "nvprofileinspector/nvidiaprofileinspector.exe" {
                avail.nvpi = true;
            } else if low.starts_with("msvcrt/") {
                avail.vcpp = true;
            } else if low == "frankendriver/nv_disp_whql_orig.cat" {
                has_eac_whql = true;
            } else if low == "frankendriver/nv_disp_eac.cat" {
                has_eac_disp = true;
            }
        }
        avail.eac_compat = has_eac_whql && has_eac_disp;
        avail
    }
}

#[derive(Default)]
pub(super) struct FontCache {
    pub(super) dpi: i32,
    pub(super) entries: Vec<((bool, i32, i32, bool), HFONT)>,
}

impl FontCache {
    pub(super) unsafe fn clear(&mut self) {
        for (_, f) in self.entries.drain(..) {
            if !f.is_null() {
                DeleteObject(f as HGDIOBJ);
            }
        }
        self.dpi = 0;
    }
}

impl Drop for FontCache {
    fn drop(&mut self) {
        unsafe { self.clear(); }
    }
}

pub(super) struct AppState {
    pub(super) pkg_root: PathBuf,
    pub(super) meta: PackageMeta,
    pub(super) sys: SystemSummary,
    pub(super) avail: ComponentAvailability,
    pub(super) opts: InstallOptions,
    pub(super) slides: Vec<SlideItem>,
    pub(super) slide_idx: usize,
    pub(super) slide_visual_pos: f32,
    pub(super) card_from_idx: usize,
    pub(super) card_to_idx: usize,
    pub(super) card_morph_t: f32,
    pub(super) card_morph_fwd: bool,
    pub(super) showcase_rc: RECT,
    pub(super) swipe_active: bool,
    pub(super) swipe_start_x: f64,
    pub(super) swipe_start_y: f64,
    pub(super) swipe_dx: f64,
    pub(super) swipe_dy: f64,
    pub(super) swipe_max_dist: f64,
    pub(super) swipe_switched: bool,
    pub(super) card_x: f64,
    pub(super) card_y: f64,
    pub(super) card_vx: f64,
    pub(super) card_vy: f64,
    pub(super) last_jelly_ms: u64,
    pub(super) last_paint_ms: u64,
    pub(super) showcase_dib: super::showcase_v12::ShowcaseDibCache,
    pub(super) backbuf: ofd_core::gdi_shared::BackBuffer,
    pub(super) last_paint_cw_ch: (i32, i32),
    pub(super) fonts: FontCache,
    pub(super) dots_first_cx: f32,
    pub(super) dots_step_x: f32,
    pub(super) dots_dragging: bool,
    pub(super) dots_hover_idx: Option<usize>,
    pub(super) screen: Screen,
    pub(super) dpi: i32,
    pub(super) last_work_w: i32,
    pub(super) last_work_h: i32,
    pub(super) user_moved: bool,
    pub(super) drag_start_pos: Option<(i32, i32)>,
    pub(super) hover: HitId,
    pub(super) hits: Vec<HitRect>,
    pub(super) progress: u32,
    pub(super) status_text: String,
    pub(super) install_report: Option<InstallReport>,
    pub(super) error_text: Option<String>,
    pub(super) uninstall_reboot: bool,
    pub(super) uninstall_succeeded: bool,
    pub(super) worker: Arc<Mutex<WorkerProgress>>,
    pub(super) unpack_shared: Option<Arc<crate::ofb_archive::UnpackShared>>,
    pub(super) had_overlay_unpack: bool,
    pub(super) unpack_active: bool,
    pub(super) unpack_all_done: bool,
    pub(super) unpack_pct: u32,
    pub(super) unpack_done_bytes: u64,
    pub(super) unpack_total_bytes: u64,
    pub(super) unpack_elapsed_ms: u64,
    pub(super) unpack_error: Option<String>,
    pub(super) unpack_crt_stage: u8,
    pub(super) window_alive: Arc<AtomicBool>,
    pub(super) should_reboot_on_exit: bool,
    pub(super) started_in_uninstall: bool,
    pub(super) crt_tab: u8, // 0 = Система, 1 = Live MM:SS log
    pub(super) crt_stream: String,
    pub(super) crt_stream_epoch: u64,
    pub(super) crt_char_phases: Vec<u8>,
    pub(super) crt_revealed_chars: usize,
    pub(super) crt_wrap_cache_key: (usize, u64, i32, i32),
    pub(super) crt_wrap_cache: Vec<Vec<(char, u8)>>,
    pub(super) slide_txt_cache: ((usize, i32, i32, bool), i32, i32, i32),
    pub(super) crt_blink_on: bool,
    pub(super) install_start_ms: Option<u64>,
    pub(super) install_end_ms: Option<u64>,
    pub(super) copied_until_ms: u64,
    pub(super) anim_start_ms: u64,
    pub(super) morph_start_ms: u64,
    pub(super) morph_from_idx: u8,
    pub(super) morph_to_idx: u8,
    pub(super) stage_fx_variant: u8,
    pub(super) cat: CatState,
}

impl AppState {
    pub(super) fn trigger_stage_morph(&mut self, from_idx: u8, to_idx: u8, now_ms: u64) {
        self.morph_from_idx = from_idx;
        self.morph_to_idx = to_idx;
        self.morph_start_ms = now_ms;
        // Randomly alternate between #01 (TNT Red Ignition) and #09 (Shrapnel Scatter + Cheek Puff)
        self.stage_fx_variant = if self.cat.next_rand() < 0.5 { 1 } else { 9 };
    }

    pub(super) fn poll_unpack_state(&mut self, now_ms: u64) -> bool {
        if !self.had_overlay_unpack {
            return false;
        }
        let Some(u) = self.unpack_shared.clone() else {
            return false;
        };
        let (want_physx, want_vcpp) = if self.screen == Screen::Components {
            let wp = self.avail.physx && self.opts.install_physx;
            let wv = self.avail.vcpp && self.opts.install_vcpp && !(self.sys.vc_x64_ok && self.sys.vc_x86_ok);
            (wp, wv)
        } else {
            (
                !u.skip_physx.load(std::sync::atomic::Ordering::Acquire),
                !u.skip_vcpp.load(std::sync::atomic::Ordering::Acquire),
            )
        };
        let pct = u.progress_pct();
        let tot_b = u.active_total_bytes();
        let done_b = u.bytes_done.load(std::sync::atomic::Ordering::Relaxed).min(tot_b);
        let core_done = u.core_done.load(std::sync::atomic::Ordering::Acquire);
        let all_done = u.all_done.load(std::sync::atomic::Ordering::Acquire);
        let err_opt = u.take_error_for(want_physx, want_vcpp);
        let mut changed = false;

        if pct != self.unpack_pct || done_b != self.unpack_done_bytes || tot_b != self.unpack_total_bytes {
            self.unpack_pct = pct;
            self.unpack_done_bytes = done_b;
            self.unpack_total_bytes = tot_b;
            changed = true;
        }
        if err_opt.is_none() && self.unpack_error.is_some() {
            self.unpack_error = None;
            if self.screen == Screen::Components {
                self.trigger_stage_morph(5, 0, now_ms);
            }
            changed = true;
        }
        if let Some(err) = err_opt {
            if self.unpack_error.as_deref() != Some(err.as_str()) {
                crate::win32::log_line(&format!("OFB1 UNPACK ERROR: {err}"));
                let from_word = if self.unpack_active { 6 } else { 0 };
                self.unpack_error = Some(err);
                self.unpack_all_done = false;
                self.unpack_active = false;
                if self.screen == Screen::Components {
                    self.trigger_stage_morph(from_word, 5, now_ms);
                }
                return true;
            }
        }

        let finished_stage = if self.screen == Screen::Installing { core_done } else { all_done };
        if self.unpack_active && finished_stage {
            self.unpack_active = false;
            if all_done {
                self.unpack_pct = 100;
                self.unpack_done_bytes = self.unpack_total_bytes;
                self.unpack_elapsed_ms = u.total_ms.load(std::sync::atomic::Ordering::Relaxed);
                self.unpack_all_done = true;
            }
            let target_word = match self.screen {
                Screen::Installing => 1,
                Screen::Done => if self.error_text.is_some() { 5 } else { 2 },
                _ => 0,
            };
            self.trigger_stage_morph(6, target_word, now_ms);
            changed = true;
        } else if !self.unpack_all_done && all_done && self.unpack_error.is_none() {
            self.unpack_all_done = true;
            self.unpack_pct = 100;
            self.unpack_done_bytes = self.unpack_total_bytes;
            self.unpack_elapsed_ms = u.total_ms.load(std::sync::atomic::Ordering::Relaxed);
            changed = true;
        }

        if matches!(self.screen, Screen::Installing) && self.unpack_error.is_none() {
            let mut toks = Vec::new();
            if self.unpack_crt_stage < 1 && core_done {
                self.unpack_crt_stage = 1;
                toks.push("OFB1:CORE.OK".to_string());
            }
            if self.unpack_crt_stage < 2 && self.unpack_all_done {
                self.unpack_crt_stage = 2;
                let sec = (self.unpack_elapsed_ms as f64) / 1000.0;
                toks.push(format!("OFB1:UNPACK_OK[{sec:.1}s]"));
            }
            if !toks.is_empty() {
                let ph = self.current_crt_phase();
                self.push_crt_tokens(&toks, ph);
                changed = true;
            }
        }
        changed
    }

    pub(super) fn current_crt_phase(&self) -> u8 {
        let vc_needed = self.opts.install_vcpp && !(self.sys.vc_x64_ok && self.sys.vc_x86_ok);
        let has_step3 = self.opts.install_physx || self.opts.install_nvpi || vc_needed;
        if self.error_text.is_none() && (matches!(self.screen, Screen::Done | Screen::UninstallDone) || self.progress >= 100) {
            6
        } else if self.progress >= 97 {
            5
        } else if self.progress >= 90 && self.opts.install_nvcpl {
            4
        } else if self.progress >= 75 && has_step3 {
            3
        } else if self.progress >= 64 && self.opts.install_hdaudio {
            2
        } else if self.progress >= 32 {
            1
        } else {
            0
        }
    }

    pub(super) fn push_crt_tokens(&mut self, tokens: &[String], phase: u8) {
        if !tokens.is_empty() {
            self.crt_stream_epoch = self.crt_stream_epoch.wrapping_add(1);
        }
        for tok in tokens {
            if !self.crt_stream.is_empty() {
                self.crt_stream.push_str(" / ");
                self.crt_char_phases.extend_from_slice(&[phase, phase, phase]);
            }
            let ch_len = tok.chars().count();
            self.crt_stream.push_str(tok);
            self.crt_char_phases.resize(self.crt_char_phases.len() + ch_len, phase);
        }
        let total = self.crt_stream.chars().count();
        if total > 8000 {
            let drop_chars = total - 8000;
            if let Some((byte_idx, _)) = self.crt_stream.char_indices().nth(drop_chars) {
                self.crt_stream.drain(..byte_idx);
                let dp = drop_chars.min(self.crt_char_phases.len());
                self.crt_char_phases.drain(..dp);
                self.crt_revealed_chars = self.crt_revealed_chars.saturating_sub(drop_chars);
            }
        }
    }

    pub(super) fn advance_crt_typewriter(&mut self) {
        let total = self.crt_stream.chars().count();
        if self.crt_revealed_chars < total {
            let backlog = total - self.crt_revealed_chars;
            // Fast char-by-char teletype (~90-300 ch/s adaptive) so characters always fly visibly without popping full words
            let step = (backlog / 35).clamp(3, 10);
            self.crt_revealed_chars = (self.crt_revealed_chars + step).min(total);
        }
    }

    /// Reveal all buffered CRT characters immediately (used when switching to Done / UninstallDone).
    pub(super) fn flush_crt_typewriter(&mut self) {
        self.crt_revealed_chars = self.crt_stream.chars().count();
        self.crt_wrap_cache_key = (usize::MAX, 0, 0, 0);
    }

    pub(super) fn s(&self, px: i32) -> i32 {
        (px * self.dpi + 48) / 96
    }

    pub(super) fn estimated_install_mb(&self) -> u64 {
        let vc_needed = self.avail.vcpp && !(self.sys.vc_x64_ok && self.sys.vc_x86_ok);
        self.meta.estimate_install_mb(
            self.avail.nvcpl && self.opts.install_nvcpl,
            self.avail.hdaudio && self.opts.install_hdaudio,
            self.avail.physx && self.opts.install_physx,
            vc_needed && self.opts.install_vcpp,
            self.avail.nvpi && self.opts.install_nvpi,
        )
    }

    pub(super) fn dot_index_for_x(&self, x: i32) -> usize {
        let n = self.slides.len();
        if n <= 1 || self.dots_step_x <= 0.5 {
            return 0;
        }
        let rel = ((x as f32) - self.dots_first_cx) / self.dots_step_x;
        (rel.round().clamp(0.0, (n - 1) as f32)) as usize
    }

    pub(super) fn dot_continuous_pos_for_x(&self, x: i32) -> f32 {
        let n = self.slides.len();
        if n <= 1 || self.dots_step_x <= 0.5 {
            return 0.0;
        }
        (((x as f32) - self.dots_first_cx) / self.dots_step_x).clamp(0.0, (n - 1) as f32)
    }

    pub(super) fn switch_slide_dir(&mut self, hwnd: HWND, new_idx: usize, forward: bool) {
        let n = self.slides.len();
        if n == 0 {
            return;
        }
        let target = new_idx.min(n - 1);
        if target != self.slide_idx {
            let cur = if self.card_morph_t >= 0.5 {
                self.card_to_idx
            } else {
                self.card_from_idx
            }
            .min(n - 1);
            self.card_from_idx = cur;
            self.card_to_idx = target;
            self.card_morph_t = 0.0;
            self.card_morph_fwd = forward;
            self.slide_idx = target;
        }
        if !hwnd.is_null() {
            unsafe {
                SetTimer(hwnd, TIMER_SLIDE, 9000, std::ptr::null());
            }
        }
    }

    pub(super) fn set_slide_scrub(&mut self, hwnd: HWND, x: i32, snap_idx: bool) {
        let n = self.slides.len();
        if n == 0 {
            return;
        }
        let pos = self.dot_continuous_pos_for_x(x);
        let idx = self.dot_index_for_x(x).min(n - 1);
        if snap_idx {
            let fwd = idx >= self.slide_idx;
            self.switch_slide_dir(hwnd, idx, fwd);
            return;
        }
        self.slide_visual_pos = pos;
        let idx_a = (pos.floor() as usize).min(n - 1);
        let idx_b = (idx_a + 1).min(n - 1);
        self.card_from_idx = idx_a;
        self.card_to_idx = idx_b;
        self.card_morph_t = (pos - (idx_a as f32)).clamp(0.0, 1.0);
        self.card_morph_fwd = true;
        if idx != self.slide_idx {
            self.slide_idx = idx;
            if !hwnd.is_null() {
                unsafe {
                    SetTimer(hwnd, TIMER_SLIDE, 9000, std::ptr::null());
                }
            }
        }
    }

    pub(super) fn tick_slide_pill(&mut self) {
        if self.dots_dragging || self.slides.is_empty() {
            return;
        }
        if self.card_morph_t < 1.0 {
            self.card_morph_t = (self.card_morph_t + 0.14).min(1.0);
        }
        let target = self.slide_idx.min(self.slides.len() - 1) as f32;
        let diff = target - self.slide_visual_pos;
        if diff.abs() < 0.01 || diff.abs() > 2.5 {
            self.slide_visual_pos = target;
        } else {
            self.slide_visual_pos += diff * 0.28;
        }
    }

    /// Rigid 2D underdamped jelly/rubber-band spring for the showcase artwork (zero deformation).
    pub(super) fn tick_showcase_jelly(&mut self, dt: f64) {
        let dt = dt.clamp(0.002, 0.05);
        if self.swipe_active && !self.swipe_switched {
            let tx = (self.swipe_dx / 85.0).tanh() * 85.0;
            let ty = (self.swipe_dy / 50.0).tanh() * 50.0;
            let follow = 1.0 - (-dt * 28.0).exp();
            let px0 = self.card_x;
            let py0 = self.card_y;
            self.card_x += (tx - self.card_x) * follow;
            self.card_y += (ty - self.card_y) * follow;
            self.card_vx = (self.card_x - px0) / dt;
            self.card_vy = (self.card_y - py0) / dt;
        } else {
            let k = 285.0;
            let damp = 8.4;
            let ax = -k * self.card_x - damp * self.card_vx;
            let ay = -k * self.card_y - damp * self.card_vy;
            self.card_vx += ax * dt;
            self.card_vy += ay * dt;
            self.card_x += self.card_vx * dt;
            self.card_y += self.card_vy * dt;
            if self.card_x.hypot(self.card_y) < 0.04 && self.card_vx.hypot(self.card_vy) < 0.4 {
                self.card_x = 0.0;
                self.card_y = 0.0;
                self.card_vx = 0.0;
                self.card_vy = 0.0;
            }
        }
    }
}

