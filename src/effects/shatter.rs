//! Shatter effect: bright fracture lines spiderweb across the text, then it
//! shatters into rigid multi-cell crystalline shards that blast outward,
//! tumble under gravity, bounce onto the floor, and finally lift back along
//! magnetic homing arcs to weld seamlessly back together.

use std::collections::HashMap;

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
pub struct ShatterConfig {
    /// Colors for the intact / rebuilt text gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#a5f3fc", "#60a5fa", "#c084fc"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "diagonal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Bright crack / seam-weld flash color.
    #[arg(long = "crack-color", default_value = "#ecfeff", value_parser = parse_color)]
    pub crack_color: Color,

    /// Secondary icy glint accent along shard edges.
    #[arg(long = "glint-color", default_value = "#38bdf8", value_parser = parse_color)]
    pub glint_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CharState {
    pub coord: Coord,
    pub fg: Option<Color>, // None = restore final ColorPair
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GlintCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct ShatterFrame {
    pub char_updates: Vec<(usize, CharState)>,
    pub glint_updates: Vec<(usize, GlintCell)>,
}

pub(crate) const GLINT_POOL: usize = 44;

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
        [165, 243, 252]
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

fn ease_in_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

struct Shard {
    members: Vec<usize>,
    offsets: Vec<(f64, f64)>,
    home_cx: f64,
    home_cy: f64,
    // Pre-simulated shatter trajectory (centroid x, y, angle) per frame of shatter phase,
    // plus resting end state.
    traj: Vec<(f64, f64, f64)>,
    rest_cx: f64,
    rest_cy: f64,
    rest_angle: f64,
    arc_lift: f64,
    arc_side: f64,
    rebuild_start: usize,
    rebuild_end: usize,
    crack_dist_norm: f64,
}

struct GlintSpark {
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    start_frame: usize,
    max_age: usize,
    sym: &'static str,
}

pub(crate) struct ShatterPlan {
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    is_seam: Vec<bool>,
    shards: Vec<Shard>,
    glints: Vec<GlintSpark>,
    crack_rgb: [u8; 3],
    glint_rgb: [u8; 3],
    crack_start: usize,
    shatter_frame: usize,
    shatter_end: usize,
    shimmer_start: usize,
    rebuild_begin: usize,
    weld_frames: usize,
    total_frames: usize,
    fps: f64,
    char_states: Vec<CharState>,
    prev_char_states: Vec<CharState>,
    glint_cells: Vec<GlintCell>,
    prev_glint_cells: Vec<GlintCell>,
    frame: usize,
}

impl ShatterPlan {
    pub fn build(
        config: &ShatterConfig,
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

        let crack_start = unit(0.45);
        let shatter_frame = crack_start + unit(0.62);
        let shatter_dur = unit(1.75);
        let shatter_end = shatter_frame + shatter_dur;
        let shimmer_start = shatter_end + unit(0.18);
        let rebuild_begin = shimmer_start + unit(0.42);
        let rebuild_dur = unit(1.25);
        let rebuild_stagger = unit(0.45);
        let weld_frames = unit(0.38);
        let final_hold = unit(1.45);

        let impact_x = canvas.text_center_column as f64 + (rng.random() - 0.5) * 4.0;
        let impact_y = canvas.text_center_row as f64 + (rng.random() - 0.5) * 1.5;

        // Partition characters into rigid Voronoi-like crystalline shards.
        let shard_count = if n == 0 {
            0
        } else {
            (n / 11).clamp(3, 36).min(n)
        };

        let mut shard_of = vec![0usize; n];
        let mut raw_shards: Vec<Vec<usize>> = Vec::new();

        if shard_count > 0 {
            let mut pool: Vec<usize> = (0..n).collect();
            rng.shuffle(&mut pool);

            // Greedy farthest-ish spacing for shard seeds so shards have nice balanced chunk sizes.
            let mut seeds: Vec<Coord> = Vec::with_capacity(shard_count);
            for &idx in &pool {
                if seeds.len() >= shard_count {
                    break;
                }
                let c = coords[idx];
                let min_d2 = seeds
                    .iter()
                    .map(|s| {
                        let dx = (c.column - s.column) as f64;
                        let dy = (c.row - s.row) as f64 * 1.8;
                        dx * dx + dy * dy
                    })
                    .fold(f64::INFINITY, f64::min);
                if seeds.is_empty() || min_d2 >= 7.5 {
                    seeds.push(c);
                }
            }
            for &idx in &pool {
                if seeds.len() >= shard_count {
                    break;
                }
                if !seeds.contains(&coords[idx]) {
                    seeds.push(coords[idx]);
                }
            }

            raw_shards.resize_with(seeds.len(), Vec::new);
            for (idx, &c) in coords.iter().enumerate() {
                let mut best_s = 0usize;
                let mut best_d = f64::INFINITY;
                for (si, &s) in seeds.iter().enumerate() {
                    let dx = (c.column - s.column) as f64;
                    let dy = (c.row - s.row) as f64 * 1.65;
                    let d = dx * dx + dy * dy;
                    if d < best_d {
                        best_d = d;
                        best_s = si;
                    }
                }
                shard_of[idx] = best_s;
                raw_shards[best_s].push(idx);
            }
            raw_shards.retain(|m| !m.is_empty());
        }

        // Identify fracture-seam characters (adjacent to a different shard).
        let mut coord_to_idx: HashMap<Coord, usize> = HashMap::with_capacity(n);
        for (i, &c) in coords.iter().enumerate() {
            coord_to_idx.insert(c, i);
        }
        let mut is_seam = vec![false; n];
        for (i, &c) in coords.iter().enumerate() {
            let my_s = shard_of[i];
            for &(dx, dy) in &[(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nb = Coord::new(c.column + dx, c.row + dy);
                if let Some(&j) = coord_to_idx.get(&nb) {
                    if shard_of[j] != my_s {
                        is_seam[i] = true;
                        break;
                    }
                }
            }
        }

        let max_dist = coords
            .iter()
            .map(|c| {
                let dx = c.column as f64 - impact_x;
                let dy = (c.row as f64 - impact_y) * 1.8;
                (dx * dx + dy * dy).sqrt()
            })
            .fold(1.0f64, f64::max);

        let dt = 1.0 / fps;
        let gravity = -42.0f64; // cells/s^2 downward (row increases upward)
        let floor_min_y = (canvas.bottom + 1) as f64;
        let left_wall = (canvas.left + 1) as f64;
        let right_wall = (canvas.right - 1).max(canvas.left + 1) as f64;
        let ceil_wall = (canvas.top - 1).max(canvas.bottom + 1) as f64;

        let mut shards = Vec::with_capacity(raw_shards.len());
        let mut max_rebuild_end = rebuild_begin + rebuild_dur;

        for members in raw_shards {
            let count = members.len().max(1) as f64;
            let home_cx = members.iter().map(|&i| coords[i].column as f64).sum::<f64>() / count;
            let home_cy = members.iter().map(|&i| coords[i].row as f64).sum::<f64>() / count;

            let offsets: Vec<(f64, f64)> = members
                .iter()
                .map(|&i| (coords[i].column as f64 - home_cx, coords[i].row as f64 - home_cy))
                .collect();

            let dx = home_cx - impact_x;
            let dy = home_cy - impact_y;
            let dist = (dx * dx + (dy * 1.8).powi(2)).sqrt().max(0.5);
            let crack_dist_norm = (dist / max_dist).clamp(0.0, 1.0);

            // Radial outward blast with a crisp upward pop so shards arc dramatically!
            let nx = dx / dist.max(1.0);
            let ny = dy / dist.max(1.0);
            let blast_power = 22.0 + (1.0 - crack_dist_norm) * 18.0 + rng.random() * 14.0;
            let mut vx = nx * blast_power + (rng.random() - 0.5) * 12.0;
            let mut vy = ny * (blast_power * 0.45) + 9.0 + rng.random() * 11.0;
            let mut omega = (rng.random() - 0.5) * 7.5;

            let min_off_y = offsets
                .iter()
                .map(|&(_, oy)| oy)
                .fold(0.0f64, f64::min);
            let shard_floor = (floor_min_y - min_off_y * 0.5).min(canvas.top as f64);

            let mut cx = home_cx;
            let mut cy = home_cy;
            let mut angle = 0.0f64;

            let mut traj = Vec::with_capacity(shatter_dur);
            for _ in 0..shatter_dur {
                vy += gravity * dt;
                cx += vx * dt;
                cy += vy * dt;
                angle += omega * dt;

                if cy < shard_floor {
                    cy = shard_floor;
                    if vy < -2.5 {
                        vy = -vy * 0.40;
                        vx *= 0.72;
                        omega *= 0.52;
                    } else {
                        vy = 0.0;
                        vx *= 0.86;
                        omega *= 0.78;
                    }
                }
                if cy > ceil_wall {
                    cy = ceil_wall;
                    vy = -vy.abs() * 0.45;
                }
                if cx < left_wall {
                    cx = left_wall;
                    vx = vx.abs() * 0.55;
                } else if cx > right_wall {
                    cx = right_wall;
                    vx = -vx.abs() * 0.55;
                }

                // Air drag
                vx *= 0.996;
                traj.push((cx, cy, angle));
            }

            let rest_cx = cx;
            let rest_cy = cy;
            let rest_angle = angle;
            let r_start = rebuild_begin + ((1.0 - crack_dist_norm) * rebuild_stagger as f64).round() as usize;
            let r_end = r_start + rebuild_dur;
            max_rebuild_end = max_rebuild_end.max(r_end);

            let arc_lift = 3.0 + rng.random() * 5.0;
            let arc_side = (rng.random() - 0.5) * 6.0;

            shards.push(Shard {
                members,
                offsets,
                home_cx,
                home_cy,
                traj,
                rest_cx,
                rest_cy,
                rest_angle,
                arc_lift,
                arc_side,
                rebuild_start: r_start,
                rebuild_end: r_end,
                crack_dist_norm,
            });
        }

        // Pre-generate crisp glass-glint burst particles at the moment of shatter.
        let mut glints = Vec::with_capacity(GLINT_POOL);
        let glint_syms = ["*", "+", "/", "\\", "'"];
        for i in 0..GLINT_POOL {
            let ang = rng.random() * std::f64::consts::TAU;
            let spd = 12.0 + rng.random() * 28.0;
            glints.push(GlintSpark {
                x: impact_x + (rng.random() - 0.5) * (canvas.text_width as f64 * 0.5),
                y: impact_y + (rng.random() - 0.5) * (canvas.text_height as f64 * 0.5),
                vx: ang.cos() * spd,
                vy: ang.sin() * spd * 0.55 + 6.0,
                start_frame: shatter_frame + (i % 5),
                max_age: ((0.30 + rng.random() * 0.45) * fps).round().max(4.0) as usize,
                sym: glint_syms[i % glint_syms.len()],
            });
        }

        let total_frames = max_rebuild_end + weld_frames + final_hold;

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([165, 243, 252])
            })
            .collect();

        let init_char_states: Vec<CharState> = coords
            .iter()
            .map(|&coord| CharState {
                coord,
                fg: None,
                visible: true,
            })
            .collect();
        let prev_char_states = init_char_states.clone();

        let blank_glint = GlintCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.crack_color,
            visible: false,
        };

        ShatterPlan {
            coords: coords.to_vec(),
            final_rgb,
            is_seam,
            shards,
            glints,
            crack_rgb: color_rgb(&config.crack_color),
            glint_rgb: color_rgb(&config.glint_color),
            crack_start,
            shatter_frame,
            shatter_end,
            shimmer_start,
            rebuild_begin,
            weld_frames,
            total_frames,
            fps,
            char_states: init_char_states,
            prev_char_states,
            glint_cells: vec![blank_glint; GLINT_POOL],
            prev_glint_cells: vec![blank_glint; GLINT_POOL],
            frame: 0,
        }
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<ShatterFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        for g in &mut self.glint_cells {
            g.visible = false;
        }

        let dt = 1.0 / self.fps;

        for shard in &self.shards {
            if f < self.crack_start {
                // Phase 1: intact logo.
                for &idx in &shard.members {
                    self.char_states[idx] = CharState {
                        coord: self.coords[idx],
                        fg: None,
                        visible: true,
                    };
                }
            } else if f < self.shatter_frame {
                // Phase 2: fracture cracks race outward along shard seams with slight tension shudder!
                let crack_p = (f - self.crack_start) as f64
                    / (self.shatter_frame - self.crack_start).max(1) as f64;
                let reached = crack_p * 1.15 >= shard.crack_dist_norm;
                let shudder_x = if crack_p > 0.72 && ((f + shard.members[0]) % 3 == 0) {
                    if (f % 2) == 0 { 1 } else { -1 }
                } else {
                    0
                };
                for &idx in &shard.members {
                    let base = self.coords[idx];
                    let coord = Coord::new(
                        (base.column + shudder_x).clamp(canvas.left, canvas.right),
                        base.row,
                    );
                    let fg = if reached && self.is_seam[idx] {
                        let flash = ((crack_p * 1.15 - shard.crack_dist_norm) * 3.2).clamp(0.0, 1.0);
                        let rgb = lerp_rgb_arr(self.glint_rgb, self.crack_rgb, flash);
                        Some(rgb_color(rgb))
                    } else if reached {
                        let rgb = lerp_rgb_arr(self.final_rgb[idx], self.crack_rgb, crack_p * 0.25);
                        Some(rgb_color(rgb))
                    } else {
                        None
                    };
                    self.char_states[idx] = CharState {
                        coord,
                        fg,
                        visible: true,
                    };
                }
            } else if f < self.shatter_end {
                // Phase 3: explosive shatter & gravity bounce!
                let ti = (f - self.shatter_frame).min(shard.traj.len().saturating_sub(1));
                let (cx, cy, ang) = shard.traj[ti];
                // Keep angle modest so terminal block shards stay visually cohesive without tearing apart.
                let vis_ang = (ang * 0.45).sin() * 0.55;
                let cos_a = vis_ang.cos();
                let sin_a = vis_ang.sin();
                let shatter_age = (f - self.shatter_frame) as f64 / self.fps;
                let flash_decay = (1.0 - shatter_age * 2.4).clamp(0.0, 1.0);

                for (&idx, &(ox, oy)) in shard.members.iter().zip(shard.offsets.iter()) {
                    // Aspect-aware rotation (cells are ~2x taller than wide).
                    let rx = ox * cos_a - (oy * 2.0) * sin_a;
                    let ry = (ox * sin_a + (oy * 2.0) * cos_a) * 0.5;
                    let col = (cx + rx).round() as i64;
                    let row = (cy + ry).round() as i64;
                    let coord = Coord::new(
                        col.clamp(canvas.left, canvas.right),
                        row.clamp(canvas.bottom, canvas.top),
                    );
                    let fg = if self.is_seam[idx] {
                        let rgb = lerp_rgb_arr(
                            lerp_rgb_arr(self.final_rgb[idx], self.glint_rgb, 0.35),
                            self.crack_rgb,
                            flash_decay * 0.85,
                        );
                        Some(rgb_color(rgb))
                    } else if flash_decay > 0.02 {
                        let rgb = lerp_rgb_arr(self.final_rgb[idx], self.crack_rgb, flash_decay * 0.45);
                        Some(rgb_color(rgb))
                    } else {
                        None
                    };
                    self.char_states[idx] = CharState {
                        coord,
                        fg,
                        visible: true,
                    };
                }
            } else if f < shard.rebuild_start {
                // Phase 4: scattered rest + chronokinetic magnetic shimmer before lift-off!
                let vis_ang = (shard.rest_angle * 0.45).sin() * 0.55;
                let cos_a = vis_ang.cos();
                let sin_a = vis_ang.sin();
                let shimmer = if f >= self.shimmer_start {
                    let sp = (f - self.shimmer_start) as f64
                        / (self.rebuild_begin - self.shimmer_start).max(1) as f64;
                    let wave = (1.0 - ((sp * 1.4 - (1.0 - shard.crack_dist_norm)).abs() * 3.0))
                        .clamp(0.0, 1.0);
                    wave
                } else {
                    0.0
                };

                for (&idx, &(ox, oy)) in shard.members.iter().zip(shard.offsets.iter()) {
                    let rx = ox * cos_a - (oy * 2.0) * sin_a;
                    let ry = (ox * sin_a + (oy * 2.0) * cos_a) * 0.5;
                    let coord = Coord::new(
                        (shard.rest_cx + rx).round().clamp(canvas.left as f64, canvas.right as f64) as i64,
                        (shard.rest_cy + ry).round().clamp(canvas.bottom as f64, canvas.top as f64) as i64,
                    );
                    let fg = if shimmer > 0.02 {
                        let target = if self.is_seam[idx] { self.crack_rgb } else { self.glint_rgb };
                        Some(rgb_color(lerp_rgb_arr(self.final_rgb[idx], target, shimmer * 0.78)))
                    } else if self.is_seam[idx] {
                        Some(rgb_color(lerp_rgb_arr(self.final_rgb[idx], self.glint_rgb, 0.25)))
                    } else {
                        None
                    };
                    self.char_states[idx] = CharState {
                        coord,
                        fg,
                        visible: true,
                    };
                }
            } else if f < shard.rebuild_end {
                // Phase 5a: magnetic curved homing flight back into place!
                let raw_t = (f - shard.rebuild_start) as f64
                    / (shard.rebuild_end - shard.rebuild_start).max(1) as f64;
                let t = ease_in_out_cubic(raw_t);
                let arc = (raw_t * std::f64::consts::PI).sin();

                let cx = shard.rest_cx + (shard.home_cx - shard.rest_cx) * t + shard.arc_side * arc;
                let cy = shard.rest_cy + (shard.home_cy - shard.rest_cy) * t + shard.arc_lift * arc;
                let vis_ang = (shard.rest_angle * 0.45).sin() * 0.55 * (1.0 - t);
                let cos_a = vis_ang.cos();
                let sin_a = vis_ang.sin();

                for (&idx, &(ox, oy)) in shard.members.iter().zip(shard.offsets.iter()) {
                    let rx = ox * cos_a - (oy * 2.0) * sin_a;
                    let ry = (ox * sin_a + (oy * 2.0) * cos_a) * 0.5;
                    let coord = Coord::new(
                        (cx + rx).round().clamp(canvas.left as f64, canvas.right as f64) as i64,
                        (cy + ry).round().clamp(canvas.bottom as f64, canvas.top as f64) as i64,
                    );
                    let glow = if self.is_seam[idx] {
                        0.30 + 0.55 * arc
                    } else {
                        0.22 * arc
                    };
                    let target = if self.is_seam[idx] { self.crack_rgb } else { self.glint_rgb };
                    let fg = Some(rgb_color(lerp_rgb_arr(self.final_rgb[idx], target, glow)));
                    self.char_states[idx] = CharState {
                        coord,
                        fg,
                        visible: true,
                    };
                }
            } else {
                // Phase 5b: snapped cleanly into home position — seam weld flash cools to final logo!
                let weld_age = f - shard.rebuild_end;
                for &idx in &shard.members {
                    let fg = if weld_age < self.weld_frames {
                        let wt = weld_age as f64 / self.weld_frames as f64;
                        let intensity = (1.0 - wt) * (1.0 - wt);
                        let boost = if self.is_seam[idx] { intensity } else { intensity * 0.55 };
                        Some(rgb_color(lerp_rgb_arr(self.final_rgb[idx], self.crack_rgb, boost)))
                    } else {
                        None
                    };
                    self.char_states[idx] = CharState {
                        coord: self.coords[idx],
                        fg,
                        visible: true,
                    };
                }
            }
        }

        // Update shatter burst glint sparkles.
        for (i, g) in self.glints.iter().enumerate() {
            if f >= g.start_frame && f < g.start_frame + g.max_age {
                let age = f - g.start_frame;
                let t = age as f64 * dt;
                let x = g.x + g.vx * t;
                let y = g.y + g.vy * t - 18.0 * t * t;
                let coord = Coord::new(x.round() as i64, y.round() as i64);
                if canvas.coord_is_in_canvas(coord) {
                    let life = age as f64 / g.max_age as f64;
                    let rgb = lerp_rgb_arr(self.crack_rgb, self.glint_rgb, life);
                    self.glint_cells[i] = GlintCell {
                        coord,
                        sym: g.sym,
                        fg: rgb_color(rgb),
                        visible: true,
                    };
                }
            }
        }

        let mut char_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .char_states
            .iter()
            .zip(self.prev_char_states.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                char_updates.push((i, cur));
            }
        }

        let mut glint_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .glint_cells
            .iter()
            .zip(self.prev_glint_cells.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                glint_updates.push((i, cur));
            }
        }

        Some(ShatterFrame {
            char_updates,
            glint_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Shatter {
    config: ShatterConfig,
    chars: Vec<(CharId, ColorPair)>,
    glint_ids: Vec<CharId>,
    plan: Option<ShatterPlan>,
}

impl Shatter {
    pub fn new(config: ShatterConfig) -> Self {
        Shatter {
            config,
            chars: Vec::new(),
            glint_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Shatter {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Shatter {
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
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.layer = 1;
                let sym = ch.input_symbol.clone();
                let uses_pre = ch.uses_input_preexisting_colors;
                ch.animation
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(colors));
            }
            ctx.terminal.set_character_visibility(id, true);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        self.glint_ids.clear();
        for _ in 0..GLINT_POOL {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.glint_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = ShatterPlan::build(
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
        let sf = self.plan.as_mut()?.step(&canvas)?;

        for (idx, st) in sf.char_updates {
            let (id, normal) = self.chars[idx];
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.motion.current_coord = st.coord;
                let sym = ch.input_symbol.clone();
                let uses_pre = ch.uses_input_preexisting_colors;
                let pair = match st.fg {
                    Some(c) => ColorPair::new(Some(c), normal.bg_color),
                    None => normal,
                };
                ch.animation
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(pair));
            }
            ctx.terminal.set_character_visibility(id, st.visible);
        }

        for (i, cell) in sf.glint_updates {
            let id = self.glint_ids[i];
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
