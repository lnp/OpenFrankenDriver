#![allow(non_camel_case_types, non_snake_case, dead_code)]

use super::gdi::{hash2_u32, KATA_5X7};
use super::state::*;
use super::win_ffi::*;
use crate::win32;

pub(super) unsafe fn spawn_hearts(st: &mut AppState, count: usize) {
    let scale = (st.dpi as f64) / 96.0;
    let c = &mut st.cat;
    let top_y = c.y + c.jump_y - if c.rear_amt > 0.4 { 40.0 * scale } else { 18.0 * scale };
    for i in 0..count {
        let rx = c.next_rand() - 0.5;
        let ry = c.next_rand();
        let r_vx = c.next_rand() - 0.5;
        let r_vy = c.next_rand();
        c.hearts.push(HeartParticle {
            x: c.x + rx * 28.0 * scale,
            y: top_y - ry * 10.0 * scale,
            vx: r_vx * 44.0 * scale,
            vy: (-36.0 - r_vy * 48.0) * scale,
            life: 1.2 + (i % 3) as f64 * 0.2,
            tint_idx: i,
        });
    }
}

pub(super) unsafe fn poke_cat(st: &mut AppState) {
    let now_ms = win32::tick_count();
    st.cat.poke_times_ms.retain(|&ts| now_ms.saturating_sub(ts) <= 5_000);
    st.cat.poke_times_ms.push(now_ms);
    let streak = st.cat.poke_times_ms.len();
    let is_boosty = streak >= 4;

    if is_boosty {
        spawn_hearts(st, 22);
        st.cat.boosty_banner_t = 4.5;
        st.cat.poke_times_ms.clear();
        win32::open_url_external("https://boosty.to/defrag");
    } else {
        let cnt = match streak {
            1 => 4,
            2 => 8,
            _ => 13,
        };
        spawn_hearts(st, cnt);
    }

    let c = &mut st.cat;
    let roll_rand = c.next_rand();
    let wants_belly = is_boosty || streak >= 2 || roll_rand < 0.65;
    if !wants_belly {
        return;
    }

    let dur = if is_boosty { 2.8 } else { 2.2 + (streak as f64) * 0.35 };
    if c.on_pc && matches!(c.behavior, CatBehavior::SleepPc | CatBehavior::WakePc | CatBehavior::PcBelly) {
        c.caught = None;
        c.behavior = CatBehavior::PcBelly;
        c.belly_t = dur;
        return;
    }
    if c.jump_y < -1.5
        || c.jump_v < 0.0
        || matches!(
            c.behavior,
            CatBehavior::HopOffPc
                | CatBehavior::JumpToPc
                | CatBehavior::PounceCatch
                | CatBehavior::PounceCursor
                | CatBehavior::SidePounce
                | CatBehavior::HopGrab
        )
    {
        c.pending_belly_t = c.pending_belly_t.max(dur);
        return;
    }
    c.wants_pc_jump = false;
    c.caught = None;
    c.behavior = CatBehavior::BellyBliss;
    c.belly_t = dur;
}

pub(super) fn relax_ribbon(nodes_x: &mut [f64; 6], nodes_y: &mut [f64; 6], floor_y: f64, dt: f64, grav: f64, seg_len: f64) {
    for i in 1..6 {
        nodes_y[i] = (nodes_y[i] + grav * dt).min(floor_y - 2.0);
        let dx = nodes_x[i] - nodes_x[i - 1];
        let dy = nodes_y[i] - nodes_y[i - 1];
        let d = dx.hypot(dy).max(0.001);
        if d > seg_len {
            nodes_x[i] = nodes_x[i - 1] + (dx / d) * seg_len;
            nodes_y[i] = (nodes_y[i - 1] + (dy / d) * seg_len).min(floor_y - 2.0);
        }
    }
}

pub(super) fn impulse_rain(c: &mut CatState, sb_w: i32, rain_cell: i32, px: f64, dir_now: f64, strength: f64, radius: f64) {
    let cols = ((sb_w / rain_cell) as usize).min(40);
    for gx in 0..cols {
        let cx = (gx as i32 * rain_cell + rain_cell / 2) as f64;
        let d = (cx - px).abs();
        if d < radius {
            let falloff = 1.0 - d / radius;
            let push_dir = if (cx - px).abs() < 1.0 { dir_now } else { (cx - px).signum() };
            c.rain_sway_v[gx] += push_dir * strength * falloff * 18.0;
            c.rain_flash[gx] = c.rain_flash[gx].max(0.75 * falloff);
        }
    }
}

pub(super) unsafe fn tick_cat_and_matrix(hwnd: HWND, st: &mut AppState) {
    let now_ms = win32::tick_count();
    let prev_ms = st.cat.last_tick_ms;
    st.cat.last_tick_ms = now_ms;
    let dt = ((now_ms.saturating_sub(prev_ms)) as f64 / 1000.0).clamp(0.005, 0.05);
    let t = (now_ms.saturating_sub(st.anim_start_ms) as f64) / 1000.0;

    let mut cr = RECT::default();
    GetClientRect(hwnd, &mut cr);
    let ch = cr.h().max(st.s(420));
    let sb_w = st.s(284);
    let hdr_h = st.s(36);
    let scale = (st.dpi as f64) / 96.0;
    let floor_y = (ch - st.s(10)) as f64;
    let rain_cell = st.s(8).max(6);

    let dg = DeskGeometry::for_sidebar(sb_w, ch, st.dpi, st.s(22), st.s(10));
    let pc_tw_x = dg.tw_x;
    let pc_mon_x = dg.mon_x;
    let sleep_x = dg.sleep_x;
    let sleep_y = dg.sleep_y;

    let floor_left = st.s(30) as f64;
    let floor_right = (pc_tw_x - (st.s(12) as f64)).max(floor_left + 30.0);
    let pc_launch_x = (pc_tw_x - 22.0 * scale).clamp(floor_left + 30.0, floor_right);

    // Initialize falling rain positions cleanly once window metrics exist
    if !st.cat.rain_init {
        st.cat.rain_init = true;
        st.cat.x = sleep_x;
        st.cat.y = sleep_y;
        st.cat.hop_from_x = sleep_x;
        st.cat.hop_from_y = sleep_y;
        for gx in 0..40 {
            st.cat.rain_y[gx] = -hash2_u32(gx as i32, 99) * (ch as f64);
        }
    }

    // Live cursor polling
    let mut pt = POINT { x: -1, y: -1 };
    GetCursorPos(&mut pt);
    ScreenToClient(hwnd, &mut pt);
    let in_sidebar = pt.x >= 0 && pt.x < sb_w && pt.y >= hdr_h && pt.y <= ch;

    let mx = pt.x as f64;
    let my = pt.y as f64;
    let prev_mx = st.cat.mouse_x;
    let prev_my = st.cat.mouse_y;

    st.cat.mouse_speed *= 0.85;
    if in_sidebar {
        if !st.cat.mouse_active {
            st.cat.mouse_active = true;
            st.cat.last_move_ms = now_ms;
            st.cat.cursor_bored = false;
        } else {
            let move_dist = (mx - prev_mx).hypot(my - prev_my);
            st.cat.mouse_speed = move_dist * 24.0;
            if move_dist > 4.0 * scale {
                st.cat.last_move_ms = now_ms;
                st.cat.cursor_bored = false;
            }
        }
        st.cat.mouse_x = mx;
        st.cat.mouse_y = my;
    } else {
        st.cat.mouse_active = false;
        st.cat.cursor_bored = false;
    }

    let c = &mut st.cat;
    c.phase += dt;
    c.timer -= dt;
    c.hop_cooldown = (c.hop_cooldown - dt).max(0.0);
    c.low_rest_t = (c.low_rest_t - dt).max(0.0);
    c.boosty_banner_t = (c.boosty_banner_t - dt).max(0.0);
    c.poke_times_ms.retain(|&ts| now_ms.saturating_sub(ts) <= 5_000);
    c.blink_t -= dt;
    if c.blink_t < -0.14 {
        c.blink_t = 2.2 + c.next_rand() * 2.8;
    }

    let h_above = floor_y - c.mouse_y;
    let zone = if !c.mouse_active || c.cursor_bored {
        0 // NONE
    } else if h_above <= 42.0 * scale {
        1 // LOW_PLAY
    } else if h_above <= 78.0 * scale {
        2 // MID_POUNCE
    } else {
        3 // HIGH_WALL
    };

    if zone != 1 {
        c.low_play_budget = (c.low_play_budget + dt * 0.7).min(5.0);
    }

    // Boredom check after 10-13 seconds of stationary mouse
    if c.mouse_active && !c.cursor_bored && now_ms.saturating_sub(c.last_move_ms) >= c.bored_timeout_ms {
        c.cursor_bored = true;
        let r = c.next_rand();
        c.bored_timeout_ms = 10_200 + (r * 2_700.0) as u64;
        if matches!(
            c.behavior,
            CatBehavior::WallReach | CatBehavior::ChaseRun | CatBehavior::SwatCursor | CatBehavior::AmbushCursor | CatBehavior::SitWatchUp
        ) {
            c.behavior = CatBehavior::Walk;
            c.timer = 2.0;
            c.phase = 0.0;
            c.tease_time = 0.0;
        }
    }

    // Priority pipeline: SleepOnPC -> HopOffPc -> Belly/PlayCaught -> Airborne -> Grounded Cursor/Autonomous
    if c.on_pc {
        c.x = sleep_x;
        c.y = sleep_y;
        match c.behavior {
            CatBehavior::SleepPc => {
                c.belly_roll += (0.0 - c.belly_roll) * (dt * 8.0).min(1.0);
                c.sleep_timer -= dt;
                if c.sleep_timer <= 0.0 {
                    c.behavior = CatBehavior::WakePc;
                    c.timer = 1.05;
                    c.phase = 0.0;
                }
            }
            CatBehavior::PcBelly => {
                c.belly_roll += (1.0 - c.belly_roll) * (dt * 7.5).min(1.0);
                c.belly_t -= dt;
                if c.belly_t <= 0.0 {
                    c.behavior = CatBehavior::WakePc;
                    c.timer = 0.85;
                    c.phase = 0.0;
                }
            }
            CatBehavior::WakePc => {
                c.belly_roll += (0.0 - c.belly_roll) * (dt * 8.0).min(1.0);
                if c.timer <= 0.0 && c.belly_roll < 0.08 {
                    c.on_pc = false;
                    c.behavior = CatBehavior::HopOffPc;
                    c.hop_from_x = c.x;
                    c.hop_from_y = c.y;
                    c.hop_p = 0.0;
                    c.dir = -1.0;
                }
            }
            _ => {
                c.behavior = CatBehavior::SleepPc;
            }
        }
    } else if c.behavior == CatBehavior::HopOffPc {
        c.belly_roll += (0.0 - c.belly_roll) * (dt * 10.0).min(1.0);
        c.hop_p += dt * 1.55;
        let p = c.hop_p.min(1.0);
        let dest_x = (pc_mon_x + 16.0 * scale).clamp(floor_left + 20.0, floor_right - 4.0 * scale);
        c.x = c.hop_from_x + (dest_x - c.hop_from_x) * p;
        c.y = c.hop_from_y + (floor_y - c.hop_from_y) * (p * p) - (p * std::f64::consts::PI).sin() * 28.0 * scale;
        if p >= 1.0 {
            c.y = floor_y;
            c.pc_return_cooldown = 13.0 + c.next_rand() * 7.0;
            c.wants_pc_jump = false;
            if c.pending_belly_t > 0.0 {
                c.behavior = CatBehavior::BellyBliss;
                c.belly_t = c.pending_belly_t;
                c.pending_belly_t = 0.0;
            } else {
                c.behavior = CatBehavior::Walk;
                c.target_x = floor_left + 40.0 * scale;
                c.timer = 2.4;
            }
        }
    } else if c.behavior == CatBehavior::PrepJumpPc {
        c.y = floor_y;
        c.belly_roll += (0.0 - c.belly_roll) * (dt * 10.0).min(1.0);
        c.dir = if sleep_x >= c.x { 1.0 } else { -1.0 };
        if zone != 0 {
            c.wants_pc_jump = false;
            c.behavior = CatBehavior::Walk;
            c.timer = 0.6;
        } else if c.timer <= 0.0 {
            c.behavior = CatBehavior::JumpToPc;
            c.hop_from_x = c.x;
            c.hop_from_y = floor_y;
            c.hop_p = 0.0;
            c.phase = 0.0;
        }
    } else if c.behavior == CatBehavior::JumpToPc {
        c.belly_roll += (0.0 - c.belly_roll) * (dt * 10.0).min(1.0);
        c.hop_p += dt * 1.50;
        let p = c.hop_p.min(1.0);
        let one_minus = 1.0 - p;
        let base_y = c.hop_from_y + (sleep_y - c.hop_from_y) * (1.0 - one_minus * one_minus);
        c.x = c.hop_from_x + (sleep_x - c.hop_from_x) * p;
        c.y = base_y - (p * std::f64::consts::PI).sin() * 24.0 * scale;
        c.dir = if sleep_x >= c.hop_from_x { 1.0 } else { -1.0 };
        if p >= 1.0 {
            c.on_pc = true;
            c.x = sleep_x;
            c.y = sleep_y;
            c.dir = -1.0;
            c.behavior = CatBehavior::SleepPc;
            c.sleep_timer = 7.0 + c.next_rand() * 4.5;
            c.pc_return_cooldown = 13.0 + c.next_rand() * 7.0;
            c.wants_pc_jump = false;
            c.pending_belly_t = 0.0;
            c.phase = 0.0;
        }
    } else if matches!(c.behavior, CatBehavior::BellyBliss | CatBehavior::PlayCaught) {
        c.y = floor_y;
        if c.behavior == CatBehavior::BellyBliss {
            c.rear_amt += (0.0 - c.rear_amt) * (dt * 10.0).min(1.0);
            let tr = if c.rear_amt < 0.25 { 1.0 } else { 0.0 };
            c.belly_roll += (tr - c.belly_roll) * (dt * 8.5).min(1.0);
        } else if c.caught.is_some() {
            if c.jump_y < 0.0 || c.jump_v < 0.0 {
                c.jump_v += 520.0 * scale * dt;
                c.jump_y += c.jump_v * dt;
                if c.jump_y >= 0.0 {
                    c.jump_y = 0.0;
                    c.jump_v = 0.0;
                }
            }
            let r1 = c.next_rand();
            let r2 = c.next_rand();
            if let Some(ref mut cd) = c.caught {
            match cd.mode {
                CatchPlayMode::BunnyKicks => {
                    c.rear_amt += (0.0 - c.rear_amt) * (dt * 11.0).min(1.0);
                    let tr = if c.rear_amt < 0.25 { 1.0 } else { 0.0 };
                    c.belly_roll += (tr - c.belly_roll) * (dt * 8.5).min(1.0);
                    if (t * 17.0).sin() > 0.85 && cd.vy > -10.0 * scale {
                        cd.vx = (r1 - 0.5) * 90.0 * scale;
                        cd.vy = (-52.0 - r2 * 44.0) * scale;
                    }
                    cd.vy += 260.0 * scale * dt;
                    cd.nodes_x[0] += cd.vx * dt;
                    cd.nodes_y[0] += cd.vy * dt;
                    cd.nodes_x[0] += (c.x + c.dir * 3.0 * scale - cd.nodes_x[0]) * (dt * 6.0).min(1.0);
                    if cd.nodes_y[0] > floor_y - 19.0 * scale {
                        cd.nodes_y[0] = floor_y - 19.0 * scale;
                        cd.vy = -44.0 * scale;
                    }
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 100.0 * scale, 7.0 * scale);
                }
                CatchPlayMode::PawJuggle => {
                    c.belly_roll += (0.0 - c.belly_roll) * (dt * 9.0).min(1.0);
                    cd.vy += 240.0 * scale * dt;
                    cd.nodes_x[0] += cd.vx * dt;
                    cd.nodes_y[0] += cd.vy * dt;
                    if cd.nodes_x[0] < floor_left || cd.nodes_x[0] > floor_right {
                        cd.vx = -cd.vx;
                    }
                    let dx = cd.nodes_x[0] - c.x;
                    if dx.abs() > 6.0 * scale {
                        c.dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                        let mv = dx.signum() * dx.abs().min(68.0 * scale * dt);
                        c.x = (c.x + mv).clamp(floor_left, floor_right);
                        c.walk_cycle += mv.abs() * 0.30;
                    }
                    if cd.nodes_y[0] >= floor_y - 26.0 * scale && cd.vy > 0.0 {
                        cd.vy = (-125.0 - r1 * 35.0) * scale;
                        cd.vx = (r2 - 0.5) * 70.0 * scale;
                        c.poke_flick = 1.0;
                    }
                    c.poke_flick = (c.poke_flick - dt * 3.5).max(0.0);
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 90.0 * scale, 7.5 * scale);
                }
                CatchPlayMode::MouthShake => {
                    c.belly_roll += (0.0 - c.belly_roll) * (dt * 9.0).min(1.0);
                    let whip = (t * 22.0).sin();
                    cd.nodes_x[0] = c.x + c.dir * 18.0 * scale + whip * 7.0 * scale;
                    cd.nodes_y[0] = floor_y - 21.0 * scale + (t * 11.0).cos() * 3.0 * scale;
                    cd.nodes_x[1] += whip * 120.0 * scale * dt;
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 65.0 * scale, 8.0 * scale);
                }
                CatchPlayMode::FloorRoll => {
                    c.belly_roll += (0.0 - c.belly_roll) * (dt * 9.0).min(1.0);
                    cd.vy += 280.0 * scale * dt;
                    cd.vx *= 0.985;
                    cd.nodes_x[0] += cd.vx * dt;
                    cd.nodes_y[0] += cd.vy * dt;
                    if cd.nodes_y[0] >= floor_y - 4.0 * scale {
                        cd.nodes_y[0] = floor_y - 4.0 * scale;
                        cd.vy = -cd.vy.abs() * 0.35;
                    }
                    if cd.nodes_x[0] < floor_left {
                        cd.nodes_x[0] = floor_left;
                        cd.vx = cd.vx.abs() + 55.0 * scale;
                    }
                    if cd.nodes_x[0] > floor_right {
                        cd.nodes_x[0] = floor_right;
                        cd.vx = -cd.vx.abs() - 55.0 * scale;
                    }
                    let dx = cd.nodes_x[0] - c.x;
                    c.dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                    if dx.abs() > 15.0 * scale {
                        let mv = dx.signum() * dx.abs().min(96.0 * scale * dt);
                        c.x = (c.x + mv).clamp(floor_left, floor_right);
                        c.walk_cycle += mv.abs() * 0.34;
                    } else {
                        let sign = if r1 < 0.5 { -1.0 } else { 1.0 };
                        cd.vx = sign * (85.0 + r2 * 55.0) * scale;
                        cd.vy = -48.0 * scale;
                        c.poke_flick = 1.0;
                    }
                    c.poke_flick = (c.poke_flick - dt * 3.5).max(0.0);
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 90.0 * scale, 7.5 * scale);
                }
                CatchPlayMode::HighToss => {
                    // 5th mode: tosses letter sky-high, sits watching upward, mini-hops to swat again
                    c.belly_roll += (0.0 - c.belly_roll) * (dt * 9.0).min(1.0);
                    cd.vy += 235.0 * scale * dt;
                    cd.nodes_x[0] = (cd.nodes_x[0] + cd.vx * dt).clamp(floor_left, floor_right);
                    cd.nodes_y[0] += cd.vy * dt;
                    if cd.nodes_x[0] <= floor_left + 1.0 || cd.nodes_x[0] >= floor_right - 1.0 {
                        cd.vx = -cd.vx;
                    }
                    let dx = cd.nodes_x[0] - c.x;
                    if dx.abs() > 4.0 * scale {
                        c.dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                    }
                    if dx.abs() > 14.0 * scale {
                        let mv = dx.signum() * dx.abs().min(72.0 * scale * dt);
                        c.x = (c.x + mv).clamp(floor_left, floor_right);
                        c.walk_cycle += mv.abs() * 0.28;
                    }
                    if cd.nodes_y[0] >= floor_y - 30.0 * scale && cd.vy > 0.0 {
                        cd.vy = (-172.0 - r1 * 26.0) * scale;
                        cd.vx = (r2 - 0.5) * 60.0 * scale;
                        if c.jump_y >= 0.0 {
                            c.jump_v = -96.0 * scale;
                        }
                        c.poke_flick = 1.0;
                    }
                    c.poke_flick = (c.poke_flick - dt * 3.2).max(0.0);
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 85.0 * scale, 7.5 * scale);
                }
                CatchPlayMode::OrbitSpin => {
                    // 6th mode: rapid figure-8 spin around the cat while chasing the swinging 5-cube ribbon
                    c.belly_roll += (0.0 - c.belly_roll) * (dt * 9.0).min(1.0);
                    let ang = t * 5.6;
                    let tx = (c.x + ang.sin() * 26.0 * scale).clamp(floor_left, floor_right);
                    let ty = floor_y - 12.0 * scale - (ang * 2.0).cos().abs() * 11.0 * scale;
                    cd.nodes_x[0] += (tx - cd.nodes_x[0]) * (dt * 14.0).min(1.0);
                    cd.nodes_y[0] += (ty - cd.nodes_y[0]) * (dt * 14.0).min(1.0);
                    c.dir = if ang.cos() >= 0.0 { 1.0 } else { -1.0 };
                    c.walk_cycle += dt * 11.5;
                    c.poke_flick = (ang * 2.0).sin().abs();
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 70.0 * scale, 7.5 * scale);
                }
                CatchPlayMode::PounceSlam => {
                    // 7th mode: sneaky ambush crouch -> sudden front-paw slam pinning twitching letter
                    c.belly_roll += (0.0 - c.belly_roll) * (dt * 9.0).min(1.0);
                    let cycle = (t * 1.15) % 1.0;
                    if cycle < 0.58 {
                        // Letter twitches slightly like prey while cat wiggles in ambush
                        cd.nodes_x[0] = (cd.nodes_x[0] + (t * 28.0).sin() * 24.0 * scale * dt).clamp(floor_left, floor_right);
                        cd.nodes_y[0] = floor_y - 5.0 * scale - ((t * 18.0).sin().max(0.0) * 6.0 * scale);
                        let dx = cd.nodes_x[0] - c.x;
                        c.dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                    } else if cycle < 0.80 {
                        // Slam! Cat pounces onto letter pinning it down
                        let dx = cd.nodes_x[0] - c.x;
                        let mv = dx.signum() * dx.abs().min(120.0 * scale * dt);
                        c.x = (c.x + mv).clamp(floor_left, floor_right);
                        cd.nodes_x[0] = (c.x + c.dir * 13.0 * scale).clamp(floor_left, floor_right);
                        cd.nodes_y[0] = floor_y - 3.5 * scale;
                        c.poke_flick = 1.0;
                    } else {
                        // Bats it slightly away for next crouch
                        cd.nodes_x[0] = (cd.nodes_x[0] + c.dir * 75.0 * scale * dt).clamp(floor_left, floor_right);
                        cd.nodes_y[0] = floor_y - 10.0 * scale;
                        c.poke_flick = (c.poke_flick - dt * 4.0).max(0.0);
                    }
                    relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 90.0 * scale, 7.2 * scale);
                }
            }
            }
        }
        c.belly_t -= dt;
        if c.belly_t <= 0.0 && c.jump_y >= 0.0 {
            let was_belly = c.belly_roll > 0.35;
            c.caught = None;
            c.jump_y = 0.0;
            c.jump_v = 0.0;
            c.behavior = if was_belly { CatBehavior::RecoverBelly } else { CatBehavior::Walk };
            c.timer = if was_belly { 0.4 } else { 2.0 };
            c.phase = 0.0;
        }
    } else if c.behavior == CatBehavior::RecoverBelly {
        c.y = floor_y;
        c.belly_roll += (0.0 - c.belly_roll) * (dt * 8.5).min(1.0);
        if c.belly_roll < 0.06 {
            c.belly_roll = 0.0;
            c.behavior = CatBehavior::Walk;
            c.timer = 2.0;
            c.phase = 0.0;
        }
    } else if c.jump_y < 0.0 || c.jump_v < 0.0 || matches!(c.behavior, CatBehavior::SidePounce | CatBehavior::PounceCatch | CatBehavior::PounceCursor | CatBehavior::HopGrab) {
        c.belly_roll += (0.0 - c.belly_roll) * (dt * 10.0).min(1.0);
        if c.behavior == CatBehavior::PounceCatch && c.caught.is_none() {
            let tgx = c.target_col_idx;
            let drop_x = (tgx as i32 * rain_cell + rain_cell / 2) as f64;
            let drop_y = c.rain_y[tgx];
            if (drop_x - c.x).hypot(drop_y - (floor_y + c.jump_y - 22.0 * scale)) < 32.0 * scale {
                let g_idx = (hash2_u32(tgx as i32, (t * 5.0) as i32) * 16.0).floor() as usize;
                let mode = match c.next_play_mode % 7 {
                    0 => CatchPlayMode::BunnyKicks,
                    1 => CatchPlayMode::PawJuggle,
                    2 => CatchPlayMode::MouthShake,
                    3 => CatchPlayMode::FloorRoll,
                    4 => CatchPlayMode::HighToss,
                    5 => CatchPlayMode::OrbitSpin,
                    _ => CatchPlayMode::PounceSlam,
                };
                c.next_play_mode += 1;
                let mut nx = [0.0; 6];
                let mut ny = [0.0; 6];
                for i in 0..6 {
                    nx[i] = drop_x;
                    ny[i] = drop_y - (i as f64) * (rain_cell as f64);
                }
                c.caught = Some(CaughtRibbon {
                    glyph_idx: g_idx.min(KATA_5X7.len() - 1),
                    is_red: c.rain_red[tgx],
                    mode,
                    vx: (c.next_rand() - 0.5) * 45.0 * scale,
                    vy: -25.0 * scale,
                    nodes_x: nx,
                    nodes_y: ny,
                });
                c.rain_flash[tgx] = 1.0;
                c.rain_y[tgx] = -48.0 * scale;
            }
        }
        if let Some(ref mut cd) = c.caught {
            if c.behavior == CatBehavior::PounceCatch {
                cd.nodes_x[0] = c.x + c.dir * 10.0 * scale;
                cd.nodes_y[0] = floor_y + c.jump_y - 20.0 * scale;
                relax_ribbon(&mut cd.nodes_x, &mut cd.nodes_y, floor_y, dt, 60.0 * scale, 7.5 * scale);
            }
        }
        c.jump_v += 520.0 * scale * dt;
        c.jump_y += c.jump_v * dt;
        c.x = (c.x + c.jump_vx * dt).clamp(floor_left, floor_right);
        if c.jump_y >= 0.0 {
            c.jump_y = 0.0;
            c.jump_v = 0.0;
            c.jump_vx = 0.0;
            if c.pending_belly_t > 0.0 {
                c.behavior = CatBehavior::BellyBliss;
                c.belly_t = c.pending_belly_t;
                c.pending_belly_t = 0.0;
            } else if c.behavior == CatBehavior::PounceCatch {
                if c.caught.is_some() {
                    c.behavior = CatBehavior::PlayCaught;
                    c.belly_t = 2.8;
                } else {
                    c.behavior = CatBehavior::Walk;
                    c.timer = 1.4;
                }
            } else if c.behavior == CatBehavior::PounceCursor {
                c.behavior = CatBehavior::SwatCursor;
                c.timer = 0.75;
            } else if c.behavior == CatBehavior::SidePounce {
                c.behavior = CatBehavior::SitWatchUp;
                c.timer = 1.4;
            } else {
                c.behavior = CatBehavior::WallReach;
                c.timer = 0.8;
            }
            c.phase = 0.0;
        }
    } else {
        // Grounded cursor zones + Autonomous AI
        c.y = floor_y;
        c.belly_roll += (0.0 - c.belly_roll) * (dt * 10.0).min(1.0);
        let mdx = c.mouse_x - c.x;
        let mut engaged = false;

        if zone == 1 && c.low_rest_t <= 0.0 {
            engaged = true;
            c.low_play_budget -= dt;
            if c.low_play_budget <= 0.0 {
                c.low_rest_t = 3.8 + c.next_rand() * 1.8;
                c.low_play_budget = 4.5 + c.next_rand() * 2.0;
                c.behavior = if c.next_rand() < 0.5 { CatBehavior::Loaf } else { CatBehavior::SitWatchUp };
                c.timer = 2.2;
                engaged = false;
            } else {
                c.low_cycle_t -= dt;
                if !matches!(c.behavior, CatBehavior::ChaseRun | CatBehavior::SwatCursor | CatBehavior::AmbushCursor) {
                    if c.next_rand() < 0.35 && mdx.abs() > 22.0 * scale {
                        c.behavior = CatBehavior::AmbushCursor;
                        c.timer = 0.9 + c.next_rand() * 0.6;
                    } else {
                        c.behavior = CatBehavior::ChaseRun;
                        c.timer = 0.8 + c.next_rand() * 0.7;
                    }
                    c.low_cycle_t = c.timer;
                    c.phase = 0.0;
                }
                if c.behavior == CatBehavior::ChaseRun {
                    c.dir = if mdx >= 0.0 { 1.0 } else { -1.0 };
                    if mdx.abs() > 22.0 * scale {
                        let spd = (62.0 * scale + mdx.abs() * 0.65).min(115.0 * scale);
                        let step = mdx.signum() * (mdx.abs() - 18.0 * scale).min(spd * dt);
                        c.x = (c.x + step).clamp(floor_left, floor_right);
                        c.walk_cycle += step.abs() * 0.30;
                    }
                    if mdx.abs() <= 28.0 * scale {
                        c.behavior = if c.next_rand() < 0.58 { CatBehavior::SwatCursor } else { CatBehavior::AmbushCursor };
                        c.timer = 0.95;
                        c.phase = 0.0;
                    } else if c.low_cycle_t <= 0.0 {
                        c.behavior = CatBehavior::AmbushCursor;
                        c.timer = 1.05;
                        c.phase = 0.0;
                    }
                } else if c.behavior == CatBehavior::SwatCursor {
                    c.dir = if mdx >= 0.0 { 1.0 } else { -1.0 };
                    if c.timer <= 0.0 {
                        if mdx.abs() > 30.0 * scale && c.next_rand() < 0.55 {
                            c.behavior = CatBehavior::AmbushCursor;
                            c.timer = 0.95;
                        } else if mdx.abs() > 24.0 * scale {
                            c.behavior = CatBehavior::ChaseRun;
                            c.timer = 1.1;
                        } else {
                            c.timer = 0.65;
                        }
                        c.phase = 0.0;
                    }
                } else if c.behavior == CatBehavior::AmbushCursor {
                    c.dir = if mdx >= 0.0 { 1.0 } else { -1.0 };
                    if c.timer <= 0.0 && c.hop_cooldown <= 0.0 {
                        let tgt_x = c.mouse_x.clamp(floor_left, floor_right);
                        c.behavior = CatBehavior::PounceCursor;
                        c.jump_v = -128.0 * scale;
                        c.jump_vx = ((tgt_x - c.x) * 2.1).clamp(-135.0 * scale, 135.0 * scale);
                        c.hop_cooldown = 1.05;
                        c.phase = 0.0;
                    }
                }
            }
        } else if zone == 2 {
            engaged = true;
            if c.behavior == CatBehavior::WallReach {
                if mdx < -8.0 * scale { c.active_paw = -1; } else if mdx > 8.0 * scale { c.active_paw = 1; }
            } else if c.behavior == CatBehavior::SitWatchUp {
                c.dir = if mdx >= 0.0 { 1.0 } else { -1.0 };
                c.tease_time += if c.mouse_speed > 10.0 * scale || mdx.abs() > 20.0 * scale { dt * 1.35 } else { dt * 0.35 };
                if c.tease_time > 1.25 {
                    c.behavior = CatBehavior::WallReach;
                    c.active_paw = if mdx < 0.0 { -1 } else { 1 };
                    c.phase = 0.0;
                } else if mdx.abs() > 54.0 * scale && c.hop_cooldown <= 0.0 {
                    c.behavior = CatBehavior::SidePounce;
                    c.jump_v = -125.0 * scale;
                    c.jump_vx = mdx.signum() * (115.0 * scale).min(mdx.abs() * 1.6);
                    c.hop_cooldown = 1.25;
                }
            } else {
                c.dir = if mdx >= 0.0 { 1.0 } else { -1.0 };
                if c.hop_cooldown <= 0.0 && mdx.abs() > 14.0 * scale {
                    c.behavior = CatBehavior::SidePounce;
                    c.jump_v = -130.0 * scale;
                    c.jump_vx = mdx.signum() * (120.0 * scale).min(mdx.abs() * 1.5);
                    c.hop_cooldown = 1.25;
                } else {
                    c.behavior = CatBehavior::SitWatchUp;
                    c.timer = 1.2;
                }
            }
        } else if zone == 3 {
            engaged = true;
            if c.behavior != CatBehavior::WallReach {
                c.behavior = CatBehavior::WallReach;
                c.timer = 0.5;
                c.phase = 0.0;
            }
            if mdx < -8.0 * scale { c.active_paw = -1; } else if mdx > 8.0 * scale { c.active_paw = 1; }

            let target_foot_x = c.mouse_x.clamp(floor_left, floor_right);
            let delta_x = target_foot_x - c.x;
            if delta_x.abs() > 4.0 * scale && c.rear_amt > 0.45 {
                let step = delta_x.signum() * delta_x.abs().min(76.0 * scale * dt);
                c.x += step;
                c.dir = if delta_x >= 0.0 { 1.0 } else { -1.0 };
                c.step_vel = step / dt;
                c.hind_step_phase += step.abs() * 0.22;
                c.hip_sway = c.hind_step_phase.sin() * 2.5 * scale;
            } else {
                c.step_vel *= 0.82;
                c.hip_sway = (t * 2.0).sin() * 0.9 * scale;
            }

            c.poke_wait -= dt;
            if c.poke_wait <= 0.0 {
                c.poke_flick = 1.0;
                c.poke_wait = 0.55 + c.next_rand() * 0.65;
            }
            c.poke_flick = (c.poke_flick - dt * 3.0).max(0.0);

            let reachable = c.mouse_y >= floor_y - 96.0 * scale;
            if c.rear_amt >= 0.85 && c.phase > 0.35 && reachable && c.hop_cooldown <= 0.0 && mdx.abs() < 38.0 * scale {
                c.behavior = CatBehavior::HopGrab;
                let need = (floor_y - 62.0 * scale - c.mouse_y).clamp(18.0 * scale, 48.0 * scale);
                c.jump_v = -(135.0 * scale + need * 1.25);
                c.jump_vx = (mdx * 1.1).clamp(-45.0 * scale, 45.0 * scale);
                c.hop_cooldown = 1.25;
            }
        }

        if engaged {
            c.wants_pc_jump = false;
        }
        if !engaged {
            c.tease_time = (c.tease_time - dt * 2.0).max(0.0);
            if c.behavior != CatBehavior::AmbushDrop {
                c.pc_return_cooldown = (c.pc_return_cooldown - dt).max(0.0);
            }
            if c.behavior == CatBehavior::AmbushDrop {
                c.wants_pc_jump = false;
                let tgx = c.target_col_idx;
                let tx = (tgx as i32 * rain_cell + rain_cell / 2) as f64;
                let ty = c.rain_y[tgx];
                if ty > floor_y + 8.0 || c.timer <= 0.0 || tx < floor_left - 18.0 * scale || tx > floor_right + 18.0 * scale {
                    c.behavior = CatBehavior::Walk;
                    c.timer = 1.5;
                } else {
                    let dx = tx - c.x;
                    c.dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                    if dx.abs() > 40.0 * scale {
                        let mv = dx.signum() * dx.abs().min(78.0 * scale * dt);
                        c.x = (c.x + mv).clamp(floor_left, floor_right);
                        c.walk_cycle += mv.abs() * 0.30;
                    }
                    if c.hop_cooldown <= 0.0 && ty >= floor_y - 102.0 * scale && ty <= floor_y - 54.0 * scale && dx.abs() < 52.0 * scale {
                        c.behavior = CatBehavior::PounceCatch;
                        c.jump_v = -192.0 * scale;
                        c.jump_vx = (dx * 2.1).clamp(-145.0 * scale, 145.0 * scale);
                        c.hop_cooldown = 1.1;
                        c.phase = 0.0;
                    }
                }
            } else {
                let r_cols = ((sb_w + rain_cell - 1) / rain_cell).min(40) as usize;
                let mut found_ambush = None;
                if !c.wants_pc_jump && matches!(c.behavior, CatBehavior::Walk | CatBehavior::Loaf | CatBehavior::Groom | CatBehavior::SitWatchUp) {
                    for gx in 0..r_cols {
                        if !c.rain_interesting[gx] { continue; }
                        let xb = (gx as i32 * rain_cell + rain_cell / 2) as f64;
                        let yb = c.rain_y[gx];
                        if xb >= floor_left && xb <= floor_right && (xb - c.x).abs() <= 95.0 * scale
                            && yb >= floor_y - 160.0 * scale && yb <= floor_y - 96.0 * scale
                        {
                            found_ambush = Some(gx);
                            break;
                        }
                    }
                }
                if let Some(gx) = found_ambush {
                    c.target_col_idx = gx;
                    c.behavior = CatBehavior::AmbushDrop;
                    c.timer = 3.2;
                    c.phase = 0.0;
                } else if c.pc_return_cooldown <= 0.0 && !c.wants_pc_jump
                    && matches!(c.behavior, CatBehavior::Walk | CatBehavior::Loaf | CatBehavior::Groom | CatBehavior::SitWatchUp)
                {
                    c.wants_pc_jump = true;
                    c.behavior = CatBehavior::Walk;
                    c.target_x = pc_launch_x;
                    c.timer = 5.5;
                    c.phase = 0.0;
                } else if !c.wants_pc_jump && (c.timer <= 0.0 || matches!(c.behavior, CatBehavior::ChaseRun | CatBehavior::SwatCursor | CatBehavior::AmbushCursor | CatBehavior::WallReach)) {
                    let r = c.next_rand();
                    if r < 0.36 {
                        c.behavior = CatBehavior::Walk;
                        c.target_x = floor_left + c.next_rand() * (floor_right - floor_left);
                        c.timer = 2.0 + c.next_rand() * 1.4;
                    } else if r < 0.68 {
                        let log_right = ((sb_w as f64) - 132.0 * scale).max(floor_left + 12.0 * scale);
                        if c.x > log_right {
                            c.behavior = CatBehavior::Walk;
                            c.target_x = floor_left + c.next_rand() * (log_right - floor_left);
                            c.timer = 2.0;
                        } else {
                            c.behavior = CatBehavior::RearBatLog;
                            c.active_paw = if c.next_rand() > 0.5 { 1 } else { -1 };
                            c.timer = 1.65;
                        }
                    } else if r < 0.84 {
                        c.behavior = CatBehavior::Loaf;
                        c.timer = 2.6 + c.next_rand() * 1.2;
                    } else {
                        c.behavior = CatBehavior::Groom;
                        c.timer = 2.2;
                    }
                    c.phase = 0.0;
                }

                if c.behavior == CatBehavior::Walk {
                    let dx = c.target_x - c.x;
                    if dx.abs() > 4.0 * scale {
                        c.dir = if dx >= 0.0 { 1.0 } else { -1.0 };
                        let speed = if c.wants_pc_jump { 56.0 } else { 48.0 };
                        let mv = dx.signum() * dx.abs().min(speed * scale * dt);
                        c.x = (c.x + mv).clamp(floor_left, floor_right);
                        c.walk_cycle += mv.abs() * 0.28;
                    } else if c.wants_pc_jump {
                        c.behavior = CatBehavior::PrepJumpPc;
                        c.timer = 0.52;
                        c.phase = 0.0;
                        c.wants_pc_jump = false;
                        c.dir = 1.0;
                    } else {
                        c.target_x = floor_left + c.next_rand() * (floor_right - floor_left);
                    }
                }
            }
        }
    }

    // Smooth posture blending & matrix/log disturbance
    let wants_rear = if matches!(c.behavior, CatBehavior::WallReach | CatBehavior::HopGrab | CatBehavior::RearBatLog) { 1.0 } else { 0.0 };
    c.rear_amt += (wants_rear - c.rear_amt) * (dt * 10.0).min(1.0);

    let tgt_ext = if matches!(c.behavior, CatBehavior::WallReach | CatBehavior::HopGrab) {
        0.45 + (c.poke_flick * std::f64::consts::PI).sin() * 0.55
    } else if matches!(c.behavior, CatBehavior::SwatCursor | CatBehavior::RearBatLog | CatBehavior::PlayCaught) {
        0.45 + (c.phase * 12.0).sin() * 0.55
    } else {
        0.0
    };
    c.paw_extend += (tgt_ext - c.paw_extend) * (dt * 15.0).min(1.0);

    c.paw_touching = false;
    if matches!(c.behavior, CatBehavior::WallReach | CatBehavior::HopGrab | CatBehavior::RearBatLog)
        && (c.rear_amt > 0.35 || c.behavior == CatBehavior::HopGrab)
    {
        let px = c.x + (c.active_paw as f64) * 8.0 * scale;
        let reach_off = if c.behavior == CatBehavior::RearBatLog {
            54.0 + c.paw_extend * 14.0
        } else {
            48.0 + c.paw_extend * 10.0
        };
        let py = floor_y + c.jump_y - reach_off * scale;
        c.paw_tip_x = px;
        c.paw_tip_y = py;
        c.paw_touching = true;
        let dir_now = c.dir;
        impulse_rain(c, sb_w, rain_cell, px, dir_now, 55.0 * dt, 22.0 * scale);
    }

    // Advance synced rain drops + pendulum sway
    for gx in 0..40 {
        c.rain_y[gx] += c.rain_speed[gx] * scale * dt;
        if c.rain_y[gx] > (ch as f64) + (46.0 * scale) {
            c.rain_y[gx] = -(14.0 * scale);
            c.interesting_seq = (c.interesting_seq + 1) % 7;
            c.rain_interesting[gx] = c.interesting_seq == 0;
        }
        let sp = -42.0 * c.rain_sway_x[gx] - 4.0 * c.rain_sway_v[gx];
        c.rain_sway_v[gx] += sp * dt;
        c.rain_sway_x[gx] = (c.rain_sway_x[gx] + c.rain_sway_v[gx] * dt).clamp(-20.0 * scale, 20.0 * scale);
        c.rain_flash[gx] = (c.rain_flash[gx] - dt * 1.4).max(0.0);
    }

    // Hearts & Log vortex shards
    let mut hi = 0;
    while hi < c.hearts.len() {
        c.hearts[hi].life -= dt;
        let sway = (t * 5.0 + (hi as f64)).sin() * 14.0 * scale;
        c.hearts[hi].x += (c.hearts[hi].vx + sway) * dt;
        c.hearts[hi].y += c.hearts[hi].vy * dt;
        c.hearts[hi].vy *= 0.985;
        if c.hearts[hi].life <= 0.0 {
            c.hearts.swap_remove(hi);
        } else {
            hi += 1;
        }
    }

    let mut si = 0;
    while si < c.shattered.len() {
        c.shattered[si].life -= dt;
        if c.shattered[si].life <= 0.0 {
            c.shattered.swap_remove(si);
        } else {
            si += 1;
        }
    }

    let px_t = c.paw_tip_x;
    let py_t = c.paw_tip_y;
    let mut shi = 0;
    while shi < c.shards.len() {
        c.shards[shi].life -= dt;
        if c.shards[shi].life <= 0.0 {
            c.shards.swap_remove(shi);
            continue;
        }
        let prog = 1.0 - (c.shards[shi].life / c.shards[shi].max_life);
        if prog < 0.44 {
            let sh = &mut c.shards[shi];
            sh.vx += (px_t - sh.x) * 15.0 * dt - (py_t - sh.y) * 10.0 * dt;
            sh.vy += (py_t - sh.y) * 15.0 * dt + (px_t - sh.x) * 10.0 * dt;
            sh.vx *= 0.93;
            sh.vy *= 0.93;
            sh.x += sh.vx * dt;
            sh.y += sh.vy * dt;
        } else {
            let pull = (dt * 12.0).min(1.0);
            let sh = &mut c.shards[shi];
            sh.x += (sh.tx - sh.x) * pull;
            sh.y += (sh.ty - sh.y) * pull;
        }
        shi += 1;
    }
}

