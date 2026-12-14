//! Prophecy effect: the letters themselves are the Deltarune prophecy — deep,
//! dark, jewel-toned shades of midnight indigo, royal violet, sapphire, and
//! azure flowing across the wordmark with drifting arcane motes. The animation
//! smoothly slows to a complete halt, cracks all over as the letters turn very
//! light icy blue, and shatters gracefully into sparkling pale-blue crystal
//! shards.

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
pub struct ProphecyConfig {
    /// Colors for the final resolved prophecy gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#312e81", "#5b21b6", "#2563eb", "#7dd3fc"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "diagonal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Deep royal-purple prophecy tone.
    #[arg(long = "prophecy-purple", default_value = "#4c1d95", value_parser = parse_color)]
    pub prophecy_purple: Color,

    /// Deep sapphire-blue prophecy tone.
    #[arg(long = "prophecy-blue", default_value = "#1d4ed8", value_parser = parse_color)]
    pub prophecy_blue: Color,

    /// Luminous very-light icy blue the letters turn as they crack and shatter.
    #[arg(long = "pale-blue", default_value = "#dcf4ff", value_parser = parse_color)]
    pub pale_blue: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextCellState {
    pub coord: Coord,
    pub fg: Option<Color>, // None = restore final ColorPair
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProphecyOverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct ProphecyFrame {
    pub text_updates: Vec<(usize, TextCellState)>,
    pub overlay_updates: Vec<(usize, ProphecyOverlayCell)>,
}

const MOTE_POOL: usize = 56; // drifting arcane motes + pale-blue crystalline shatter sparkles
const SHARD_DUST_POOL: usize = 110; // extra shimmering pale-blue glass splinters during shatter
pub(crate) const OVERLAY_COUNT: usize = MOTE_POOL + SHARD_DUST_POOL;

pub(crate) fn overlay_layer(i: usize) -> i64 {
    if i < MOTE_POOL { 1 } else { 3 }
}

pub(crate) fn initial_text_color(config: &ProphecyConfig) -> Color {
    let p = color_rgb(&config.prophecy_purple);
    let b = color_rgb(&config.prophecy_blue);
    rgb_color(lerp_rgb_arr(p, b, 0.5))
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
        [76, 29, 149]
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

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

struct TextShard {
    members: Vec<usize>,
    offsets: Vec<(f64, f64)>,
    home_cx: f64,
    home_cy: f64,
    vx: f64,
    vy: f64,
    omega: f64,
    delay: usize,
    life: usize,
    crack_dist: f64,
    glint_phase: f64,
}

struct ProphecyMote {
    base_x: f64,
    base_y: f64,
    drift_x: f64,
    drift_y: f64,
    phase: f64,
    sym: &'static str,
    is_purple: bool,
    burst_vx: f64,
    burst_vy: f64,
    burst_life: usize,
}

struct CrystalSplinter {
    start_x: f64,
    start_y: f64,
    vx: f64,
    vy: f64,
    delay: usize,
    life: usize,
    glint_phase: f64,
    sym: &'static str,
}

pub(crate) struct ProphecyPlan {
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    is_text_seam: Vec<bool>,
    text_shards: Vec<TextShard>,
    motes: Vec<ProphecyMote>,
    splinters: Vec<CrystalSplinter>,
    // Deep, dark, jewel-toned purple & blue prophecy palette
    deep_midnight: [u8; 3],
    deep_indigo: [u8; 3],
    prophecy_purple: [u8; 3],
    bright_violet: [u8; 3],
    prophecy_blue: [u8; 3],
    cerulean_crest: [u8; 3],
    pale_blue: [u8; 3],
    crack_white: [u8; 3],
    anim_phase: Vec<f64>,
    crack_start: usize,
    shatter_frame: usize,
    shatter_end: usize,
    resolve_start: usize,
    resolve_end: usize,
    total_frames: usize,
    fps: f64,
    text_states: Vec<TextCellState>,
    prev_text_states: Vec<TextCellState>,
    overlay: Vec<ProphecyOverlayCell>,
    prev_overlay: Vec<ProphecyOverlayCell>,
    frame: usize,
}

impl ProphecyPlan {
    pub fn build(
        config: &ProphecyConfig,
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

        // Dramatic prophecy timeline:
        // 1. Deep purple & blue animated prophecy inside the letters (0.0 -> 2.40s)
        // 2. Smoothly slows down (2.40s -> 3.65s)
        // 3. Complete motionless stop (3.65s -> 4.25s)
        // 4. Cracks all over & turns very light icy blue (4.25s -> 5.50s)
        // 5. Shatters beautifully into sparkling pale-blue crystal shards (5.50s -> 7.75s)
        // 6. Quietly resolves back into the deep prophecy wordmark (7.75s -> 9.10s)
        let slow_start = unit(2.40);
        let stop_frame = slow_start + unit(1.25);
        let crack_start = stop_frame + unit(0.60);
        let shatter_frame = crack_start + unit(1.25);
        let shatter_dur = unit(2.25);
        let shatter_end = shatter_frame + shatter_dur;
        let resolve_start = shatter_end;
        let resolve_end = resolve_start + unit(0.95);
        let total_frames = resolve_end + unit(1.10);

        let mut anim_phase = Vec::with_capacity(total_frames + 1);
        let mut phase_acc = 0.0f64;
        let dt = 1.0 / fps;
        for f in 0..=total_frames {
            anim_phase.push(phase_acc);
            let speed = if f < slow_start {
                1.0
            } else if f < stop_frame {
                let t = (f - slow_start) as f64 / (stop_frame - slow_start).max(1) as f64;
                let e = 1.0 - smoothstep(t);
                e * e
            } else {
                0.0
            };
            phase_acc += speed * dt;
        }

        let center_x = canvas.text_center_column as f64;
        let center_y = canvas.text_center_row as f64;
        let half_w = ((canvas.text_right - canvas.text_left) as f64 * 0.5).max(1.0);
        let half_h = ((canvas.text_top - canvas.text_bottom) as f64 * 0.5).max(1.0);

        // Partition the letters into crisp crystalline Voronoi shards (finer cracks all over!).
        let shard_count = if n == 0 {
            0
        } else {
            (n / 8).clamp(3, 46).min(n)
        };
        let mut shard_of = vec![0usize; n];
        let mut raw_shards: Vec<Vec<usize>> = Vec::new();
        let mut seeds: Vec<Coord> = Vec::with_capacity(shard_count);
        if shard_count > 0 {
            let mut pool: Vec<usize> = (0..n).collect();
            rng.shuffle(&mut pool);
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
                if seeds.is_empty() || min_d2 >= 5.5 {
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

        let mut text_map: HashMap<Coord, usize> = HashMap::with_capacity(n);
        for (i, &c) in coords.iter().enumerate() {
            text_map.insert(c, i);
        }
        let mut is_text_seam = vec![false; n];
        for (i, &c) in coords.iter().enumerate() {
            let my_s = shard_of[i];
            for &(dx, dy) in &[(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let nb = Coord::new(c.column + dx, c.row + dy);
                if let Some(&j) = text_map.get(&nb) {
                    if shard_of[j] != my_s {
                        is_text_seam[i] = true;
                        break;
                    }
                }
            }
        }

        let mut text_shards = Vec::with_capacity(raw_shards.len());
        for members in raw_shards {
            let cnt = members.len().max(1) as f64;
            let home_cx = members.iter().map(|&i| coords[i].column as f64).sum::<f64>() / cnt;
            let home_cy = members.iter().map(|&i| coords[i].row as f64).sum::<f64>() / cnt;
            let offsets: Vec<(f64, f64)> = members
                .iter()
                .map(|&i| (coords[i].column as f64 - home_cx, coords[i].row as f64 - home_cy))
                .collect();
            let nx = (home_cx - center_x) / half_w;
            let ny = (home_cy - center_y) / half_h;
            let crack_dist = ((nx * nx + ny * ny).sqrt() * 0.72).clamp(0.0, 1.0);
            let vx = nx * (15.0 + rng.random() * 14.0) + (rng.random() - 0.5) * 9.0;
            let vy = ny * (6.0 + rng.random() * 6.0) + 4.5 + rng.random() * 6.5;
            let omega = (rng.random() - 0.5) * 4.8;
            let delay = ((crack_dist * 0.16 + rng.random() * 0.10) * fps).round() as usize;
            let life = ((1.35 + rng.random() * 0.85) * fps).round().max(8.0) as usize;
            text_shards.push(TextShard {
                members,
                offsets,
                home_cx,
                home_cy,
                vx,
                vy,
                omega,
                delay,
                life,
                crack_dist,
                glint_phase: rng.random() * std::f64::consts::TAU,
            });
        }

        // Delicate arcane purple-and-blue prophecy motes floating gently around the letters
        // (NO rectangular panel frame — pure floating prophecy!).
        let mote_syms = ["*", "+", "'", "◇"];
        let mut motes = Vec::with_capacity(MOTE_POOL);
        let span_l = (canvas.text_left - 5).max(canvas.left);
        let span_r = (canvas.text_right + 5).min(canvas.right);
        let span_b = (canvas.text_bottom - 3).max(canvas.bottom);
        let span_t = (canvas.text_top + 3).min(canvas.top);
        for i in 0..MOTE_POOL {
            let bx = span_l as f64 + rng.random() * ((span_r - span_l).max(1) as f64);
            let by = span_b as f64 + rng.random() * ((span_t - span_b).max(1) as f64);
            let ang = rng.random() * std::f64::consts::TAU;
            let spd = 8.0 + rng.random() * 20.0;
            motes.push(ProphecyMote {
                base_x: bx,
                base_y: by,
                drift_x: (rng.random() - 0.5) * 3.8,
                drift_y: 1.4 + rng.random() * 2.4,
                phase: rng.random() * std::f64::consts::TAU,
                sym: mote_syms[i % mote_syms.len()],
                is_purple: i % 2 == 0,
                burst_vx: ang.cos() * spd,
                burst_vy: ang.sin() * spd * 0.52 + 3.5,
                burst_life: ((1.15 + rng.random() * 0.95) * fps).round().max(6.0) as usize,
            });
        }

        // Sparkling pale-blue crystal splinters spawned from the letters on shatter!
        let splinter_syms = ["*", "+", "/", "\\", "▓", "▒", "░", "▄", "▀", "'"];
        let mut splinters = Vec::with_capacity(SHARD_DUST_POOL);
        if n > 0 {
            for i in 0..SHARD_DUST_POOL {
                let c = coords[(rng.random() * n as f64) as usize % n];
                let nx = (c.column as f64 - center_x) / half_w;
                let ny = (c.row as f64 - center_y) / half_h;
                let dist = ((nx * nx + ny * ny).sqrt() * 0.7).clamp(0.0, 1.0);
                let vx = nx * (14.0 + rng.random() * 20.0) + (rng.random() - 0.5) * 14.0;
                let vy = ny * (6.0 + rng.random() * 8.0) + 4.0 + rng.random() * 9.0;
                splinters.push(CrystalSplinter {
                    start_x: c.column as f64,
                    start_y: c.row as f64,
                    vx,
                    vy,
                    delay: ((dist * 0.14 + rng.random() * 0.12) * fps).round() as usize,
                    life: ((1.10 + rng.random() * 1.05) * fps).round().max(6.0) as usize,
                    glint_phase: rng.random() * std::f64::consts::TAU,
                    sym: splinter_syms[i % splinter_syms.len()],
                });
            }
        }

        // Deep, dark, jewel-toned purple & blue prophecy palette!
        let prophecy_purple = color_rgb(&config.prophecy_purple); // #4c1d95
        let prophecy_blue = color_rgb(&config.prophecy_blue); // #1d4ed8
        let deep_midnight = [22u8, 17, 66]; // abyssal midnight indigo
        let deep_indigo = [45u8, 34, 122]; // rich twilight indigo
        let bright_violet = lerp_rgb_arr(prophecy_purple, [147, 88, 255], 0.55); // luminous royal violet
        let cerulean_crest = lerp_rgb_arr(prophecy_blue, [96, 196, 255], 0.58); // glowing sapphire-cerulean crest
        let pale_blue = color_rgb(&config.pale_blue); // #dcf4ff very light icy blue
        let crack_white = [245u8, 252, 255];

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([91, 33, 182])
            })
            .collect();

        let init_col = initial_text_color(config);
        let init_text: Vec<TextCellState> = coords
            .iter()
            .map(|&coord| TextCellState {
                coord,
                fg: Some(init_col),
                visible: true,
            })
            .collect();
        let prev_text = init_text.clone();

        let blank_overlay = ProphecyOverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.prophecy_blue,
            visible: false,
        };

        ProphecyPlan {
            coords: coords.to_vec(),
            final_rgb,
            is_text_seam,
            text_shards,
            motes,
            splinters,
            deep_midnight,
            deep_indigo,
            prophecy_purple,
            bright_violet,
            prophecy_blue,
            cerulean_crest,
            pale_blue,
            crack_white,
            anim_phase,
            crack_start,
            shatter_frame,
            shatter_end,
            resolve_start,
            resolve_end,
            total_frames,
            fps,
            text_states: init_text,
            prev_text_states: prev_text,
            overlay: vec![blank_overlay; OVERLAY_COUNT],
            prev_overlay: vec![blank_overlay; OVERLAY_COUNT],
            frame: 0,
        }
    }

    /// Sample the rich dark-and-deep purple/blue prophecy stained-glass field at `(col, row, phase)`.
    fn sample_prophecy_rgb(&self, col: i64, row: i64, phase: f64) -> [u8; 3] {
        let x = col as f64;
        let y = row as f64;
        // Flowing multi-layered stained-glass aurora currents across the letters!
        let flow_a = (x * 0.14 - y * 0.34 + phase * 3.2).sin();
        let flow_b = (x * 0.08 + y * 0.46 - phase * 2.1 + flow_a * 0.85).cos();
        let flow_c = (x * 0.21 + y * 0.18 + phase * 1.65).sin();

        // Hue blend between deep royal purple (0.0) and rich sapphire blue (1.0)
        let hue_mix = (0.5 + 0.5 * (0.62 * flow_b + 0.38 * flow_c)).clamp(0.0, 1.0);
        // Luminance depth: rich dark valleys -> vibrant jewel midtones -> glowing arcane crests!
        let depth = (0.5 + 0.5 * (0.55 * flow_a + 0.45 * flow_b)).clamp(0.0, 1.0);

        let purple_tone = if depth < 0.42 {
            lerp_rgb_arr(self.deep_midnight, self.prophecy_purple, depth / 0.42)
        } else if depth < 0.80 {
            lerp_rgb_arr(self.prophecy_purple, self.bright_violet, (depth - 0.42) / 0.38)
        } else {
            lerp_rgb_arr(self.bright_violet, [196, 165, 255], (depth - 0.80) / 0.20)
        };

        let blue_tone = if depth < 0.42 {
            lerp_rgb_arr(self.deep_midnight, self.deep_indigo, depth / 0.42)
        } else if depth < 0.78 {
            lerp_rgb_arr(self.deep_indigo, self.prophecy_blue, (depth - 0.42) / 0.36)
        } else {
            lerp_rgb_arr(self.prophecy_blue, self.cerulean_crest, (depth - 0.78) / 0.22)
        };

        lerp_rgb_arr(purple_tone, blue_tone, hue_mix)
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<ProphecyFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let phase = self.anim_phase[f.min(self.anim_phase.len() - 1)];
        let dt = 1.0 / self.fps;

        if f < self.shatter_frame {
            // Phases 1–4: Deep purple & blue flowing letters -> slow -> dead stop ->
            // spiderweb cracks all over as the letters turn very light icy blue!
            let crack_t = if f < self.crack_start {
                0.0
            } else {
                smoothstep(
                    (f - self.crack_start) as f64
                        / (self.shatter_frame - self.crack_start).max(1) as f64,
                )
            };
            let tremble_x = if crack_t > 0.72 && (f % 3 == 0) {
                if f % 2 == 0 { 1 } else { -1 }
            } else {
                0
            };

            // 1. Update every letter character!
            for shard in &self.text_shards {
                let reached = crack_t * 1.18 >= shard.crack_dist;
                let local_crack = ((crack_t * 1.18 - shard.crack_dist) * 2.4).clamp(0.0, 1.0);
                for &idx in &shard.members {
                    let c = self.coords[idx];
                    let deep_rgb = self.sample_prophecy_rgb(c.column, c.row, phase);
                    // Smoothly turn the entire letter from deep purple/blue into very light icy blue!
                    let pale_shifted = lerp_rgb_arr(deep_rgb, self.pale_blue, smoothstep(crack_t * 1.05));
                    let rgb = if reached && self.is_text_seam[idx] {
                        // Crisp bright ice-white fracture seams cracking all over the letters!
                        lerp_rgb_arr(pale_shifted, self.crack_white, local_crack)
                    } else if reached {
                        // Subtle frosted pale-blue shimmer across each cracked shard face.
                        lerp_rgb_arr(pale_shifted, self.crack_white, local_crack * 0.18)
                    } else {
                        pale_shifted
                    };
                    let coord = Coord::new(
                        (c.column + if reached { tremble_x } else { 0 }).clamp(canvas.left, canvas.right),
                        c.row,
                    );
                    self.text_states[idx] = TextCellState {
                        coord,
                        fg: Some(rgb_color(rgb)),
                        visible: true,
                    };
                }
            }

            // 2. Subtle floating purple/blue arcane motes around the letters (slow & freeze with the prophecy!).
            for (mi, m) in self.motes.iter().enumerate() {
                if mi % 2 == 1 && crack_t < 0.25 {
                    continue;
                }
                let mx = m.base_x + (phase * 1.7 + m.phase).sin() * m.drift_x;
                let my = m.base_y + (phase * m.drift_y) % 5.5 - 2.0;
                let coord = Coord::new(mx.round() as i64, my.round() as i64);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let pulse = 0.5 + 0.5 * (phase * 4.8 + m.phase).sin();
                let jewel = if m.is_purple {
                    self.bright_violet
                } else {
                    self.cerulean_crest
                };
                let shifted = lerp_rgb_arr(jewel, self.pale_blue, crack_t);
                let col = lerp_rgb_arr(shifted, self.crack_white, pulse * 0.45);
                self.overlay[mi] = ProphecyOverlayCell {
                    coord,
                    sym: m.sym,
                    fg: rgb_color(col),
                    visible: true,
                };
            }
        } else if f < self.shatter_end {
            // Phase 5: BEAUTIFUL PALE-BLUE CRYSTALLINE SHATTER!!
            let s_age = f - self.shatter_frame;

            // 5a. Shattering pale-blue letter shards tumbling & sparkling outward!
            for shard in &self.text_shards {
                if s_age < shard.delay {
                    for &idx in &shard.members {
                        self.text_states[idx] = TextCellState {
                            coord: self.coords[idx],
                            fg: Some(rgb_color(self.crack_white)),
                            visible: true,
                        };
                    }
                    continue;
                }
                let age = s_age - shard.delay;
                if age >= shard.life {
                    for &idx in &shard.members {
                        self.text_states[idx].visible = false;
                    }
                    continue;
                }
                let t = age as f64 * dt;
                let life = age as f64 / shard.life as f64;
                let drag = 1.0 - (-t * 1.30).exp();
                let cx = shard.home_cx + shard.vx * drag * 0.85;
                let cy = shard.home_cy + shard.vy * drag * 0.74 - 10.0 * t * t;
                let vis_ang = (shard.omega * t).sin() * 0.55;
                let cos_a = vis_ang.cos();
                let sin_a = vis_ang.sin();
                let sparkle = 0.5 + 0.5 * (t * 16.0 + shard.glint_phase).sin();
                let fade = (1.0 - smoothstep((life - 0.50) / 0.50)).clamp(0.0, 1.0);

                for (&idx, &(ox, oy)) in shard.members.iter().zip(shard.offsets.iter()) {
                    let rx = ox * cos_a - (oy * 2.0) * sin_a;
                    let ry = (ox * sin_a + (oy * 2.0) * cos_a) * 0.5;
                    let col = (cx + rx).round() as i64;
                    let row = (cy + ry).round() as i64;
                    let coord = Coord::new(col, row);
                    if !canvas.coord_is_in_canvas(coord) || fade <= 0.06 {
                        self.text_states[idx].visible = false;
                        continue;
                    }
                    let base = if self.is_text_seam[idx] {
                        lerp_rgb_arr(self.pale_blue, self.crack_white, 0.60 + sparkle * 0.40)
                    } else {
                        lerp_rgb_arr([162, 230, 255], self.pale_blue, 0.50 + sparkle * 0.45)
                    };
                    let faded = lerp_rgb_arr([0, 0, 0], base, fade);
                    self.text_states[idx] = TextCellState {
                        coord,
                        fg: Some(rgb_color(faded)),
                        visible: true,
                    };
                }
            }

            // 5b. Delicate pale-blue crystal splinters spraying from the fractured letters!
            for (si, sp) in self.splinters.iter().enumerate() {
                if s_age < sp.delay {
                    continue;
                }
                let age = s_age - sp.delay;
                if age >= sp.life {
                    continue;
                }
                let t = age as f64 * dt;
                let life = age as f64 / sp.life as f64;
                let drag = 1.0 - (-t * 1.45).exp();
                let x = sp.start_x + sp.vx * drag * 0.82;
                let y = sp.start_y + sp.vy * drag * 0.72 - 9.0 * t * t;
                let coord = Coord::new(x.round() as i64, y.round() as i64);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let sparkle = 0.5 + 0.5 * (t * 18.0 + sp.glint_phase).sin();
                let fade = (1.0 - smoothstep((life - 0.42) / 0.58)).clamp(0.0, 1.0);
                let bright = lerp_rgb_arr(self.pale_blue, self.crack_white, sparkle * 0.85);
                let col = lerp_rgb_arr([0, 0, 0], bright, fade);
                let sym = if life > 0.74 {
                    "'"
                } else if sparkle > 0.86 {
                    "*"
                } else {
                    sp.sym
                };
                self.overlay[MOTE_POOL + si] = ProphecyOverlayCell {
                    coord,
                    sym,
                    fg: rgb_color(col),
                    visible: fade > 0.06,
                };
            }

            // 5c. Motes bloom outward as glittering pale-blue glass dust!
            for (mi, m) in self.motes.iter().enumerate() {
                if s_age >= m.burst_life {
                    continue;
                }
                let t = s_age as f64 * dt;
                let life = s_age as f64 / m.burst_life as f64;
                let x = m.base_x + m.burst_vx * t;
                let y = m.base_y + m.burst_vy * t - 7.0 * t * t;
                let coord = Coord::new(x.round() as i64, y.round() as i64);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let fade = (1.0 - smoothstep(life)).clamp(0.0, 1.0);
                let twinkle = 0.5 + 0.5 * (t * 20.0 + m.phase).sin();
                let bright = lerp_rgb_arr(self.pale_blue, self.crack_white, twinkle);
                let col = lerp_rgb_arr([0, 0, 0], bright, fade);
                self.overlay[mi] = ProphecyOverlayCell {
                    coord,
                    sym: if twinkle > 0.72 { "*" } else { m.sym },
                    fg: rgb_color(col),
                    visible: fade > 0.05,
                };
            }
        } else {
            // Phase 6: After the crystal dust fades into darkness, the deep purple-blue wordmark resolves cleanly!
            let rt = if f >= self.resolve_end {
                1.0
            } else {
                smoothstep(
                    (f - self.resolve_start) as f64
                        / (self.resolve_end - self.resolve_start).max(1) as f64,
                )
            };
            for idx in 0..self.coords.len() {
                let fg = if f >= self.resolve_end {
                    None
                } else {
                    let tint = lerp_rgb_arr(self.pale_blue, self.final_rgb[idx], rt);
                    Some(rgb_color(lerp_rgb_arr([0, 0, 0], tint, rt)))
                };
                self.text_states[idx] = TextCellState {
                    coord: self.coords[idx],
                    fg,
                    visible: true,
                };
            }
        }

        let mut text_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .text_states
            .iter()
            .zip(self.prev_text_states.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                text_updates.push((i, cur));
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

        Some(ProphecyFrame {
            text_updates,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Prophecy {
    config: ProphecyConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<ProphecyPlan>,
}

impl Prophecy {
    pub fn new(config: ProphecyConfig) -> Self {
        Prophecy {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Prophecy {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Prophecy {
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
        let init_color = initial_text_color(&self.config);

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
                ch.animation.set_appearance(
                    &sym,
                    uses_pre,
                    Some(&sym),
                    Some(ColorPair::new(Some(init_color), colors.bg_color)),
                );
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
        let plan = ProphecyPlan::build(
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
        let pf = self.plan.as_mut()?.step(&canvas)?;

        for (idx, st) in pf.text_updates {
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

        for (i, cell) in pf.overlay_updates {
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
