#![allow(non_camel_case_types, non_snake_case, dead_code)]

use super::format_elapsed;
use super::gdi::*;
use super::mascot_render::*;
use super::state::*;
use super::win_ffi::*;
use crate::i18n::tr;
use crate::win32;

pub(super) fn creeper_mosaic_rgb(c: i32, r: i32, t: f64) -> u32 {
    let base_tick = (t * 1.7).floor();
    let sub = t * 1.7 - base_tick;
    let seed = hash2_u32(c * 3 + r * 5, 19);
    let (br, bg, bb) = if seed > 0.68 {
        (158.0, 224.0, 38.0)
    } else if seed < 0.26 {
        (72.0, 128.0, 0.0)
    } else {
        (118.0, 185.0, 0.0)
    };
    let sp_hash = hash2_u32(c + (base_tick as i32) * 13, r + (base_tick as i32) * 7);
    let env = if sp_hash > 0.81 {
        (sub * std::f64::consts::PI).sin()
    } else {
        0.0
    };
    let scale = 0.94 + env * 0.36;
    let lift = env * 28.0;
    rgb(
        clamp_u8(br * scale + lift * 0.7),
        clamp_u8(bg * scale + lift * 0.9),
        clamp_u8(bb * scale + lift * 0.4),
    )
}

pub(super) fn error_mosaic_rgb(c: i32, r: i32, t: f64) -> u32 {
    let base_tick = (t * 1.7).floor();
    let sub = t * 1.7 - base_tick;
    let seed = hash2_u32(c * 3 + r * 5, 29);
    let (br, bg, bb) = if seed > 0.68 {
        (226.0, 68.0, 74.0)
    } else if seed < 0.26 {
        (136.0, 28.0, 34.0)
    } else {
        (184.0, 44.0, 50.0)
    };
    let sp_hash = hash2_u32(c + (base_tick as i32) * 13, r + (base_tick as i32) * 7);
    let env = if sp_hash > 0.81 { (sub * std::f64::consts::PI).sin() } else { 0.0 };
    let scale = 0.94 + env * 0.30;
    let lift = env * 22.0;
    rgb(
        clamp_u8(br * scale + lift * 0.9),
        clamp_u8(bg * scale + lift * 0.4),
        clamp_u8(bb * scale + lift * 0.4),
    )
}

pub(super) fn steel_mosaic_rgb(c: i32, r: i32, t: f64) -> u32 {
    let seed = hash2_u32(c * 5 + r * 3, 41);
    let pulse = 0.5 + 0.5 * (t * 1.5 + seed * std::f64::consts::TAU).sin();
    if seed > 0.68 {
        rgb(clamp_u8(94.0 + pulse * 14.0), clamp_u8(108.0 + pulse * 14.0), clamp_u8(122.0 + pulse * 14.0))
    } else if seed < 0.26 {
        rgb(clamp_u8(58.0 + pulse * 8.0), clamp_u8(70.0 + pulse * 8.0), clamp_u8(82.0 + pulse * 8.0))
    } else {
        rgb(clamp_u8(76.0 + pulse * 10.0), clamp_u8(88.0 + pulse * 10.0), clamp_u8(100.0 + pulse * 10.0))
    }
}

pub(super) fn comp_mosaic_rgb(c: i32, r: i32) -> u32 {
    let s = hash2_u32(c * 3, r * 7);
    if s > 0.65 {
        rgb(220, 230, 240)
    } else if s < 0.25 {
        rgb(164, 180, 196)
    } else {
        rgb(196, 210, 222)
    }
}

pub(super) fn drop_rgb(k_in: f64, is_head: bool, is_red: bool) -> u32 {
    let k = k_in.clamp(0.0, 1.0);
    if is_red {
        if is_head {
            rgb(clamp_u8(44.0 + k * 192.0), clamp_u8(24.0 + k * 40.0), clamp_u8(30.0 + k * 44.0))
        } else {
            rgb(clamp_u8(26.0 + k * 112.0), clamp_u8(22.0 + k * 18.0), clamp_u8(26.0 + k * 24.0))
        }
    } else if is_head {
        rgb(clamp_u8(42.0 + k * 110.0), clamp_u8(54.0 + k * 186.0), clamp_u8(38.0 + k * 88.0))
    } else {
        rgb(clamp_u8(22.0 + k * 42.0), clamp_u8(27.0 + k * 90.0), clamp_u8(30.0 + k * 34.0))
    }
}

/// Harder bottom-to-top Anvil mechanical impact curve: deep upper cushion slam (-5), heavy rebound (+kick), tight settle.
pub(super) fn eval_anvil_impact(bp: f64, kick: f64) -> i32 {
    let p = bp.clamp(0.0, 1.0);
    let pi = std::f64::consts::PI;
    if p < 0.10 {
        (-5.0 * ((p / 0.10) * pi).sin()).round() as i32
    } else if p < 0.44 {
        ((((p - 0.10) / 0.34) * pi).sin() * kick).round() as i32
    } else if p < 0.76 {
        (-(((p - 0.44) / 0.32) * pi).sin() * (kick * 0.34)).round() as i32
    } else {
        ((((p - 0.76) / 0.24) * pi).sin() * 2.5).round() as i32
    }
}

/// Draw 8x8 pixel creeper face (#8 Bio-Spark + reactive Stage Impact #01 TNT Red Ignition / #09 Shrapnel Scatter & Cheek Puff).
pub(super) unsafe fn draw_creeper(hdc: HDC, st: &AppState, x: i32, y: i32, size: i32, t: f64, shock: f64, fx_variant: u8) {
    let pi = std::f64::consts::PI;
    let s = shock.clamp(0.0, 1.0);
    let ox = x;
    let mut oy = y;
    let mut sh = size;

    if s > 0.01 {
        if fx_variant == 1 {
            // #01 TNT Ignition: high upward hop + brief landing squash
            oy -= (((s * 1.4).min(1.0) * pi).sin() * (st.s(12) as f64)).round() as i32;
            if s > 0.15 && s < 0.45 {
                let sq = st.s(6).max(3);
                sh = (size - sq).max(16);
                oy += st.s(4);
            }
        } else {
            // #09 Shrapnel Scatter: crisp upward jolt
            oy -= (s * (st.s(9) as f64)).round() as i32;
        }
    }

    let cw = (size as f64) / 8.0;
    let ch_f = (sh as f64) / 8.0;

    let slot = (t * 2.0).floor() as i32;
    let sub = t * 2.0 - (slot as f64);

    let rows: [&[u8; 8]; 8] = [
        b"31211213",
        b"12122121",
        b"1BB11BB1",
        b"1BB11BB1",
        b"311BB113",
        b"11BBBB11",
        b"12BBBB21",
        b"31B33B13",
    ];
    for (ry, row) in rows.iter().enumerate() {
        for (rx, &ch) in row.iter().enumerate() {
            let mut px_shift = 0i32;
            if fx_variant == 9 && s > 0.15 && (4..=6).contains(&ry) && (rx == 0 || rx == 7) {
                let puff = (s * (st.s(4) as f64)).round() as i32;
                px_shift = if rx == 0 { -puff } else { puff };
            }

            let col = if ch == b'B' {
                let is_eye = ry <= 3;
                if fx_variant == 1 && s > 0.08 {
                    if ((t * 24.0) as i32) % 2 == 0 || !is_eye {
                        rgb(255, clamp_u8(45.0 * (1.0 - s)), 50)
                    } else {
                        rgb(255, 255, 255)
                    }
                } else if fx_variant == 9 && s > 0.10 {
                    if is_eye { rgb(255, 184, 48) } else { rgb(28, 18, 8) }
                } else {
                    rgb(14, 17, 20)
                }
            } else {
                let (mut br, mut bg, mut bb) = match ch {
                    b'2' => (158.0, 224.0, 38.0),
                    b'3' => (72.0, 128.0, 0.0),
                    _ => (118.0, 185.0, 0.0),
                };
                let irx = rx as i32;
                let iry = ry as i32;
                let spark_on = hash2_u32(irx + slot * 13, iry + slot * 7) > 0.78;
                let env = if spark_on { (sub * pi).sin() } else { 0.0 };
                let is_red = spark_on && hash2_u32(irx * 11, iry + slot * 3) < 0.14;
                if is_red {
                    br = br + env * (210.0 - br);
                    bg = bg * (1.0 - env * 0.65);
                    bb = bb + env * 52.0;
                } else {
                    let mul = 0.94 + env * 0.42;
                    br = br * mul + env * 22.0;
                    bg = bg * mul + env * 28.0;
                    bb = bb * mul + env * 12.0;
                }
                if fx_variant == 1 && s > 0.45 {
                    let k = (s - 0.45) * 0.65;
                    br += k * 70.0;
                    bg += k * 55.0;
                }
                rgb(clamp_u8(br), clamp_u8(bg), clamp_u8(bb))
            };
            let x0 = ox + ((rx as f64) * cw).round() as i32 + px_shift;
            let y0 = oy + ((ry as f64) * ch_f).round() as i32;
            let x1 = ox + (((rx + 1) as f64) * cw).round() as i32 + px_shift;
            let y1 = oy + (((ry + 1) as f64) * ch_f).round() as i32;
            fill_rect(
                hdc,
                RECT { left: x0, top: y0, right: x1.max(x0 + 1), bottom: y1.max(y0 + 1) },
                col,
            );
        }
    }
}

/// Pure code-driven Matrix rain (mirrored 5x7 katakana head + square trail) synced with cat physics & pendulum sway!
pub(super) unsafe fn draw_matrix_rain(
    hdc: HDC,
    st: &AppState,
    sb_w: i32,
    ch: i32,
    creeper_rc: RECT,
    stage_rc: RECT,
    log_top: i32,
    t: f64,
) {
    let hdr_h = st.s(36);
    let rain_cell = st.s(8).max(6);
    let r_cols = ((sb_w + rain_cell - 1) / rain_cell).min(40);
    let trail = 6i32;

    for gx in 0..r_cols {
        let gxu = gx as usize;
        let col_red = st.cat.rain_red[gxu];
        let head_y = st.cat.rain_y[gxu];
        let is_special = st.cat.rain_interesting[gxu];
        let sway_col = st.cat.rain_sway_x[gxu];
        let flash_col = st.cat.rain_flash[gxu];

        for ti in 0..trail {
            let y_px = head_y.round() as i32 - ti * rain_cell;
            let x_base = gx * rain_cell;
            if y_px < hdr_h || y_px > ch - rain_cell {
                continue;
            }
            if x_base + rain_cell > creeper_rc.left && x_base < creeper_rc.right
                && y_px + rain_cell > creeper_rc.top && y_px < creeper_rc.bottom
            {
                continue;
            }
            if x_base + rain_cell > stage_rc.left && x_base < stage_rc.right
                && y_px + rain_cell > stage_rc.top && y_px < stage_rc.bottom
            {
                continue;
            }
            // Keep Matrix rain cleanly outside the opaque framed CRT log box (only around/below it)
            if x_base + rain_cell > st.s(22) && x_base < sb_w - st.s(22)
                && y_px + rain_cell > log_top && y_px < ch - st.s(62)
            {
                continue;
            }

            let depth_w = ((y_px as f64 - (log_top as f64 * 0.45)) / (ch as f64).max(1.0)).clamp(0.0, 1.35);
            let x_px = (x_base as f64 + sway_col * depth_w * (1.0 - (ti as f64) / ((trail as f64) * 1.4))).round() as i32;
            if x_px < 0 || x_px + rain_cell > sb_w {
                continue;
            }

            let k = (1.0 - (ti as f64) / (trail as f64)).powf(1.45);
            if k < 0.05 {
                continue;
            }

            if ti == 0 {
                let glyph_tick = (t * 6.0).floor() as i32;
                let g_idx = (hash2_u32(gx, (y_px / rain_cell) + glyph_tick) * 16.0).floor() as usize;
                let glyph = &KATA_5X7[g_idx.min(KATA_5X7.len() - 1)];
                let col = if flash_col > 0.15 {
                    rgb(clamp_u8(165.0 + flash_col * 85.0), clamp_u8(235.0 + flash_col * 20.0), clamp_u8(90.0 + flash_col * 90.0))
                } else if is_special {
                    rgb(clamp_u8(175.0 + k * 70.0), clamp_u8(230.0 + k * 25.0), clamp_u8(85.0 + k * 75.0))
                } else {
                    drop_rgb(k, true, col_red)
                };
                let px_s = (rain_cell / 6).max(1);
                let gx0 = x_px + (rain_cell - 5 * px_s) / 2;
                let gy0 = y_px + (rain_cell - 7 * px_s) / 2;
                for (r, &bits) in glyph.iter().enumerate() {
                    for c in 0..5 {
                        if (bits >> (4 - c)) & 1 != 0 {
                            fill_rect(
                                hdc,
                                RECT {
                                    left: gx0 + c * px_s,
                                    top: gy0 + (r as i32) * px_s,
                                    right: gx0 + (c + 1) * px_s,
                                    bottom: gy0 + ((r as i32) + 1) * px_s,
                                },
                                col,
                            );
                        }
                    }
                }
            } else {
                let pad = st.s(1).max(1);
                let col = if flash_col > 0.25 {
                    rgb(clamp_u8(105.0 + flash_col * 95.0), clamp_u8(190.0 + flash_col * 55.0), clamp_u8(50.0 + flash_col * 60.0))
                } else {
                    drop_rgb(k * 0.72, false, col_red)
                };
                fill_rect(
                    hdc,
                    RECT {
                        left: x_px + pad,
                        top: y_px + pad,
                        right: x_px + rain_cell - pad,
                        bottom: y_px + rain_cell - pad,
                    },
                    col,
                );
            }
        }
    }
}

/// Hydraulic reverse V-bend wave during Anvil #02 landing impact (down -> snap back up -> settle).
pub(super) fn eval_hydraulic_wave(bp: f64) -> f64 {
    let p = bp.clamp(0.0, 1.0);
    let pi = std::f64::consts::PI;
    if p < 0.36 {
        ((p / 0.36) * pi).sin()
    } else if p < 0.72 {
        -(((p - 0.36) / 0.36) * pi).sin() * 0.65
    } else {
        (((p - 0.72) / 0.28) * pi).sin() * 0.22
    }
}

pub(super) unsafe fn draw_stage_snapshot(
    hdc: HDC,
    st: &AppState,
    sb_w: i32,
    y_base: i32,
    word_idx: u8,
    progress_f: f64,
    comp_squash: i32,
    impact_wave: f64,
    t: f64,
) {
    let cw = ((sb_w - st.s(44)) / (MAX_STAGE_WORD_COLS as i32)).max(2);
    let word_px_w = (MAX_STAGE_WORD_COLS as i32) * cw;
    let word_x0 = (sb_w - word_px_w) / 2;

    let g_etap = rasterize_bold_word(tr("ЭТАП", "STAGE"));
    let e_step = st.s(2).max(2);
    let ew = (g_etap.w as i32) * e_step;
    let eh = 7 * e_step;
    let ex = (sb_w - ew) / 2;
    let ey_base = y_base + st.s(4);
    let lw = (ex - word_x0 - st.s(7)).max(6);
    let rx_start = ex + ew + st.s(7);

    let phase_mode = screen_phase_mode(word_idx);
    let eff_p = if phase_mode == 2 || phase_mode == 3 {
        1.0
    } else if phase_mode == 1 {
        progress_f.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fill_x = (word_x0 as f64) + eff_p * (word_px_w as f64);

    let out_col = rgb(8, 10, 13);
    // Variant 07 · "Гидравлический Обратный Прогиб": thick 10px flanking girders + V-bend flex!
    let bar_h = st.s(10).max(6);
    let seg = st.s(3).max(2);
    let flex_amp = st.s(6) as f64;
    let cy_bar_base = ey_base + eh / 2;

    let eval_vbend_dy = |px_center: i32| -> i32 {
        if impact_wave.abs() < 0.01 {
            return 0;
        }
        let nx = ((((px_center - word_x0) as f64) / (word_px_w.max(1) as f64)) * 2.0 - 1.0).clamp(-1.0, 1.0);
        (impact_wave * flex_amp * (1.0 - nx.abs())).round() as i32
    };

    // Pass 1: Black +1px outline under thick 10px girders & "ЭТАП"
    for (sx, width) in [(word_x0, lw), (rx_start, lw)] {
        let mut dx = 0;
        while dx < width {
            let px = sx + dx;
            let sw = seg.min(width - dx);
            let bend = eval_vbend_dy(px + sw / 2);
            let top_y = cy_bar_base + bend - bar_h / 2;
            fill_rect(hdc, RECT { left: px - 1, top: top_y - 1, right: px + sw + 1, bottom: top_y + bar_h + 1 }, out_col);
            dx += seg;
        }
    }
    for r in 0..7usize {
        for c in 0..g_etap.w {
            if g_etap.rows[r][c] {
                let px = ex + (c as i32) * e_step;
                let bend = eval_vbend_dy(px + e_step / 2);
                let py = ey_base + bend + (r as i32) * e_step;
                fill_rect(hdc, RECT { left: px - 1, top: py - 1, right: px + e_step + 1, bottom: py + e_step + 1 }, out_col);
            }
        }
    }

    // Pass 2: 2-row textured thick 10px beams flexing with the V-bend
    for (sx, width) in [(word_x0, lw), (rx_start, lw)] {
        let mut dx = 0;
        while dx < width {
            let px = sx + dx;
            let sw = seg.min(width - dx);
            let bend = eval_vbend_dy(px + sw / 2);
            let top_y = cy_bar_base + bend - bar_h / 2;
            for ri in 0..2i32 {
                let ry0 = top_y + (ri * bar_h) / 2;
                let ry1 = top_y + ((ri + 1) * bar_h) / 2;
                let col = if phase_mode == 0 {
                    comp_mosaic_rgb(px / 3, ri * 3 + 1)
                } else if phase_mode == 2 {
                    creeper_mosaic_rgb(px / 3, ri * 3 + 1, t)
                } else if phase_mode == 3 {
                    error_mosaic_rgb(px / 3, ri * 3 + 1, t)
                } else {
                    let d_edge = fill_x - (px as f64);
                    if d_edge >= 0.0 {
                        if d_edge < 6.0 {
                            if hash2_u32(px, (t * 18.0) as i32) > 0.72 { rgb(226, 68, 74) } else { rgb(204, 255, 84) }
                        } else {
                            creeper_mosaic_rgb(px / 3, ri * 3 + 1, t)
                        }
                    } else {
                        steel_mosaic_rgb(px / 3, ri * 3 + 1, t)
                    }
                };
                fill_rect(hdc, RECT { left: px, top: ry0, right: px + sw, bottom: ry1 }, col);
            }
            dx += seg;
        }
    }

    // "ЭТАП" pixel word
    for r in 0..7usize {
        for c in 0..g_etap.w {
            if !g_etap.rows[r][c] {
                continue;
            }
            let px = ex + (c as i32) * e_step;
            let bend = eval_vbend_dy(px + e_step / 2);
            let py = ey_base + bend + (r as i32) * e_step;
            let col = if phase_mode == 0 {
                comp_mosaic_rgb(c as i32, r as i32)
            } else if phase_mode == 2 {
                creeper_mosaic_rgb(c as i32, r as i32, t)
            } else if phase_mode == 3 {
                error_mosaic_rgb(c as i32, r as i32, t)
            } else {
                let d_edge = fill_x - (px as f64);
                if d_edge >= 0.0 {
                    if d_edge < 6.0 {
                        if hash2_u32(c as i32, (t * 18.0) as i32) > 0.72 { rgb(226, 68, 74) } else { rgb(204, 255, 84) }
                    } else {
                        creeper_mosaic_rgb(c as i32, r as i32, t)
                    }
                } else {
                    steel_mosaic_rgb(c as i32, r as i32, t)
                }
            };
            fill_rect(hdc, RECT { left: px, top: py, right: px + e_step, bottom: py + e_step }, col);
        }
    }

    // 2) Main bold morphing stage word ("КОМПОНЕНТЫ" / "УСТАНОВКА" / "ГОТОВО" / uninstall)
    let word = stage_word_by_idx(word_idx);
    let g_word = rasterize_bold_word(word);
    let col_off = (MAX_STAGE_WORD_COLS.saturating_sub(g_word.w)) / 2;
    let word_y = y_base + st.s(25);
    let word_h = (7 * cw - comp_squash).max(14);
    let fill_cols = progress_f.clamp(0.0, 1.0) * (MAX_STAGE_WORD_COLS as f64);

    // Pass 1: #10 +1px Black outline
    for r in 0..7usize {
        let ry0 = word_y + (r as i32) * word_h / 7;
        let ry1 = word_y + ((r as i32) + 1) * word_h / 7;
        for c in 0..g_word.w {
            if !g_word.rows[r][c] {
                continue;
            }
            let px = word_x0 + ((c + col_off) as i32) * cw;
            fill_rect(hdc, RECT { left: px - 1, top: ry0 - 1, right: px + cw + 1, bottom: ry1 + 1 }, out_col);
        }
    }

    // Pass 2: Creeper/Steel camo textured double-stem blocks with jagged thermal progress frontier
    let box_gap = if cw >= 4 { 1 } else { 0 };
    for r in 0..7usize {
        let ry0 = word_y + (r as i32) * word_h / 7;
        let ry1 = (word_y + ((r as i32) + 1) * word_h / 7 - box_gap).max(ry0 + 1);
        let eff_fill = fill_cols + (hash2_u32(r as i32, (t * 14.0) as i32) - 0.5) * 2.4;
        for c in 0..g_word.w {
            if !g_word.rows[r][c] {
                continue;
            }
            let gc = (c + col_off) as i32;
            let px = word_x0 + gc * cw;
            let dist_edge = eff_fill - (gc as f64);
            let col = if phase_mode == 2 {
                creeper_mosaic_rgb(gc, r as i32, t)
            } else if phase_mode == 3 {
                error_mosaic_rgb(gc, r as i32, t)
            } else if phase_mode == 1 {
                if dist_edge >= 0.0 {
                    if dist_edge < 1.9 {
                        if hash2_u32(gc, (t * 18.0) as i32) > 0.72 { rgb(226, 68, 74) } else { rgb(204, 255, 84) }
                    } else {
                        creeper_mosaic_rgb(gc, r as i32, t)
                    }
                } else {
                    steel_mosaic_rgb(gc, r as i32, t)
                }
            } else {
                comp_mosaic_rgb(gc, r as i32)
            };
            fill_rect(hdc, RECT { left: px, top: ry0, right: px + cw - box_gap, bottom: ry1 }, col);
        }
    }
}

/// Render unified Stage block ("══ ЭТАП ══" Hydraulic V-Bend + bold word) with heavy bottom-to-top Anvil slam & return shock `0.0..1.0`.
pub(super) unsafe fn draw_stage_block(hdc: HDC, st: &AppState, sb_w: i32, stage_rc: RECT, now_ms: u64, t: f64) -> f64 {
    const MORPH_DUR_MS: u64 = 410;
    const SHOCK_DECAY_MS: u64 = 600;
    let y0 = stage_rc.top;
    let box_h = stage_rc.h();
    let (cur_idx, prog) = if st.unpack_active && st.error_text.is_none() && st.unpack_error.is_none() && !st.started_in_uninstall {
        (6, (st.unpack_pct.min(100) as f64) / 100.0)
    } else {
        (
            screen_to_word_idx(st.screen, st.error_text.is_some() || st.unpack_error.is_some()),
            (st.progress.min(100) as f64) / 100.0,
        )
    };

    let saved = SaveDC(hdc);
    IntersectClipRect(hdc, 0, y0 - st.s(12), sb_w, stage_rc.bottom + st.s(18));

    let elapsed_morph = if st.morph_start_ms > 0 { now_ms.saturating_sub(st.morph_start_ms) } else { u64::MAX };
    let in_morph = elapsed_morph < MORPH_DUR_MS;
    let impact_at_ms = ((MORPH_DUR_MS as f64) * 0.42).round() as u64;
    let shock = if st.morph_start_ms > 0 && elapsed_morph >= impact_at_ms {
        let se = ((elapsed_morph - impact_at_ms) as f64) / (SHOCK_DECAY_MS as f64);
        if se < 1.0 { (1.0 - se).powf(1.35) } else { 0.0 }
    } else {
        0.0
    };

    if !in_morph {
        draw_stage_snapshot(hdc, st, sb_w, y0, cur_idx, prog, 0, 0.0, t);
    } else {
        let u = (elapsed_morph as f64) / (MORPH_DUR_MS as f64);
        let split_at = 0.42;
        let to_p = if st.morph_to_idx == 2 || st.morph_to_idx == 5 { 1.0 } else { prog };
        let from_p = if matches!(st.morph_from_idx, 1 | 4 | 6) { 1.0 } else { 0.0 };

        if u < split_at {
            // Accelerating bottom -> top heavy Anvil slam
            let p = u / split_at;
            let off = (p.powf(2.0) * (box_h as f64)).round() as i32;
            draw_stage_snapshot(hdc, st, sb_w, y0 - off, st.morph_from_idx, from_p, 0, 0.0, t);
            draw_stage_snapshot(hdc, st, sb_w, y0 + box_h - off, st.morph_to_idx, to_p, 0, 0.0, t);

            // Sync seam flash riding the upward frame boundary
            let seam_y = y0 + box_h - off;
            fill_rect(hdc, RECT { left: 0, top: seam_y - st.s(4), right: sb_w, bottom: seam_y + st.s(4) }, rgb(7, 9, 12));
            fill_rect(hdc, RECT { left: st.s(22), top: seam_y - 1, right: sb_w - st.s(22), bottom: seam_y + 1 }, rgb(204, 255, 84));
        } else {
            // Hard 17px Anvil recoil + Hydraulic V-bend + vertical squash
            let bp = (u - split_at) / (1.0 - split_at);
            let dy = eval_anvil_impact(bp, st.s(17) as f64);
            let wave = eval_hydraulic_wave(bp);
            let comp_h = if bp < 0.18 {
                (((bp / 0.18) * std::f64::consts::PI).sin() * (st.s(5) as f64)).round() as i32
            } else {
                0
            };
            draw_stage_snapshot(hdc, st, sb_w, y0 + dy, st.morph_to_idx, to_p, comp_h, wave, t);
        }
    }

    RestoreDC(hdc, saved);
    shock
}


/// Per-character paw-scatter pass ("Вихрь Лапки") used when glyphs shatter or sit near the cat's paw.
unsafe fn draw_shatterable_iter<I: Iterator<Item = (char, u32)>>(
    hdc: HDC,
    st: &mut AppState,
    row_id: usize,
    x0: i32,
    y0: i32,
    line_h: i32,
    char_w: i32,
    chars: I,
    font: HFONT,
    max_right: i32,
) {
    let paw_x = st.cat.paw_tip_x;
    let paw_y = st.cat.paw_tip_y;
    let paw_on = st.cat.paw_touching;
    let rad = st.s(32) as f64;
    let scale = (st.dpi as f64) / 96.0;

    let mut cur_x = x0;
    for (ci, (ch, col)) in chars.enumerate() {
        if cur_x + char_w > max_right {
            break;
        }
        if ch != ' ' {
            let cx = (cur_x + char_w / 2) as f64;
            let cy = (y0 + line_h / 2) as f64;
            let dist = (cx - paw_x).hypot(cy - paw_y);

            let already = st.cat.shattered.iter().position(|s| s.row == row_id && s.col == ci);
            if paw_on && dist < rad && already.is_none() {
                st.cat.shattered.push(ShatterSlot { row: row_id, col: ci, life: 0.90 });
                let vx_dir = st.cat.dir;
                for s in 0..2 {
                    let r1 = st.cat.next_rand() - 0.5;
                    let r2 = st.cat.next_rand() - 0.5;
                    let tx = cur_x as f64 + (s as f64) * 3.0 * scale;
                    let ty = y0 as f64 + 3.0 * scale;
                    st.cat.shards.push(LogShard {
                        x: tx,
                        y: ty,
                        tx,
                        ty,
                        vx: vx_dir * 35.0 * scale + r1 * 65.0 * scale,
                        vy: (-35.0 - r2 * 45.0) * scale,
                        life: 0.90,
                        max_life: 0.90,
                        is_bright: s == 0,
                    });
                }
            }

            let is_hidden = st.cat.shattered.iter().any(|s| s.row == row_id && s.col == ci && s.life > 0.18);
            if !is_hidden {
                let mut buf = [0u8; 4];
                let ch_str = ch.encode_utf8(&mut buf);
                draw_text(
                    hdc,
                    ch_str,
                    RECT { left: cur_x, top: y0, right: cur_x + char_w + 2, bottom: y0 + line_h },
                    font,
                    col,
                    DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }
        cur_x += char_w;
    }
}

/// Draw monospace glyphs with per-character colors & Variant 5 ("Вихрь Лапки") paw scatter!
pub(super) unsafe fn draw_shatterable_glyphs(
    hdc: HDC,
    st: &mut AppState,
    row_id: usize,
    x0: i32,
    y0: i32,
    line_h: i32,
    glyphs: &[(char, u32)],
    font: HFONT,
    max_right: i32,
) {
    let char_w = text_width(hdc, font, "M").max(5);
    let cy = (y0 + line_h / 2) as f64;
    let has_row_shatter = st.cat.shattered.iter().any(|s| s.row == row_id);
    let near_paw = st.cat.paw_touching && (cy - st.cat.paw_tip_y).abs() < st.s(32) as f64;
    if !has_row_shatter && !near_paw {
        // Fast path: when no glyphs in this row are shattered or near the cat's paw, batch same-color spans in one DrawTextW call.
        let mut cur_x = x0;
        let mut i = 0usize;
        let mut run = String::new();
        while i < glyphs.len() && cur_x + char_w <= max_right {
            let run_col = glyphs[i].1;
            let run_x = cur_x;
            run.clear();
            while i < glyphs.len() && glyphs[i].1 == run_col && cur_x + char_w <= max_right {
                run.push(glyphs[i].0);
                cur_x += char_w;
                i += 1;
            }
            if run.bytes().any(|b| b != b' ') {
                draw_text(
                    hdc,
                    &run,
                    RECT { left: run_x, top: y0, right: (cur_x + char_w).min(max_right + char_w), bottom: y0 + line_h },
                    font,
                    run_col,
                    DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
                );
            }
        }
        return;
    }
    draw_shatterable_iter(hdc, st, row_id, x0, y0, line_h, char_w, glyphs.iter().copied(), font, max_right);
}

pub(super) unsafe fn draw_shatterable_line(
    hdc: HDC,
    st: &mut AppState,
    row_id: usize,
    x0: i32,
    y0: i32,
    line_h: i32,
    text: &str,
    font: HFONT,
    col: u32,
    max_right: i32,
) {
    let char_w = text_width(hdc, font, "M").max(5);
    let cy = (y0 + line_h / 2) as f64;
    let has_row_shatter = st.cat.shattered.iter().any(|s| s.row == row_id);
    let near_paw = st.cat.paw_touching && (cy - st.cat.paw_tip_y).abs() < st.s(32) as f64;
    if !has_row_shatter && !near_paw {
        // Zero-allocation fast path for monochrome non-shattering lines.
        let max_chars = ((max_right - x0).max(0) / char_w) as usize;
        let end_byte = text.char_indices().nth(max_chars).map_or(text.len(), |(b, _)| b);
        let prefix = &text[..end_byte];
        if prefix.bytes().any(|b| b != b' ') {
            let count = prefix.chars().count() as i32;
            let right = (x0 + count * char_w + char_w).min(max_right + char_w);
            draw_text(hdc, prefix, RECT { left: x0, top: y0, right, bottom: y0 + line_h }, font, col, DT_LEFT | DT_SINGLELINE | DT_NOPREFIX);
        }
        return;
    }
    draw_shatterable_iter(hdc, st, row_id, x0, y0, line_h, char_w, text.chars().map(|ch| (ch, col)), font, max_right);
}

pub(super) unsafe fn paint_sidebar(hdc: HDC, st: &mut AppState, sb_w: i32, ch: i32) {
    let sb_rect = RECT { left: 0, top: st.s(36), right: sb_w, bottom: ch };
    fill_rect(hdc, sb_rect, COL_SIDEBAR);

    let now_ms = win32::tick_count();
    let t = (now_ms.saturating_sub(st.anim_start_ms) as f64) / 1000.0;

    // 8x8 Creeper face (#8 Bio-Spark animated)
    let csize = (st.s(72) / 8) * 8;
    let creeper_x = (sb_w - csize) / 2;
    let creeper_y = st.s(48);
    let creeper_pad = RECT {
        left: creeper_x - st.s(4),
        top: creeper_y - st.s(4),
        right: creeper_x + csize + st.s(4),
        bottom: creeper_y + csize + st.s(4),
    };

    let stage_top = st.s(134);
    let stage_rc = RECT {
        left: st.s(22),
        top: stage_top,
        right: sb_w - st.s(22),
        bottom: stage_top + st.s(64),
    };
    let log_top = st.s(210);

    // 1) Pure code-driven mirrored Katakana + square trail Matrix rain with cat-reactive pendulum sway
    draw_matrix_rain(hdc, st, sb_w, ch, creeper_pad, stage_rc, log_top, t);

    // 2) Stage Block with hard bottom-to-top Anvil slam -> returns shock 0..1 to drive Creeper (#01 / #09)
    let stage_shock = draw_stage_block(hdc, st, sb_w, stage_rc, now_ms, t);
    draw_creeper(hdc, st, creeper_x, creeper_y, csize, t, stage_shock, st.stage_fx_variant);

    if stage_shock > 0.14 {
        let sp_count = if st.stage_fx_variant == 9 { 16 } else { 8 };
        let prog = 1.0 - stage_shock;
        let tick = (t * 25.0) as i32;
        for i in 0..sp_count {
            let side = if i % 2 == 0 { -1 } else { 1 };
            let (sx, sy) = if st.stage_fx_variant == 9 {
                let rx = creeper_x + (i % 4) * st.s(18)
                    + ((hash2_u32(i, 7) - 0.5) * (st.s(28) as f64)).round() as i32
                    - if side < 0 { st.s(18) } else { -st.s(10) };
                let ry = stage_rc.top - (prog * ((st.s(60) as f64) + hash2_u32(i, 3) * (st.s(45) as f64))).round() as i32;
                (rx, ry)
            } else {
                let rx = sb_w / 2 + side * (st.s(55) + (prog * (st.s(56) as f64)).round() as i32 + i * st.s(2));
                let ry = stage_rc.top + st.s(20) - (prog * (st.s(36) as f64)).round() as i32
                    + ((hash2_u32(i, tick) - 0.5) * (st.s(26) as f64)).round() as i32;
                (rx, ry)
            };
            let sp_col = if i % 3 == 0 { rgb(255, 255, 255) } else { rgb(255, 184, 48) };
            fill_rect(hdc, RECT { left: sx, top: sy, right: sx + st.s(3).max(2), bottom: sy + st.s(2).max(2) }, sp_col);
        }
    }

    // 3) Classic opaque framed CRT log panel (cat can still bat & scatter lines!)
    paint_crt_panel(hdc, st, sb_w, ch, log_top, t);

    // 4) Swirling log pixel shards + bottom-right PC corner + Fluffy Calico Cat + Caught 5-cube ribbon!
    let sh_sz = st.s(2).max(2);
    for sh in &st.cat.shards {
        let col = if sh.is_bright { rgb(204, 255, 84) } else { COL_CRT_PH };
        let sx = sh.x.round() as i32;
        let sy = sh.y.round() as i32;
        fill_rect(hdc, RECT { left: sx, top: sy, right: sx + sh_sz, bottom: sy + sh_sz }, col);
    }
    fill_rect(hdc, RECT { left: st.s(22), top: ch - st.s(9), right: sb_w - st.s(22), bottom: ch - st.s(8) }, rgb(36, 56, 26));
    draw_pc_corner(hdc, st, sb_w, ch, t);
    draw_calico_cat_gdip(hdc, st, ch, t);

    if st.cat.boosty_banner_t > 0.0 {
        let bt = st.cat.boosty_banner_t;
        let fade_in = ((4.5 - bt) / 0.16).clamp(0.0, 1.0);
        let fade_out = (bt / 0.45).clamp(0.0, 1.0);
        let vis = fade_in.min(fade_out);
        let f_egg = make_mono_font(st, 10, FW_BOLD);
        let h_px = st.s(2).max(1);
        let txt_w = text_width(hdc, f_egg, "boosty.to/defrag");
        let bw = (st.s(10) + h_px * 8 + st.s(7) + txt_w + st.s(11)).min(sb_w - st.s(44));
        let bh = st.s(24);
        let min_x = st.s(22);
        let max_x = (sb_w - st.s(22) - bw).max(min_x);
        let bx = ((st.cat.x.round() as i32) - bw / 2).clamp(min_x, max_x);
        let head_top = (st.cat.y + st.cat.jump_y).round() as i32 - st.s(38);
        let by = (head_top - bh - st.s(9)).clamp(st.s(236), ch - st.s(64) - bh);
        let hovered = st.hover == HitId::BtnBoosty;

        let mut gfx: *mut std::ffi::c_void = std::ptr::null_mut();
        if GdipCreateFromHDC(hdc, &mut gfx) == 0 && !gfx.is_null() {
            let _ = GdipSetSmoothingMode(gfx, 4);
            let sc = (st.dpi as f32) / 96.0;
            let r = 4.0 * sc;
            let x0 = bx as f32;
            let y0 = by as f32;
            let x1 = (bx + bw) as f32;
            let y1 = (by + bh) as f32;
            let tx = (st.cat.x as f32 + (st.cat.dir as f32) * 5.0 * sc).clamp(x0 + r + 8.0 * sc, x1 - r - 8.0 * sc);
            let poly = [
                POINTF { x: x0 + r, y: y0 },
                POINTF { x: x1 - r, y: y0 },
                POINTF { x: x1, y: y0 + r },
                POINTF { x: x1, y: y1 - r },
                POINTF { x: x1 - r, y: y1 },
                POINTF { x: tx + 5.0 * sc, y: y1 },
                POINTF { x: tx, y: y1 + 6.0 * sc },
                POINTF { x: tx - 5.0 * sc, y: y1 },
                POINTF { x: x0 + r, y: y1 },
                POINTF { x: x0, y: y1 - r },
                POINTF { x: x0, y: y0 + r },
            ];
            let mut br_bg: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut p_bd: *mut std::ffi::c_void = std::ptr::null_mut();
            let a_bg = ((if hovered { 248.0 } else { 242.0 }) * vis).round() as u8;
            let a_bd = (255.0 * vis).round() as u8;
            let bg_argb = if hovered { argb(a_bg, 16, 30, 20) } else { argb(a_bg, 11, 20, 14) };
            let bd_argb = if hovered { argb(a_bd, 204, 255, 84) } else { argb(a_bd, 118, 185, 0) };
            let _ = GdipCreateSolidFill(bg_argb, &mut br_bg);
            let _ = GdipCreatePen1(bd_argb, (1.2 * sc).max(1.0), 2, &mut p_bd);
            if !br_bg.is_null() {
                let _ = GdipFillPolygon(gfx, br_bg, poly.as_ptr(), poly.len() as i32, 0);
                let _ = GdipDeleteBrush(br_bg);
            }
            if !p_bd.is_null() {
                let _ = GdipDrawPolygon(gfx, p_bd, poly.as_ptr(), poly.len() as i32);
                let _ = GdipDeletePen(p_bd);
            }
            let _ = GdipDeleteGraphics(gfx);
        }

        if vis > 0.25 {
            let mix = |base: f64, dst: f64| -> u8 { (base + (dst - base) * vis).round().clamp(0.0, 255.0) as u8 };
            let hx0 = bx + st.s(10);
            let hy0 = by + (bh - h_px * 6) / 2;
            const HEART_BITS: [u8; 6] = [0b01100110, 0b11111111, 0b11111111, 0b01111110, 0b00111100, 0b00011000];
            for (ri, &row_bits) in HEART_BITS.iter().enumerate() {
                for ci in 0..8 {
                    if ((row_bits >> (7 - ci)) & 1) != 0 {
                        let col = if ri == 1 && (ci == 1 || ci == 2) {
                            rgb(mix(11.0, 255.0), mix(20.0, 205.0), mix(14.0, 135.0))
                        } else {
                            rgb(mix(11.0, 226.0), mix(20.0, 136.0), mix(14.0, 62.0))
                        };
                        let rx = hx0 + (ci as i32) * h_px;
                        let ry = hy0 + (ri as i32) * h_px;
                        fill_rect(hdc, RECT { left: rx, top: ry, right: rx + h_px, bottom: ry + h_px }, col);
                    }
                }
            }

            let link_col = if hovered {
                rgb(mix(11.0, 204.0), mix(20.0, 255.0), mix(14.0, 84.0))
            } else {
                rgb(mix(11.0, 141.0), mix(20.0, 248.0), mix(14.0, 128.0))
            };
            draw_text(
                hdc,
                "boosty.to/defrag",
                RECT { left: hx0 + h_px * 8 + st.s(7), top: by, right: bx + bw - st.s(8), bottom: by + bh },
                f_egg,
                link_col,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        }
        st.hits.push(HitRect {
            id: HitId::BtnBoosty,
            rect: RECT { left: bx, top: by, right: bx + bw, bottom: by + bh + st.s(6) },
        });
    }
}

pub(super) unsafe fn paint_crt_panel(hdc: HDC, st: &mut AppState, sb_w: i32, ch: i32, log_top: i32, t: f64) {
    let crt = RECT { left: st.s(22), top: log_top, right: sb_w - st.s(22), bottom: ch - st.s(62) };

    // Classic opaque framed CRT box (prevents Matrix rain bleeding through log text)
    draw_square_box(hdc, crt, COL_CRT_BG, COL_CRT_BORDER);

    let f_tab = make_mono_font(st, 11, FW_BOLD);
    let f_log = make_mono_font(st, 10, FW_NORMAL);

    // Framed Tabs: tall narrow vertical bars flush full-height before BOTH [▏Система] | [▏00:28] (no bottom underline)
    let tab_h = st.s(24);
    fill_rect(hdc, RECT { left: crt.left, top: crt.top + tab_h, right: crt.right, bottom: crt.top + tab_h + 1 }, rgb(22, 36, 26));
    let mid_x = (crt.left + crt.right) / 2;
    let sys_rc = RECT { left: crt.left, top: crt.top, right: mid_x, bottom: crt.top + tab_h };
    let log_rc = RECT { left: mid_x, top: crt.top, right: crt.right, bottom: crt.top + tab_h };
    let accent_w = st.s(4).max(3);
    let elapsed_txt = format_elapsed(st);

    for (active, trc, label) in [
        (st.crt_tab == 0, sys_rc, tr("Система", "System")),
        (st.crt_tab == 1, log_rc, elapsed_txt.as_str()),
    ] {
        let bar_rc = RECT {
            left: trc.left,
            top: trc.top,
            right: trc.left + accent_w,
            bottom: trc.bottom,
        };
        if active {
            fill_rect(hdc, bar_rc, rgb(60, 230, 80));
        } else {
            fill_rect(hdc, bar_rc, rgb(28, 51, 34));
        }
        draw_text(
            hdc,
            label,
            RECT { left: bar_rc.right + st.s(7), top: trc.top, right: trc.right - st.s(4), bottom: trc.bottom },
            f_tab,
            if active { COL_CRT_PH } else { COL_CRT_DIM },
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }

    st.hits.push(HitRect { id: HitId::TabCrtSys, rect: sys_rc });
    st.hits.push(HitRect { id: HitId::TabCrtLog, rect: log_rc });

    let cx0 = crt.left + st.s(8);
    let cx1 = crt.right - st.s(8);
    let mut ly = crt.top + tab_h + st.s(8);

    if st.crt_tab == 0 {
        let gpu_text = if st.sys.gpu_names.is_empty() {
            tr("NVIDIA GPU не найдена", "No NVIDIA GPU detected").to_string()
        } else {
            st.sys.gpu_names.join(", ")
        };
        let cur_drv = match (
            &st.sys.openfranken_installed_version,
            &st.sys.current_driver_version,
        ) {
            (Some(ofv), _) => format!("OpenFranken {ofv}"),
            (None, Some(dv)) => dv.clone(),
            (None, None) => tr("Не установлен", "Not installed").to_string(),
        };
        let est_gb = (st.estimated_install_mb() as f64) / 1024.0;
        let lh = st.s(15);

        draw_shatterable_line(hdc, st, 100, cx0, ly, lh, "> GPU:", f_log, COL_CRT_DIM, cx1);
        ly += st.s(16);
        let char_w = text_width(hdc, f_log, "W").max(5);
        let max_chars = ((cx1 - cx0) / char_w).max(12) as usize;
        let gpu_chars: Vec<char> = gpu_text.chars().collect();
        if gpu_chars.len() <= max_chars {
            draw_shatterable_line(hdc, st, 101, cx0, ly, st.s(16), &gpu_text, f_log, COL_CRT_PH, cx1);
        } else {
            let line1: String = gpu_chars[..max_chars].iter().collect();
            let line2: String = gpu_chars[max_chars..].iter().collect();
            draw_shatterable_line(hdc, st, 101, cx0, ly, st.s(16), &line1, f_log, COL_CRT_PH, cx1);
            draw_shatterable_line(hdc, st, 107, cx0, ly + st.s(15), st.s(16), &line2, f_log, COL_CRT_PH, cx1);
        }
        ly += st.s(36);

        draw_shatterable_line(hdc, st, 102, cx0, ly, lh, "> DRIVER:", f_log, COL_CRT_DIM, cx1);
        ly += st.s(16);
        draw_shatterable_line(hdc, st, 103, cx0, ly, st.s(18), &cur_drv, f_log, COL_CRT_PH, cx1);
        ly += st.s(26);

        if !st.started_in_uninstall && !matches!(st.screen, Screen::UninstallConfirm | Screen::Uninstalling | Screen::UninstallDone) {
            draw_shatterable_line(hdc, st, 104, cx0, ly, lh, "> DISK SPACE:", f_log, COL_CRT_DIM, cx1);
            ly += st.s(16);
            let unit = tr("ГБ", "GB");
            draw_shatterable_line(hdc, st, 105, cx0, ly, st.s(18), &format!("~{est_gb:.1} {unit}"), f_log, COL_CRT_PH, cx1);
        }

        if st.had_overlay_unpack && !st.started_in_uninstall {
            let status_y = crt.bottom - st.s(22);
            if st.unpack_error.is_some() {
                draw_shatterable_line(hdc, st, 106, cx0, status_y, st.s(16), "> UNPACK ERR!", f_log, rgb(226, 68, 74), cx1);
            } else if st.unpack_active || !st.unpack_all_done {
                let done_b = st.unpack_done_bytes.min(st.unpack_total_bytes);
                let msg = if st.unpack_total_bytes >= 1024 * 1024 * 1024 {
                    let done_g = (done_b as f64) / (1024.0 * 1024.0 * 1024.0);
                    let tot_g = (st.unpack_total_bytes as f64) / (1024.0 * 1024.0 * 1024.0);
                    let unit = tr("ГБ", "GB");
                    format!("> UNPACK: {}% ({done_g:.1}/{tot_g:.1} {unit})", st.unpack_pct)
                } else {
                    let done_m = done_b / (1024 * 1024);
                    let tot_m = (st.unpack_total_bytes / (1024 * 1024)).max(1);
                    let unit = tr("МБ", "MB");
                    format!("> UNPACK: {}% ({done_m}/{tot_m} {unit})", st.unpack_pct)
                };
                draw_shatterable_line(hdc, st, 106, cx0, status_y, st.s(16), &msg, f_log, COL_GREEN, cx1);
            } else {
                let secs = (st.unpack_elapsed_ms as f64) / 1000.0;
                let cur = if st.crt_blink_on { "_" } else { "" };
                let msg = format!("> UNPACK OK: {secs:.1}s{cur}");
                draw_shatterable_line(hdc, st, 106, cx0, status_y, st.s(16), &msg, f_log, COL_GREEN, cx1);
            }
        } else {
            let prompt = if st.crt_blink_on { ">_" } else { ">" };
            draw_shatterable_line(hdc, st, 106, cx0, crt.bottom - st.s(22), st.s(16), prompt, f_tab, COL_GREEN, cx1);
        }
    } else {
        let active_phase = st.current_crt_phase();
        let line_h = st.s(13).max(11);

        // Variant #11: Live Component Checklist at top, synced 1:1 with log token dimming below
        if !st.started_in_uninstall && !matches!(st.screen, Screen::UninstallConfirm | Screen::Uninstalling | Screen::UninstallDone) {
            let mut items: Vec<(u8, String)> = vec![
                (0, tr("Подготовка / Сертификат", "Prepare / Certificate").to_string()),
                (1, format!("Display.Driver {}", st.meta.driver_version)),
            ];
            if st.opts.install_hdaudio {
                items.push((2, format!("HD Audio {}", st.meta.hdaudio_version)));
            }
            let install_vcpp_needed = st.opts.install_vcpp && !(st.sys.vc_x64_ok && st.sys.vc_x86_ok);
            if st.opts.install_physx || st.opts.install_nvpi || install_vcpp_needed {
                let mut parts = Vec::with_capacity(3);
                if st.opts.install_physx {
                    parts.push("PhysX");
                }
                if st.opts.install_nvpi {
                    parts.push("NVPI");
                }
                if install_vcpp_needed {
                    parts.push("VC++");
                }
                items.push((3, parts.join(" + ")));
            }
            if st.opts.install_nvcpl {
                items.push((4, tr("Панель NVCPL (Win32)", "Control Panel (Win32)").to_string()));
            }
            items.push((5, tr("Регистрация / ARP", "ARP / System Config").to_string()));

            let draw_phase_row = |hdc: HDC, st: &mut AppState, row_id: usize, y_row: i32, is_active: bool, is_failed: bool, mark: &str, col: u32, label: &str| {
                if is_active {
                    fill_rect(hdc, RECT { left: crt.left + st.s(2), top: y_row - st.s(1), right: crt.right - st.s(2), bottom: y_row + line_h - st.s(1) }, rgb(13, 37, 20));
                } else if is_failed {
                    fill_rect(hdc, RECT { left: crt.left + st.s(2), top: y_row - st.s(1), right: crt.right - st.s(2), bottom: y_row + line_h - st.s(1) }, rgb(48, 16, 18));
                }
                let row_txt = format!("[{mark}] {label}");
                draw_shatterable_line(hdc, st, row_id, cx0, y_row, line_h, &row_txt, f_log, col, cx1);
                if is_active && !st.cat.shattered.iter().any(|s| s.row == row_id && s.col == 1) {
                    let char_w = text_width(hdc, f_log, "M").max(5);
                    let sq = st.s(4).max(3);
                    let ix = cx0 + char_w + (char_w - sq) / 2;
                    let iy = y_row + (line_h - sq) / 2;
                    let u = (t * 2.2).sin() * 0.5 + 0.5;
                    let sr = (53.0 + (110.0 - 53.0) * u).round() as u8;
                    let sg = (184.0 + (255.0 - 184.0) * u).round() as u8;
                    let sb = (86.0 + (142.0 - 86.0) * u).round() as u8;
                    fill_rect(hdc, RECT { left: ix, top: iy, right: ix + sq, bottom: iy + sq }, rgb(sr, sg, sb));
                }
            };

            if st.had_overlay_unpack {
                let u_failed = st.unpack_error.is_some();
                let u_done = !u_failed && st.unpack_all_done;
                let u_active = !u_failed && !u_done;
                let (u_mark, u_col, u_lbl) = if u_failed {
                    ("!", rgb(226, 68, 74), tr("Распаковка пакета", "Unpacking package").to_string())
                } else if u_done {
                    let sec = (st.unpack_elapsed_ms as f64) / 1000.0;
                    ("✓", rgb(56, 124, 72), format!("{} ({sec:.1}s)", tr("Распаковка", "Unpacking")))
                } else {
                    (" ", rgb(66, 255, 122), format!("{} ({}%)", tr("Распаковка", "Unpacking"), st.unpack_pct))
                };
                draw_phase_row(hdc, st, 209, ly, u_active, u_failed, u_mark, u_col, &u_lbl);
                ly += line_h;
            }

            for (idx, (p_id, label)) in items.iter().enumerate() {
                let has_err = st.error_text.is_some();
                let is_failed = has_err && *p_id == active_phase;
                let is_active = !has_err && *p_id == active_phase && matches!(st.screen, Screen::Installing);
                let (mark, col) = if is_failed {
                    ("!", rgb(226, 68, 74))
                } else if *p_id < active_phase {
                    ("✓", rgb(56, 124, 72))
                } else if is_active {
                    (" ", rgb(66, 255, 122))
                } else {
                    (" ", rgb(37, 69, 46))
                };
                draw_phase_row(hdc, st, 210 + idx, ly, is_active, is_failed, mark, col, label);
                ly += line_h;
            }
            ly += st.s(2);
            fill_rect(hdc, RECT { left: crt.left + st.s(6), top: ly, right: crt.right - st.s(6), bottom: ly + 1 }, rgb(24, 43, 28));
            ly += st.s(6);
        } else {
            let trace_hdr = format!("CALL OPT::NV{} TRACE:ACTIVE", st.meta.driver_version);
            draw_shatterable_line(hdc, st, 200, cx0, ly, line_h, &trace_hdr, f_tab, COL_GREEN, cx1);
            ly += line_h + st.s(4);
        }

        let avail_h = (crt.bottom - st.s(4) - ly).max(line_h);
        let max_lines = (avail_h / line_h).max(1) as usize;
        let max_w = (cx1 - cx0).max(40);
        let cursor_w = text_width(hdc, f_log, "_");

        let total_chars = st.crt_stream.chars().count();
        let revealed = st.crt_revealed_chars.min(total_chars);
        let is_typing = revealed < total_chars;
        let show_cursor = is_typing || st.crt_blink_on;

        if revealed == 0 {
            let prompt = if st.crt_blink_on { ">_" } else { ">" };
            draw_shatterable_line(hdc, st, 201, cx0, ly, line_h, prompt, f_log, COL_GREEN, cx1);
        } else {
            let cache_key = (revealed, st.crt_stream_epoch, max_w, st.dpi);
            if st.crt_wrap_cache_key != cache_key {
                let end_byte = st
                    .crt_stream
                    .char_indices()
                    .nth(revealed)
                    .map(|(idx, _)| idx)
                    .unwrap_or(st.crt_stream.len());
                let stream = &st.crt_stream[..end_byte];
                let limit_w = max_w.saturating_sub(cursor_w);
                let char_w = text_width(hdc, f_log, "W").max(5);
                let wrap_tokens = |tokens: &[(char, u8)], w_lim: i32| -> Vec<Vec<(char, u8)>> {
                    let mut lines_out: Vec<Vec<(char, u8)>> = Vec::new();
                    let mut cur: Vec<(char, u8)> = Vec::new();
                    let mut est_w = 0i32;
                    for &(ch_c, ph) in tokens {
                        if est_w + char_w > w_lim && !cur.is_empty() {
                            lines_out.push(cur);
                            cur = Vec::new();
                            est_w = 0;
                            if ch_c != ' ' {
                                cur.push((ch_c, ph));
                                est_w += char_w;
                            }
                        } else if !(cur.is_empty() && ch_c == ' ') {
                            cur.push((ch_c, ph));
                            est_w += char_w;
                        }
                    }
                    if !cur.is_empty() || lines_out.is_empty() {
                        lines_out.push(cur);
                    }
                    lines_out
                };
                let all_toks: Vec<(char, u8)> = stream
                    .chars()
                    .enumerate()
                    .map(|(ci, ch_c)| (ch_c, st.crt_char_phases.get(ci).copied().unwrap_or(active_phase)))
                    .collect();
                st.crt_wrap_cache = wrap_tokens(&all_toks, limit_w);
                st.crt_wrap_cache_key = cache_key;
            }

            let total = st.crt_wrap_cache.len();
            let start_idx = total.saturating_sub(max_lines);
            let slice_start = start_idx;
            let f_log_bold = make_mono_font(st, 10, FW_BOLD);
            let mut row_glyphs: Vec<(char, u32)> = Vec::new();
            for idx in 0..(total - slice_start) {
                let is_last = slice_start + idx + 1 == total;
                row_glyphs.clear();
                row_glyphs.extend(
                    st.crt_wrap_cache[slice_start + idx]
                        .iter()
                        .map(|&(ch, ph)| {
                            let col = if ph < active_phase {
                                // Completed component above is checked [✓] -> dim ONLY its log tokens!
                                rgb(53, 111, 66)
                            } else if is_last {
                                rgb(168, 255, 146)
                            } else {
                                COL_CRT_PH
                            };
                            (ch, col)
                        }),
                );
                if is_last && show_cursor {
                    row_glyphs.push(('_', rgb(168, 255, 146)));
                }
                let font = if is_last { f_log_bold } else { f_log };
                draw_shatterable_glyphs(hdc, st, 300 + idx, cx0, ly, line_h, &row_glyphs, font, cx1);
                ly += line_h;
            }
        }
    }
}

