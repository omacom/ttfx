//! Robot effect: an articulated overhead gantry robot arm glides along a steel
//! rail, extends its hydraulic piston and welding claw to fabricate each letter
//! from a blueprint schematic with flying welding sparks and a live robotic
//! telemetry HUD, then performs a cyan diagnostic laser scan across the result.

use std::collections::{HashMap, VecDeque};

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
pub struct RobotConfig {
    /// Colors for the finished metallic-cybernetic text gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#e2e8f0", "#38bdf8", "#06b6d4"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "vertical", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Dim blueprint schematic tint before each letter is fabricated.
    #[arg(long = "blueprint-color", default_value = "#12424a", value_parser = parse_color)]
    pub blueprint_color: Color,

    /// Industrial safety-amber accent color for robotic joints and weld sparks.
    #[arg(long = "accent-color", default_value = "#f59e0b", value_parser = parse_color)]
    pub accent_color: Color,

    /// Cybernetic cyan accent color for scanner laser and telemetry HUD.
    #[arg(long = "laser-color", default_value = "#22d3ee", value_parser = parse_color)]
    pub laser_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextUpdate {
    SetColor(usize, Color),
    RestoreFinal(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RobotCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct RobotFrame {
    pub text_updates: Vec<TextUpdate>,
    pub overlay_updates: Vec<(usize, RobotCell)>,
}

const RAIL_POOL: usize = 160; // overhead gantry track + mounting struts (layer 1)
const ARM_POOL: usize = 96; // sliding servo carriage + telescoping articulated piston + claw (layer 3)
const SPARK_POOL: usize = 36; // electric welding sparks (layer 4)
const SCAN_POOL: usize = 48; // diagnostic laser scan beam (layer 4)
const HUD_POOL: usize = 72; // live robotic telemetry bar at bottom (layer 2)
pub(crate) const OVERLAY_COUNT: usize = RAIL_POOL + ARM_POOL + SPARK_POOL + SCAN_POOL + HUD_POOL;

pub(crate) fn overlay_layer(i: usize) -> i64 {
    if i < RAIL_POOL {
        1
    } else if i < RAIL_POOL + ARM_POOL {
        3
    } else if i < RAIL_POOL + ARM_POOL + SPARK_POOL + SCAN_POOL {
        4
    } else {
        2
    }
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
        [34, 211, 238]
    }
}

fn lerp_rgb_arr(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

fn ease_in_out_quad(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        2.0 * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
    }
}

/// Group characters into connected mechanical modules (letters left-to-right).
fn build_modules(coords: &[Coord]) -> Vec<Vec<usize>> {
    let n = coords.len();
    if n == 0 {
        return Vec::new();
    }
    let mut by_coord: HashMap<Coord, usize> = HashMap::with_capacity(n);
    for (i, &c) in coords.iter().enumerate() {
        by_coord.insert(c, i);
    }

    let mut visited = vec![false; n];
    let mut comps: Vec<Vec<usize>> = Vec::new();
    let mut queue = VecDeque::new();

    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut comp = Vec::new();
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            let cu = coords[u];
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nb = Coord::new(cu.column + dx, cu.row + dy);
                    if let Some(&v) = by_coord.get(&nb) {
                        if !visited[v] {
                            visited[v] = true;
                            queue.push_back(v);
                        }
                    }
                }
            }
        }
        comps.push(comp);
    }

    comps.sort_by_key(|comp| {
        let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
        let sum_c: i64 = comp.iter().map(|&i| coords[i].column).sum();
        (min_c, sum_c / comp.len().max(1) as i64)
    });

    comps
}

/// Static ASCII single-character slices for zero-allocation HUD rendering.
fn ascii_str(b: u8) -> &'static str {
    const TABLE: [&str; 95] = [
        " ", "!", "\"", "#", "$", "%", "&", "'", "(", ")", "*", "+", ",", "-", ".", "/",
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", ":", ";", "<", "=", ">", "?",
        "@", "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O",
        "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "[", "\\", "]", "^", "_",
        "`", "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o",
        "p", "q", "r", "s", "t", "u", "v", "w", "x", "y", "z", "{", "|", "}", "~",
    ];
    if (32..=126).contains(&b) {
        TABLE[(b - 32) as usize]
    } else {
        " "
    }
}

struct BuildModule {
    members: Vec<usize>,
    min_col: i64,
    max_col: i64,
    min_row: i64,
    max_row: i64,
    center_x: f64,
    seek_start: usize,
    weld_start: usize,
    weld_end: usize,
}

struct WeldSpark {
    active: bool,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    age: usize,
    max_age: usize,
    sym: &'static str,
    is_cyan: bool,
}

pub(crate) struct RobotPlan {
    coords: Vec<Coord>,
    modules: Vec<BuildModule>,
    final_rgb: Vec<[u8; 3]>,
    blueprint_rgb: [u8; 3],
    accent_rgb: [u8; 3],
    laser_rgb: [u8; 3],
    rail_y: i64,
    hud_y: i64,
    show_rail: bool,
    show_hud: bool,
    entry_x: f64,
    exit_x: f64,
    retract_start: usize,
    retract_end: usize,
    scan_start: usize,
    scan_end: usize,
    hud_off_frame: usize,
    total_frames: usize,
    fps: f64,
    char_welded_at: Vec<Option<usize>>,
    text_rendered: Vec<Option<Color>>,
    overlay: Vec<RobotCell>,
    prev_overlay: Vec<RobotCell>,
    sparks: Vec<WeldSpark>,
    rng_stream: Vec<f64>,
    rng_cursor: usize,
    frame: usize,
}

impl RobotPlan {
    pub fn build(
        config: &RobotConfig,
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
        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let raw_modules = build_modules(coords);
        let num_mods = raw_modules.len().max(1);

        let rail_y = (canvas.text_top + 6)
            .min(canvas.top - 1)
            .max(canvas.text_top + 2)
            .min(canvas.top);
        let show_rail = rail_y > canvas.text_top && canvas.height >= canvas.text_height + 4;
        let hud_y = (canvas.text_bottom - 3).max(canvas.bottom + 1);
        let show_hud = hud_y < canvas.text_bottom && canvas.width >= 38;

        let entry_frames = unit(0.45);
        let seek_frames = unit(0.18);
        let total_weld_secs = (2.4 + num_mods as f64 * 0.34).clamp(2.4, 4.4);
        let per_mod_weld = ((total_weld_secs * fps / num_mods as f64).round() as usize).max(unit(0.28));

        let mut modules = Vec::with_capacity(raw_modules.len());
        let mut cursor = entry_frames;
        for (i, members) in raw_modules.into_iter().enumerate() {
            let min_col = members.iter().map(|&idx| coords[idx].column).min().unwrap_or(canvas.text_left);
            let max_col = members.iter().map(|&idx| coords[idx].column).max().unwrap_or(canvas.text_right);
            let min_row = members.iter().map(|&idx| coords[idx].row).min().unwrap_or(canvas.text_bottom);
            let max_row = members.iter().map(|&idx| coords[idx].row).max().unwrap_or(canvas.text_top);
            let center_x = (min_col + max_col) as f64 * 0.5;
            let seek_start = if i == 0 { 0 } else { cursor };
            let weld_start = if i == 0 { entry_frames } else { seek_start + seek_frames };
            let weld_end = weld_start + per_mod_weld;
            modules.push(BuildModule {
                members,
                min_col,
                max_col,
                min_row,
                max_row,
                center_x,
                seek_start,
                weld_start,
                weld_end,
            });
            cursor = weld_end;
        }

        let retract_start = modules.last().map(|m| m.weld_end).unwrap_or(entry_frames);
        let retract_end = retract_start + unit(0.55);
        let scan_start = retract_end + unit(0.08);
        let scan_end = scan_start + unit(0.95);
        let hud_off_frame = scan_end + unit(0.45);
        let total_frames = hud_off_frame + unit(0.95);

        let entry_x = (canvas.left - 4) as f64;
        let exit_x = (canvas.right + 6) as f64;

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([56, 189, 248])
            })
            .collect();

        let mut rng_stream = Vec::with_capacity(1024);
        for _ in 0..1024 {
            rng_stream.push(rng.random());
        }

        let sparks = (0..SPARK_POOL)
            .map(|_| WeldSpark {
                active: false,
                x: 0.0,
                y: 0.0,
                vx: 0.0,
                vy: 0.0,
                age: 0,
                max_age: 1,
                sym: "*",
                is_cyan: false,
            })
            .collect();

        let blank = RobotCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.laser_color,
            visible: false,
        };

        RobotPlan {
            coords: coords.to_vec(),
            modules,
            final_rgb,
            blueprint_rgb: color_rgb(&config.blueprint_color),
            accent_rgb: color_rgb(&config.accent_color),
            laser_rgb: color_rgb(&config.laser_color),
            rail_y,
            hud_y,
            show_rail,
            show_hud,
            entry_x,
            exit_x,
            retract_start,
            retract_end,
            scan_start,
            scan_end,
            hud_off_frame,
            total_frames,
            fps,
            char_welded_at: vec![None; n],
            text_rendered: vec![Some(config.blueprint_color); n],
            overlay: vec![blank; OVERLAY_COUNT],
            prev_overlay: vec![blank; OVERLAY_COUNT],
            sparks,
            rng_stream,
            rng_cursor: 0,
            frame: 0,
        }
    }

    fn next_rand(&mut self) -> f64 {
        let v = self.rng_stream[self.rng_cursor % self.rng_stream.len()];
        self.rng_cursor = self.rng_cursor.wrapping_add(1);
        v
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<RobotFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;
        let t_sec = f as f64 / self.fps;
        let dt = 1.0 / self.fps;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let steel_hi = [215u8, 224, 236];
        let steel_mid = [142u8, 156, 174];
        let steel_dark = [76u8, 88, 106];
        let led_green = [52u8, 211, 153];
        let white_hot = [255u8, 252, 240];

        // 1. Determine current servo carriage X, articulated welding head (head_x, head_y), and active state.
        let mut carriage_x = self.entry_x;
        let mut head_x = self.entry_x;
        let mut head_y = (self.rail_y - 2) as f64;
        let mut arm_visible = false;
        let mut welding_now = false;
        let mut status_label = "IDLE";

        if f < self.retract_start && !self.modules.is_empty() {
            arm_visible = true;
            for (mi, m) in self.modules.iter().enumerate() {
                if f >= m.seek_start && f < m.weld_start {
                    let prev_x = if mi == 0 {
                        self.entry_x
                    } else {
                        self.modules[mi - 1].center_x
                    };
                    let t = ease_in_out_quad(
                        (f - m.seek_start) as f64 / (m.weld_start - m.seek_start).max(1) as f64,
                    );
                    carriage_x = prev_x + (m.center_x - prev_x) * t;
                    head_x = carriage_x;
                    // Arm retracts slightly during horizontal traverse, then lowers toward letter bottom.
                    let park_y = (self.rail_y - 2).max(m.max_row + 1) as f64;
                    let target_y = (m.min_row + 1) as f64;
                    head_y = park_y + (target_y - park_y) * (t * t);
                    status_label = if mi == 0 { "INIT" } else { "SEEK" };
                    break;
                } else if f >= m.weld_start && f < m.weld_end {
                    let p = (f - m.weld_start) as f64 / (m.weld_end - m.weld_start).max(1) as f64;
                    // Rapid mechanical back-and-forth weld weave across the letter's width as it builds bottom-up!
                    let half_w = ((m.max_col - m.min_col) as f64 * 0.5).max(0.5);
                    let weave = (p * std::f64::consts::TAU * 3.5).sin();
                    carriage_x = m.center_x + weave * (half_w * 0.35);
                    head_x = m.center_x + weave * half_w;
                    let h = (m.max_row - m.min_row) as f64;
                    head_y = m.min_row as f64 + p * h;
                    welding_now = true;
                    status_label = "WELDING";

                    // Mark characters at or below the active weld row as fabricated!
                    let build_row = head_y.floor() as i64;
                    for &idx in &m.members {
                        if self.char_welded_at[idx].is_none() && self.coords[idx].row <= build_row {
                            self.char_welded_at[idx] = Some(f);
                        }
                    }
                    break;
                }
            }
            // Ensure completed modules have every cell welded.
            for m in &self.modules {
                if f >= m.weld_end {
                    for &idx in &m.members {
                        if self.char_welded_at[idx].is_none() {
                            self.char_welded_at[idx] = Some(m.weld_end);
                        }
                    }
                }
            }
        } else if f < self.retract_end {
            // Ensure all modules are welded before retracting.
            for idx in 0..self.char_welded_at.len() {
                if self.char_welded_at[idx].is_none() {
                    self.char_welded_at[idx] = Some(self.retract_start);
                }
            }
            arm_visible = true;
            status_label = "RETRACT";
            let last_x = self.modules.last().map(|m| m.center_x).unwrap_or(canvas.text_center_column as f64);
            let last_y = self.modules.last().map(|m| m.max_row as f64).unwrap_or(canvas.text_top as f64);
            let t = ease_in_out_quad(
                (f - self.retract_start) as f64 / (self.retract_end - self.retract_start).max(1) as f64,
            );
            carriage_x = last_x + (self.exit_x - last_x) * t;
            head_x = carriage_x;
            head_y = last_y + ((self.rail_y - 2) as f64 - last_y) * (t * 2.0).min(1.0);
        } else if f < self.scan_end {
            status_label = "SCANNING";
        } else {
            status_label = "COMPLETE";
        }

        // 2. Render overhead steel gantry rail (fades cleanly off with HUD before final hold).
        if self.show_rail && f < self.hud_off_frame {
            let mut r_idx = 0usize;
            let rail_fade = if f > self.scan_end {
                1.0 - (f - self.scan_end) as f64 / (self.hud_off_frame - self.scan_end).max(1) as f64
            } else {
                1.0
            };
            let rail_rgb = lerp_rgb_arr([0, 0, 0], steel_dark, rail_fade);
            let strut_rgb = lerp_rgb_arr([0, 0, 0], steel_mid, rail_fade);
            let r_left = (canvas.text_left - 6).max(canvas.left);
            let r_right = (canvas.text_right + 6).min(canvas.right);
            for col in r_left..=r_right {
                if r_idx >= RAIL_POOL {
                    break;
                }
                let is_bracket = col == r_left || col == r_right || (col - r_left) % 14 == 0;
                let sym = if col == r_left {
                    "╠"
                } else if col == r_right {
                    "╣"
                } else if is_bracket {
                    "╤"
                } else {
                    "═"
                };
                self.overlay[r_idx] = RobotCell {
                    coord: Coord::new(col, self.rail_y),
                    sym,
                    fg: rgb_color(if is_bracket { strut_rgb } else { rail_rgb }),
                    visible: rail_fade > 0.06,
                };
                r_idx += 1;
            }
        }

        // 3. Render articulated robotic gantry carriage + telescoping piston arm + welding claw!
        if arm_visible && self.show_rail {
            let mut a_idx = 0usize;
            let mut put_arm = |coord: Coord, sym: &'static str, rgb: [u8; 3]| {
                if a_idx < ARM_POOL && canvas.coord_is_in_canvas(coord) {
                    self.overlay[RAIL_POOL + a_idx] = RobotCell {
                        coord,
                        sym,
                        fg: rgb_color(rgb),
                        visible: true,
                    };
                    a_idx += 1;
                }
            };

            let cx = carriage_x.round() as i64;
            let hx = head_x.round() as i64;
            let hy = head_y.round().clamp(canvas.bottom as f64, (self.rail_y - 1) as f64) as i64;
            let led_blink = ((f / ((self.fps * 0.14).round().max(2.0) as usize)) % 2) == 0;
            let led_rgb = if welding_now {
                if led_blink { self.accent_rgb } else { white_hot }
            } else if led_blink {
                led_green
            } else {
                self.laser_rgb
            };

            // Sliding servo carriage mounted on rail_y & rail_y - 1:
            //   [═█═]   on rail_y
            //   ╚═╦═╝   on rail_y - 1
            put_arm(Coord::new(cx - 2, self.rail_y), "[", steel_mid);
            put_arm(Coord::new(cx - 1, self.rail_y), "■", led_rgb);
            put_arm(Coord::new(cx, self.rail_y), "█", steel_hi);
            put_arm(Coord::new(cx + 1, self.rail_y), "■", led_rgb);
            put_arm(Coord::new(cx + 2, self.rail_y), "]", steel_mid);

            let shoulder_y = (self.rail_y - 1).max(canvas.bottom);
            put_arm(Coord::new(cx - 2, shoulder_y), "╚", steel_dark);
            put_arm(Coord::new(cx - 1, shoulder_y), "═", steel_mid);
            put_arm(Coord::new(cx, shoulder_y), "╦", self.accent_rgb);
            put_arm(Coord::new(cx + 1, shoulder_y), "═", steel_mid);
            put_arm(Coord::new(cx + 2, shoulder_y), "╝", steel_dark);

            // Articulated 2-segment hydraulic arm from (cx, shoulder_y - 1) down to (hx, hy + 1)
            // with a safety-amber elbow joint midway!
            let top_arm_y = shoulder_y - 1;
            let elbow_y = ((top_arm_y + hy + 1) / 2).max(hy + 1).min(top_arm_y);

            // Upper piston segment (vertical from cx down to elbow_y)
            for row in (elbow_y + 1..=top_arm_y).rev() {
                let sym = if row == top_arm_y { "║" } else { "│" };
                put_arm(Coord::new(cx, row), sym, steel_hi);
            }

            // Horizontal elbow crossbar connecting cx to hx at elbow_y (articulated linkage!)
            if cx != hx && elbow_y > hy {
                let lo = cx.min(hx);
                let hi = cx.max(hx);
                for col in lo..=hi {
                    let sym = if col == cx {
                        if hx > cx { "╚" } else { "╝" }
                    } else if col == hx {
                        if hx > cx { "╗" } else { "╔" }
                    } else {
                        "═"
                    };
                    let col_rgb = if col == cx || col == hx {
                        self.accent_rgb
                    } else {
                        steel_mid
                    };
                    put_arm(Coord::new(col, elbow_y), sym, col_rgb);
                }
            } else if elbow_y > hy {
                put_arm(Coord::new(cx, elbow_y), "╬", self.accent_rgb);
            }

            // Lower telescoping piston from elbow_y - 1 down to hy + 2
            for row in (hy + 2..elbow_y).rev() {
                put_arm(Coord::new(hx, row), "║", steel_mid);
            }

            // Animated robotic servo claw & plasma-welder tip at (hx, hy + 1)!
            let claw_y = (hy + 1).min(shoulder_y);
            let claw_open = welding_now && ((f / 4) % 2 == 0);
            let tip_rgb = if welding_now {
                if led_blink { white_hot } else { self.laser_rgb }
            } else {
                self.laser_rgb
            };
            put_arm(Coord::new(hx, claw_y), "▼", tip_rgb);
            put_arm(
                Coord::new(hx - 1, claw_y),
                if claw_open { "╱" } else { "╠" },
                self.accent_rgb,
            );
            put_arm(
                Coord::new(hx + 1, claw_y),
                if claw_open { "╲" } else { "╣" },
                self.accent_rgb,
            );
            if welding_now {
                // Bright electric weld arc contact point right at (hx, hy)!
                put_arm(
                    Coord::new(hx, hy),
                    if led_blink { "*" } else { "+" },
                    white_hot,
                );
            }
        }

        // 4. Spawn & advance electric welding sparks while welding!
        if welding_now {
            let spawn_tries = 2;
            for _ in 0..spawn_tries {
                if self.next_rand() < 0.72 {
                    let vx = (self.next_rand() - 0.5) * 28.0;
                    let vy = 4.0 + self.next_rand() * 14.0;
                    let max_age = ((0.18 + self.next_rand() * 0.28) * self.fps).round().max(3.0) as usize;
                    let sym = match (self.next_rand() * 5.0) as usize {
                        0 => "*",
                        1 => "+",
                        2 => "'",
                        3 => "/",
                        _ => "\\",
                    };
                    let is_cyan = self.next_rand() < 0.38;
                    for sp in &mut self.sparks {
                        if !sp.active {
                            *sp = WeldSpark {
                                active: true,
                                x: head_x,
                                y: head_y,
                                vx,
                                vy,
                                age: 0,
                                max_age,
                                sym,
                                is_cyan,
                            };
                            break;
                        }
                    }
                }
            }
        }

        for (i, sp) in self.sparks.iter_mut().enumerate() {
            if !sp.active {
                continue;
            }
            sp.age += 1;
            if sp.age >= sp.max_age || f >= self.scan_start {
                sp.active = false;
                continue;
            }
            sp.vy -= 42.0 * dt;
            sp.x += sp.vx * dt;
            sp.y += sp.vy * dt;
            let coord = Coord::new(sp.x.round() as i64, sp.y.round() as i64);
            if !canvas.coord_is_in_canvas(coord) {
                continue;
            }
            let life = sp.age as f64 / sp.max_age as f64;
            let target = if sp.is_cyan { self.laser_rgb } else { self.accent_rgb };
            let rgb = if life < 0.30 {
                lerp_rgb_arr(white_hot, target, life / 0.30)
            } else {
                lerp_rgb_arr(target, [90, 40, 20], (life - 0.30) / 0.70)
            };
            self.overlay[RAIL_POOL + ARM_POOL + i] = RobotCell {
                coord,
                sym: sp.sym,
                fg: rgb_color(rgb),
                visible: true,
            };
        }

        // 5. Diagnostic cyan laser verification scan sweeping left-to-right!
        let mut scan_col_f: Option<f64> = None;
        if f >= self.scan_start && f < self.scan_end {
            let st = (f - self.scan_start) as f64 / (self.scan_end - self.scan_start).max(1) as f64;
            let col_f = (canvas.text_left - 2) as f64
                + st * ((canvas.text_right - canvas.text_left + 4).max(1) as f64);
            scan_col_f = Some(col_f);
            let sc = col_f.round() as i64;
            let mut s_idx = 0usize;
            for row in (canvas.text_bottom - 1).max(canvas.bottom)..=(canvas.text_top + 1).min(canvas.top) {
                if s_idx >= SCAN_POOL {
                    break;
                }
                let coord = Coord::new(sc, row);
                if canvas.coord_is_in_canvas(coord) {
                    let is_tip = row == canvas.text_bottom - 1 || row == canvas.text_top + 1;
                    self.overlay[RAIL_POOL + ARM_POOL + SPARK_POOL + s_idx] = RobotCell {
                        coord,
                        sym: if is_tip { "◆" } else { "│" },
                        fg: rgb_color(if is_tip { white_hot } else { self.laser_rgb }),
                        visible: true,
                    };
                    s_idx += 1;
                }
            }
        }

        // 6. Update text character colors (blueprint -> white-hot weld flash -> metallic final + scan glint!).
        let mut text_updates = Vec::new();
        let weld_cool_frames = ((0.36 * self.fps).round() as usize).max(4);
        let mut welded_count = 0usize;

        for idx in 0..self.coords.len() {
            if let Some(w_at) = self.char_welded_at[idx] {
                welded_count += 1;
                let age = f.saturating_sub(w_at);
                if let Some(sc_f) = scan_col_f {
                    let d = (self.coords[idx].column as f64 - sc_f).abs();
                    if d <= 2.4 {
                        let boost = (1.0 - d / 2.4).clamp(0.0, 1.0);
                        let rgb = lerp_rgb_arr(self.final_rgb[idx], white_hot, boost * 0.85);
                        let c = rgb_color(rgb);
                        if self.text_rendered[idx] != Some(c) {
                            self.text_rendered[idx] = Some(c);
                            text_updates.push(TextUpdate::SetColor(idx, c));
                        }
                        continue;
                    }
                }
                if age < weld_cool_frames {
                    let wt = age as f64 / weld_cool_frames as f64;
                    let rgb = if wt < 0.35 {
                        lerp_rgb_arr(white_hot, self.accent_rgb, wt / 0.35)
                    } else {
                        lerp_rgb_arr(self.accent_rgb, self.final_rgb[idx], (wt - 0.35) / 0.65)
                    };
                    let c = rgb_color(rgb);
                    if self.text_rendered[idx] != Some(c) {
                        self.text_rendered[idx] = Some(c);
                        text_updates.push(TextUpdate::SetColor(idx, c));
                    }
                } else if self.text_rendered[idx].is_some() {
                    self.text_rendered[idx] = None;
                    text_updates.push(TextUpdate::RestoreFinal(idx));
                }
            } else {
                // Subtle pulsing blueprint schematic grid shimmer while awaiting the robot arm.
                let pulse = 0.84 + 0.16 * (t_sec * 3.5 + self.coords[idx].column as f64 * 0.15).sin();
                let rgb = lerp_rgb_arr([8, 26, 32], self.blueprint_rgb, pulse);
                let c = rgb_color(rgb);
                if self.text_rendered[idx] != Some(c) {
                    self.text_rendered[idx] = Some(c);
                    text_updates.push(TextUpdate::SetColor(idx, c));
                }
            }
        }

        // 7. Live robotic telemetry HUD centered along the bottom!
        if self.show_hud && f < self.hud_off_frame {
            let pct = if self.coords.is_empty() {
                100usize
            } else {
                (welded_count * 100) / self.coords.len()
            };
            let filled = (pct + 5) / 10;
            let bar_slots = 10usize;
            let sx = head_x.round().clamp(0.0, 999.0) as i64;
            let sy = head_y.round().clamp(0.0, 99.0) as i64;
            let prefix = format!("[BOT-01] X:{sx:03} Y:{sy:02}  {status_label:<8}  [");
            let suffix = format!("] {pct:3}%");
            let total_len = prefix.len() + bar_slots + suffix.len();
            let start_col = (canvas.text_center_column - (total_len as i64) / 2).max(canvas.left);

            let hud_fade = if f > self.scan_end {
                1.0 - (f - self.scan_end) as f64 / (self.hud_off_frame - self.scan_end).max(1) as f64
            } else {
                1.0
            };

            let mut h_idx = 0usize;
            let base_slot = RAIL_POOL + ARM_POOL + SPARK_POOL + SCAN_POOL;

            for (bi, &b) in prefix.as_bytes().iter().enumerate() {
                if h_idx >= HUD_POOL {
                    break;
                }
                let coord = Coord::new(start_col + bi as i64, self.hud_y);
                if canvas.coord_is_in_canvas(coord) {
                    let raw_rgb = if bi < 8 {
                        self.accent_rgb
                    } else if bi >= 22 {
                        if status_label == "COMPLETE" { led_green } else { self.laser_rgb }
                    } else {
                        steel_mid
                    };
                    self.overlay[base_slot + h_idx] = RobotCell {
                        coord,
                        sym: ascii_str(b),
                        fg: rgb_color(lerp_rgb_arr([0, 0, 0], raw_rgb, hud_fade)),
                        visible: hud_fade > 0.06,
                    };
                    h_idx += 1;
                }
            }

            for bi in 0..bar_slots {
                if h_idx >= HUD_POOL {
                    break;
                }
                let coord = Coord::new(start_col + (prefix.len() + bi) as i64, self.hud_y);
                if canvas.coord_is_in_canvas(coord) {
                    let is_fill = bi < filled;
                    let raw_rgb = if is_fill {
                        if pct == 100 { led_green } else { self.laser_rgb }
                    } else {
                        steel_dark
                    };
                    self.overlay[base_slot + h_idx] = RobotCell {
                        coord,
                        sym: if is_fill { "█" } else { "░" },
                        fg: rgb_color(lerp_rgb_arr([0, 0, 0], raw_rgb, hud_fade)),
                        visible: hud_fade > 0.06,
                    };
                    h_idx += 1;
                }
            }

            for (bi, &b) in suffix.as_bytes().iter().enumerate() {
                if h_idx >= HUD_POOL {
                    break;
                }
                let coord = Coord::new(start_col + (prefix.len() + bar_slots + bi) as i64, self.hud_y);
                if canvas.coord_is_in_canvas(coord) {
                    let raw_rgb = if pct == 100 { led_green } else { steel_hi };
                    self.overlay[base_slot + h_idx] = RobotCell {
                        coord,
                        sym: ascii_str(b),
                        fg: rgb_color(lerp_rgb_arr([0, 0, 0], raw_rgb, hud_fade)),
                        visible: hud_fade > 0.06,
                    };
                    h_idx += 1;
                }
            }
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

        Some(RobotFrame {
            text_updates,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Robot {
    config: RobotConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<RobotPlan>,
}

impl Robot {
    pub fn new(config: RobotConfig) -> Self {
        Robot {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Robot {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Robot {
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
        let blueprint_pair = ColorPair::new(Some(self.config.blueprint_color), None);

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
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.layer = 2;
                let sym = ch.input_symbol.clone();
                let uses_pre = ch.uses_input_preexisting_colors;
                ch.animation
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(blueprint_pair));
            }
            ctx.terminal.set_character_visibility(id, true);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        self.overlay_ids.clear();
        for i in 0..OVERLAY_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = overlay_layer(i);
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = RobotPlan::build(
            &self.config,
            &canvas,
            &coords,
            &final_colors,
            frame_rate,
            &mut ctx.rng,
        );
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let canvas = ctx.terminal.canvas.clone();
        let rf = self.plan.as_mut()?.step(&canvas)?;

        for upd in rf.text_updates {
            match upd {
                TextUpdate::SetColor(idx, color) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation.set_appearance(
                        &sym,
                        uses_pre,
                        Some(&sym),
                        Some(ColorPair::new(Some(color), normal.bg_color)),
                    );
                }
                TextUpdate::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                }
            }
        }

        for (i, cell) in rf.overlay_updates {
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
