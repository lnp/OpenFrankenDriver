#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

use super::gdi::*;
use super::state::*;
use super::win_ffi::*;
use crate::i18n::tr;
use crate::win32;

pub(super) unsafe fn paint_content(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    match st.screen {
        Screen::Components => paint_screen_components(hdc, st, x0, cw, ch),
        Screen::Installing => paint_screen_installing(hdc, st, x0, cw, ch),
        Screen::Done => paint_screen_done(hdc, st, x0, cw, ch),
        Screen::UninstallConfirm => paint_screen_uninstall_confirm(hdc, st, x0, cw, ch),
        Screen::Uninstalling => paint_screen_uninstalling(hdc, st, x0, cw, ch),
        Screen::UninstallDone => paint_screen_uninstall_done(hdc, st, x0, cw, ch),
    }
}


pub(super) unsafe fn paint_screen_components(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);

    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_sub = make_font(st, 13, FW_NORMAL, false);
    let f_row_t = make_font(st, 13, FW_SEMIBOLD, false);
    let f_row_s = make_font(st, 11, FW_NORMAL, false);
    let f_btn = make_font(st, 13, FW_BOLD, false);

    draw_text(hdc, tr("Выбор компонентов", "Select Components"), RECT { left, top: st.s(48), right, bottom: st.s(76) }, f_h1, COL_TEXT, DT_LEFT | DT_SINGLELINE);
    draw_text(
        hdc,
        tr("Нативная быстрая установка без NVI2, телеметрии и NVIDIA App", "Fast native SetupAPI install — zero NVI2, telemetry, or NVIDIA App"),
        RECT { left, top: st.s(78), right, bottom: st.s(98) },
        f_sub,
        COL_MUTED,
        DT_LEFT | DT_SINGLELINE,
    );

    let mut y = st.s(98);
    let rh = st.s(42);
    let gap = st.s(4);

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::None, true, true, false,
        tr("Видеодрайвер NVIDIA (Display.Driver)", "NVIDIA Display Driver (Display.Driver)"),
        tr("Обязательный компонент: ядро, CUDA, Vulkan, DLSS, мутанты и Error 43", "Required: WHQL kernel, CUDA, Vulkan, DLSS, mutants & Code 43 bypass"),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkNvcpl, st.opts.install_nvcpl, false, false,
        tr("Классическая Панель управления (nvcplui.exe)", "Classic NVIDIA Control Panel (nvcplui.exe)"),
        tr("Автономная Win32-панель без Microsoft Store + ярлыки и контекстное меню", "Standalone Win32 panel without Microsoft Store + shortcuts & context menu"),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkHdaudio, st.opts.install_hdaudio, false, false,
        &format!("{} ({})", tr("Аудиодрайвер NVIDIA HD Audio", "NVIDIA HD Audio Driver"), st.meta.hdaudio_version),
        &format!(
            "{} (~{} {})",
            tr("Вывод звука через HDMI и DisplayPort", "HDMI / DisplayPort digital audio driver"),
            st.meta.component_sizes_mb.hdaudio,
            tr("МБ", "MB")
        ),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkPhysx, st.opts.install_physx, false, false,
        &format!("NVIDIA PhysX ({})", st.meta.physx_version),
        tr("Игровой физический движок (32+64 реестр, снос старого MSI)", "Physics engine runtime (x86+x64 registry, cleans legacy MSI)"),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    let vc_sub = if st.sys.vc_x64_ok && st.sys.vc_x86_ok {
        tr("Уже установлен в системе (пропуск при установке)", "Already installed on system (will be skipped)")
    } else {
        tr("Установит отсутствующие библиотеки VC++ x64 / x86 тихо", "Silently installs missing VC++ x64 / x86 redistributables")
    };
    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkVcpp, st.opts.install_vcpp, false, false,
        &format!("Visual C++ Runtime 2015–2022 ({})", st.meta.vcpp_version),
        vc_sub,
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkNvpi, st.opts.install_nvpi, false, false,
        &format!("NVIDIA Profile Inspector (v{})", st.meta.nvpi_version),
        tr("Продвинутая настройка профилей игр и скрытых флагов (ярлык в Пуск -> NVIDIA)", "Advanced per-game profiles & hidden flags (Start Menu -> NVIDIA)"),
        f_row_t, f_row_s,
    );
    y += rh + st.s(11);

    fill_rect(hdc, RECT { left, top: y - st.s(6), right, bottom: y - st.s(5) }, COL_BORDER);

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkClean, st.opts.clean_install, false, true,
        tr("Чистая установка", "Clean Install"),
        tr("Полностью удалить прежний драйвер NVIDIA (в т.ч. официальный) и кэши", "Purge previous NVIDIA driver packages (incl. official) and shader caches"),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkBlockWu, st.opts.block_wu, false, false,
        tr("Запретить перезапись через Windows Update", "Block Windows Update Driver Overwrites"),
        tr("Блокирует автообновление драйвера Windows (наши сборки ставятся штатно)", "Stops Windows Update from overwriting mutant drivers (manual updates work)"),
        f_row_t, f_row_s,
    );

    let btn_y1 = ch - st.s(54);
    let btn_y2 = ch - st.s(18);
    let cancel_lbl = tr("Отмена", "Cancel");
    let inst_lbl = tr("Установить", "Install");
    let bw_cancel = btn_width(hdc, f_btn, cancel_lbl, 108, st);
    let bw_inst = btn_width(hdc, f_btn, inst_lbl, 146, st);
    draw_button(hdc, st, RECT { left: right - bw_inst, top: btn_y1, right, bottom: btn_y2 }, HitId::BtnInstall, inst_lbl, true, false, f_btn);
    draw_button(hdc, st, RECT { left: right - bw_inst - st.s(10) - bw_cancel, top: btn_y1, right: right - bw_inst - st.s(10), bottom: btn_y2 }, HitId::BtnCancel, cancel_lbl, false, false, f_btn);

    for f in [f_h1, f_sub, f_row_t, f_row_s, f_btn] {
        DeleteObject(f as HGDIOBJ);
    }
}

pub(super) unsafe fn paint_screen_installing(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);

    let f_quote = make_font(st, 13, FW_NORMAL, true);
    let f_author = make_font(st, 12, FW_NORMAL, false);
    let f_stat = make_font(st, 13, FW_SEMIBOLD, false);

    // Full-bleed borderless showcase artwork + bottom dark fade into COL_BG (#16191D)
    let img_box = RECT { left, top: st.s(46), right, bottom: ch - st.s(86) };
    fill_rect(hdc, img_box, rgb(14, 17, 20));

    // Variant 02 ("Elongated Pill"): right-aligned micro-dot strip with generous hit track + smooth scrub
    let scale_f = (st.dpi as f32) / 96.0;
    let slide_n = st.slides.len();
    let dot_step = 12.0 * scale_f;
    let pill_w = 16.0 * scale_f;
    let pill_h = if st.dots_dragging || st.hover == HitId::DotTrack { 5.8 * scale_f } else { 5.0 * scale_f };
    let dot_d = 4.8 * scale_f;
    let dots_cy = (img_box.bottom as f32) - 24.0 * scale_f;
    let dots_right = (img_box.right as f32) - 18.0 * scale_f;
    let dots_last_cx = dots_right - pill_w * 0.5;
    let dots_first_cx = if slide_n > 1 {
        dots_last_cx - ((slide_n - 1) as f32) * dot_step
    } else {
        dots_last_cx
    };
    if slide_n > 1 {
        let pad_x = st.s(14);
        let pad_y = st.s(14);
        let track_rc = RECT {
            left: (dots_first_cx - pill_w * 0.5).round() as i32 - pad_x,
            top: dots_cy.round() as i32 - pad_y,
            right: dots_right.round() as i32 + pad_x,
            bottom: dots_cy.round() as i32 + pad_y,
        };
        st.dots_track_rc = track_rc;
        st.dots_first_cx = dots_first_cx;
        st.dots_step_x = dot_step;
        st.hits.push(HitRect { id: HitId::DotTrack, rect: track_rc });
    } else {
        st.dots_track_rc = RECT::default();
        st.dots_first_cx = 0.0;
        st.dots_step_x = 0.0;
    }

    if !st.slides.is_empty() {
        let idx = st.slide_idx.min(st.slides.len() - 1);
        let slide_title = st.slides[idx].title.clone();
        let slide_quote = st.slides[idx].quote.clone();
        let slide_author = st.slides[idx].author.clone();

        if let Some(Some(img)) = st.slide_imgs.get(idx) {
            if img.w > 0 && img.h > 0 && img_box.w() > 0 && img_box.h() > 0 {
                let mut gp: *mut c_void = std::ptr::null_mut();
                if GdipCreateFromHDC(hdc, &mut gp) == 0 && !gp.is_null() {
                    GdipSetInterpolationMode(gp, 7 /* HighQualityBicubic */);
                    let bw = img_box.w() as f64;
                    let bh = img_box.h() as f64;
                    let box_ar = bw / bh;
                    let iw = img.w as f64;
                    let ih = img.h as f64;
                    let img_ar = iw / ih;

                    let (sx, sy, sw, sh) = if img_ar > box_ar {
                        let crop_w = (ih * box_ar).round().max(1.0) as i32;
                        (((img.w as i32 - crop_w) / 2).max(0), 0, crop_w.min(img.w as i32), img.h as i32)
                    } else {
                        let crop_h = (iw / box_ar).round().max(1.0) as i32;
                        (0, ((img.h as i32 - crop_h) / 4).max(0), img.w as i32, crop_h.min(img.h as i32))
                    };
                    GdipDrawImageRectRectI(
                        gp,
                        img.gp_img,
                        img_box.left,
                        img_box.top,
                        img_box.w(),
                        img_box.h(),
                        sx,
                        sy,
                        sw,
                        sh,
                        2, /* UnitPixel */
                        std::ptr::null(),
                        std::ptr::null(),
                        std::ptr::null(),
                    );

                    // Soft dark gradient over bottom portion seamlessly matching COL_BG
                    let grad_h = st.s(190).min(img_box.h());
                    let grad_top = img_box.bottom - grad_h;
                    let p1 = POINT { x: img_box.left, y: grad_top };
                    let p2 = POINT { x: img_box.left, y: img_box.bottom };
                    let mut br: *mut c_void = std::ptr::null_mut();
                    if GdipCreateLineBrushI(
                        &p1,
                        &p2,
                        argb(0, 22, 25, 29),
                        argb(252, 22, 25, 29),
                        3, /* WrapModeTileFlipXY */
                        &mut br,
                    ) == 0
                        && !br.is_null()
                    {
                        GdipFillRectangleI(gp, br, img_box.left, grad_top, img_box.w(), grad_h);
                        GdipDeleteBrush(br);
                    }
                    GdipDeleteGraphics(gp);
                }
            }
        }

        // Overlaid Variant 2 editorial block (bottom-left with green accent bar) kept clear of dot pill track
        let tx0 = img_box.left + st.s(30);
        let right_guard = if slide_n > 1 {
            (dots_first_cx - pill_w * 0.5).round() as i32 - st.s(18)
        } else {
            img_box.right - st.s(20)
        };
        let tx1 = right_guard.max(tx0 + st.s(180));
        let txt_w = (tx1 - tx0).max(st.s(180));

        // Measure auto-fitted title height (1..2 lines, shrinking font cleanly so long titles never clip)
        let mut chosen_font = make_font(st, 20, FW_BOLD, false);
        let mut title_h = st.s(26);
        for px in [21, 19, 17, 15] {
            let cand = make_font(st, px, FW_BOLD, false);
            let old_f = SelectObject(hdc, cand as HGDIOBJ);
            let mut calc = RECT { left: tx0, top: 0, right: tx0 + txt_w, bottom: 0 };
            let w_t = to_wide(&slide_title);
            DrawTextW(hdc, w_t.as_ptr(), -1, &mut calc, DT_LEFT | DT_WORDBREAK | 0x0400 /* DT_CALCRECT */ | DT_NOPREFIX);
            SelectObject(hdc, old_f);
            let single_h = st.s(px + 8);
            if calc.h() <= single_h || px == 15 {
                DeleteObject(chosen_font as HGDIOBJ);
                chosen_font = cand;
                title_h = calc.h().min(st.s(54));
                break;
            }
            DeleteObject(cand as HGDIOBJ);
        }

        // Measure quote height cleanly
        let quote_str = if crate::i18n::is_ru() {
            format!("«{slide_quote}»")
        } else {
            format!("\"{slide_quote}\"")
        };
        let quote_h = {
            let old_f = SelectObject(hdc, f_quote as HGDIOBJ);
            let mut calc = RECT { left: tx0, top: 0, right: tx0 + txt_w, bottom: 0 };
            let w_q = to_wide(&quote_str);
            DrawTextW(hdc, w_q.as_ptr(), -1, &mut calc, DT_LEFT | DT_WORDBREAK | 0x0400 | DT_NOPREFIX);
            SelectObject(hdc, old_f);
            calc.h().min(st.s(64))
        };

        let has_author = !slide_author.is_empty();
        let author_h = if has_author { st.s(20) } else { 0 };
        let total_blk_h = title_h + st.s(5) + quote_h + if has_author { st.s(4) + author_h } else { 0 };
        let blk_bottom = img_box.bottom - st.s(16);
        let title_top = blk_bottom - total_blk_h;

        // Vertical green accent bar
        fill_rect(
            hdc,
            RECT { left: img_box.left + st.s(16), top: title_top + st.s(2), right: img_box.left + st.s(19), bottom: blk_bottom - st.s(2) },
            COL_GREEN,
        );

        draw_text(
            hdc,
            &slide_title,
            RECT { left: tx0, top: title_top, right: tx1, bottom: title_top + title_h + st.s(4) },
            chosen_font,
            COL_TEXT,
            DT_LEFT | DT_WORDBREAK,
        );
        DeleteObject(chosen_font as HGDIOBJ);

        let q_top = title_top + title_h + st.s(5);
        draw_text(
            hdc,
            &quote_str,
            RECT { left: tx0, top: q_top, right: tx1, bottom: q_top + quote_h + st.s(4) },
            f_quote,
            rgb(214, 222, 230),
            DT_LEFT | DT_WORDBREAK,
        );
        if has_author {
            let a_top = q_top + quote_h + st.s(4);
            draw_text(
                hdc,
                &format!("— {slide_author}"),
                RECT { left: tx0, top: a_top, right: tx1, bottom: a_top + st.s(20) },
                f_author,
                COL_MUTED,
                DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }

        // Draw Variant 02 micro-dots + floating elongated green pill
        if slide_n > 1 {
            let mut gp: *mut c_void = std::ptr::null_mut();
            if GdipCreateFromHDC(hdc, &mut gp) == 0 && !gp.is_null() {
                let _ = GdipSetSmoothingMode(gp, 4 /* AntiAlias */);
                let pill_pos = st.slide_visual_pos.clamp(0.0, (slide_n - 1) as f32);
                let pill_cx = dots_first_cx + pill_pos * dot_step;

                let mut b_dot: *mut c_void = std::ptr::null_mut();
                let mut b_dot_hov: *mut c_void = std::ptr::null_mut();
                let _ = GdipCreateSolidFill(argb(128, 152, 162, 174), &mut b_dot);
                let _ = GdipCreateSolidFill(argb(228, 212, 226, 238), &mut b_dot_hov);

                for i in 0..slide_n {
                    let cx = dots_first_cx + (i as f32) * dot_step;
                    let dist = (cx - pill_cx).abs();
                    let vis = ((dist - pill_w * 0.34) / (dot_step * 0.45)).clamp(0.0, 1.0);
                    if vis > 0.08 {
                        let is_hov = st.dots_hover_idx == Some(i) && i != idx;
                        let d_eff = dot_d * (0.55 + 0.45 * vis) * if is_hov { 1.24 } else { 1.0 };
                        let br = if is_hov { b_dot_hov } else { b_dot };
                        if !br.is_null() {
                            let _ = GdipFillEllipse(gp, br, cx - d_eff * 0.5, dots_cy - d_eff * 0.5, d_eff, d_eff);
                        }
                    }
                }
                if !b_dot.is_null() { let _ = GdipDeleteBrush(b_dot); }
                if !b_dot_hov.is_null() { let _ = GdipDeleteBrush(b_dot_hov); }

                let pill_col = if st.dots_dragging {
                    argb(255, 141, 248, 128)
                } else if st.hover == HitId::DotTrack {
                    argb(255, 134, 206, 8)
                } else {
                    argb(255, 118, 185, 0)
                };
                let mut p_pill: *mut c_void = std::ptr::null_mut();
                if GdipCreatePen1(pill_col, pill_h, 2, &mut p_pill) == 0 && !p_pill.is_null() {
                    let _ = GdipSetPenStartCap(p_pill, 2);
                    let _ = GdipSetPenEndCap(p_pill, 2);
                    let half_line = ((pill_w - pill_h) * 0.5).max(1.0);
                    let _ = GdipDrawLine(gp, p_pill, pill_cx - half_line, dots_cy, pill_cx + half_line, dots_cy);
                    let _ = GdipDeletePen(p_pill);
                }
                GdipDeleteGraphics(gp);
            }
        }
    }

    // Bottom progress bar (0px square)
    let bar_top = ch - st.s(42);
    draw_text(
        hdc,
        &st.status_text,
        RECT { left, top: ch - st.s(68), right: right - st.s(54), bottom: ch - st.s(46) },
        f_stat,
        COL_TEXT,
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    draw_text(
        hdc,
        &format!("{}%", st.progress),
        RECT { left: right - st.s(50), top: ch - st.s(68), right, bottom: ch - st.s(46) },
        f_stat,
        COL_GREEN,
        DT_RIGHT | DT_SINGLELINE,
    );

    let track = RECT { left, top: bar_top, right, bottom: bar_top + st.s(14) };
    draw_square_box(hdc, track, rgb(32, 37, 44), COL_BORDER);
    let fw = ((track.w() as u32) * st.progress.min(100) / 100) as i32;
    if fw > 0 {
        fill_rect(hdc, RECT { left: track.left, top: track.top, right: track.left + fw, bottom: track.bottom }, COL_GREEN);
    }

    for f in [f_quote, f_author, f_stat] {
        DeleteObject(f as HGDIOBJ);
    }
}

pub(super) unsafe fn paint_screen_done(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);

    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_txt = make_font(st, 13, FW_NORMAL, false);
    let f_small = make_font(st, 11, FW_NORMAL, false);
    let f_btn = make_font(st, 13, FW_BOLD, false);

    if let Some(err) = st.error_text.clone() {
        draw_text(hdc, tr("Установка прервана с ошибкой", "Installation Failed"), RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_RED_HOVER, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        let box_rc = RECT { left, top: st.s(92), right, bottom: ch - st.s(94) };
        draw_square_box(hdc, box_rc, COL_CARD, COL_RED_HOVER);
        draw_text(hdc, &err, RECT { left: box_rc.left + st.s(16), top: box_rc.top + st.s(16), right: box_rc.right - st.s(16), bottom: box_rc.bottom - st.s(16) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK);
        draw_text(hdc, &format!("{}: {}", tr("Лог сохранён", "Log saved"), win32::log_file_path().display()), RECT { left, top: ch - st.s(82), right, bottom: ch - st.s(62) }, f_small, COL_MUTED, DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS);
        let close_lbl = tr("Закрыть", "Close");
        let bw_close = btn_width(hdc, f_btn, close_lbl, 130, st);
        draw_button(hdc, st, RECT { left: right - bw_close, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnDoneClose, close_lbl, false, false, f_btn);
    } else if let Some(rep) = st.install_report.clone() {
        let heading = if rep.reboot_required {
            tr("Установка завершена (нужна перезагрузка)", "Installation Complete (Reboot Required)")
        } else {
            tr("Установка успешно завершена", "Installation Completed Successfully")
        };
        draw_text(hdc, heading, RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_GREEN, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);

        let box_rc = RECT { left, top: st.s(92), right, bottom: ch - st.s(96) };
        draw_square_box(hdc, box_rc, COL_CARD, COL_BORDER);

        let mut summary = String::from(tr("Установлены компоненты:\r\n", "Installed components:\r\n"));
        for c in &rep.installed_components {
            summary.push_str(&format!("  • {c}\r\n"));
        }
        if !rep.warnings.is_empty() {
            summary.push_str(tr("\r\nПримечания:\r\n", "\r\nWarnings:\r\n"));
            for w in &rep.warnings {
                summary.push_str(&format!("  • {w}\r\n"));
            }
        }
        draw_text(hdc, &summary, RECT { left: box_rc.left + st.s(16), top: box_rc.top + st.s(16), right: box_rc.right - st.s(16), bottom: box_rc.bottom - st.s(16) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK);
        draw_text(hdc, &format!("{}: {}", tr("Лог сохранён", "Log saved"), rep.log_path.display()), RECT { left, top: ch - st.s(82), right, bottom: ch - st.s(62) }, f_small, COL_MUTED, DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS);

        if rep.reboot_required {
            let reb_lbl = tr("Перезагрузить сейчас", "Reboot Now");
            let lat_lbl = tr("Позже", "Later");
            let bw_reb = btn_width(hdc, f_btn, reb_lbl, 200, st);
            let bw_lat = btn_width(hdc, f_btn, lat_lbl, 110, st);
            draw_button(hdc, st, RECT { left: right - bw_reb, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnDonePrimary, reb_lbl, true, false, f_btn);
            draw_button(hdc, st, RECT { left: right - bw_reb - st.s(10) - bw_lat, top: ch - st.s(54), right: right - bw_reb - st.s(10), bottom: ch - st.s(18) }, HitId::BtnDoneClose, lat_lbl, false, false, f_btn);
        } else {
            let done_lbl = tr("Готово", "Finish");
            let bw_done = btn_width(hdc, f_btn, done_lbl, 146, st);
            draw_button(hdc, st, RECT { left: right - bw_done, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnDonePrimary, done_lbl, true, false, f_btn);
        }
    }

    for f in [f_h1, f_txt, f_small, f_btn] {
        DeleteObject(f as HGDIOBJ);
    }
}

pub(super) unsafe fn paint_screen_uninstall_confirm(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);

    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_txt = make_font(st, 13, FW_NORMAL, false);
    let f_btn = make_font(st, 13, FW_BOLD, false);

    draw_text(hdc, tr("Удаление OpenFrankenDriver", "Uninstall OpenFrankenDriver"), RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_TEXT, DT_LEFT | DT_SINGLELINE);
    let box_rc = RECT { left, top: st.s(92), right, bottom: ch - st.s(90) };
    draw_square_box(hdc, box_rc, COL_CARD, COL_BORDER);

    let msg = tr(
        "Будут полностью удалены:\r\n\
      • Видеодрайвер NVIDIA и аудиодрайвер HD Audio из DriverStore (pnputil)\r\n\
      • Классическая Панель управления NVIDIA (Win32) и ярлыки\r\n\
      • NVIDIA PhysX (файлы, 32+64 ветки реестра и переменная PATH)\r\n\
      • Настройки NGXCore, nvtopps, кэши шейдеров (DXCache / GLCache / ComputeCache)\r\n\
      • Запись OpenFrankenDriver в «Программах и компонентах» Windows",
        "The following components will be completely removed:\r\n\
      • NVIDIA Display Driver & HD Audio from DriverStore (pnputil)\r\n\
      • Classic NVIDIA Control Panel (Win32) and shortcuts\r\n\
      • NVIDIA PhysX (files, x86+x64 registry keys, and system PATH)\r\n\
      • NGXCore, plugin settings, and shader caches (DXCache / GLCache / ComputeCache)\r\n\
      • OpenFrankenDriver entry in Windows Installed Apps",
    );
    draw_text(hdc, msg, RECT { left: box_rc.left + st.s(18), top: box_rc.top + st.s(18), right: box_rc.right - st.s(18), bottom: box_rc.bottom - st.s(18) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK);

    let back_lbl = if st.started_in_uninstall { tr("Отмена", "Cancel") } else { tr("Назад", "Back") };
    let del_lbl = tr("Удалить полностью", "Uninstall Everything");
    let bw_del = btn_width(hdc, f_btn, del_lbl, 180, st);
    let bw_back = btn_width(hdc, f_btn, back_lbl, 110, st);
    draw_button(hdc, st, RECT { left: right - bw_del, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnUninstallConfirm, del_lbl, false, true, f_btn);
    draw_button(hdc, st, RECT { left: right - bw_del - st.s(10) - bw_back, top: ch - st.s(54), right: right - bw_del - st.s(10), bottom: ch - st.s(18) }, HitId::BtnUninstallBack, back_lbl, false, false, f_btn);

    for f in [f_h1, f_txt, f_btn] {
        DeleteObject(f as HGDIOBJ);
    }
}

pub(super) unsafe fn paint_screen_uninstalling(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);
    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_stat = make_font(st, 13, FW_SEMIBOLD, false);

    draw_text(hdc, tr("Удаление драйвера...", "Uninstalling Driver..."), RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_TEXT, DT_LEFT | DT_SINGLELINE);
    draw_text(hdc, &st.status_text, RECT { left, top: st.s(180), right: right - st.s(60), bottom: st.s(204) }, f_stat, COL_TEXT, DT_LEFT | DT_SINGLELINE);
    draw_text(hdc, &format!("{}%", st.progress), RECT { left: right - st.s(56), top: st.s(180), right, bottom: st.s(204) }, f_stat, COL_GREEN, DT_RIGHT | DT_SINGLELINE);

    let track = RECT { left, top: st.s(212), right, bottom: st.s(226) };
    draw_square_box(hdc, track, rgb(32, 37, 44), COL_BORDER);
    let fw = ((track.w() as u32) * st.progress.min(100) / 100) as i32;
    if fw > 0 {
        fill_rect(hdc, RECT { left: track.left, top: track.top, right: track.left + fw, bottom: track.bottom }, COL_GREEN);
    }

    let _ = ch;
    DeleteObject(f_h1 as HGDIOBJ);
    DeleteObject(f_stat as HGDIOBJ);
}

pub(super) unsafe fn paint_screen_uninstall_done(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);
    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_txt = make_font(st, 13, FW_NORMAL, false);
    let f_small = make_font(st, 11, FW_NORMAL, false);
    let f_btn = make_font(st, 13, FW_BOLD, false);

    if let Some(err) = st.error_text.clone() {
        draw_text(
            hdc,
            tr("Удаление прервано с ошибкой", "Uninstallation Failed"),
            RECT { left, top: st.s(48), right, bottom: st.s(78) },
            f_h1,
            COL_RED_HOVER,
            DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        let box_rc = RECT { left, top: st.s(92), right, bottom: ch - st.s(94) };
        draw_square_box(hdc, box_rc, COL_CARD, COL_RED_HOVER);
        draw_text(
            hdc,
            &err,
            RECT {
                left: box_rc.left + st.s(16),
                top: box_rc.top + st.s(16),
                right: box_rc.right - st.s(16),
                bottom: box_rc.bottom - st.s(16),
            },
            f_txt,
            COL_TEXT,
            DT_LEFT | DT_WORDBREAK,
        );
        draw_text(
            hdc,
            &format!("{}: {}", tr("Лог сохранён", "Log saved"), win32::log_file_path().display()),
            RECT { left, top: ch - st.s(82), right, bottom: ch - st.s(62) },
            f_small,
            COL_MUTED,
            DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS,
        );
        let close_lbl = tr("Закрыть", "Close");
        let bw_close = btn_width(hdc, f_btn, close_lbl, 130, st);
        draw_button(
            hdc,
            st,
            RECT { left: right - bw_close, top: ch - st.s(54), right, bottom: ch - st.s(18) },
            HitId::BtnDoneClose,
            close_lbl,
            false,
            false,
            f_btn,
        );
    } else {
        draw_text(hdc, tr("Удаление завершено", "Uninstallation Complete"), RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_GREEN, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
        let info = if st.uninstall_reboot {
            tr(
                "Драйвер NVIDIA и все компоненты OpenFrankenDriver удалены.\r\nРекомендуется перезагрузить компьютер.",
                "NVIDIA drivers and OpenFrankenDriver components have been removed.\r\nA system reboot is recommended.",
            )
        } else {
            tr(
                "Драйвер NVIDIA и все компоненты OpenFrankenDriver полностью удалены.",
                "NVIDIA drivers and all OpenFrankenDriver components were completely removed.",
            )
        };
        draw_text(hdc, info, RECT { left, top: st.s(96), right, bottom: st.s(166) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK);

        if st.uninstall_reboot {
            let reb_lbl = tr("Перезагрузить сейчас", "Reboot Now");
            let lat_lbl = tr("Позже", "Later");
            let bw_reb = btn_width(hdc, f_btn, reb_lbl, 200, st);
            let bw_lat = btn_width(hdc, f_btn, lat_lbl, 110, st);
            draw_button(hdc, st, RECT { left: right - bw_reb, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnDonePrimary, reb_lbl, true, false, f_btn);
            draw_button(hdc, st, RECT { left: right - bw_reb - st.s(10) - bw_lat, top: ch - st.s(54), right: right - bw_reb - st.s(10), bottom: ch - st.s(18) }, HitId::BtnDoneClose, lat_lbl, false, false, f_btn);
        } else {
            let done_lbl = tr("Готово", "Finish");
            let bw_done = btn_width(hdc, f_btn, done_lbl, 146, st);
            draw_button(hdc, st, RECT { left: right - bw_done, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnDoneClose, done_lbl, true, false, f_btn);
        }
    }

    for f in [f_h1, f_txt, f_small, f_btn] {
        DeleteObject(f as HGDIOBJ);
    }
}

