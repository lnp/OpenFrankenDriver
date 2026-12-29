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
        RECT { left, top: st.s(76), right, bottom: st.s(94) },
        f_sub,
        COL_MUTED,
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    let mut y = st.s(98);
    let rh = st.s(40);
    let gap = st.s(3);

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::None, true, true, RowTone::Normal,
        tr("Видеодрайвер NVIDIA (Display.Driver)", "NVIDIA Display Driver (Display.Driver)"),
        tr("Обязательный компонент: видеодрайвер, CUDA, Vulkan, DLSS, мутанты и Error 43", "Required: Display driver, CUDA, Vulkan, DLSS, mutants & Code 43 bypass"),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    let missing_msg = tr("Компонент отсутствует в этом пакете", "Component is not present in this package");
    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkNvcpl,
        st.avail.nvcpl && st.opts.install_nvcpl, !st.avail.nvcpl, RowTone::Normal,
        tr("Классическая Панель управления (nvcplui.exe)", "Classic NVIDIA Control Panel (nvcplui.exe)"),
        if st.avail.nvcpl {
            tr("Автономная Win32-панель без Microsoft Store + ярлыки и контекстное меню", "Standalone Win32 panel without Microsoft Store + shortcuts & context menu")
        } else {
            missing_msg
        },
        f_row_t, f_row_s,
    );
    y += rh + gap;

    let hda_sub = if st.avail.hdaudio {
        format!(
            "{} (~{} {})",
            tr("Вывод звука через HDMI и DisplayPort", "HDMI / DisplayPort digital audio driver"),
            st.meta.component_sizes_mb.hdaudio,
            tr("МБ", "MB")
        )
    } else {
        missing_msg.to_string()
    };
    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkHdaudio,
        st.avail.hdaudio && st.opts.install_hdaudio, !st.avail.hdaudio, RowTone::Normal,
        &if st.meta.hdaudio_version.trim().is_empty() {
            tr("Аудиодрайвер NVIDIA HD Audio", "NVIDIA HD Audio Driver").to_string()
        } else {
            format!("{} ({})", tr("Аудиодрайвер NVIDIA HD Audio", "NVIDIA HD Audio Driver"), st.meta.hdaudio_version)
        },
        &hda_sub,
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkPhysx,
        st.avail.physx && st.opts.install_physx, !st.avail.physx, RowTone::Normal,
        &if st.meta.physx_version.trim().is_empty() {
            "NVIDIA PhysX".to_string()
        } else {
            format!("NVIDIA PhysX ({})", st.meta.physx_version)
        },
        if st.avail.physx {
            tr("Игровой физический движок (32+64 реестр, снос старого MSI)", "Physics engine runtime (x86+x64 registry, cleans legacy MSI)")
        } else {
            missing_msg
        },
        f_row_t, f_row_s,
    );
    y += rh + gap;

    let vc_already_ok = st.sys.vc_x64_ok && st.sys.vc_x86_ok;
    let vc_disabled = !st.avail.vcpp || vc_already_ok;
    let vc_sub = if !st.avail.vcpp {
        missing_msg
    } else if vc_already_ok {
        tr("Уже установлен в системе (пропуск при установке)", "Already installed on system (will be skipped)")
    } else {
        tr("Установит отсутствующие библиотеки VC++ x64 / x86 тихо", "Silently installs missing VC++ x64 / x86 redistributables")
    };
    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkVcpp,
        st.avail.vcpp && (vc_already_ok || st.opts.install_vcpp), vc_disabled, RowTone::Normal,
        &if st.meta.vcpp_version.trim().is_empty() {
            "Visual C++ Runtime 2015–2022".to_string()
        } else {
            format!("Visual C++ Runtime 2015–2022 ({})", st.meta.vcpp_version)
        },
        vc_sub,
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkNvpi,
        st.avail.nvpi && st.opts.install_nvpi, !st.avail.nvpi, RowTone::Normal,
        &if st.meta.nvpi_version.trim().is_empty() {
            "NVIDIA Profile Inspector".to_string()
        } else {
            format!("NVIDIA Profile Inspector (v{})", st.meta.nvpi_version)
        },
        if st.avail.nvpi {
            tr("Продвинутая настройка профилей игр и скрытых флагов (ярлык в Пуск -> NVIDIA)", "Advanced per-game profiles & hidden flags (Start Menu -> NVIDIA)")
        } else {
            missing_msg
        },
        f_row_t, f_row_s,
    );
    y += rh + st.s(10);

    fill_rect(hdc, RECT { left, top: y - st.s(5), right, bottom: y - st.s(4) }, COL_BORDER);

    let foreign_nv = st.sys.has_foreign_nvidia();
    let clean_tone = if st.opts.clean_install {
        RowTone::CleanSafe
    } else if foreign_nv {
        RowTone::DangerUnchecked
    } else {
        RowTone::Normal
    };
    let clean_sub = if !st.opts.clean_install && foreign_nv {
        match st.sys.current_driver_version.as_deref() {
            Some(ver) => format!(
                "{} ({ver}) — {}",
                tr("Внимание: обнаружен сторонний драйвер NVIDIA", "Warning: third-party NVIDIA driver detected"),
                tr("без очистки возможны конфликты служб!", "upgrading without Clean Install may leave conflicts!")
            ),
            None => tr(
                "Внимание: найдены компоненты NVIDIA App / NVI2 — рекомендуется чистая установка!",
                "Warning: NVIDIA App / NVI2 leftovers detected — Clean Install strongly recommended!",
            )
            .to_string(),
        }
    } else if st.opts.clean_install && foreign_nv {
        tr(
            "Рекомендуется при переходе со стороннего драйвера: удалит старые службы, ярлыки и кэши",
            "Recommended when migrating from a 3rd-party driver: purges old services, shortcuts & caches",
        )
        .to_string()
    } else {
        tr(
            "Полностью удалить прежний драйвер NVIDIA (в т.ч. официальный) и кэши",
            "Purge previous NVIDIA driver packages (incl. official) and shader caches",
        )
        .to_string()
    };
    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkClean, st.opts.clean_install, false, clean_tone,
        tr("Чистая установка", "Clean Install"),
        &clean_sub,
        f_row_t, f_row_s,
    );
    y += rh + gap;

    draw_checkbox_row(
        hdc, st, RECT { left, top: y, right, bottom: y + rh }, HitId::ChkBlockWu, st.opts.block_wu, false, RowTone::Normal,
        tr("Запретить перезапись через Windows Update", "Block Windows Update Driver Overwrites"),
        tr("Блокирует автообновление драйвера Windows (наши сборки ставятся штатно)", "Stops Windows Update from overwriting mutant drivers (manual updates work)"),
        f_row_t, f_row_s,
    );
    y += rh + gap;

    let eac_avail = st.avail.eac_compat;
    let eac_checked = eac_avail && st.opts.eac_compat;
    let eac_tone = if eac_checked { RowTone::CleanSafe } else { RowTone::Normal };
    let eac_sub = if !eac_avail {
        tr("Недоступно в этом пакете (нет WHQL/EAC-каталогов)", "Unavailable in this package (missing WHQL/EAC catalogs)")
    } else if eac_checked {
        tr("Windows покажет 1 красное окно — нажмите «Всё равно установить»", "Windows will show 1 red dialog — click 'Install this driver software anyway'")
    } else {
        tr("Не нужна большинству игр — включайте при ошибке античита на nvldumdx.dll", "Not needed for most games — enable if anti-cheat flags nvldumdx.dll")
    };
    let eac_rc = RECT { left, top: y, right, bottom: y + rh };
    draw_checkbox_row(
        hdc, st, eac_rc, HitId::ChkEacCompat, eac_checked, !eac_avail, eac_tone,
        tr("Режим совместимости с Easy Anti-Cheat (WHQL-каталог)", "Easy Anti-Cheat Compatibility Mode (WHQL Catalog)"),
        eac_sub,
        f_row_t, f_row_s,
    );

    let btn_y1 = ch - st.s(54);
    let btn_y2 = ch - st.s(18);
    if let Some(ref unpack_err) = st.unpack_error {
        let err_rc = RECT {
            left,
            top: y + rh + st.s(10),
            right,
            bottom: btn_y1 - st.s(8),
        };
        draw_square_box(hdc, err_rc, COL_CARD, COL_RED_HOVER);
        draw_text(
            hdc,
            &format!("{} {unpack_err}", tr("Ошибка распаковки:", "Unpack error:")),
            RECT {
                left: err_rc.left + st.s(10),
                top: err_rc.top + st.s(6),
                right: err_rc.right - st.s(10),
                bottom: err_rc.bottom - st.s(6),
            },
            f_row_s,
            COL_RED_HOVER,
            DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS,
        );
    }
    let cancel_lbl = tr("Отмена", "Cancel");
    let inst_lbl = tr("Установить", "Install");
    let bw_cancel = btn_width(hdc, f_btn, cancel_lbl, 108, st);
    let bw_inst = btn_width(hdc, f_btn, inst_lbl, 146, st);
    let inst_rc = RECT { left: right - bw_inst, top: btn_y1, right, bottom: btn_y2 };
    if st.unpack_error.is_some() {
        draw_square_box(hdc, inst_rc, COL_CARD, COL_BORDER);
        draw_text(hdc, inst_lbl, inst_rc, f_btn, COL_MUTED, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        draw_button(hdc, st, inst_rc, HitId::BtnInstall, inst_lbl, true, false, f_btn);
    }
    draw_button(hdc, st, RECT { left: right - bw_inst - st.s(10) - bw_cancel, top: btn_y1, right: right - bw_inst - st.s(10), bottom: btn_y2 }, HitId::BtnCancel, cancel_lbl, false, false, f_btn);

    if eac_avail && st.hover == HitId::ChkEacCompat {
        draw_eac_hover_tooltip(hdc, st, eac_rc, f_row_s);
    }
}

unsafe fn draw_eac_hover_tooltip(hdc: HDC, st: &AppState, anchor: RECT, f_tip: HFONT) {
    const DT_CALCRECT: u32 = 0x0400;
    let tip = tr(
        "Большинству игр не нужна — без неё установка полностью тихая.\r\nВключайте, только если игра с античитом (часто при Secure Boot) падает с ошибкой Untrusted system file (nvldumdx.dll) или «DX11/DX12 не поддерживается».\r\nПри установке Windows покажет 1 красное окно — нажмите «Всё равно установить».",
        "Not needed for most games — keeping it off keeps setup fully silent.\r\nEnable only if an anti-cheat game (often with Secure Boot) fails with Untrusted system file (nvldumdx.dll) or \"DX11/DX12 is not supported\".\r\nWindows will show 1 red warning dialog — click \"Install this driver software anyway\".",
    );
    let pad_l = st.s(14);
    let pad_r = st.s(12);
    let pad_y = st.s(9);
    let wide = to_wide(tip);
    let mut calc = RECT {
        left: anchor.left + pad_l,
        top: 0,
        right: anchor.right - pad_r,
        bottom: 0,
    };
    let old_font = SelectObject(hdc, f_tip as HGDIOBJ);
    DrawTextW(hdc, wide.as_ptr(), -1, &mut calc, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX | DT_CALCRECT);
    SelectObject(hdc, old_font);
    let text_h = (calc.bottom - calc.top).max(st.s(42));
    let tip_bottom = anchor.top - st.s(6);
    let tip_top = (tip_bottom - text_h - pad_y * 2).max(st.s(48));
    let tip_rc = RECT {
        left: anchor.left,
        top: tip_top,
        right: anchor.right,
        bottom: tip_bottom,
    };
    draw_square_box(hdc, tip_rc, rgb(18, 25, 20), COL_GREEN);
    fill_rect(hdc, RECT { left: tip_rc.left, top: tip_rc.top, right: tip_rc.left + st.s(3), bottom: tip_rc.bottom }, COL_GREEN);
    draw_text(
        hdc,
        tip,
        RECT {
            left: tip_rc.left + pad_l,
            top: tip_rc.top + pad_y,
            right: tip_rc.right - pad_r,
            bottom: tip_rc.bottom - pad_y,
        },
        f_tip,
        COL_TEXT,
        DT_LEFT | DT_WORDBREAK,
    );
}

pub(super) unsafe fn paint_screen_installing(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);

    let f_quote = make_font(st, 13, FW_NORMAL, true);
    let f_author = make_font(st, 12, FW_NORMAL, false);
    let f_stat = make_font(st, 13, FW_SEMIBOLD, false);

    // Pure #0E1114 dark background showcase viewport (zero blurred background duplicate)
    let img_box = RECT { left, top: st.s(46), right, bottom: ch - st.s(86) };
    fill_rect(hdc, img_box, rgb(14, 17, 20));
    st.showcase_rc = img_box;
    if !st.slides.is_empty() {
        st.hits.push(HitRect { id: HitId::ShowcaseArea, rect: img_box });
    }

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
        st.dots_first_cx = dots_first_cx;
        st.dots_step_x = dot_step;
        st.hits.push(HitRect { id: HitId::DotTrack, rect: track_rc });
    } else {
        st.dots_first_cx = 0.0;
        st.dots_step_x = 0.0;
    }

    if !st.slides.is_empty() {
        let idx = st.slide_idx.min(st.slides.len() - 1);
        let slide_title = st.slides[idx].title.clone();
        let slide_quote = st.slides[idx].quote.clone();
        let slide_author = st.slides[idx].author.clone();

        super::showcase_v12::paint_v12_showcase(hdc, st, img_box);

        // Overlaid Variant 2 editorial block (bottom-left with green accent bar) kept clear of dot pill track
        let tx0 = img_box.left + st.s(30);
        let right_guard = if slide_n > 1 {
            (dots_first_cx - pill_w * 0.5).round() as i32 - st.s(18)
        } else {
            img_box.right - st.s(20)
        };
        let tx1 = right_guard.max(tx0 + st.s(180));
        let txt_w = (tx1 - tx0).max(st.s(180));

        let cache_key = (idx, txt_w, st.dpi, crate::i18n::is_ru());
        let (title_px, title_h, quote_h) = if st.slide_txt_cache.0 == cache_key {
            (st.slide_txt_cache.1, st.slide_txt_cache.2, st.slide_txt_cache.3)
        } else {
            let mut fit_px = 15;
            let mut fit_th = st.s(26);
            for px in [21, 19, 17, 15] {
                let cand = make_font(st, px, FW_BOLD, false);
                let old_f = SelectObject(hdc, cand as HGDIOBJ);
                let mut calc = RECT { left: tx0, top: 0, right: tx0 + txt_w, bottom: 0 };
                let w_t = to_wide(&slide_title);
                DrawTextW(hdc, w_t.as_ptr(), -1, &mut calc, DT_LEFT | DT_WORDBREAK | 0x0400 /* DT_CALCRECT */ | DT_NOPREFIX);
                SelectObject(hdc, old_f);
                let single_h = st.s(px + 8);
                if calc.h() <= single_h || px == 15 {
                    fit_px = px;
                    fit_th = calc.h().min(st.s(54));
                    break;
                }
            }
            let q_h = {
                let quote_tmp = if crate::i18n::is_ru() {
                    format!("«{slide_quote}»")
                } else {
                    format!("\"{slide_quote}\"")
                };
                let old_f = SelectObject(hdc, f_quote as HGDIOBJ);
                let mut calc = RECT { left: tx0, top: 0, right: tx0 + txt_w, bottom: 0 };
                let w_q = to_wide(&quote_tmp);
                DrawTextW(hdc, w_q.as_ptr(), -1, &mut calc, DT_LEFT | DT_WORDBREAK | 0x0400 | DT_NOPREFIX);
                SelectObject(hdc, old_f);
                calc.h().min(st.s(64))
            };
            st.slide_txt_cache = (cache_key, fit_px, fit_th, q_h);
            (fit_px, fit_th, q_h)
        };
        let chosen_font = make_font(st, title_px, FW_BOLD, false);
        let quote_str = if crate::i18n::is_ru() {
            format!("«{slide_quote}»")
        } else {
            format!("\"{slide_quote}\"")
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
    let fw = ((track.w().max(0) as u32) * st.progress.min(100) / 100) as i32;
    if fw > 0 {
        fill_rect(hdc, RECT { left: track.left, top: track.top, right: track.left + fw, bottom: track.bottom }, COL_GREEN);
    }
}

unsafe fn paint_error_card(
    hdc: HDC,
    st: &mut AppState,
    left: i32,
    right: i32,
    ch: i32,
    title: &str,
    err: &str,
    f_h1: HFONT,
    f_txt: HFONT,
    f_small: HFONT,
    f_btn: HFONT,
) {
    draw_text(hdc, title, RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_RED_HOVER, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
    let box_rc = RECT { left, top: st.s(92), right, bottom: ch - st.s(94) };
    draw_square_box(hdc, box_rc, COL_CARD, COL_RED_HOVER);
    draw_text(hdc, err, RECT { left: box_rc.left + st.s(16), top: box_rc.top + st.s(16), right: box_rc.right - st.s(16), bottom: box_rc.bottom - st.s(16) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);
    draw_text(hdc, &format!("{}: {}", tr("Лог сохранён", "Log saved"), win32::log_file_path().display()), RECT { left, top: ch - st.s(82), right, bottom: ch - st.s(62) }, f_small, COL_MUTED, DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS);
    let close_lbl = tr("Закрыть", "Close");
    let bw_close = btn_width(hdc, f_btn, close_lbl, 130, st);
    draw_button(hdc, st, RECT { left: right - bw_close, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnDoneClose, close_lbl, false, false, f_btn);
}

pub(super) unsafe fn paint_screen_done(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);

    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_txt = make_font(st, 13, FW_NORMAL, false);
    let f_small = make_font(st, 11, FW_NORMAL, false);
    let f_btn = make_font(st, 13, FW_BOLD, false);

    if let Some(err) = st.error_text.clone() {
        paint_error_card(hdc, st, left, right, ch, tr("Установка прервана с ошибкой", "Installation Failed"), &err, f_h1, f_txt, f_small, f_btn);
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
        draw_text(hdc, &summary, RECT { left: box_rc.left + st.s(16), top: box_rc.top + st.s(16), right: box_rc.right - st.s(16), bottom: box_rc.bottom - st.s(16) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS);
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
      • Классическая Панель управления NVIDIA (Win32), Profile Inspector и ярлыки\r\n\
      • NVIDIA PhysX (файлы, 32+64 ветки реестра и переменная PATH)\r\n\
      • Настройки NGXCore, nvtopps, кэши шейдеров и сертификат FrankenDriver\r\n\
      • Восстановлена политика Windows Update и удалена запись OpenFrankenDriver из Программ Windows",
        "The following components will be completely removed:\r\n\
      • NVIDIA Display Driver & HD Audio from DriverStore (pnputil)\r\n\
      • Classic NVIDIA Control Panel (Win32), Profile Inspector, and shortcuts\r\n\
      • NVIDIA PhysX (files, x86+x64 registry keys, and system PATH)\r\n\
      • NGXCore, plugin settings, shader caches, and the FrankenDriver certificate\r\n\
      • Windows Update driver policy will be restored and the OpenFrankenDriver ARP entry removed",
    );
    draw_text(hdc, msg, RECT { left: box_rc.left + st.s(18), top: box_rc.top + st.s(18), right: box_rc.right - st.s(18), bottom: box_rc.bottom - st.s(18) }, f_txt, COL_TEXT, DT_LEFT | DT_WORDBREAK);

    let back_lbl = tr("Отмена", "Cancel");
    let del_lbl = tr("Удалить полностью", "Uninstall Everything");
    let bw_del = btn_width(hdc, f_btn, del_lbl, 180, st);
    let bw_back = btn_width(hdc, f_btn, back_lbl, 110, st);
    draw_button(hdc, st, RECT { left: right - bw_del, top: ch - st.s(54), right, bottom: ch - st.s(18) }, HitId::BtnUninstallConfirm, del_lbl, false, true, f_btn);
    draw_button(hdc, st, RECT { left: right - bw_del - st.s(10) - bw_back, top: ch - st.s(54), right: right - bw_del - st.s(10), bottom: ch - st.s(18) }, HitId::BtnUninstallBack, back_lbl, false, false, f_btn);
}

pub(super) unsafe fn paint_screen_uninstalling(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);
    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_stat = make_font(st, 13, FW_SEMIBOLD, false);

    draw_text(hdc, tr("Удаление драйвера...", "Uninstalling Driver..."), RECT { left, top: st.s(48), right, bottom: st.s(78) }, f_h1, COL_TEXT, DT_LEFT | DT_SINGLELINE);
    draw_text(hdc, &st.status_text, RECT { left, top: st.s(180), right: right - st.s(60), bottom: st.s(204) }, f_stat, COL_TEXT, DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS);
    draw_text(hdc, &format!("{}%", st.progress), RECT { left: right - st.s(56), top: st.s(180), right, bottom: st.s(204) }, f_stat, COL_GREEN, DT_RIGHT | DT_SINGLELINE);

    let track = RECT { left, top: st.s(212), right, bottom: st.s(226) };
    draw_square_box(hdc, track, rgb(32, 37, 44), COL_BORDER);
    let fw = ((track.w().max(0) as u32) * st.progress.min(100) / 100) as i32;
    if fw > 0 {
        fill_rect(hdc, RECT { left: track.left, top: track.top, right: track.left + fw, bottom: track.bottom }, COL_GREEN);
    }

    let _ = ch;
}

pub(super) unsafe fn paint_screen_uninstall_done(hdc: HDC, st: &mut AppState, x0: i32, cw: i32, ch: i32) {
    let left = x0;
    let right = cw - st.s(22);
    let f_h1 = make_font(st, 22, FW_BOLD, false);
    let f_txt = make_font(st, 13, FW_NORMAL, false);
    let f_small = make_font(st, 11, FW_NORMAL, false);
    let f_btn = make_font(st, 13, FW_BOLD, false);

    if let Some(err) = st.error_text.clone() {
        paint_error_card(hdc, st, left, right, ch, tr("Удаление прервано с ошибкой", "Uninstallation Failed"), &err, f_h1, f_txt, f_small, f_btn);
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
        draw_text(hdc, &format!("{}: {}", tr("Лог сохранён", "Log saved"), win32::log_file_path().display()), RECT { left, top: ch - st.s(82), right, bottom: ch - st.s(62) }, f_small, COL_MUTED, DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS);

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
}

