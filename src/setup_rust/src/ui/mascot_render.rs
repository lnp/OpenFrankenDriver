#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

use super::gdi::{draw_text, fill_rect, make_mono_font, text_width, KATA_5X7};
use super::sidebar::drop_rgb;
use super::state::*;
use super::win_ffi::*;

pub(super) unsafe fn fill_poly(gfx: *mut c_void, br: *mut c_void, pts: &[(f32, f32)]) {
    let p: Vec<POINTF> = pts.iter().map(|&(x, y)| POINTF { x, y }).collect();
    let _ = GdipFillPolygon(gfx, br, p.as_ptr(), p.len() as i32, 0);
}

pub(super) unsafe fn draw_poly(gfx: *mut c_void, pen: *mut c_void, pts: &[(f32, f32)]) {
    let p: Vec<POINTF> = pts.iter().map(|&(x, y)| POINTF { x, y }).collect();
    let _ = GdipDrawPolygon(gfx, pen, p.as_ptr(), p.len() as i32);
}

pub(super) unsafe fn draw_pc_corner(hdc: HDC, st: &mut AppState, sb_w: i32, ch: i32, t: f64) {
    let dg = DeskGeometry::for_sidebar(sb_w, ch, st.dpi, st.s(22), st.s(10));
    let s = (st.dpi as f32) / 96.0;
    let right_edge = dg.right_edge as f32;
    let floor_y = dg.floor_y as f32;

    let mx = dg.mon_x as f32;
    let my = floor_y - 53.0 * s;
    let bw = 42.0 * s;
    let bh = 36.0 * s;
    let mcx = mx + bw * 0.5;
    let side_depth = 8.0 * s;

    let tw = dg.tw_w as f32;
    let th = dg.tw_h as f32;
    let dx = dg.tw_dx as f32;
    let dy = dg.tw_dy as f32;
    let tx = dg.tw_x as f32;
    let ty = dg.tw_y as f32;
    let fx = tx;
    let fy = ty + dy;
    let fh = th - dy;

    let mut gfx: *mut c_void = std::ptr::null_mut();
    if GdipCreateFromHDC(hdc, &mut gfx) == 0 && !gfx.is_null() {
        let _ = GdipSetSmoothingMode(gfx, 4);

        let mk_br = |a: u8, r: u8, g: u8, b: u8| -> *mut c_void {
            let mut br: *mut c_void = std::ptr::null_mut();
            let _ = GdipCreateSolidFill(argb(a, r, g, b), &mut br);
            br
        };
        let mk_pen = |a: u8, r: u8, g: u8, b: u8, w: f32| -> *mut c_void {
            let mut pen: *mut c_void = std::ptr::null_mut();
            let _ = GdipCreatePen1(argb(a, r, g, b), w, 2, &mut pen);
            pen
        };

        let mut brushes: Vec<*mut c_void> = Vec::new();
        let mut pens: Vec<*mut c_void> = Vec::new();
        let mut add_b = |a, r, g, b| -> *mut c_void {
            let ptr = mk_br(a, r, g, b);
            brushes.push(ptr);
            ptr
        };
        let mut add_p = |a, r, g, b, w| -> *mut c_void {
            let ptr = mk_pen(a, r, g, b, w);
            pens.push(ptr);
            ptr
        };

        // 0) Desk contact shadow + rear cable between monitor and tower
        let b_shad = add_b(118, 0, 0, 0);
        let _ = GdipFillEllipse(gfx, b_shad, right_edge - 114.0 * s, floor_y - 2.5 * s, 112.0 * s, 7.0 * s);
        let p_cable = add_p(255, 62, 73, 84, 1.5 * s);
        let _ = GdipDrawBezier(
            gfx,
            p_cable,
            mx + 42.0 * s, floor_y - 17.0 * s,
            tx - 6.0 * s, floor_y - 26.0 * s,
            tx - 2.0 * s, floor_y - 23.0 * s,
            tx, floor_y - 21.0 * s,
        );

        // 1) BF-2 Glass Glow Tall Mid-Tower (58px high, upper backlit blue fan, steady power button)
        let b_tw_side = add_b(255, 25, 32, 40);
        let b_tw_top = add_b(255, 58, 70, 84);
        let b_tw_front = add_b(255, 38, 47, 58);
        let p_tw_edge = add_p(255, 78, 95, 112, 1.0 * s);

        fill_poly(gfx, b_tw_side, &[
            (tx + tw, ty + dy),
            (tx + tw + dx, ty),
            (tx + tw + dx, floor_y - dy),
            (tx + tw, floor_y),
        ]);
        fill_poly(gfx, b_tw_top, &[
            (tx, ty + dy),
            (tx + dx, ty),
            (tx + tw + dx, ty),
            (tx + tw, ty + dy),
        ]);
        let b_glass = add_b(255, 11, 21, 34);
        fill_poly(gfx, b_glass, &[
            (tx + tw + 1.5 * s, ty + 8.0 * s),
            (tx + tw + dx - 1.5 * s, ty + 3.5 * s),
            (tx + tw + dx - 1.5 * s, floor_y - 12.0 * s),
            (tx + tw + 1.5 * s, floor_y - 7.0 * s),
        ]);
        // Internal cyan-blue glass glow + GPU edge bar
        let b_sg1 = add_b(46, 56, 189, 248);
        let b_sg2 = add_b(78, 56, 189, 248);
        let b_gpu = add_b(255, 125, 211, 252);
        let _ = GdipFillEllipse(gfx, b_sg1, tx + tw + 0.5 * s, ty + 14.0 * s, dx - 1.0 * s, 28.0 * s);
        let _ = GdipFillEllipse(gfx, b_sg2, tx + tw + 2.0 * s, ty + 20.0 * s, (dx - 4.0 * s).max(2.0), 16.0 * s);
        fill_poly(gfx, b_gpu, &[
            (tx + tw + 2.5 * s, ty + 27.0 * s),
            (tx + tw + dx - 2.5 * s, ty + 25.2 * s),
            (tx + tw + dx - 2.5 * s, ty + 27.2 * s),
            (tx + tw + 2.5 * s, ty + 29.0 * s),
        ]);

        // Tower front panel + upper fan bay
        fill_poly(gfx, b_tw_front, &[(fx, fy), (fx + tw, fy), (fx + tw, fy + fh), (fx, fy + fh)]);
        draw_poly(gfx, p_tw_edge, &[(fx, fy), (fx + tw, fy), (fx + tw, fy + fh), (fx, fy + fh)]);

        let b_bay = add_b(255, 17, 24, 34);
        fill_poly(gfx, b_bay, &[
            (fx + 3.5 * s, fy + 4.0 * s),
            (fx + tw - 3.5 * s, fy + 4.0 * s),
            (fx + tw - 3.5 * s, fy + 25.0 * s),
            (fx + 3.5 * s, fy + 25.0 * s),
        ]);

        // Backlit upper blue spinning fan (with 3-ring radial aura)
        let fcx = fx + tw * 0.5;
        let fcy = fy + 14.5 * s;
        let fr = 8.0 * s;
        let b_au1 = add_b(28, 37, 99, 235);
        let b_au2 = add_b(58, 56, 189, 248);
        let b_au3 = add_b(110, 56, 189, 248);
        let _ = GdipFillEllipse(gfx, b_au1, fcx - fr * 1.75, fcy - fr * 1.75, fr * 3.5, fr * 3.5);
        let _ = GdipFillEllipse(gfx, b_au2, fcx - fr * 1.35, fcy - fr * 1.35, fr * 2.7, fr * 2.7);
        let b_fcav = add_b(255, 12, 19, 28);
        let _ = GdipFillEllipse(gfx, b_fcav, fcx - fr, fcy - fr, fr * 2.0, fr * 2.0);
        let _ = GdipFillEllipse(gfx, b_au3, fcx - fr * 0.65, fcy - fr * 0.65, fr * 1.3, fr * 1.3);

        let p_fring = add_p(255, 56, 189, 248, 1.7 * s);
        let _ = GdipDrawEllipse(gfx, p_fring, fcx - fr + 0.6 * s, fcy - fr + 0.6 * s, (fr - 0.6 * s) * 2.0, (fr - 0.6 * s) * 2.0);
        let b_blade = add_b(235, 125, 211, 252);
        let br_len = (fr - 1.5 * s).max(2.0);
        for i in 0..5 {
            let a0 = (t as f32) * 5.8 + (i as f32) * (std::f32::consts::TAU / 5.0);
            let a1 = a0 + 0.56;
            let am = (a0 + a1) * 0.5;
            fill_poly(gfx, b_blade, &[
                (fcx, fcy),
                (fcx + a0.cos() * br_len, fcy + a0.sin() * br_len),
                (fcx + am.cos() * br_len, fcy + am.sin() * br_len),
                (fcx + a1.cos() * br_len, fcy + a1.sin() * br_len),
            ]);
        }
        let b_hub = add_b(255, 30, 58, 95);
        let p_hub = add_p(255, 186, 230, 253, 0.8 * s);
        let hr = fr * 0.30;
        let _ = GdipFillEllipse(gfx, b_hub, fcx - hr, fcy - hr, hr * 2.0, hr * 2.0);
        let _ = GdipDrawEllipse(gfx, p_hub, fcx - hr, fcy - hr, hr * 2.0, hr * 2.0);

        // Lower intake louver lines + STEADY non-blinking blue/cyan power button
        let b_vent = add_b(255, 20, 26, 33);
        for i in 0..4 {
            let vy = fy + (29.0 + (i as f32) * 3.8) * s;
            fill_poly(gfx, b_vent, &[
                (fx + 4.0 * s, vy),
                (fx + tw - 4.0 * s, vy),
                (fx + tw - 4.0 * s, vy + 1.8 * s),
                (fx + 4.0 * s, vy + 1.8 * s),
            ]);
        }
        let px = fx + tw * 0.5;
        let py = fy + fh - 5.0 * s;
        let pr = 2.2 * s;
        let b_btn_bg = add_b(255, 18, 24, 32);
        let p_btn = add_p(255, 56, 189, 248, 1.1 * s);
        let b_btn_core = add_b(255, 96, 165, 250);
        let _ = GdipFillEllipse(gfx, b_btn_bg, px - pr - 1.1 * s, py - pr - 1.1 * s, (pr + 1.1 * s) * 2.0, (pr + 1.1 * s) * 2.0);
        let _ = GdipDrawEllipse(gfx, p_btn, px - pr - 0.3 * s, py - pr - 0.3 * s, (pr + 0.3 * s) * 2.0, (pr + 0.3 * s) * 2.0);
        let _ = GdipFillEllipse(gfx, b_btn_core, px - pr * 0.55, py - pr * 0.55, pr * 1.1, pr * 1.1);

        // 2) Approved iiyama Vision Master Pro 413 #1 CRT Monitor (no top wedge!)
        let b_neck = add_b(255, 185, 180, 170);
        let b_base = add_b(255, 207, 202, 192);
        let p_base_hi = add_p(255, 240, 236, 228, 0.7 * s);
        fill_poly(gfx, b_neck, &[
            (mcx - 7.0 * s, my + bh - 1.0 * s),
            (mcx + 7.0 * s, my + bh - 1.0 * s),
            (mcx + 10.0 * s, floor_y - 7.0 * s),
            (mcx - 10.0 * s, floor_y - 7.0 * s),
        ]);
        let _ = GdipFillEllipse(gfx, b_base, mcx - 16.5 * s, floor_y - 10.0 * s, 33.0 * s, 7.6 * s);
        let _ = GdipDrawEllipse(gfx, p_base_hi, mcx - 11.5 * s, floor_y - 9.2 * s, 23.0 * s, 4.4 * s);

        // Compact curved CRT rear housing receding behind & down
        let b_crt_rear = add_b(255, 167, 162, 152);
        fill_poly(gfx, b_crt_rear, &[
            (mx + bw - 1.0 * s, my + 3.0 * s),
            (mx + bw + side_depth * 0.75, my + 4.8 * s),
            (mx + bw + side_depth, my + 9.0 * s),
            (mx + bw + side_depth, my + bh - 10.0 * s),
            (mx + bw + side_depth * 0.6, my + bh - 4.0 * s),
            (mx + bw - 1.0 * s, my + bh - 2.0 * s),
        ]);
        let p_mvent = add_p(255, 109, 104, 94, 0.85 * s);
        for i in 0..4 {
            let vy = (11.0 + (i as f32) * 3.8) * s;
            let _ = GdipDrawLine(gfx, p_mvent, mx + bw + 2.0 * s, my + vy, mx + bw + side_depth - 1.5 * s, my + vy + 1.0 * s);
        }

        // Front off-white HM703UT bezel with gently arched top (NO protrusion!)
        let b_bezel = add_b(255, 226, 222, 213);
        let p_bezel = add_p(255, 138, 133, 124, 1.0 * s);
        let bezel_pts = [
            (mx, my + 4.5 * s),
            (mx + 2.2 * s, my + 1.2 * s),
            (mx + 5.5 * s, my + 0.6 * s),
            (mcx, my - 0.6 * s),
            (mx + bw - 5.5 * s, my + 0.6 * s),
            (mx + bw - 2.2 * s, my + 1.2 * s),
            (mx + bw, my + 4.5 * s),
            (mx + bw, my + bh - 2.0 * s),
            (mx + bw - 2.0 * s, my + bh),
            (mx + 2.0 * s, my + bh),
            (mx, my + bh - 2.0 * s),
        ];
        fill_poly(gfx, b_bezel, &bezel_pts);
        draw_poly(gfx, p_bezel, &bezel_pts);

        // Signature purple/periwinkle arched stripe near top
        let p_arch = add_p(255, 126, 124, 178, 1.35 * s);
        let _ = GdipDrawBezier(
            gfx,
            p_arch,
            mx + 6.0 * s, my + 2.4 * s,
            mcx - 8.0 * s, my + 0.9 * s,
            mcx + 8.0 * s, my + 0.9 * s,
            mx + bw - 6.0 * s, my + 2.4 * s,
        );

        // Inner dark bezel + Diamondtron screen background
        let b_inframe = add_b(255, 43, 48, 54);
        fill_poly(gfx, b_inframe, &[
            (mx + 3.2 * s, my + 4.0 * s),
            (mx + bw - 3.2 * s, my + 4.0 * s),
            (mx + bw - 3.2 * s, my + bh - 8.0 * s),
            (mx + 3.2 * s, my + bh - 8.0 * s),
        ]);
        let sx = mx + 4.2 * s;
        let sy = my + 5.0 * s;
        let sw = bw - 8.4 * s;
        let sh = bh - 14.0 * s;
        let b_scr = add_b(255, 8, 19, 11);
        fill_poly(gfx, b_scr, &[(sx, sy), (sx + sw, sy), (sx + sw, sy + sh), (sx, sy + sh)]);
        let b_glare = add_b(16, 170, 255, 160);
        fill_poly(gfx, b_glare, &[(sx + 1.0 * s, sy + 1.0 * s), (sx + sw * 0.55, sy + 1.0 * s), (sx + 1.0 * s, sy + sh * 0.58)]);
        let b_scan = add_b(28, 118, 185, 0);
        let mut scy = sy + 2.0 * s;
        while scy < sy + sh - 1.0 * s {
            fill_poly(gfx, b_scan, &[(sx + 1.0 * s, scy), (sx + sw - 1.0 * s, scy), (sx + sw - 1.0 * s, scy + 0.7 * s), (sx + 1.0 * s, scy + 0.7 * s)]);
            scy += 2.5 * s;
        }
        let b_div = add_b(72, 118, 185, 0);
        fill_poly(gfx, b_div, &[
            (sx + 3.0 * s, sy + sh * 0.48),
            (sx + sw - 5.0 * s, sy + sh * 0.48),
            (sx + sw - 5.0 * s, sy + sh * 0.48 + 1.2 * s),
            (sx + 3.0 * s, sy + sh * 0.48 + 1.2 * s),
        ]);

        // Recessed OSD groove + blue logo + 5 round buttons + steady green power LED
        let gy = my + bh - 6.8 * s;
        let b_grv = add_b(255, 199, 194, 183);
        fill_poly(gfx, b_grv, &[(mx + 3.2 * s, gy), (mx + bw - 3.2 * s, gy), (mx + bw - 3.2 * s, gy + 4.6 * s), (mx + 3.2 * s, gy + 4.6 * s)]);
        let b_logo = add_b(255, 76, 125, 196);
        fill_poly(gfx, b_logo, &[(mx + 5.0 * s, gy + 1.5 * s), (mx + 9.0 * s, gy + 1.5 * s), (mx + 9.0 * s, gy + 3.0 * s), (mx + 5.0 * s, gy + 3.0 * s)]);
        let b_obtn = add_b(255, 112, 108, 100);
        for b in 0..5 {
            let bx_o = mx + (14.0 + (b as f32) * 3.8) * s;
            let _ = GdipFillEllipse(gfx, b_obtn, bx_o - 1.0 * s, gy + 1.3 * s, 2.0 * s, 2.0 * s);
        }
        let b_opwr = add_b(255, 140, 135, 126);
        let _ = GdipFillEllipse(gfx, b_opwr, mx + bw - 8.1 * s, gy + 0.7 * s, 3.2 * s, 3.2 * s);
        let b_oled = add_b(255, 118, 185, 0);
        let _ = GdipFillEllipse(gfx, b_oled, mx + bw - 11.0 * s, gy + 1.35 * s, 1.9 * s, 1.9 * s);

        // 3) Off-white mechanical keyboard + green Esc + Mouse on dark pad
        let kx0 = mx - 4.0 * s;
        let ky0 = floor_y - 8.5 * s;
        let kw0 = 38.0 * s;
        let kh0 = 8.5 * s;
        let b_kbbg = add_b(255, 158, 151, 137);
        let b_kcap = add_b(255, 236, 231, 220);
        let b_kesc = add_b(255, 118, 185, 0);
        fill_poly(gfx, b_kbbg, &[(kx0, ky0), (kx0 + kw0, ky0), (kx0 + kw0, ky0 + kh0), (kx0, ky0 + kh0)]);
        let pad_k = 1.4 * s;
        let k_cols = 10;
        let k_rows = 3;
        let kw = (kw0 - pad_k * 2.0 - 9.0 * 0.9 * s) / (k_cols as f32);
        let kh = (kh0 - pad_k * 2.0 - 2.0 * 0.9 * s) / (k_rows as f32);
        for r in 0..k_rows {
            for c in 0..k_cols {
                if r == 2 && c >= 3 && c <= 6 {
                    if c > 3 { continue; }
                    let sw = kw * 4.0 + 3.0 * 0.9 * s;
                    let rx = kx0 + pad_k + (c as f32) * (kw + 0.9 * s);
                    let ry = ky0 + pad_k + (r as f32) * (kh + 0.9 * s);
                    fill_poly(gfx, b_kcap, &[(rx, ry), (rx + sw, ry), (rx + sw, ry + kh), (rx, ry + kh)]);
                } else {
                    let rx = kx0 + pad_k + (c as f32) * (kw + 0.9 * s);
                    let ry = ky0 + pad_k + (r as f32) * (kh + 0.9 * s);
                    let br = if r == 0 && c == 0 { b_kesc } else { b_kcap };
                    fill_poly(gfx, br, &[(rx, ry), (rx + kw, ry), (rx + kw, ry + kh), (rx, ry + kh)]);
                }
            }
        }

        // Mousepad + Mouse with cord
        let mox = mx + 37.0 * s;
        let moy = floor_y - 8.0 * s;
        let mow = 7.5 * s;
        let moh = 8.5 * s;
        let b_mpad = add_b(255, 28, 35, 43);
        fill_poly(gfx, b_mpad, &[
            (mox - 2.5 * s, moy - 1.5 * s),
            (mox + mow + 2.5 * s, moy - 1.5 * s),
            (mox + mow + 2.5 * s, moy + moh + 1.5 * s),
            (mox - 2.5 * s, moy + moh + 1.5 * s),
        ]);
        let p_mcord = add_p(255, 75, 89, 104, 1.0 * s);
        let _ = GdipDrawBezier(
            gfx,
            p_mcord,
            mox + mow * 0.5, moy,
            mox + mow * 0.5 + 2.0 * s, moy - 4.0 * s,
            mx + 41.0 * s, floor_y - 12.0 * s,
            mx + 41.0 * s, floor_y - 14.0 * s,
        );
        let b_mbody = add_b(255, 220, 215, 205);
        let p_mrim = add_p(255, 17, 22, 28, 0.8 * s);
        let _ = GdipFillEllipse(gfx, b_mbody, mox, moy, mow, moh);
        let _ = GdipDrawEllipse(gfx, p_mrim, mox, moy, mow, moh);
        let _ = GdipDrawLine(gfx, p_mrim, mox + 1.0 * s, moy + moh * 0.42, mox + mow - 1.0 * s, moy + moh * 0.42);
        let _ = GdipDrawLine(gfx, p_mrim, mox + mow * 0.5, moy + 0.8 * s, mox + mow * 0.5, moy + moh * 0.42);
        fill_poly(gfx, b_kesc, &[
            (mox + mow * 0.5 - 0.8 * s, moy + 1.5 * s),
            (mox + mow * 0.5 + 0.8 * s, moy + 1.5 * s),
            (mox + mow * 0.5 + 0.8 * s, moy + 4.3 * s),
            (mox + mow * 0.5 - 0.8 * s, moy + 4.3 * s),
        ]);

        for b in brushes {
            if !b.is_null() { let _ = GdipDeleteBrush(b); }
        }
        for p in pens {
            if !p.is_null() { let _ = GdipDeletePen(p); }
        }
        let _ = GdipDeleteGraphics(gfx);
    }

    // Crisp GDI 01A CRT Screen Text: "DRV OK" at top + "C:\>" + blinking block cursor at BOTTOM!
    let sx_i = (mx + 4.2 * s).round() as i32;
    let sy_i = (my + 5.0 * s).round() as i32;
    let sw_i = (bw - 8.4 * s).round() as i32;
    let sh_i = (bh - 14.0 * s).round() as i32;

    let f_crt = make_mono_font(st, 6, FW_BOLD);
    draw_text(
        hdc,
        "DRV OK",
        RECT { left: sx_i + st.s(2), top: sy_i + st.s(1), right: sx_i + sw_i - st.s(2), bottom: sy_i + sh_i / 2 },
        f_crt,
        rgb(93, 160, 0),
        DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
    );
    let pr_top = sy_i + sh_i - st.s(10);
    let pr_left = sx_i + st.s(2);
    draw_text(
        hdc,
        "C:\\>",
        RECT { left: pr_left, top: pr_top, right: sx_i + sw_i - st.s(2), bottom: sy_i + sh_i },
        f_crt,
        rgb(141, 248, 128),
        DT_LEFT | DT_SINGLELINE | DT_NOPREFIX,
    );
    if (t * 5.2).sin() > -0.1 {
        let cw_pr = text_width(hdc, f_crt, "C:\\>");
        let cx_cur = (pr_left + cw_pr + st.s(1)).min(sx_i + sw_i - st.s(5));
        fill_rect(
            hdc,
            RECT {
                left: cx_cur,
                top: pr_top + st.s(2),
                right: cx_cur + st.s(3).max(3),
                bottom: pr_top + st.s(7).max(5),
            },
            rgb(168, 255, 96),
        );
    }
}

pub(super) unsafe fn draw_plush_tail_gdip(
    gfx: *mut c_void,
    p_rim: *mut c_void,
    p_fill: *mut c_void,
    b_tip: *mut c_void,
    pts: [(f32, f32); 4],
    sc: f32,
) {
    let _ = GdipDrawBezier(gfx, p_rim, pts[0].0, pts[0].1, pts[1].0, pts[1].1, pts[2].0, pts[2].1, pts[3].0, pts[3].1);
    let _ = GdipDrawBezier(gfx, p_fill, pts[0].0, pts[0].1, pts[1].0, pts[1].1, pts[2].0, pts[2].1, pts[3].0, pts[3].1);
    let _ = GdipFillEllipse(gfx, b_tip, pts[3].0 - 2.6 * sc, pts[3].1 - 2.2 * sc, 5.2 * sc, 4.4 * sc);
}

pub(super) unsafe fn draw_fluffy_head_gdip(
    gfx: *mut c_void,
    b_body: *mut c_void,
    b_patch: *mut c_void,
    b_white: *mut c_void,
    b_ear: *mut c_void,
    b_eye: *mut c_void,
    b_dark: *mut c_void,
    p_rim: *mut c_void,
    p_eye: *mut c_void,
    hx: f32,
    hy: f32,
    tilt_rad: f32,
    flip_x: f32,
    sc: f32,
    happy_eyes: bool,
    wide_eyes: bool,
    look_x: f32,
    look_y: f32,
) {
    let (sa, ca) = tilt_rad.sin_cos();
    let xh = |lx: f32, ly: f32| -> (f32, f32) {
        let sx = lx * flip_x;
        (hx + (sx * ca - ly * sa) * sc, hy + (sx * sa + ly * ca) * sc)
    };
    let pt_h = |lx: f32, ly: f32| -> POINTF {
        let (x, y) = xh(lx, ly);
        POINTF { x, y }
    };

    // Ears
    let e1 = [pt_h(-3.7, -3.5), pt_h(-5.0, -11.5), pt_h(-0.2, -4.8)];
    let e2 = [pt_h(3.7, -3.5), pt_h(5.0, -11.5), pt_h(0.2, -4.8)];
    let _ = GdipFillPolygon(gfx, b_body, e1.as_ptr(), 3, 0);
    let _ = GdipDrawPolygon(gfx, p_rim, e1.as_ptr(), 3);
    let _ = GdipFillPolygon(gfx, b_patch, e2.as_ptr(), 3, 0);
    let _ = GdipDrawPolygon(gfx, p_rim, e2.as_ptr(), 3);
    let ei1 = [pt_h(-3.4, -4.4), pt_h(-4.4, -9.0), pt_h(-1.4, -5.0)];
    let ei2 = [pt_h(3.4, -4.4), pt_h(4.4, -9.0), pt_h(1.4, -5.0)];
    let _ = GdipFillPolygon(gfx, b_ear, ei1.as_ptr(), 3, 0);
    let _ = GdipFillPolygon(gfx, b_ear, ei2.as_ptr(), 3, 0);

    // Cheek-tuft fluffy polygon head silhouette
    let head_poly = [
        pt_h(-6.2, -2.5),
        pt_h(0.0, -5.6),
        pt_h(6.2, -2.5),
        pt_h(8.6, 0.2),
        pt_h(6.4, 2.4),
        pt_h(4.0, 5.2),
        pt_h(0.0, 5.8),
        pt_h(-4.0, 5.2),
        pt_h(-6.4, 2.4),
        pt_h(-8.6, 0.2),
    ];
    let _ = GdipFillPolygon(gfx, b_body, head_poly.as_ptr(), head_poly.len() as i32, 0);
    let _ = GdipDrawPolygon(gfx, p_rim, head_poly.as_ptr(), head_poly.len() as i32);

    // Ginger forehead & white muzzle
    let (fx, fy) = xh(2.2, -3.3);
    let _ = GdipFillEllipse(gfx, b_patch, fx - 3.0 * sc, fy - 1.8 * sc, 6.0 * sc, 3.6 * sc);
    let (mx, my) = xh(0.6, 2.6);
    let _ = GdipFillEllipse(gfx, b_white, mx - 4.0 * sc, my - 2.2 * sc, 8.0 * sc, 4.4 * sc);

    if happy_eyes {
        for ex in [-2.2f32, 2.4] {
            let (e0x, e0y) = xh(ex - 1.3, -0.5);
            let (e1x, e1y) = xh(ex + 1.3, -0.5);
            let _ = GdipDrawLine(gfx, p_eye, e0x, e0y, e1x, e1y);
        }
    } else {
        let w = if wide_eyes { 1.22 } else { 1.0 };
        for ex in [-2.0f32, 2.8] {
            let (ecx, ecy) = xh(ex, -0.8);
            let _ = GdipFillEllipse(gfx, b_eye, ecx - 1.8 * w * sc, ecy - 2.0 * w * sc, 3.6 * w * sc, 4.0 * w * sc);
            let _ = GdipFillEllipse(gfx, b_dark, ecx + (look_x * 0.65 - 0.72 * w) * sc, ecy + (look_y * 0.6 - 1.3 * w) * sc, 1.44 * w * sc, 2.6 * w * sc);
            let _ = GdipFillEllipse(gfx, b_white, ecx - 0.8 * sc, ecy - 1.3 * sc, 1.0 * sc, 1.0 * sc);
        }
    }
    let (nx, ny) = xh(0.2, 1.8);
    let _ = GdipFillEllipse(gfx, b_ear, nx - 1.0 * sc, ny - 0.8 * sc, 2.0 * sc, 1.6 * sc);
}

pub(super) unsafe fn draw_calico_cat_gdip(hdc: HDC, st: &mut AppState, ch: i32, t: f64) {
    let mut gfx: *mut c_void = std::ptr::null_mut();
    if GdipCreateFromHDC(hdc, &mut gfx) != 0 || gfx.is_null() {
        return;
    }
    let _ = GdipSetSmoothingMode(gfx, 4);

    let scale = (st.dpi as f32) / 96.0;
    let sc = scale * 1.26;
    let floor_y = (ch - st.s(10)) as f32;
    let c = &st.cat;
    let bx = c.x as f32;
    let by = (c.y + c.jump_y) as f32;
    let tf = t as f32;

    let col_body = argb(255, 42, 50, 60);
    let col_patch = argb(255, 226, 136, 62);
    let col_white = argb(255, 238, 244, 250);
    let col_rim = argb(255, 184, 236, 76);
    let col_ear_in = argb(255, 242, 160, 172);
    let col_eye = argb(255, 158, 224, 38);
    let col_dark = argb(255, 8, 10, 13);

    let mut b_body: *mut c_void = std::ptr::null_mut();
    let mut b_patch: *mut c_void = std::ptr::null_mut();
    let mut b_white: *mut c_void = std::ptr::null_mut();
    let mut b_ear: *mut c_void = std::ptr::null_mut();
    let mut b_eye: *mut c_void = std::ptr::null_mut();
    let mut b_dark: *mut c_void = std::ptr::null_mut();
    let mut b_shad: *mut c_void = std::ptr::null_mut();

    let mut p_rim: *mut c_void = std::ptr::null_mut();
    let mut p_tail_rim: *mut c_void = std::ptr::null_mut();
    let mut p_tail_in: *mut c_void = std::ptr::null_mut();
    let mut p_thigh_rim: *mut c_void = std::ptr::null_mut();
    let mut p_thigh_in: *mut c_void = std::ptr::null_mut();
    let mut p_leg_rim: *mut c_void = std::ptr::null_mut();
    let mut p_leg_w: *mut c_void = std::ptr::null_mut();
    let mut p_eye: *mut c_void = std::ptr::null_mut();

    let _ = GdipCreateSolidFill(col_body, &mut b_body);
    let _ = GdipCreateSolidFill(col_patch, &mut b_patch);
    let _ = GdipCreateSolidFill(col_white, &mut b_white);
    let _ = GdipCreateSolidFill(col_ear_in, &mut b_ear);
    let _ = GdipCreateSolidFill(col_eye, &mut b_eye);
    let _ = GdipCreateSolidFill(col_dark, &mut b_dark);
    let _ = GdipCreateSolidFill(argb(120, 0, 0, 0), &mut b_shad);

    let _ = GdipCreatePen1(col_rim, 1.3 * sc, 2, &mut p_rim);
    let _ = GdipCreatePen1(col_rim, 5.6 * sc, 2, &mut p_tail_rim);
    let _ = GdipCreatePen1(col_body, 4.0 * sc, 2, &mut p_tail_in);
    let _ = GdipCreatePen1(col_rim, 4.6 * sc, 2, &mut p_thigh_rim);
    let _ = GdipCreatePen1(col_body, 3.2 * sc, 2, &mut p_thigh_in);
    let _ = GdipCreatePen1(col_rim, 3.8 * sc, 2, &mut p_leg_rim);
    let _ = GdipCreatePen1(col_white, 2.4 * sc, 2, &mut p_leg_w);
    let _ = GdipCreatePen1(col_eye, 1.6 * sc, 2, &mut p_eye);
    for pen in [p_tail_rim, p_tail_in, p_thigh_rim, p_thigh_in, p_leg_rim, p_leg_w, p_eye] {
        if !pen.is_null() {
            let _ = GdipSetPenStartCap(pen, 2);
            let _ = GdipSetPenEndCap(pen, 2);
            let _ = GdipSetPenLineJoin(pen, 2);
        }
    }

    let draw_paw_tip = |px: f32, py: f32, rx: f32, ry: f32| {
        let _ = GdipFillEllipse(gfx, b_white, px - rx * sc, py - ry * sc, rx * 2.0 * sc, ry * 2.0 * sc);
        let _ = GdipDrawEllipse(gfx, p_rim, px - rx * sc, py - ry * sc, rx * 2.0 * sc, ry * 2.0 * sc);
    };

    // Belly-up helper used on both PC roof and floor!
    let draw_belly = |cx: f32, gy: f32, bs: f32, r_blend: f32, playing: bool| {
        let rate = if playing { 17.0 } else { 7.5 };
        let k1 = (tf * rate).sin() * if playing { 3.8 } else { 1.8 };
        let k2 = (tf * rate).cos() * if playing { 3.8 } else { 1.8 };
        draw_plush_tail_gdip(
            gfx, p_tail_rim, p_tail_in, b_white,
            [
                (cx - 11.0 * bs, gy - 3.0 * bs),
                (cx - 18.0 * bs, gy - 1.0 * bs),
                (cx - 22.0 * bs, gy + (-6.0 + (tf * 4.0).sin() * 2.0) * bs),
                (cx - 19.0 * bs, gy - 11.0 * bs),
            ],
            bs,
        );
        let spine = [
            POINTF { x: cx - 13.0 * bs, y: gy - 3.5 * bs },
            POINTF { x: cx - 11.0 * bs, y: gy - 12.0 * bs },
            POINTF { x: cx, y: gy - 13.0 * bs },
            POINTF { x: cx + 11.0 * bs, y: gy - 10.5 * bs },
            POINTF { x: cx + 12.0 * bs, y: gy - 4.0 * bs },
            POINTF { x: cx, y: gy - 0.5 * bs },
        ];
        let _ = GdipFillPolygon(gfx, b_body, spine.as_ptr(), spine.len() as i32, 0);
        let _ = GdipDrawPolygon(gfx, p_rim, spine.as_ptr(), spine.len() as i32);
        if r_blend > 0.2 {
            let _ = GdipFillEllipse(gfx, b_white, cx - 9.4 * bs, gy - 13.4 * bs, 18.8 * bs, 9.0 * bs);
            let _ = GdipFillEllipse(gfx, b_patch, cx - 12.5 * bs, gy - 9.0 * bs, 7.2 * bs, 5.4 * bs);
            // Kicking hind legs + kneading front paws with round paw tips
            for (x0, y0, x1, y1) in [
                (cx - 8.5 * bs, gy - 6.0 * bs, cx - 8.5 * bs, gy + (-15.0 + k2) * bs),
                (cx - 4.5 * bs, gy - 9.0 * bs, cx - 3.0 * bs, gy + (-16.8 - k2) * bs),
                (cx + 4.0 * bs, gy - 9.0 * bs, cx + 5.0 * bs, gy + (-16.0 + k1) * bs),
                (cx + 7.5 * bs, gy - 8.5 * bs, cx + 10.5 * bs, gy + (-14.8 - k1) * bs),
            ] {
                let _ = GdipDrawLine(gfx, p_leg_rim, x0, y0, x1, y1);
                let _ = GdipDrawLine(gfx, p_leg_w, x0, y0, x1, y1);
                let _ = GdipFillEllipse(gfx, b_white, x1 - 2.0 * bs, y1 - 1.6 * bs, 4.0 * bs, 3.2 * bs);
            }
        }
        draw_fluffy_head_gdip(
            gfx, b_body, b_patch, b_white, b_ear, b_eye, b_dark, p_rim, p_eye,
            cx + 13.5 * bs, gy - 5.5 * bs, -2.35 * r_blend, 1.0, bs, !playing, playing, 0.0, -0.6,
        );
    };

    if c.on_pc {
        if c.belly_roll > 0.35 {
            draw_belly(bx, by, sc * 0.90, c.belly_roll as f32, false);
        } else {
            let stretch = if c.behavior == CatBehavior::WakePc { ((c.timer / 1.05).clamp(0.0, 1.0) * std::f64::consts::PI).sin() as f32 * 4.2 } else { 0.0 };
            let breath = if c.behavior == CatBehavior::SleepPc { (tf * 2.1).sin() * 0.45 } else { 0.0 };
            let stretch_fwd = if c.behavior == CatBehavior::WakePc { stretch * 0.9 } else { 0.0 };
            let wake_squint = c.behavior == CatBehavior::SleepPc || (c.behavior == CatBehavior::WakePc && c.timer > 0.38);
            let ps = sc * 0.90;
            draw_plush_tail_gdip(
                gfx, p_tail_rim, p_tail_in, b_white,
                [
                    (bx + 10.0 * ps, by - 3.0 * ps),
                    (bx + 15.0 * ps, by + 2.0 * ps),
                    (bx + 14.0 * ps, by + 8.0 * ps),
                    (bx + 11.0 * ps, by + (11.0 + (tf * 1.9).sin() * 1.8) * ps),
                ],
                ps,
            );
            let _ = GdipFillEllipse(gfx, b_body, bx - 12.0 * ps, by - (10.5 + stretch + breath) * ps, 24.0 * ps, (10.5 + stretch * 0.6 + breath) * ps);
            let _ = GdipDrawEllipse(gfx, p_rim, bx - 12.0 * ps, by - (10.5 + stretch + breath) * ps, 24.0 * ps, (10.5 + stretch * 0.6 + breath) * ps);
            let _ = GdipFillEllipse(gfx, b_patch, bx - 2.0 * ps, by - (9.5 + stretch + breath) * ps, 9.5 * ps, 5.5 * ps);
            // Two tucked/stretching front paws resting on top of the PC tower
            let _ = GdipFillEllipse(gfx, b_white, bx - (12.2 + stretch_fwd) * ps, by - 3.2 * ps, 4.4 * ps, 3.0 * ps);
            let _ = GdipDrawEllipse(gfx, p_rim, bx - (12.2 + stretch_fwd) * ps, by - 3.2 * ps, 4.4 * ps, 3.0 * ps);
            let _ = GdipFillEllipse(gfx, b_white, bx - (7.6 + stretch_fwd * 0.45) * ps, by - 2.8 * ps, 4.4 * ps, 3.0 * ps);
            let _ = GdipDrawEllipse(gfx, p_rim, bx - (7.6 + stretch_fwd * 0.45) * ps, by - 2.8 * ps, 4.4 * ps, 3.0 * ps);
            draw_fluffy_head_gdip(
                gfx, b_body, b_patch, b_white, b_ear, b_eye, b_dark, p_rim, p_eye,
                bx - (8.0 + stretch_fwd * 0.25) * ps, by - (6.0 + stretch * 0.3 + breath * 0.4) * ps, 0.0, 1.0, ps, wake_squint, false, 0.0, 0.0,
            );
        }
    } else if c.belly_roll > 0.22 {
        let _ = GdipFillEllipse(gfx, b_shad, bx - 19.0 * sc, floor_y - 2.0, 38.0 * sc, 5.5 * sc);
        draw_belly(bx, by, sc, c.belly_roll as f32, c.behavior == CatBehavior::PlayCaught);
    } else if (matches!(c.behavior, CatBehavior::WallReach | CatBehavior::HopGrab | CatBehavior::RearBatLog) && c.rear_amt > 0.35) {
        let sh_sc = (1.0f32 + (c.jump_y as f32) / 90.0).max(0.45);
        let _ = GdipFillEllipse(gfx, b_shad, bx - 15.0 * sc * sh_sc, floor_y - 2.0, 30.0 * sc * sh_sc, 5.5 * sc * sh_sc);

        let ap = c.active_paw as f32;
        let hip_x = bx + (c.hip_sway as f32);
        let spd_n = ((c.step_vel as f32).abs() / 70.0).clamp(0.0, 1.0);
        let ph = c.hind_step_phase as f32;
        let l_lift = ph.sin().max(0.0) * (1.2 + spd_n * 3.8);
        let r_lift = (-ph).sin().max(0.0) * (1.2 + spd_n * 3.8);
        let l_st = ph.cos() * spd_n * 3.5;
        let r_st = -ph.cos() * spd_n * 3.5;
        let tiptoe = if c.mouse_active && (c.mouse_y as f32) < floor_y - 85.0 * scale { 2.0 } else { 0.0 };
        let bounce = ph.sin().abs() * spd_n * -2.0 - tiptoe;

        let cy0 = by + bounce;
        let sh_x = hip_x + ap * 5.0 * sc;
        let sh_y = cy0 - 22.0 * sc;
        let (rx, ry) = if c.behavior != CatBehavior::RearBatLog && c.mouse_active {
            ((c.mouse_x as f32) - sh_x, (c.mouse_y as f32) - sh_y)
        } else {
            (ap * 3.0, -15.0)
        };
        let d_vec = rx.hypot(ry).max(1.0);
        let arm_len = (11.5 + (c.paw_extend as f32) * 4.5) * sc;
        let arm_x = sh_x + (rx / d_vec) * arm_len;
        let arm_y = sh_y + (ry / d_vec * arm_len).min(-5.0);
        let brace_x = hip_x - ap * 7.8 * sc;
        let brace_y = cy0 - 24.0 * sc;

        // Braced support arm + active stretching paw
        let _ = GdipDrawLine(gfx, p_leg_rim, hip_x - ap * 4.5 * sc, cy0 - 21.0 * sc, brace_x, brace_y);
        let _ = GdipDrawLine(gfx, p_leg_w, hip_x - ap * 4.5 * sc, cy0 - 21.0 * sc, brace_x, brace_y);
        let _ = GdipFillEllipse(gfx, b_white, brace_x - 2.4 * sc, brace_y - 1.8 * sc, 4.8 * sc, 3.6 * sc);

        let _ = GdipDrawLine(gfx, p_leg_rim, sh_x, sh_y, arm_x, arm_y);
        let _ = GdipDrawLine(gfx, p_leg_w, sh_x, sh_y, arm_x, arm_y);
        let _ = GdipFillEllipse(gfx, b_white, arm_x - 2.2 * sc, arm_y - 2.2 * sc, 4.4 * sc, 4.4 * sc);

        // Fluffy tapered hourglass back silhouette (NO turtle shell!)
        let back_poly = [
            POINTF { x: hip_x, y: cy0 - 25.5 * sc },
            POINTF { x: hip_x + 5.6 * sc, y: cy0 - 22.0 * sc },
            POINTF { x: hip_x + 7.2 * sc, y: cy0 - 19.5 * sc },
            POINTF { x: hip_x + 5.2 * sc, y: cy0 - 13.5 * sc },
            POINTF { x: hip_x + 7.8 * sc, y: cy0 - 7.8 * sc },
            POINTF { x: hip_x, y: cy0 - 5.6 * sc },
            POINTF { x: hip_x - 7.8 * sc, y: cy0 - 7.8 * sc },
            POINTF { x: hip_x - 5.2 * sc, y: cy0 - 13.5 * sc },
            POINTF { x: hip_x - 7.2 * sc, y: cy0 - 19.5 * sc },
            POINTF { x: hip_x - 5.6 * sc, y: cy0 - 22.0 * sc },
        ];
        let _ = GdipFillPolygon(gfx, b_body, back_poly.as_ptr(), back_poly.len() as i32, 0);
        let _ = GdipDrawPolygon(gfx, p_rim, back_poly.as_ptr(), back_poly.len() as i32);
        let _ = GdipFillEllipse(gfx, b_patch, hip_x - 6.6 * sc, cy0 - 14.5 * sc, 6.2 * sc, 6.6 * sc);
        let _ = GdipFillEllipse(gfx, b_patch, hip_x + 0.5 * sc, cy0 - 23.2 * sc, 5.2 * sc, 4.6 * sc);

        // Articulated plush hind thighs -> white feet
        for (side, lift, sx) in [(-1.0f32, l_lift, l_st), (1.0f32, r_lift, r_st)] {
            let hx0 = hip_x + side * 4.5 * sc;
            let hy0 = cy0 - 9.5 * sc;
            let kx = hip_x + (side * 6.0 + sx * 0.45) * sc;
            let ky = cy0 - (4.8 + lift * 0.65) * sc;
            let fx = hip_x + (side * 5.2 + sx) * sc;
            let fy = cy0 - (0.8 + lift) * sc + tiptoe;
            let _ = GdipDrawLine(gfx, p_thigh_rim, hx0, hy0, kx, ky);
            let _ = GdipDrawLine(gfx, p_thigh_in, hx0, hy0, kx, ky);
            let _ = GdipDrawLine(gfx, p_leg_rim, kx, ky, fx, fy);
            let _ = GdipDrawLine(gfx, p_leg_w, kx, ky, fx, fy);
        }

        // Back of fluffy head with cheek tufts
        let hx = hip_x + ap * 0.9 * sc;
        let hy = cy0 - 30.5 * sc;
        let el = [POINTF { x: hx - 5.2 * sc, y: hy }, POINTF { x: hx - 6.6 * sc, y: hy - 8.8 * sc }, POINTF { x: hx - 1.4 * sc, y: hy - 4.0 * sc }];
        let er = [POINTF { x: hx + 5.2 * sc, y: hy }, POINTF { x: hx + 6.6 * sc, y: hy - 8.8 * sc }, POINTF { x: hx + 1.4 * sc, y: hy - 4.0 * sc }];
        let _ = GdipFillPolygon(gfx, b_body, el.as_ptr(), 3, 0);
        let _ = GdipDrawPolygon(gfx, p_rim, el.as_ptr(), 3);
        let _ = GdipFillPolygon(gfx, b_patch, er.as_ptr(), 3, 0);
        let _ = GdipDrawPolygon(gfx, p_rim, er.as_ptr(), 3);
        let h_poly = [
            POINTF { x: hx - 6.0 * sc, y: hy - 2.5 * sc },
            POINTF { x: hx, y: hy - 5.5 * sc },
            POINTF { x: hx + 6.0 * sc, y: hy - 2.5 * sc },
            POINTF { x: hx + 8.6 * sc, y: hy + 0.5 * sc },
            POINTF { x: hx + 5.2 * sc, y: hy + 4.4 * sc },
            POINTF { x: hx, y: hy + 5.2 * sc },
            POINTF { x: hx - 5.2 * sc, y: hy + 4.4 * sc },
            POINTF { x: hx - 8.6 * sc, y: hy + 0.5 * sc },
        ];
        let _ = GdipFillPolygon(gfx, b_body, h_poly.as_ptr(), h_poly.len() as i32, 0);
        let _ = GdipDrawPolygon(gfx, p_rim, h_poly.as_ptr(), h_poly.len() as i32);
        let _ = GdipFillEllipse(gfx, b_patch, hx - 1.0 * sc, hy - 4.8 * sc, 5.4 * sc, 3.8 * sc);

        let tail_wag = (tf * 3.0).sin() * 6.0 - ((c.step_vel as f32) * 0.08 / scale);
        draw_plush_tail_gdip(
            gfx, p_tail_rim, p_tail_in, b_white,
            [
                (hip_x, cy0 - 8.0 * sc),
                (hip_x + tail_wag * 0.4 * sc, cy0 - 2.0 * sc),
                (hip_x + tail_wag * 0.95 * sc, cy0 - 5.0 * sc),
                (hip_x + tail_wag * 1.15 * sc, cy0 - 13.5 * sc),
            ],
            sc,
        );
    } else {
        // Side-view Fluffy Calico Cat
        let alt = (floor_y - by).max(0.0);
        let sh_sc = (1.0f32 - alt / (115.0 * sc)).clamp(0.32, 1.0);
        let _ = GdipFillEllipse(gfx, b_shad, bx - 16.0 * sc * sh_sc, floor_y - 2.0, 32.0 * sc * sh_sc, 5.0 * sc * sh_sc);

        let dir = c.dir as f32;
        let xf = |lx: f32, ly: f32| -> (f32, f32) { (bx + lx * dir * sc, by + ly * sc) };
        let c_mode = c.caught.as_ref().map(|r| r.mode);
        let toss_air = c_mode == Some(CatchPlayMode::HighToss)
            && c.caught.as_ref().map_or(false, |r| r.nodes_y[0] < (floor_y - 44.0 * scale) as f64);
        let slam_phase = if c_mode == Some(CatchPlayMode::PounceSlam) { (t * 1.15) % 1.0 } else { 0.99 };
        let is_walk = matches!(c.behavior, CatBehavior::Walk | CatBehavior::ChaseRun)
            || (c.behavior == CatBehavior::PlayCaught && matches!(c_mode, Some(CatchPlayMode::PawJuggle | CatchPlayMode::FloorRoll | CatchPlayMode::OrbitSpin)))
            || (c_mode == Some(CatchPlayMode::HighToss) && !toss_air);
        let is_ambush = matches!(c.behavior, CatBehavior::AmbushDrop | CatBehavior::AmbushCursor | CatBehavior::PrepJumpPc)
            || (c_mode == Some(CatchPlayMode::PounceSlam) && slam_phase < 0.58);
        let is_sit = c.behavior == CatBehavior::SitWatchUp
            || (c.behavior == CatBehavior::BellyBliss && c.rear_amt > 0.15)
            || (c.behavior == CatBehavior::PlayCaught && toss_air);
        let is_loaf = c.behavior == CatBehavior::Loaf;
        let is_groom = c.behavior == CatBehavior::Groom;
        let is_swat = c.behavior == CatBehavior::SwatCursor
            || (c.behavior == CatBehavior::PlayCaught && matches!(c_mode, Some(CatchPlayMode::PawJuggle | CatchPlayMode::FloorRoll | CatchPlayMode::OrbitSpin)))
            || (c_mode == Some(CatchPlayMode::PounceSlam) && slam_phase >= 0.58)
            || (c_mode == Some(CatchPlayMode::HighToss) && c.poke_flick > 0.25);
        let is_pounce = matches!(
            c.behavior,
            CatBehavior::SidePounce | CatBehavior::PounceCatch | CatBehavior::PounceCursor | CatBehavior::JumpToPc | CatBehavior::HopOffPc
        );
        let is_shake = c.behavior == CatBehavior::PlayCaught && c_mode == Some(CatchPlayMode::MouthShake);

        let wiggle = if is_ambush { (tf * 18.0).sin() * 0.7 } else { 0.0 };
        let bob = if is_walk { -(c.walk_cycle as f32).sin().abs() * 1.4 } else { 0.0 };
        let body_y = if is_loaf { -6.5 } else if is_ambush { -7.2 + wiggle } else if is_sit { -12.0 } else { -13.5 + bob };

        let t_rate = if is_sit || is_ambush || is_swat || is_shake { 6.4 } else { 2.8 };
        let w1 = (tf * t_rate).sin() * 5.2;
        draw_plush_tail_gdip(
            gfx, p_tail_rim, p_tail_in, b_white,
            [
                xf(-11.0, if is_sit { -4.0 } else { body_y }),
                xf(-18.0, (if is_sit { -8.0 } else { body_y - 6.0 }) + w1 * 0.4),
                xf(-21.0, body_y - 15.0),
                xf(-14.0 + w1 * 0.7, body_y - 20.0),
            ],
            sc,
        );

        if is_sit {
            // Far supporting front leg (drawn behind chest/body)
            let (ff0x, ff0y) = xf(7.4, -10.5);
            let (ff1x, ff1y) = xf(8.6, -1.0);
            let _ = GdipDrawLine(gfx, p_leg_rim, ff0x, ff0y, ff1x, ff1y);
            let _ = GdipDrawLine(gfx, p_leg_w, ff0x, ff0y, ff1x, ff1y);
            let (fpwx, fpwy) = xf(9.2, -1.0);
            draw_paw_tip(fpwx, fpwy, 2.3, 1.6);

            let (sx, sy) = xf(-2.0, -9.0);
            let _ = GdipFillEllipse(gfx, b_body, sx - 9.4 * sc, sy - 9.0 * sc, 18.8 * sc, 18.0 * sc);
            let _ = GdipDrawEllipse(gfx, p_rim, sx - 9.4 * sc, sy - 9.0 * sc, 18.8 * sc, 18.0 * sc);
            let (px, py) = xf(-5.0, -10.0);
            let _ = GdipFillEllipse(gfx, b_patch, px - 4.2 * sc, py - 3.2 * sc, 8.4 * sc, 6.4 * sc);
            let (wx, wy) = xf(5.0, -11.5);
            let _ = GdipFillEllipse(gfx, b_white, wx - 3.6 * sc, wy - 4.2 * sc, 7.2 * sc, 8.4 * sc);

            // Near front leg drawn cleanly in front of chest so both paws are unmistakable
            let (f0x, f0y) = xf(3.8, -10.0);
            let (f1x, f1y) = xf(5.2, -0.8);
            let _ = GdipDrawLine(gfx, p_leg_rim, f0x, f0y, f1x, f1y);
            let _ = GdipDrawLine(gfx, p_leg_w, f0x, f0y, f1x, f1y);
            let (npwx, npwy) = xf(5.8, -0.8);
            draw_paw_tip(npwx, npwy, 2.4, 1.6);

            let (hx, hy) = xf(4.5, -20.5);
            draw_fluffy_head_gdip(gfx, b_body, b_patch, b_white, b_ear, b_eye, b_dark, p_rim, p_eye, hx, hy, -0.45 * dir, dir, sc, false, true, 0.2, -0.7);
        } else {
            let ph = c.walk_cycle as f32;
            let sw = if is_walk { ph.sin() * 4.8 } else if is_pounce { 1.8 } else { 0.0 };
            let sw_far = if is_walk { -ph.sin() * 4.8 } else if is_pounce { 3.2 } else { 0.0 };
            let l_f = if is_walk { ph.cos().max(0.0) * 2.5 } else { 0.0 };
            let l_b = if is_walk { (-ph.cos()).max(0.0) * 2.5 } else { 0.0 };

            // 1) Far-side background legs (drawn before torso for true 2.5D shoulder/hip depth)
            if !is_loaf {
                if is_ambush {
                    // Tucked far hind paw peeking neatly at the floor right under rear belly
                    let (fh0x, fh0y) = xf(-7.8, -2.6);
                    let (fhfx, fhfy) = xf(-10.2, -1.1);
                    let _ = GdipDrawLine(gfx, p_leg_rim, fh0x, fh0y, fhfx, fhfy);
                    let _ = GdipDrawLine(gfx, p_leg_w, fh0x, fh0y, fhfx, fhfy);
                    draw_paw_tip(fhfx + 1.4 * dir * sc, fhfy, 2.0, 1.3);
                } else {
                    let (fh0x, fh0y) = xf(-7.0, body_y + 2.0);
                    let (fhkx, fhky) = xf(-8.6 - sw_far * 0.4, -5.5 - l_f * 0.5);
                    let (fhfx, fhfy) = xf(-6.8 - sw_far, -0.7 - l_f);
                    let _ = GdipDrawLine(gfx, p_thigh_rim, fh0x, fh0y, fhkx, fhky);
                    let _ = GdipDrawLine(gfx, p_thigh_in, fh0x, fh0y, fhkx, fhky);
                    let _ = GdipDrawLine(gfx, p_leg_rim, fhkx, fhky, fhfx, fhfy);
                    let _ = GdipDrawLine(gfx, p_leg_w, fhkx, fhky, fhfx, fhfy);
                    draw_paw_tip(fhfx + 0.8 * dir * sc, fhfy, 2.2, 1.5);
                }

                // Far front leg: clean forward reach with dark chest separation from head
                let (ff0x, ff0y) = xf(
                    if is_ambush { 10.6 } else if is_pounce { 9.2 } else { 9.6 },
                    if is_pounce { body_y + 1.0 } else { body_y + 1.5 },
                );
                let (ff1x, ff1y) = if is_swat || is_groom {
                    xf(10.6, -0.7)
                } else if is_pounce {
                    xf(17.6, body_y - 0.4)
                } else if is_ambush {
                    xf(19.2, -1.7)
                } else {
                    xf(9.8 - sw, -0.7 - l_b)
                };
                let _ = GdipDrawLine(gfx, p_leg_rim, ff0x, ff0y, ff1x, ff1y);
                let _ = GdipDrawLine(gfx, p_leg_w, ff0x, ff0y, ff1x, ff1y);
                draw_paw_tip(ff1x + 0.8 * dir * sc, ff1y, 2.2, 1.5);
            }

            // 2) Fluffy Calico torso, orange saddle, and white chest (omitted in pounce so white paws never merge into white chest)
            let (tx1, ty1) = xf(-1.0, body_y);
            let bh = if is_loaf || is_ambush { 6.2 } else { 5.4 };
            let _ = GdipFillEllipse(gfx, b_body, tx1 - 12.6 * sc, ty1 - bh * sc, 25.2 * sc, bh * 2.0 * sc);
            let _ = GdipDrawEllipse(gfx, p_rim, tx1 - 12.6 * sc, ty1 - bh * sc, 25.2 * sc, bh * 2.0 * sc);
            let (px1, py1) = xf(-2.5, body_y - 1.2);
            let _ = GdipFillEllipse(gfx, b_patch, px1 - 4.8 * sc, py1 - 3.0 * sc, 9.6 * sc, 6.0 * sc);
            if !is_pounce {
                let (cx1, cy1) = xf(9.2, body_y + 0.6);
                let _ = GdipFillEllipse(gfx, b_white, cx1 - 3.8 * sc, cy1 - 3.0 * sc, 7.6 * sc, 6.0 * sc);
            }

            // 3) Near-side foreground legs/paws
            if !is_loaf {
                if is_ambush {
                    // Tucked near hind paw folded quietly right under rear belly (no frog-knee sticking up)
                    let (hkx, hky) = xf(-6.2, -2.5);
                    let (hfx, hfy) = xf(-8.6, -1.0);
                    let _ = GdipDrawLine(gfx, p_leg_rim, hkx, hky, hfx, hfy);
                    let _ = GdipDrawLine(gfx, p_leg_w, hkx, hky, hfx, hfy);
                    draw_paw_tip(hfx + 1.5 * dir * sc, hfy, 2.2, 1.4);
                } else {
                    let (h0x, h0y) = xf(-9.4, body_y + 1.8);
                    let (hkx, hky) = xf(-11.2 - sw * 0.4, -5.5 - l_b * 0.5);
                    let (hfx, hfy) = xf(-9.4 - sw, -0.5 - l_b);
                    let _ = GdipDrawLine(gfx, p_thigh_rim, h0x, h0y, hkx, hky);
                    let _ = GdipDrawLine(gfx, p_thigh_in, h0x, h0y, hkx, hky);
                    let _ = GdipDrawLine(gfx, p_leg_rim, hkx, hky, hfx, hfy);
                    let _ = GdipDrawLine(gfx, p_leg_w, hkx, hky, hfx, hfy);
                    draw_paw_tip(hfx + 0.8 * dir * sc, hfy, 2.3, 1.5);

                    let (f0x, f0y) = xf(
                        if is_pounce { 7.2 } else { 6.8 },
                        if is_pounce { body_y + 2.8 } else { body_y + 1.8 },
                    );
                    let (f1x, f1y) = if is_swat {
                        xf(16.2, body_y - (if c_mode == Some(CatchPlayMode::PawJuggle) { 8.0 } else { 2.2 }) - (c.paw_extend as f32) * 5.2)
                    } else if is_groom {
                        xf(14.4, body_y - 3.2 + (tf * 8.0).sin() * 1.6)
                    } else if is_pounce {
                        xf(15.4, body_y + 3.6)
                    } else {
                        xf(7.0 + sw, -0.5 - l_f)
                    };
                    let _ = GdipDrawLine(gfx, p_leg_rim, f0x, f0y, f1x, f1y);
                    let _ = GdipDrawLine(gfx, p_leg_w, f0x, f0y, f1x, f1y);
                    draw_paw_tip(f1x + (if is_swat { 0.4 } else { 0.8 }) * dir * sc, f1y, 2.3, 1.6);
                }
            } else {
                let (lp0x, lp0y) = xf(10.6, -1.6);
                let (lp1x, lp1y) = xf(6.6, -1.5);
                draw_paw_tip(lp0x, lp0y, 2.8, 1.7);
                draw_paw_tip(lp1x, lp1y, 2.9, 1.8);
            }

            let hx_l = (if is_ambush { 11.0 } else if is_pounce { 6.0 } else { 9.8 }) + if is_shake { (tf * 22.0).sin() * 3.0 } else { 0.0 };
            let hy_l = body_y - (if is_ambush { 3.2 } else if is_pounce { 8.8 } else { 6.0 }) + if is_shake { (tf * 11.0).cos() * 1.8 } else { 0.0 };
            let (hx, hy) = xf(hx_l, hy_l);
            let tilt = if is_shake {
                (tf * 22.0).sin() * 0.35
            } else if matches!(c.behavior, CatBehavior::AmbushDrop | CatBehavior::PrepJumpPc) {
                -0.35
            } else if c.behavior == CatBehavior::JumpToPc {
                -0.28
            } else if c.behavior == CatBehavior::HopOffPc {
                0.22
            } else if is_pounce {
                -0.12
            } else {
                0.0
            };
            let look_y = if matches!(c.behavior, CatBehavior::AmbushDrop | CatBehavior::PrepJumpPc | CatBehavior::JumpToPc) {
                -0.7
            } else if c.behavior == CatBehavior::HopOffPc {
                0.55
            } else {
                0.0
            };
            draw_fluffy_head_gdip(
                gfx, b_body, b_patch, b_white, b_ear, b_eye, b_dark, p_rim, p_eye,
                hx, hy, tilt * dir, dir, sc, c.blink_t < 0.0 || is_groom, is_ambush || is_pounce || is_swat || is_shake,
                0.35, look_y,
            );

            // Foreground crouched front leg drawn after head only in Ambush so ground paws peek ahead of chin
            if is_ambush {
                let (f0x, f0y) = xf(6.8, body_y + 2.0);
                let (elx, ely) = xf(9.6, -2.5);
                let (f1x, f1y) = xf(14.6, -0.8);
                let _ = GdipDrawLine(gfx, p_leg_rim, f0x, f0y, elx, ely);
                let _ = GdipDrawLine(gfx, p_leg_rim, elx, ely, f1x, f1y);
                let _ = GdipDrawLine(gfx, p_leg_w, f0x, f0y, elx, ely);
                let _ = GdipDrawLine(gfx, p_leg_w, elx, ely, f1x, f1y);
                draw_paw_tip(f1x + 0.8 * dir * sc, f1y, 2.6, 1.7);
            }
        }
    }

    for ptr in [b_body, b_patch, b_white, b_ear, b_eye, b_dark, b_shad] {
        if !ptr.is_null() { let _ = GdipDeleteBrush(ptr); }
    }
    for pen in [p_rim, p_tail_rim, p_tail_in, p_thigh_rim, p_thigh_in, p_leg_rim, p_leg_w, p_eye] {
        if !pen.is_null() { let _ = GdipDeletePen(pen); }
    }
    let _ = GdipDeleteGraphics(gfx);

    // Draw sleep "Zzz" above cat on PC tower
    if st.cat.on_pc && st.cat.behavior == CatBehavior::SleepPc && st.cat.belly_roll < 0.25 {
        let z_off = ((t * 18.0) % 14.0) as i32;
        let f_z = make_mono_font(st, 9, FW_BOLD);
        draw_text(hdc, "Zzz", RECT { left: (bx as i32) - st.s(14), top: (by as i32) - st.s(20) - z_off, right: (bx as i32) + st.s(14), bottom: (by as i32) - z_off }, f_z, rgb(204, 255, 84), DT_LEFT | DT_SINGLELINE);
    }

    // Draw Caught Katakana Head + its 5 Trailing Square Cubes!
    if let Some(ref cd) = st.cat.caught {
        let rain_cell = st.s(8).max(6);
        for i in (1..6).rev() {
            let k = 1.0 - (i as f64) / 6.0;
            let sz = (rain_cell - i as i32).max(st.s(3));
            let col = drop_rgb(k * 0.9, false, cd.is_red);
            let nx = cd.nodes_x[i].round() as i32;
            let ny = cd.nodes_y[i].round() as i32;
            fill_rect(hdc, RECT { left: nx - sz / 2, top: ny - sz / 2, right: nx + sz / 2, bottom: ny + sz / 2 }, col);
        }
        let glyph = &KATA_5X7[cd.glyph_idx.min(KATA_5X7.len() - 1)];
        let px_s = (rain_cell / 5).max(1);
        let hx = cd.nodes_x[0].round() as i32 - (5 * px_s) / 2;
        let hy = cd.nodes_y[0].round() as i32 - (7 * px_s) / 2;
        let hcol = if cd.is_red { rgb(255, 104, 112) } else { rgb(204, 255, 84) };
        for (r, &bits) in glyph.iter().enumerate() {
            for col_i in 0..5 {
                if (bits >> (4 - col_i)) & 1 != 0 {
                    fill_rect(hdc, RECT { left: hx + col_i * px_s, top: hy + (r as i32) * px_s, right: hx + (col_i + 1) * px_s, bottom: hy + ((r as i32) + 1) * px_s }, hcol);
                }
            }
        }
    }

    // Floating hearts from poking cat
    if !st.cat.hearts.is_empty() {
        let f_h = make_mono_font(st, 11, FW_BOLD);
        for hr in &st.cat.hearts {
            let col = match hr.tint_idx % 3 {
                0 => rgb(255, 94, 138),
                1 => rgb(241, 95, 44),
                _ => rgb(204, 255, 84),
            };
            let hx = hr.x.round() as i32;
            let hy = hr.y.round() as i32;
            draw_text(hdc, "♥", RECT { left: hx - st.s(6), top: hy - st.s(6), right: hx + st.s(12), bottom: hy + st.s(12) }, f_h, col, DT_LEFT | DT_SINGLELINE);
        }
    }
}

