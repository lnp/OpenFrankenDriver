//! V12+ Living Creeper-Cubes Pixel/Braille Showcase Renderer + Rigid 2D Jelly Physics.
//! Variant 1: CPU-direct 32-bpp DIBSection framebuffer (cubes, 2x4 Braille pixel matrix,
//! 5x7 spark sprites, bottom COL_BG fade) blitted in a single BitBlt for 60 FPS even on MSBDA.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

use super::gdi::hash2_u32;
use super::state::*;
use super::win_ffi::*;
use crate::win32;

const BG_XRGB: u32 = 0x000E_1114; // #0E1114
const FADE_R: u32 = 22; // COL_BG (#16191D)
const FADE_G: u32 = 25;
const FADE_B: u32 = 29;

const SPARK_EDGE_IDX: [u8; 4] = [0 /* + */, 1 /* * */, 2 /* # */, 3 /* ◇ */];
const SPARK_SOFT_IDX: [u8; 4] = [4 /* · */, 0 /* + */, 1 /* * */, 2 /* # */];

// 5x7 pixel spark glyphs (+, *, #, ◇, ·) — zero GDI ExtTextOutW / font creation overhead.
const SPARK_SPRITES_5X7: [[u8; 7]; 5] = [
    [0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000], // +
    [0b00000, 0b10101, 0b01110, 0b11111, 0b01110, 0b10101, 0b00000], // *
    [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010], // #
    [0b00100, 0b01010, 0b10001, 0b10001, 0b01010, 0b00100, 0b00000], // ◇
    [0b00000, 0b00000, 0b00110, 0b00110, 0b00000, 0b00000, 0b00000], // ·
];

const BRAILLE_BIT_POS: [(i32, i32, u8); 8] = [
    (0, 0, 0x01),
    (0, 1, 0x02),
    (0, 2, 0x04),
    (0, 3, 0x40),
    (1, 0, 0x08),
    (1, 1, 0x10),
    (1, 2, 0x20),
    (1, 3, 0x80),
];

struct PendingSpark {
    x: i32,
    y: i32,
    sprite_idx: u8,
    color: u32,
    big: bool,
}

/// Persistent top-down 32-bpp DIBSection surface for zero-transition pixel rendering.
pub(super) struct ShowcaseDibCache {
    hdc: HDC,
    hbmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Default for ShowcaseDibCache {
    fn default() -> Self {
        Self {
            hdc: std::ptr::null_mut(),
            hbmp: std::ptr::null_mut(),
            old_bmp: std::ptr::null_mut(),
            bits: std::ptr::null_mut(),
            w: 0,
            h: 0,
        }
    }
}

impl Drop for ShowcaseDibCache {
    fn drop(&mut self) {
        unsafe {
            self.release();
        }
    }
}

impl ShowcaseDibCache {
    unsafe fn release(&mut self) {
        if !self.hdc.is_null() {
            if !self.old_bmp.is_null() {
                SelectObject(self.hdc, self.old_bmp);
            }
            DeleteDC(self.hdc);
        }
        if !self.hbmp.is_null() {
            DeleteObject(self.hbmp as HGDIOBJ);
        }
        self.hdc = std::ptr::null_mut();
        self.hbmp = std::ptr::null_mut();
        self.old_bmp = std::ptr::null_mut();
        self.bits = std::ptr::null_mut();
        self.w = 0;
        self.h = 0;
    }

    unsafe fn ensure_size(&mut self, ref_hdc: HDC, w: i32, h: i32) -> Option<(&mut [u32], HDC)> {
        let px_len = (w as usize).checked_mul(h as usize)?;
        if w <= 0 || h <= 0 || px_len == 0 {
            return None;
        }
        if self.w != w || self.h != h || self.hdc.is_null() || self.bits.is_null() {
            self.release();
            let hdc = CreateCompatibleDC(ref_hdc);
            if hdc.is_null() {
                return None;
            }
            let bmi = BitmapInfo {
                bmi_header: BitmapInfoHeader {
                    bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                    bi_width: w,
                    bi_height: -h, // top-down
                    bi_planes: 1,
                    bi_bit_count: 32,
                    bi_compression: 0, // BI_RGB
                    bi_size_image: (px_len * 4) as u32,
                    bi_x_pels: 0,
                    bi_y_pels: 0,
                    bi_clr_used: 0,
                    bi_clr_important: 0,
                },
                bmi_colors: [0; 3],
            };
            let mut raw_bits: *mut c_void = std::ptr::null_mut();
            let hbmp = CreateDIBSection(ref_hdc, &bmi, 0, &mut raw_bits, std::ptr::null_mut(), 0);
            if hbmp.is_null() || raw_bits.is_null() {
                if !hbmp.is_null() {
                    DeleteObject(hbmp as HGDIOBJ);
                }
                DeleteDC(hdc);
                return None;
            }
            let old_bmp = SelectObject(hdc, hbmp as HGDIOBJ);
            self.hdc = hdc;
            self.hbmp = hbmp;
            self.old_bmp = old_bmp;
            self.bits = raw_bits as *mut u32;
            self.w = w;
            self.h = h;
        }
        GdiFlush();
        Some((std::slice::from_raw_parts_mut(self.bits, px_len), self.hdc))
    }
}

#[inline]
pub(super) const fn dib_rgb(r: u8, g: u8, b: u8) -> u32 {
    ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
}

#[inline]
fn lerp_f64(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline]
fn smoothstep_f64(t: f64) -> f64 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn clamp_u8_f64(v: f64) -> u8 {
    if v <= 0.0 {
        0
    } else if v >= 255.0 {
        255
    } else {
        v as u8
    }
}

#[inline]
fn fill_rect_dib(buf: &mut [u32], w: i32, h: i32, x0: i32, y0: i32, x1: i32, y1: i32, col: u32) {
    let lx0 = x0.max(0);
    let ly0 = y0.max(0);
    let lx1 = x1.min(w);
    let ly1 = y1.min(h);
    if lx0 >= lx1 || ly0 >= ly1 {
        return;
    }
    let wu = w as usize;
    let xs = lx0 as usize;
    let xe = lx1 as usize;
    for y in ly0..ly1 {
        let row = (y as usize) * wu;
        buf[row + xs..row + xe].fill(col);
    }
}

#[inline]
fn blend_fade_pixel(src: u32, a: u32) -> u32 {
    let inv = 255 - a;
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;
    let rr = (sr * inv + FADE_R * a + 127) / 255;
    let gg = (sg * inv + FADE_G * a + 127) / 255;
    let bb = (sb * inv + FADE_B * a + 127) / 255;
    (rr << 16) | (gg << 8) | bb
}

/// Draw the animated V12+ cover grid + rigid 2D jelly offset inside `img_box` over pure `#0E1114`.
pub(super) unsafe fn paint_v12_showcase(hdc: HDC, st: &mut AppState, img_box: RECT) {
    let w = img_box.w();
    let h = img_box.h();
    if st.slides.is_empty() || w <= 20 || h <= 20 {
        return;
    }

    let n = st.slides.len();
    let idx_a = st.card_from_idx.min(n - 1);
    let idx_b = st.card_to_idx.min(n - 1);
    let frac = st.card_morph_t.clamp(0.0, 1.0) as f64;
    let dir_forward = st.card_morph_fwd;

    let (cols, rows, ba_ptr, ba_len, bb_ptr, bb_len) = {
        let sa = &st.slides[idx_a];
        let sb = &st.slides[idx_b];
        (
            sa.cols,
            sa.rows,
            sa.grid.as_ptr(),
            sa.grid.len(),
            sb.grid.as_ptr(),
            sb.grid.len(),
        )
    };
    if cols == 0 || rows == 0 || ba_len != cols * rows * 6 || bb_len != cols * rows * 6 {
        return;
    }
    let ba = std::slice::from_raw_parts(ba_ptr, ba_len);
    let bb = std::slice::from_raw_parts(bb_ptr, bb_len);

    let now_ms = win32::tick_count();
    let t_sec = (now_ms.saturating_sub(st.anim_start_ms) as f64) * 0.001;
    let slot_a = (t_sec * 1.45).floor() as i32;
    let sub_a = t_sec * 1.45 - (slot_a as f64);
    let env_base_a = (sub_a * std::f64::consts::PI).sin().max(0.0);

    let slot_b = (t_sec * 1.45 + 0.5).floor() as i32;
    let sub_b = t_sec * 1.45 + 0.5 - (slot_b as f64);
    let env_base_b = (sub_b * std::f64::consts::PI).sin().max(0.0);

    let scale_f = (st.dpi as f64) / 96.0;
    let off_x = st.card_x * scale_f;
    let off_y = st.card_y * scale_f;

    let pad_x = 10.0 * scale_f;
    let pad_y = 6.0 * scale_f;
    let usable_w = ((w as f64) - pad_x * 2.0).max(cols as f64);
    let usable_h = ((h as f64) - pad_y * 2.0).max(rows as f64);
    let cw = usable_w / (cols as f64);
    let rh = usable_h / (rows as f64);

    let grad_h = st.s(110).min(h);
    let edge_w = st.s(4).max(3);
    let swipe_cue = if st.swipe_active && !st.swipe_switched && st.swipe_dx.abs() > 12.0 {
        Some((st.swipe_dx, (st.swipe_dx.abs() / 90.0).min(1.0)))
    } else {
        None
    };

    let Some((buf, dib_dc)) = st.showcase_dib.ensure_size(hdc, w, h) else {
        return;
    };
    buf.fill(BG_XRGB);

    let dot_w_sm = (cw * 0.31).round().clamp(1.0, 6.0) as i32;
    let dot_h_sm = (rh * 0.18).round().clamp(1.0, 5.0) as i32;
    let dot_w_lg = (cw * 0.38).round().clamp(2.0, 7.0) as i32;
    let dot_h_lg = (rh * 0.22).round().clamp(2.0, 6.0) as i32;
    let sp_px_sm = (scale_f * 1.0).round().clamp(1.0, 3.0) as i32;
    let sp_px_lg = (scale_f * 1.4).round().clamp(1.0, 4.0) as i32;

    let mut sparks: Vec<PendingSpark> = Vec::with_capacity(280);

    for r in 0..rows {
        let rf = (r as f64) + 0.5;
        for c in 0..cols {
            let cf = (c as f64) + 0.5;
            let o = (r * cols + c) * 6;
            let h1 = hash2_u32((c as i32) + 1, (r as i32) + 1);
            let h2 = hash2_u32((c as i32) * 7 + 19, (r as i32) * 11 + 31);

            let wave_coord = if dir_forward {
                (c as f64) / (cols as f64)
            } else {
                1.0 - (c as f64) / (cols as f64)
            };
            let local_raw = (frac * 1.42 - wave_coord * 0.30 - h1 * 0.12).clamp(0.0, 1.0);
            let ease = smoothstep_f64(local_raw);
            let pulse = (ease * std::f64::consts::PI).sin();

            let ra = ba[o] as f64;
            let ga = ba[o + 1] as f64;
            let b_a = ba[o + 2] as f64;
            let la = ba[o + 3] as f64;
            let ea = ba[o + 4] as f64;
            let bra = ba[o + 5];

            let rb = bb[o] as f64;
            let gb = bb[o + 1] as f64;
            let b_b = bb[o + 2] as f64;
            let lb = bb[o + 3] as f64;
            let eb = bb[o + 4] as f64;
            let brb = bb[o + 5];

            let mut rr = lerp_f64(ra, rb, ease);
            let mut gg = lerp_f64(ga, gb, ease);
            let mut bb_ = lerp_f64(b_a, b_b, ease);
            let lum = lerp_f64(la, lb, ease) / 255.0;
            let emag = lerp_f64(ea, eb, ease) / 255.0;

            if rr <= 17.0 && gg <= 21.0 && bb_ <= 24.0 && bra == 0 && brb == 0 {
                continue;
            }

            let spark_a = if hash2_u32(c as i32 + slot_a * 13, r as i32 + slot_a * 7) > 0.76 {
                env_base_a
            } else {
                0.0
            };
            let spark_b = if hash2_u32(c as i32 + slot_b * 17, r as i32 + slot_b * 11) > 0.80 {
                env_base_b
            } else {
                0.0
            };
            let env = spark_a.max(spark_b);

            let checker = if (r + c) % 2 == 0 { 0.04 } else { -0.04 } + (h1 - 0.5) * 0.08;
            let drift = (t_sec * 1.35 + h1 * std::f64::consts::TAU + (c as f64) * 0.16 + (r as f64) * 0.21).sin() * 0.08;
            let shade_mul = 0.88 + checker + drift + env * 0.46;
            let tint_boost = env * 28.0;
            let mx = rr.max(gg).max(bb_).max(1.0);
            rr = (rr * shade_mul + tint_boost * (rr / mx)).clamp(0.0, 255.0);
            gg = (gg * shade_mul + tint_boost * (gg / mx)).clamp(0.0, 255.0);
            bb_ = (bb_ * shade_mul + tint_boost * (bb_ / mx)).clamp(0.0, 255.0);

            let br_mask = if ease < 0.08 {
                bra
            } else if ease > 0.92 {
                brb
            } else {
                let bit_cut = (ease * 8.0).floor() as u32;
                let lo_mask = ((1u16 << bit_cut) - 1) as u8;
                let hi_mask = 0xFF ^ lo_mask;
                (bra & hi_mask) | (brb & lo_mask)
            };

            let px = pad_x + cf * cw + off_x;
            let py = pad_y + rf * rh + off_y;
            let cube_scale = 1.0 + pulse * 0.26 + env * 0.10;

            if lum > 0.075 {
                let eff_lum = ((lum - 0.065) / 0.935).max(0.0);
                let alpha = (eff_lum * 0.78 + env * 0.22 * eff_lum + pulse * 0.14).min(0.86);
                if alpha > 0.015 {
                    let tile_w = ((cw - 1.1 * scale_f) * cube_scale).max(2.0 * scale_f);
                    let tile_h = ((rh - 1.2 * scale_f) * cube_scale).max(2.0 * scale_f);
                    let cr = clamp_u8_f64(14.0 + (rr - 14.0) * alpha);
                    let cg = clamp_u8_f64(17.0 + (gg - 17.0) * alpha);
                    let cb = clamp_u8_f64(20.0 + (bb_ - 20.0) * alpha);
                    let x0 = (px - tile_w * 0.5).round() as i32;
                    let y0 = (py - tile_h * 0.5).round() as i32;
                    let x1 = (px + tile_w * 0.5).round() as i32;
                    let y1 = (py + tile_h * 0.5).round() as i32;
                    fill_rect_dib(buf, w, h, x0, y0, x1, y1, dib_rgb(cr, cg, cb));
                }
            }

            if br_mask != 0 {
                let want_lg = pulse > 0.35;
                let mul = if want_lg { 1.24 } else { 1.0 };
                let (dw, dh) = if want_lg { (dot_w_lg, dot_h_lg) } else { (dot_w_sm, dot_h_sm) };
                let dx_step = cw * 0.44 * mul;
                let dy_step = rh * 0.23 * mul;
                let (tr, tg, tb) = if pulse > 0.45 {
                    (
                        clamp_u8_f64(rr * 0.72 + 52.0 * pulse),
                        clamp_u8_f64(gg * 0.72 + 115.0 * pulse),
                        clamp_u8_f64(bb_ * 0.72 + 48.0 * pulse),
                    )
                } else {
                    let boost = 36.0 + env * 30.0;
                    (clamp_u8_f64(rr + boost), clamp_u8_f64(gg + boost), clamp_u8_f64(bb_ + boost))
                };
                let dot_col = dib_rgb(tr, tg, tb);
                let base_x = px - dx_step * 0.5 - (dw as f64) * 0.5;
                let base_y = py - dy_step * 1.5 - (dh as f64) * 0.5;
                for &(dc, dr, bit) in &BRAILLE_BIT_POS {
                    if (br_mask & bit) != 0 {
                        let x0 = (base_x + (dc as f64) * dx_step).round() as i32;
                        let y0 = (base_y + (dr as f64) * dy_step).round() as i32;
                        fill_rect_dib(buf, w, h, x0, y0, x0 + dw, y0 + dh, dot_col);
                    }
                }
            }

            let is_hl = (lum > 0.67 && ((r + c) % 3 == 0)) || (emag > 0.52 && ((r * 3 + c) % 5 == 0));
            let is_wave = pulse > 0.28 && h1 > 0.78;
            if is_hl || is_wave {
                let pool = if emag > 0.5 { &SPARK_EDGE_IDX } else { &SPARK_SOFT_IDX };
                let sprite_idx = pool[((h2 * 4.0) as usize).min(3)];
                let sx = (px + pulse * (h1 - 0.5) * 24.0 * scale_f).round() as i32;
                let sy = (py - pulse * (0.3 + h2) * 15.0 * scale_f).round() as i32;
                let color = if is_wave || pulse > 0.35 {
                    let a = (0.55 + pulse * 0.42).min(1.0);
                    dib_rgb(
                        clamp_u8_f64(14.0 + (184.0 - 14.0) * a),
                        clamp_u8_f64(17.0 + (255.0 - 17.0) * a),
                        clamp_u8_f64(20.0 + (110.0 - 20.0) * a),
                    )
                } else {
                    let boost = 28.0 + env * 55.0;
                    dib_rgb(clamp_u8_f64(rr + boost), clamp_u8_f64(gg + boost), clamp_u8_f64(bb_ + boost))
                };
                sparks.push(PendingSpark { x: sx, y: sy, sprite_idx, color, big: is_wave });
            }
        }
    }

    for sp in &sparks {
        let px_sz = if sp.big { sp_px_lg } else { sp_px_sm };
        let sprite = &SPARK_SPRITES_5X7[sp.sprite_idx as usize];
        let bx0 = sp.x - (5 * px_sz) / 2;
        let by0 = sp.y - (7 * px_sz) / 2;
        for (ry, &mask) in sprite.iter().enumerate() {
            if mask == 0 {
                continue;
            }
            let y0 = by0 + (ry as i32) * px_sz;
            for rx in 0..5 {
                if ((mask >> (4 - rx)) & 1) != 0 {
                    let x0 = bx0 + (rx as i32) * px_sz;
                    fill_rect_dib(buf, w, h, x0, y0, x0 + px_sz, y0 + px_sz, sp.color);
                }
            }
        }
    }

    // Soft editorial fade at bottom matching COL_BG (#16191D) directly in pixel buffer
    if grad_h > 0 {
        let grad_top = h - grad_h;
        let denom = grad_h.max(1) as u32;
        let wu = w as usize;
        for dy in 0..grad_h {
            let a = ((dy as u32) * 252) / denom;
            if a == 0 {
                continue;
            }
            let bg_blended = blend_fade_pixel(BG_XRGB, a);
            let row_start = ((grad_top + dy) as usize) * wu;
            let row = &mut buf[row_start..row_start + wu];
            for px in row.iter_mut() {
                if *px == BG_XRGB {
                    *px = bg_blended;
                } else {
                    *px = blend_fade_pixel(*px, a);
                }
            }
        }
    }

    // Subtle green edge cue when dragging toward left/right flip boundary
    if let Some((dx, prog)) = swipe_cue {
        let edge_a = 0.18 + prog * 0.55;
        let edge_col = dib_rgb(
            clamp_u8_f64(14.0 + (118.0 - 14.0) * edge_a),
            clamp_u8_f64(17.0 + (185.0 - 17.0) * edge_a),
            clamp_u8_f64(20.0 + (0.0 - 20.0) * edge_a),
        );
        if dx < 0.0 {
            fill_rect_dib(buf, w, h, 0, 0, edge_w, h, edge_col);
        } else {
            fill_rect_dib(buf, w, h, w - edge_w, 0, w, h, edge_col);
        }
    }

    BitBlt(hdc, img_box.left, img_box.top, w, h, dib_dc, 0, 0, 0x00CC_0020 /* SRCCOPY */);
}
