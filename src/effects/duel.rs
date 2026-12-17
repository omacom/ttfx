//! Duel effect: two expressive stickmen engage in a high-energy ~6-second
//! sword duel with dashes, aerial parries, and flying clash sparks before
//! slamming head-on at full speed and exploding into the logo.

use std::collections::HashMap;
use std::f64::consts::PI;

use clap::Args;

use crate::cli::parse_color;
use crate::effects::common::{parse_gradient_direction, parse_gradient_steps};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::canvas::Canvas;
use crate::engine::character::CharId;
use crate::engine::ctx::{EffectHooks, EngineCtx};
use crate::engine::effect::Effect;
use crate::engine::error::EngineError;
use crate::engine::events::EffectCallback;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair, Gradient, GradientDirection};
use crate::utils::rng::Rng;

#[derive(Args, Debug, Clone)]
pub struct DuelConfig {
    /// Colors for the final logo gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#38bdf8", "#a855f7", "#f43f5e", "#fbbf24"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "horizontal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAction {
    Hide(usize),
    PlaceColor(usize, Coord, Color),
    RestoreFinal(usize, Coord),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct DuelFrame {
    pub text_actions: Vec<TextAction>,
    pub overlay_updates: Vec<(usize, OverlayCell)>,
}

fn color_rgb(color: &Color) -> [u8; 3] {
    let hex = color.rgb_color.as_bytes();
    let byte = |hi: u8, lo: u8| -> u8 {
        let nibble = |b: u8| match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => 0,
        };
        (nibble(hi) << 4) | nibble(lo)
    };
    if hex.len() == 6 {
        [byte(hex[0], hex[1]), byte(hex[2], hex[3]), byte(hex[4], hex[5])]
    } else {
        [240, 244, 248]
    }
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn scale_rgb(c: [u8; 3], f: f64) -> [u8; 3] {
    let f = f.clamp(0.0, 1.0);
    [
        (c[0] as f64 * f).round() as u8,
        (c[1] as f64 * f).round() as u8,
        (c[2] as f64 * f).round() as u8,
    ]
}

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

#[derive(Clone, Copy)]
enum FighterPose {
    Guard,
    Run(usize),
    SlashHigh,
    SlashLow,
    Parry,
    JumpSlash,
    Charge,
    DashSlam,
}

#[derive(Clone, Copy)]
struct BlastParticle {
    vx: f64,
    vy: f64,
    rgb: [u8; 3],
    sym: &'static str,
}

#[derive(Clone, Copy)]
struct LogoShard {
    launch_delay: f64,
    arc_x: f64,
    arc_y: f64,
    hot_rgb: [u8; 3],
}

pub(crate) struct DuelPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    shards: Vec<LogoShard>,
    blast: Vec<BlastParticle>,
    show_duel: bool,
    cx: f64,
    cy: f64,
    ground_y: i64,
    arena_half_w: f64,
    fps: f64,
    slam_sec: f64,
    impact_end_sec: f64,
    settle_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl DuelPlan {
    pub fn build(
        canvas: &Canvas,
        coords: &[Coord],
        final_colors: &[ColorPair],
        frame_rate: i64,
        rng: &mut Rng,
    ) -> Self {
        let n = coords.len();
        let fps = if frame_rate > 0 {
            frame_rate as f64
        } else {
            60.0
        };

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([240, 244, 248])
            })
            .collect();

        let show_duel = canvas.height >= 12 && canvas.width >= 30;
        let cx = (canvas.left + canvas.right) as f64 * 0.5;
        let cy = (canvas.bottom + canvas.top) as f64 * 0.5;
        let ground_y = (canvas.bottom + (canvas.height / 4).max(2)).min(canvas.top - 8);
        let arena_half_w = ((canvas.width as f64) * 0.36).clamp(10.0, 34.0);

        // Precompute explosive radial launch parameters for every logo character!
        let mut shards = Vec::with_capacity(n);
        let hot_palette: [[u8; 3]; 4] = [
            [255, 250, 210],
            [72, 216, 255],
            [255, 96, 112],
            [255, 196, 64],
        ];
        for (i, &c) in coords.iter().enumerate() {
            let dx = c.column as f64 - cx;
            let dy = c.row as f64 - cy;
            let dist = (dx * dx + dy * dy).sqrt().max(1.0);
            let dir_x = dx / dist;
            let dir_y = dy / dist;
            // Dramatic explosive overshoot arc before snapping cleanly onto home coord!
            let boost = 3.0 + rng.random() * 6.5;
            let launch_delay = (dist / 90.0).min(0.16) + rng.random() * 0.08;
            shards.push(LogoShard {
                launch_delay,
                arc_x: dir_x * boost + (rng.random() - 0.5) * 3.0,
                arc_y: dir_y * boost * 0.6 + (rng.random() - 0.5) * 2.5,
                hot_rgb: hot_palette[i % hot_palette.len()],
            });
        }

        // Precompute explosion debris & shockwave sparks
        let mut blast = Vec::with_capacity(72);
        let spark_syms = ["*", "+", "X", "▓", "░", "'", "◆"];
        for i in 0..72usize {
            let ang = (i as f64 / 72.0) * 2.0 * PI + (rng.random() - 0.5) * 0.14;
            let spd = 14.0 + rng.random() * 28.0;
            blast.push(BlastParticle {
                vx: ang.cos() * spd * 1.65,
                vy: ang.sin() * spd * 0.85,
                rgb: hot_palette[i % hot_palette.len()],
                sym: spark_syms[i % spark_syms.len()],
            });
        }

        // Timeline:
        // When `show_duel` fits (~9.35 seconds total):
        //   0.00s .. 6.00s: intense 6-second stickman sword duel!
        //   6.00s .. 6.32s: brutal center slam & blinding shockwave freeze!
        //   6.32s .. 7.90s: logo explodes outward from impact and snaps cleanly into place!
        //   7.90s .. 9.35s: crisp intact final logo hold
        // When the canvas is too small for the duel arena, launch straight into the explosion.
        if !show_duel && !shards.is_empty() {
            let min_delay = shards
                .iter()
                .map(|s| s.launch_delay)
                .fold(f64::INFINITY, f64::min);
            for s in &mut shards {
                s.launch_delay = (s.launch_delay - min_delay).max(0.0);
            }
        }
        let (slam_sec, impact_end_sec, settle_sec, total_sec) = if show_duel {
            (6.00, 6.32, 7.90, 9.35)
        } else {
            (0.0, 0.0, 1.55, 2.75)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_duel { 620 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        DuelPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            shards,
            blast,
            show_duel,
            cx,
            cy,
            ground_y,
            arena_half_w,
            fps,
            slam_sec,
            impact_end_sec,
            settle_sec,
            total_frames,
            pool_len,
            text_state: vec![None; n],
            overlay: vec![blank; pool_len],
            prev_overlay: vec![blank; pool_len],
            frame: 0,
        }
    }

    pub fn overlay_count(&self) -> usize {
        self.pool_len
    }

    /// Choreographed 6-second stickman fight state:
    /// returns (left_x, left_y, left_pose, right_x, right_y, right_pose, clash_intensity, clash_x, clash_y)
    fn choreography(&self, t: f64) -> (f64, f64, FighterPose, f64, f64, FighterPose, f64, f64, f64) {
        let g = (self.ground_y + 1) as f64;
        let w = self.arena_half_w;
        let cx = self.cx;

        if t < 0.65 {
            // Sprint into the arena from opposite edges!
            let u = (t / 0.65).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powi(2);
            let lx = cx - w * (1.2 - 0.65 * ease);
            let rx = cx + w * (1.2 - 0.65 * ease);
            let step = ((t * 14.0) as usize) % 2;
            let pose = if u < 0.85 { FighterPose::Run(step) } else { FighterPose::Guard };
            (lx, g, pose, rx, g, pose, 0.0, cx, g + 3.0)
        } else if t < 1.95 {
            // Exchange 1: rapid dash-in & triple sword clash!
            let u = (t - 0.65) / 1.30;
            if u < 0.22 {
                let p = u / 0.22;
                let lx = cx - w * 0.55 + (w * 0.55 - 4.0) * p;
                let rx = cx + w * 0.55 - (w * 0.55 - 4.0) * p;
                (lx, g, FighterPose::Run(0), rx, g, FighterPose::Run(1), 0.0, cx, g + 3.0)
            } else if u < 0.78 {
                let c = ((u - 0.22) * 14.0).floor() as usize;
                let recoil = ((u - 0.22) * 28.0).sin() * 1.4;
                let (lp, rp) = match c % 3 {
                    0 => (FighterPose::SlashHigh, FighterPose::Parry),
                    1 => (FighterPose::Parry, FighterPose::SlashLow),
                    _ => (FighterPose::SlashLow, FighterPose::SlashHigh),
                };
                let spark = (((u - 0.22) * 30.0).sin().abs()).powf(0.6);
                (cx - 4.0 + recoil, g, lp, cx + 4.0 - recoil, g, rp, spark, cx, g + 3.0)
            } else {
                // Backflip separation
                let p = (u - 0.78) / 0.22;
                let jump = (p * PI).sin() * 4.5;
                let lx = cx - 4.0 - p * (w * 0.55);
                let rx = cx + 4.0 + p * (w * 0.55);
                (lx, g + jump, FighterPose::JumpSlash, rx, g + jump, FighterPose::JumpSlash, 0.0, cx, g + 3.0)
            }
        } else if t < 3.45 {
            // Exchange 2: high-flying aerial clash right over center!
            let u = (t - 1.95) / 1.50;
            if u < 0.45 {
                let p = u / 0.45;
                let arc = (p * PI).sin() * 7.0;
                let lx = cx - w * 0.65 + (w * 0.65 - 3.5) * p;
                let rx = cx + w * 0.65 - (w * 0.65 - 3.5) * p;
                let clash = if p > 0.72 { 1.0 } else { 0.0 };
                (
                    lx,
                    g + arc,
                    FighterPose::JumpSlash,
                    rx,
                    g + arc * 0.85,
                    FighterPose::Parry,
                    clash,
                    cx,
                    g + arc + 2.0,
                )
            } else if u < 0.75 {
                // Mid-air deadlock clash & dramatic drop!
                let p = (u - 0.45) / 0.30;
                let h = (1.0 - p) * 5.0;
                let jitter = (p * 32.0).sin() * 1.0;
                (
                    cx - 3.5 + jitter,
                    g + h,
                    FighterPose::SlashHigh,
                    cx + 3.5 - jitter,
                    g + h,
                    FighterPose::SlashHigh,
                    0.95,
                    cx,
                    g + h + 3.0,
                )
            } else {
                // Counter-dash cross-up: they swap sides briefly and dash back!
                let p = (u - 0.75) / 0.25;
                let lx = cx - 3.5 - p * (w * 0.48);
                let rx = cx + 3.5 + p * (w * 0.48);
                (lx, g, FighterPose::Run(1), rx, g, FighterPose::Run(0), 0.2, cx, g + 3.0)
            }
        } else if t < 4.85 {
            // Exchange 3: blazing high-speed combo barrage moving across the arena!
            let u = (t - 3.45) / 1.40;
            let drift = (u * 2.0 * PI).sin() * (w * 0.28);
            let mid = cx + drift;
            let hop = (u * 4.0 * PI).sin().abs() * 3.0;
            let step = (u * 12.0).floor() as usize;
            let (lp, rp) = match step % 4 {
                0 => (FighterPose::SlashHigh, FighterPose::Parry),
                1 => (FighterPose::JumpSlash, FighterPose::SlashHigh),
                2 => (FighterPose::Parry, FighterPose::SlashLow),
                _ => (FighterPose::SlashLow, FighterPose::JumpSlash),
            };
            let spark = 0.75 + 0.25 * (u * 40.0).sin().abs();
            (
                mid - 3.5,
                g + if step % 2 == 0 { hop } else { 0.0 },
                lp,
                mid + 3.5,
                g + if step % 2 == 1 { hop } else { 0.0 },
                rp,
                spark,
                mid,
                g + hop * 0.5 + 3.0,
            )
        } else if t < 5.55 {
            // Dramatic recoil to opposite sides & glowing aura charge-up!
            let u = (t - 4.85) / 0.70;
            let leap = (u / 0.35).min(1.0);
            let jump = if u < 0.35 { (leap * PI).sin() * 4.0 } else { 0.0 };
            let dist = 4.0 + (w * 0.92 - 4.0) * (1.0 - (1.0 - leap).powi(2));
            let pose = if u < 0.35 { FighterPose::JumpSlash } else { FighterPose::Charge };
            (cx - dist, g + jump, pose, cx + dist, g + jump, pose, 0.0, cx, g + 3.0)
        } else {
            // FINAL FULL-SPEED CHARGE INTO THE HARD CENTER SLAM!
            let u = ((t - 5.55) / (self.slam_sec - 5.55).max(0.1)).clamp(0.0, 1.0);
            let accel = u.powf(2.2);
            let dist = (w * 0.92) * (1.0 - accel) + 1.2 * accel;
            let lift = (u * PI).sin() * 2.5;
            (
                cx - dist,
                g + lift,
                FighterPose::DashSlam,
                cx + dist,
                g + lift,
                FighterPose::DashSlam,
                if u > 0.92 { 1.0 } else { 0.0 },
                cx,
                g + lift + 3.0,
            )
        }
    }

    /// Draw an expressive articulated stickman + glowing sword into the frame map.
    fn draw_stickman(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        x: i64,
        y: i64,
        facing_right: bool,
        pose: FighterPose,
        body_rgb: [u8; 3],
        blade_rgb: [u8; 3],
        aura_t: f64,
    ) {
        let dir: i64 = if facing_right { 1 } else { -1 };
        let mut put = |dx: i64, dy: i64, sym: &'static str, rgb: [u8; 3]| {
            let c = Coord::new(x + dx, y + dy);
            if self.canvas.coord_is_in_canvas(c) {
                map.insert(c, (sym, rgb));
            }
        };

        let head_rgb = lerp_rgb(body_rgb, [255, 255, 255], 0.32);

        // Head & headband trail
        let (head_dx, torso_sym) = match pose {
            FighterPose::DashSlam => (dir * 2, if facing_right { "/" } else { "\\" }),
            FighterPose::Charge => (dir, if facing_right { "/" } else { "\\" }),
            FighterPose::Run(_) => (dir, if facing_right { "/" } else { "\\" }),
            FighterPose::SlashHigh | FighterPose::SlashLow => (dir, "|"),
            _ => (0, "|"),
        };
        put(head_dx, 4, "O", head_rgb);
        put(head_dx - dir, 4, "~", blade_rgb); // fluttering anime martial headband!

        // Torso
        put(0, 3, torso_sym, body_rgb);
        put(0, 2, "|", body_rgb);

        // Legs
        match pose {
            FighterPose::Guard | FighterPose::Parry => {
                put(-1, 1, "/", body_rgb);
                put(1, 1, "\\", body_rgb);
                put(-2, 0, "/", body_rgb);
                put(2, 0, "\\", body_rgb);
            }
            FighterPose::Run(step) => {
                if step % 2 == 0 {
                    put(-1, 1, "/", body_rgb);
                    put(1, 1, "\\", body_rgb);
                    put(-2, 0, "-", body_rgb);
                    put(2, 0, "\\", body_rgb);
                } else {
                    put(0, 1, "|", body_rgb);
                    put(1, 1, "/", body_rgb);
                    put(-1, 0, "/", body_rgb);
                    put(1, 0, "|", body_rgb);
                }
            }
            FighterPose::JumpSlash => {
                put(-dir, 1, "<", body_rgb);
                put(dir, 1, ">", body_rgb);
                put(-dir * 2, 0, "/", body_rgb);
            }
            FighterPose::Charge => {
                put(-1, 1, "/", body_rgb);
                put(1, 1, "\\", body_rgb);
                put(-2, 0, "▄", body_rgb);
                put(2, 0, "▄", body_rgb);
            }
            FighterPose::DashSlam => {
                put(-dir, 1, if facing_right { "/" } else { "\\" }, body_rgb);
                put(-dir * 2, 1, "=", blade_rgb);
                put(-dir * 3, 2, "=", scale_rgb(blade_rgb, 0.7));
                put(-dir * 4, 3, "-", scale_rgb(blade_rgb, 0.45));
            }
            FighterPose::SlashHigh | FighterPose::SlashLow => {
                put(-dir, 1, if facing_right { "/" } else { "\\" }, body_rgb);
                put(dir, 1, if facing_right { "\\" } else { "/" }, body_rgb);
                put(-dir * 2, 0, if facing_right { "/" } else { "\\" }, body_rgb);
                put(dir * 2, 0, "|", body_rgb);
            }
        }

        // Arms & glowing katana blade + slash trail!
        let tip_rgb = lerp_rgb(blade_rgb, [255, 255, 255], 0.65);
        match pose {
            FighterPose::Guard => {
                put(-dir, 3, if facing_right { "/" } else { "\\" }, body_rgb);
                put(dir, 3, "-", body_rgb);
                put(dir * 2, 3, if facing_right { "/" } else { "\\" }, blade_rgb);
                put(dir * 3, 4, if facing_right { "/" } else { "\\" }, blade_rgb);
                put(dir * 4, 5, if facing_right { "/" } else { "\\" }, tip_rgb);
            }
            FighterPose::Run(_) => {
                put(-dir, 3, "-", body_rgb);
                put(dir, 3, "-", body_rgb);
                put(-dir * 2, 3, "=", blade_rgb);
                put(-dir * 3, 4, if facing_right { "\\" } else { "/" }, tip_rgb);
            }
            FighterPose::SlashHigh => {
                put(dir, 3, "-", body_rgb);
                put(dir * 2, 3, "=", blade_rgb);
                put(dir * 3, 3, "=", blade_rgb);
                put(dir * 4, 3, if facing_right { ">" } else { "<" }, tip_rgb);
                // Glowing slash arc trail
                put(dir * 3, 4, if facing_right { ")" } else { "(" }, scale_rgb(blade_rgb, 0.6));
                put(dir * 2, 5, if facing_right { "\\" } else { "/" }, scale_rgb(blade_rgb, 0.35));
            }
            FighterPose::SlashLow => {
                put(dir, 2, "-", body_rgb);
                put(dir * 2, 2, "=", blade_rgb);
                put(dir * 3, 2, "=", blade_rgb);
                put(dir * 4, 2, if facing_right { ">" } else { "<" }, tip_rgb);
                put(dir * 3, 1, if facing_right { "/" } else { "\\" }, scale_rgb(blade_rgb, 0.55));
            }
            FighterPose::Parry => {
                put(dir, 3, "|", body_rgb);
                put(dir * 2, 4, "|", tip_rgb);
                put(dir * 2, 3, "|", blade_rgb);
                put(dir * 2, 2, "|", blade_rgb);
                put(dir * 2, 1, "|", scale_rgb(blade_rgb, 0.75));
            }
            FighterPose::JumpSlash => {
                put(dir, 3, "-", body_rgb);
                put(dir * 2, 4, if facing_right { "/" } else { "\\" }, blade_rgb);
                put(dir * 3, 3, if facing_right { "\\" } else { "/" }, tip_rgb);
                put(dir * 3, 2, if facing_right { ")" } else { "(" }, scale_rgb(blade_rgb, 0.6));
            }
            FighterPose::Charge => {
                put(-dir, 3, "-", body_rgb);
                put(dir, 3, "=", blade_rgb);
                put(dir * 2, 3, "=", tip_rgb);
                // Pulsing charge aura around fighter!
                let pulse = (aura_t * 18.0).sin().abs();
                let aura_c = scale_rgb(blade_rgb, 0.45 + 0.55 * pulse);
                put(-2, 3, "+", aura_c);
                put(2, 3, "+", aura_c);
                put(0, 5, "*", aura_c);
                put(-1, 5, "'", aura_c);
                put(1, 5, "'", aura_c);
            }
            FighterPose::DashSlam => {
                put(dir, 3, "=", blade_rgb);
                put(dir * 2, 3, "=", blade_rgb);
                put(dir * 3, 3, "=", tip_rgb);
                put(dir * 4, 3, if facing_right { ">" } else { "<" }, [255, 255, 255]);
            }
        }
    }

    pub fn step(&mut self) -> Option<DuelFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;
        let t = f as f64 / self.fps;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let mut text_actions = Vec::new();
        let mut fx_map: HashMap<Coord, (&'static str, [u8; 3])> = HashMap::new();

        let left_body = [72, 204, 255];
        let left_blade = [172, 246, 255];
        let right_body = [255, 86, 98];
        let right_blade = [255, 212, 92];

        if t < self.slam_sec {
            // Keep logo hidden during the 6-second sword duel.
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }

            if self.show_duel {
                // Draw crisp subtle duel arena floor
                let floor_l = (self.cx - self.arena_half_w - 6.0).round() as i64;
                let floor_r = (self.cx + self.arena_half_w + 6.0).round() as i64;
                for col in floor_l.max(self.canvas.left)..=floor_r.min(self.canvas.right) {
                    let edge_fade = 1.0 - ((col as f64 - self.cx).abs() / (self.arena_half_w + 7.0)).powi(2);
                    fx_map.insert(
                        Coord::new(col, self.ground_y),
                        ("═", scale_rgb([92, 102, 134], edge_fade.max(0.15))),
                    );
                }

                let (lx, ly, lp, rx, ry, rp, clash, cl_x, cl_y) = self.choreography(t);
                self.draw_stickman(
                    &mut fx_map,
                    lx.round() as i64,
                    ly.round() as i64,
                    true,
                    lp,
                    left_body,
                    left_blade,
                    t,
                );
                self.draw_stickman(
                    &mut fx_map,
                    rx.round() as i64,
                    ry.round() as i64,
                    false,
                    rp,
                    right_body,
                    right_blade,
                    t,
                );

                // Flying sword-clash sparks!
                if clash > 0.25 {
                    let bx = cl_x.round() as i64;
                    let by = cl_y.round() as i64;
                    let core = Coord::new(bx, by);
                    if self.canvas.coord_is_in_canvas(core) {
                        fx_map.insert(core, ("X", [255, 255, 240]));
                    }
                    let spark_offsets: [(i64, i64, &'static str); 8] = [
                        (-2, 1, "*"),
                        (2, 1, "*"),
                        (-1, 2, "+"),
                        (1, 2, "+"),
                        (-3, 0, "-"),
                        (3, 0, "-"),
                        (0, -1, "'"),
                        (0, 2, "|"),
                    ];
                    for (si, &(dx, dy, sym)) in spark_offsets.iter().enumerate() {
                        if (f + si) % 2 == 0 {
                            let sc = Coord::new(bx + dx, by + dy);
                            if self.canvas.coord_is_in_canvas(sc) {
                                let c = if si % 2 == 0 { [255, 234, 128] } else { [255, 168, 72] };
                                fx_map.insert(sc, (sym, scale_rgb(c, clash)));
                            }
                        }
                    }
                }
            }
        } else if t < self.impact_end_sec {
            // HARD SLAM IMPACT FREEZE & BLINDING COLLISION CORE!
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }

            if self.show_duel {
                let u = ((t - self.slam_sec) / (self.impact_end_sec - self.slam_sec).max(0.05))
                    .clamp(0.0, 1.0);
                // Violent screen-shake jitter on impact!
                let shake_x = if f % 2 == 0 { 1 } else { -1 };
                let shake_y = if (f / 2) % 2 == 0 { 1 } else { -1 };
                let icx = self.cx.round() as i64 + shake_x;
                let icy = self.cy.round() as i64 + shake_y;

                // Expanding white-hot core + electric shockwave ring!
                let r = 1.5 + u * 11.0;
                for deg in 0..36 {
                    let a = (deg as f64 / 36.0) * 2.0 * PI;
                    let rx = (icx as f64 + a.cos() * r * 1.9).round() as i64;
                    let ry = (icy as f64 + a.sin() * r * 0.85).round() as i64;
                    let c = Coord::new(rx, ry);
                    if self.canvas.coord_is_in_canvas(c) {
                        let ring_c = if deg % 2 == 0 { [255, 255, 255] } else { [255, 212, 92] };
                        fx_map.insert(c, (if u < 0.5 { "█" } else { "▓" }, ring_c));
                    }
                }
                // Blinding impact cross-flare at center
                for d in -4..=4 {
                    let h = Coord::new(icx + d * 2, icy);
                    let v = Coord::new(icx, icy + d);
                    if self.canvas.coord_is_in_canvas(h) {
                        fx_map.insert(h, ("█", [255, 255, 255]));
                    }
                    if self.canvas.coord_is_in_canvas(v) {
                        fx_map.insert(v, ("█", [255, 248, 200]));
                    }
                }
            }
        } else if t < self.settle_sec {
            // EXPLOSION INTO THE LOGO!
            // Every character blasts outward from the slam center and snaps cleanly into home!
            let age = t - self.impact_end_sec;
            let dur = (self.settle_sec - self.impact_end_sec).max(0.2);

            for (idx, &home) in self.coords.iter().enumerate() {
                let sh = self.shards[idx];
                let local = ((age - sh.launch_delay) / (dur - sh.launch_delay).max(0.2)).clamp(0.0, 1.0);
                if (self.show_duel && local <= 0.0) || (!self.show_duel && age < sh.launch_delay) {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }

                // Explosive fast launch from center with overshoot arc, settling cleanly onto home!
                let ease = 1.0 - (1.0 - local).powf(3.2);
                let arc_env = (local * PI).sin() * (1.0 - local);
                let cur_x = self.cx + (home.column as f64 - self.cx) * ease + sh.arc_x * arc_env;
                let cur_y = self.cy + (home.row as f64 - self.cy) * ease + sh.arc_y * arc_env;
                let coord = Coord::new(
                    (cur_x.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (cur_y.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );

                // Blazing white -> fiery cyan/gold -> final logo color
                let heat = (1.0 - local).powf(1.6);
                let mid_rgb = lerp_rgb(self.final_rgb[idx], sh.hot_rgb, (heat * 1.4).min(1.0));
                let lit_rgb = lerp_rgb(mid_rgb, [255, 255, 255], (heat * heat * 0.9).min(1.0));
                let col_c = rgb_color(lit_rgb);
                let target = Some((coord, Some(col_c)));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::PlaceColor(idx, coord, col_c));
                }
            }

            // Flying explosion sparks & fading radial blast wave
            if self.show_duel {
                let blast_fade = (1.0 - (age / (dur * 0.85)).clamp(0.0, 1.0)).powf(1.4);
                if blast_fade > 0.04 {
                    for bp in &self.blast {
                        let px = (self.cx + bp.vx * age).round() as i64;
                        let py = (self.cy + bp.vy * age).round() as i64;
                        let c = Coord::new(px, py);
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, (bp.sym, scale_rgb(bp.rgb, blast_fade)));
                        }
                    }
                }
            }
        } else {
            // Crisp final intact logo hold!
            for (idx, &home) in self.coords.iter().enumerate() {
                let target = Some((home, None));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx, home));
                }
            }
        }

        let mut sorted: Vec<(Coord, (&'static str, [u8; 3]))> = fx_map.into_iter().collect();
        sorted.sort_by_key(|&(c, _)| (c.row, c.column));
        for (i, (coord, (sym, rgb))) in sorted.into_iter().take(self.pool_len).enumerate() {
            self.overlay[i] = OverlayCell {
                coord,
                sym,
                fg: rgb_color(rgb),
                visible: true,
            };
        }

        let mut overlay_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .overlay
            .iter()
            .zip(self.prev_overlay.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                overlay_updates.push((i, cur));
            }
        }

        Some(DuelFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Duel {
    config: DuelConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<DuelPlan>,
}

impl Duel {
    pub fn new(config: DuelConfig) -> Self {
        Duel {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Duel {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Duel {
    fn build(&mut self, ctx: &mut EngineCtx) -> Result<(), EngineError> {
        let final_gradient = Gradient::new(
            &self.config.final_gradient_stops,
            &self.config.final_gradient_steps,
            false,
            false,
        )
        .map_err(EngineError::Other)?;
        let final_gradient_mapping = final_gradient
            .build_coordinate_color_mapping(
                ctx.terminal.canvas.text_bottom,
                ctx.terminal.canvas.text_top,
                ctx.terminal.canvas.text_left,
                ctx.terminal.canvas.text_right,
                self.config.final_gradient_direction,
            )
            .map_err(EngineError::Other)?;

        let dynamic = ctx.terminal.config.existing_color_handling == ExistingColorHandling::Dynamic;
        let characters = ctx.terminal.get_characters(
            &mut ctx.rng,
            CharacterFilter::default(),
            CharacterSort::TopToBottomLeftToRight,
        );

        self.chars.clear();
        let mut coords = Vec::with_capacity(characters.len());
        let mut final_colors = Vec::with_capacity(characters.len());

        for id in characters {
            let (input_fg, input_bg, input_coord) = {
                let ch = &ctx.terminal.arena[id.0 as usize];
                (
                    ch.animation.input_fg_color,
                    ch.animation.input_bg_color,
                    ch.input_coord,
                )
            };
            let colors = if dynamic {
                ColorPair::new(input_fg, input_bg)
            } else {
                ColorPair::new(
                    Some(
                        *final_gradient_mapping
                            .get(&input_coord)
                            .expect("gradient mapping fg"),
                    ),
                    None,
                )
            };
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = DuelPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

        self.overlay_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.overlay_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let df = self.plan.as_mut()?.step()?;

        for act in df.text_actions {
            match act {
                TextAction::Hide(idx) => {
                    let (id, _) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, false);
                }
                TextAction::PlaceColor(idx, coord, color) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    ch.motion.current_coord = coord;
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation.set_appearance(
                        &sym,
                        uses_pre,
                        Some(&sym),
                        Some(ColorPair::new(Some(color), normal.bg_color)),
                    );
                }
                TextAction::RestoreFinal(idx, home) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    ch.motion.current_coord = home;
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                }
            }
        }

        for (i, cell) in df.overlay_updates {
            let id = self.overlay_ids[i];
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.motion.current_coord = cell.coord;
                ch.animation.set_appearance(
                    cell.sym,
                    false,
                    Some(cell.sym),
                    Some(ColorPair::new(Some(cell.fg), None)),
                );
            }
            ctx.terminal.set_character_visibility(id, cell.visible);
        }

        Some(ctx.terminal.get_formatted_output_string())
    }
}
