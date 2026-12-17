//! Christmas-lights inspired circular effect: many distinct warm-white glowing
//! circles light up one by one and twinkle like fairy lights, then pulse and
//! bloom outward into waves of light that smoothly reveal the final letters.

use std::collections::HashSet;

use clap::Args;

use crate::cli::parse_color;
use crate::effects::common::{
    parse_gradient_direction, parse_gradient_steps, parse_positive_float,
};
use crate::engine::animation::ExistingColorHandling;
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
pub struct CirclesConfig {
    /// Minimum spacing multiplier between circular lights.
    #[arg(long = "circle-radius", default_value_t = 2.6, value_parser = parse_positive_float)]
    pub circle_radius: f64,

    /// Bright pure-white incandescent core and bloom color.
    #[arg(long = "flash-color", default_value = "FFFFFF", value_parser = parse_color)]
    pub flash_color: Color,

    /// Warm incandescent halo color around each Christmas-light circle's edge.
    #[arg(long = "warm-color", default_value = "FFE6B0", value_parser = parse_color)]
    pub warm_color: Color,

    /// Space separated, unquoted, list of colors for the revealed final gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        value_parser = parse_color,
        default_values = ["FFECC4", "FFF8E7", "FFFFFF"]
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps to use.
    #[arg(
        long = "final-gradient-steps",
        num_args = 1..,
        value_parser = parse_gradient_steps,
        default_values = ["12"]
    )]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final gradient.
    #[arg(
        long = "final-gradient-direction",
        default_value = "diagonal",
        value_parser = parse_gradient_direction
    )]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BulbCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub color: Color,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextUpdate {
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct CirclesFrame {
    pub bulb_updates: Vec<(usize, BulbCell)>,
    pub text_updates: Vec<TextUpdate>,
}

struct BulbCellSpec {
    coord: Coord,
    sym: &'static str,
    radial: f64,
}

#[derive(Clone, Copy)]
struct SparkleRay {
    coord: Coord,
    sym_peak: &'static str,
    sym_dim: &'static str,
    is_diagonal: bool,
    phase_offset: f64,
}

struct LightCircle {
    center: Coord,
    start_frame: usize,
    bloom_frames: usize,
    twinkle_phase: f64,
    twinkle_speed: f64,
    sparkle_phase: f64,
    sparkle_speed: f64,
    cell_start: usize,
    cell_len: usize,
    ray_start: usize,
    ray_len: usize,
}

struct SparkleMote {
    coord: Coord,
    start_frame: usize,
    phase: f64,
    speed: f64,
    sym_peak: &'static str,
}

pub(crate) struct CirclesPlan {
    specs: Vec<BulbCellSpec>,
    rays: Vec<SparkleRay>,
    motes: Vec<SparkleMote>,
    circles: Vec<LightCircle>,
    cells: Vec<BulbCell>,
    prev_cells: Vec<BulbCell>,
    /// Aspect-corrected distance from each input char to its nearest circle center.
    char_min_dist: Vec<f64>,
    max_char_dist: f64,
    final_rgb: Vec<[u8; 3]>,
    text_lit_at: Vec<Option<usize>>,
    text_rendered: Vec<Option<Color>>,
    flash_rgb: [u8; 3],
    mid_rgb: [u8; 3],
    warm_rgb: [u8; 3],
    settle_frames: usize,
    pulse_start_frame: usize,
    bloom_start_frame: usize,
    bloom_end_frame: usize,
    text_cool_frames: usize,
    total_frames: usize,
    fps: f64,
    frame: usize,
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
        [
            byte(hex[0], hex[1]),
            byte(hex[2], hex[3]),
            byte(hex[4], hex[5]),
        ]
    } else {
        [255, 255, 255]
    }
}

fn lerp_rgb_arr(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f64) + ((y as f64) - (x as f64)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn aspect_distance(a: Coord, b: Coord) -> f64 {
    let dx = (a.column - b.column) as f64;
    let dy = (a.row - b.row) as f64 * 2.0;
    (dx * dx + dy * dy).sqrt()
}

/// 4x3 round bulb (56x56 px at 1:2 terminal cell aspect).
const LARGE_CIRCLE: [(i64, i64, &str, f64); 8] = [
    (0, 1, "▄", 0.85),
    (1, 1, "▄", 0.85),
    (-1, 0, "█", 0.55),
    (0, 0, "█", 0.0),
    (1, 0, "█", 0.0),
    (2, 0, "█", 0.55),
    (0, -1, "▀", 0.85),
    (1, -1, "▀", 0.85),
];

/// 2x2 fairy-light mini circle (28x28 px at 1:2 cell aspect).
const SMALL_CIRCLE: [(i64, i64, &str, f64); 4] = [
    (0, 1, "▄", 0.45),
    (1, 1, "▄", 0.45),
    (0, 0, "▀", 0.15),
    (1, 0, "▀", 0.15),
];

impl CirclesPlan {
    pub fn build(
        config: &CirclesConfig,
        canvas: &crate::engine::canvas::Canvas,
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

        let mut candidates: Vec<usize> = (0..n).collect();
        rng.shuffle(&mut candidates);

        let mut placed: Vec<(Coord, f64, bool)> = Vec::new();
        let large_r = (config.circle_radius * 1.15).max(2.6);
        let small_r = (config.circle_radius * 0.72).max(1.7);

        let allow_large = n >= 16;
        for &idx in &candidates {
            let c = coords[idx];
            let try_large = allow_large && rng.random() < 0.72;
            let r = if try_large { large_r } else { small_r };
            let min_sep = if try_large { 2.4 } else { 1.8 };
            let collides = placed
                .iter()
                .any(|&(other, other_r, _)| aspect_distance(c, other) < r + other_r + min_sep * 0.4);
            if collides {
                continue;
            }
            placed.push((c, r, try_large));
        }

        for &idx in &candidates {
            let c = coords[idx];
            let collides = placed
                .iter()
                .any(|&(other, other_r, _)| aspect_distance(c, other) < small_r + other_r + 0.9);
            if collides {
                continue;
            }
            placed.push((c, small_r, false));
        }

        if placed.is_empty() && n > 0 {
            placed.push((coords[0], small_r, false));
        }

        if placed.len() > 1 {
            rng.shuffle(&mut placed);
        }

        let circle_count = placed.len();
        let intro_delay = ((0.18 * fps).round() as usize).max(1);
        let bloom_frames = ((0.14 * fps).round() as usize).max(2);
        let settle_frames = ((0.30 * fps).round() as usize).max(3);
        let twinkle_pause = ((0.95 * fps).round() as usize).max(5);
        let pulse_dur = ((1.05 * fps).round() as usize).max(6);
        let expand_dur = ((0.90 * fps).round() as usize).max(6);
        let text_cool_frames = ((0.55 * fps).round() as usize).max(4);
        let final_hold = ((1.50 * fps).round() as usize).max(3);

        let target_reveal_secs = (0.6 + circle_count as f64 * 0.13).clamp(1.5, 3.4);
        let reveal_span = ((target_reveal_secs * fps).round() as usize).max(circle_count);

        let mut specs = Vec::new();
        let mut bulb_occupied: HashSet<Coord> = HashSet::new();
        let mut circles = Vec::with_capacity(circle_count);
        let mut circle_is_large = Vec::with_capacity(circle_count);

        for (i, (center, _, is_large)) in placed.into_iter().enumerate() {
            let start_frame = if circle_count <= 1 {
                intro_delay
            } else {
                intro_delay + (i * reveal_span) / (circle_count - 1).max(1)
            };
            let twinkle_phase = rng.random() * std::f64::consts::TAU;
            let twinkle_speed = 3.2 + rng.random() * 3.4;
            let sparkle_phase = rng.random() * std::f64::consts::TAU;
            let sparkle_speed = 2.6 + rng.random() * 3.2;
            let cell_start = specs.len();

            if is_large {
                for &(dx, dy, sym, radial) in &LARGE_CIRCLE {
                    let coord = Coord::new(center.column + dx, center.row + dy);
                    if canvas.coord_is_in_canvas(coord) && bulb_occupied.insert(coord) {
                        specs.push(BulbCellSpec { coord, sym, radial });
                    }
                }
            } else {
                for &(dx, dy, sym, radial) in &SMALL_CIRCLE {
                    let coord = Coord::new(center.column + dx, center.row + dy);
                    if canvas.coord_is_in_canvas(coord) && bulb_occupied.insert(coord) {
                        specs.push(BulbCellSpec { coord, sym, radial });
                    }
                }
            }
            if specs.len() == cell_start && canvas.coord_is_in_canvas(center) {
                bulb_occupied.insert(center);
                specs.push(BulbCellSpec {
                    coord: center,
                    sym: "█",
                    radial: 0.0,
                });
            }

            circle_is_large.push(is_large);
            circles.push(LightCircle {
                center,
                start_frame,
                bloom_frames,
                twinkle_phase,
                twinkle_speed,
                sparkle_phase,
                sparkle_speed,
                cell_start,
                cell_len: specs.len() - cell_start,
                ray_start: 0,
                ray_len: 0,
            });
        }

        // Build non-overlapping starburst sparkle rays around every Christmas-light bulb!
        let mut sparkle_occupied = bulb_occupied.clone();
        let mut rays = Vec::new();
        for (ci, circle) in circles.iter_mut().enumerate() {
            let is_large = circle_is_large[ci];
            let ray_start = rays.len();
            // Cardinal starburst flare points + delicate diagonal corner twinkles
            let offsets: &[(i64, i64, &str, &str, bool)] = if is_large {
                &[
                    (-2, 0, "─", "'", false),
                    (3, 0, "─", "'", false),
                    (0, 2, "│", "'", false),
                    (1, -2, "│", "'", false),
                    (-1, 1, "*", "'", true),
                    (2, 1, "+", "'", true),
                    (-1, -1, "+", "'", true),
                    (2, -1, "*", "'", true),
                ]
            } else {
                &[
                    (-1, 0, "+", "'", false),
                    (2, 0, "+", "'", false),
                    (0, 2, "*", "'", false),
                    (1, -1, "*", "'", false),
                    (-1, 1, "'", "'", true),
                    (2, 1, "'", "'", true),
                ]
            };
            for (k, &(dx, dy, sym_peak, sym_dim, is_diagonal)) in offsets.iter().enumerate() {
                let coord = Coord::new(circle.center.column + dx, circle.center.row + dy);
                if canvas.coord_is_in_canvas(coord) && sparkle_occupied.insert(coord) {
                    rays.push(SparkleRay {
                        coord,
                        sym_peak,
                        sym_dim,
                        is_diagonal,
                        phase_offset: k as f64 * 0.45,
                    });
                }
            }
            circle.ray_start = ray_start;
            circle.ray_len = rays.len() - ray_start;
        }

        // Subtle ambient holiday starlight sparkles glittering in the open space around the bulbs!
        let mut motes = Vec::new();
        if canvas.height >= 8 && canvas.width >= 20 && !circles.is_empty() {
            let x0 = (canvas.text_left - 4).max(canvas.left);
            let x1 = (canvas.text_right + 4).min(canvas.right);
            let y0 = (canvas.text_bottom - 2).max(canvas.bottom);
            let y1 = (canvas.text_top + 2).min(canvas.top);
            let span_x = (x1 - x0 + 1).max(1) as f64;
            let span_y = (y1 - y0 + 1).max(1) as f64;
            let mote_syms = ["*", "+", "◆", "'"];
            let target_motes = (circle_count * 2).clamp(12, 42);
            for m in 0..target_motes {
                for _attempt in 0..6 {
                    let mx = x0 + (rng.random() * span_x).floor() as i64;
                    let my = y0 + (rng.random() * span_y).floor() as i64;
                    let c = Coord::new(mx, my);
                    if canvas.coord_is_in_canvas(c) && sparkle_occupied.insert(c) {
                        // Start twinkling once the nearest bulb lights up!
                        let nearest_start = circles
                            .iter()
                            .min_by(|a, b| {
                                aspect_distance(c, a.center)
                                    .total_cmp(&aspect_distance(c, b.center))
                            })
                            .map(|b| b.start_frame)
                            .unwrap_or(intro_delay);
                        motes.push(SparkleMote {
                            coord: c,
                            start_frame: nearest_start,
                            phase: rng.random() * std::f64::consts::TAU,
                            speed: 3.4 + rng.random() * 4.2,
                            sym_peak: mote_syms[m % mote_syms.len()],
                        });
                        break;
                    }
                }
            }
        }

        // Compute distance from every letter character to its nearest Christmas-light circle center
        // so the pulsing circles smoothly expand and wash light across every letter!
        let mut char_min_dist = vec![0.0f64; n];
        let mut max_char_dist = 1.0f64;
        for (idx, &coord) in coords.iter().enumerate() {
            let d = circles
                .iter()
                .map(|c| aspect_distance(coord, c.center))
                .fold(f64::INFINITY, f64::min);
            let d = if d.is_finite() { d } else { 0.0 };
            char_min_dist[idx] = d;
            max_char_dist = max_char_dist.max(d);
        }

        let all_placed_frame = circles
            .last()
            .map(|c| c.start_frame + c.bloom_frames + settle_frames)
            .unwrap_or(intro_delay);
        let pulse_start_frame = all_placed_frame + twinkle_pause;
        let bloom_start_frame = pulse_start_frame + pulse_dur;
        let bloom_end_frame = bloom_start_frame + expand_dur;
        let total_frames = bloom_end_frame + text_cool_frames + final_hold;

        let flash_rgb = color_rgb(&config.flash_color);
        let warm_rgb = color_rgb(&config.warm_color);
        let mid_rgb = lerp_rgb_arr(flash_rgb, warm_rgb, 0.32);
        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([255, 248, 231])
            })
            .collect();

        let mut cells: Vec<BulbCell> = Vec::with_capacity(specs.len() + rays.len() + motes.len());
        for s in &specs {
            cells.push(BulbCell {
                coord: s.coord,
                sym: s.sym,
                color: config.flash_color,
                visible: false,
            });
        }
        for r in &rays {
            cells.push(BulbCell {
                coord: r.coord,
                sym: r.sym_dim,
                color: config.flash_color,
                visible: false,
            });
        }
        for m in &motes {
            cells.push(BulbCell {
                coord: m.coord,
                sym: m.sym_peak,
                color: config.flash_color,
                visible: false,
            });
        }
        let prev_cells = cells.clone();

        CirclesPlan {
            specs,
            rays,
            motes,
            circles,
            cells,
            prev_cells,
            char_min_dist,
            max_char_dist,
            final_rgb,
            text_lit_at: vec![None; n],
            text_rendered: vec![None; n],
            flash_rgb,
            mid_rgb,
            warm_rgb,
            settle_frames,
            pulse_start_frame,
            bloom_start_frame,
            bloom_end_frame,
            text_cool_frames,
            total_frames,
            fps,
            frame: 0,
        }
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn step(&mut self) -> Option<CirclesFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let t_secs = f as f64 / self.fps;
        let mut text_updates = Vec::new();
        let warm_dim = lerp_rgb_arr([60, 42, 18], self.warm_rgb, 0.45);
        let ray_base = self.specs.len();
        let mote_base = ray_base + self.rays.len();

        if f < self.bloom_start_frame {
            // Phase 1 & 2: circles blink on one by one with crisp starburst sparkles,
            // glitter like fairy lights, then perform 2 rhythmic breathing warm-white
            // pulses with radiating sparkles before expanding into the letters!
            let pulse_wave = if f >= self.pulse_start_frame {
                let span = (self.bloom_start_frame - self.pulse_start_frame).max(1) as f64;
                let p = ((f - self.pulse_start_frame) as f64 / span).clamp(0.0, 1.0);
                // Two smooth pulses rising stronger into the bloom: 0 -> 1 -> 0.25 -> 1.0
                let osc = ((p * std::f64::consts::TAU * 1.75).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                Some((p, osc))
            } else {
                None
            };

            for circle in &self.circles {
                if f < circle.start_frame {
                    continue;
                }
                let age = f - circle.start_frame;
                let bloom_frac = ((age + 1) as f64 / circle.bloom_frames as f64).clamp(0.0, 1.0);
                let wave = (t_secs * circle.twinkle_speed + circle.twinkle_phase).sin();
                let twinkle = (wave * 0.5 + 0.5).powf(2.0);
                // Sharp glittering sparkle peak (like a glass Christmas bulb catching light!)
                let glint_raw = (t_secs * circle.sparkle_speed + circle.sparkle_phase).sin() * 0.5 + 0.5;
                let glint = glint_raw.powf(5.5);
                // Crisp ignition starburst right as the bulb pops on!
                let ignite_glint = if age < self.settle_frames {
                    (1.0 - age as f64 / self.settle_frames as f64).powf(1.6)
                } else {
                    0.0
                };
                let pulse_glint = pulse_wave
                    .map(|(p, osc)| osc * (0.55 + 0.45 * p))
                    .unwrap_or(0.0);
                let star_level = glint.max(ignite_glint).max(pulse_glint);

                for i in circle.cell_start..(circle.cell_start + circle.cell_len) {
                    let spec = &self.specs[i];
                    let visible = pulse_wave.is_some() || bloom_frac >= spec.radial * 0.7;
                    if !visible {
                        continue;
                    }
                    let rgb = if let Some((p, osc)) = pulse_wave {
                        // Synchronized warm-white Christmas-light heartbeat building into pure light!
                        let low = lerp_rgb_arr(warm_dim, self.warm_rgb, 0.35 + p * 0.45);
                        let high = lerp_rgb_arr(self.mid_rgb, self.flash_rgb, (0.55 + p * 0.45).min(1.0));
                        let mixed = lerp_rgb_arr(low, high, osc);
                        lerp_rgb_arr(mixed, self.flash_rgb, (p * p) * 0.65)
                    } else if age < self.settle_frames {
                        let t = age as f64 / self.settle_frames as f64;
                        let rim_target = lerp_rgb_arr(self.mid_rgb, self.warm_rgb, spec.radial);
                        let core_start =
                            lerp_rgb_arr(self.flash_rgb, self.mid_rgb, spec.radial * 0.35);
                        lerp_rgb_arr(core_start, rim_target, t * t)
                    } else {
                        let base = lerp_rgb_arr(warm_dim, self.warm_rgb, 0.55 + (1.0 - spec.radial) * 0.45);
                        let boost = (twinkle * 0.65 + glint * 0.95).min(1.0) * (1.0 - spec.radial * 0.25);
                        lerp_rgb_arr(base, self.flash_rgb, boost)
                    };

                    self.cells[i].visible = true;
                    self.cells[i].color = Color::from_rgb(rgb[0], rgb[1], rgb[2]);
                }

                // Radiate sparkling star-glints around each lit bulb!
                for r_idx in circle.ray_start..(circle.ray_start + circle.ray_len) {
                    let ray = self.rays[r_idx];
                    let cell_i = ray_base + r_idx;
                    let shimmer = ((t_secs * (circle.sparkle_speed * 1.45)
                        + circle.sparkle_phase
                        + ray.phase_offset)
                        .sin()
                        * 0.5
                        + 0.5)
                        .powf(3.2);
                    let intensity = if ray.is_diagonal {
                        (star_level * 0.92 + shimmer * 0.30 - 0.32).clamp(0.0, 1.0)
                    } else {
                        (star_level * 1.05 + shimmer * 0.28 - 0.18).clamp(0.0, 1.0)
                    };

                    if intensity > 0.08 {
                        let sym = if intensity > 0.48 {
                            ray.sym_peak
                        } else {
                            ray.sym_dim
                        };
                        let col_low = lerp_rgb_arr([42, 30, 14], self.warm_rgb, 0.65);
                        let rgb = lerp_rgb_arr(col_low, self.flash_rgb, intensity.powf(0.75));
                        self.cells[cell_i].sym = sym;
                        self.cells[cell_i].visible = true;
                        self.cells[cell_i].color = Color::from_rgb(rgb[0], rgb[1], rgb[2]);
                    } else {
                        self.cells[cell_i].visible = false;
                    }
                }
            }

            // Ambient twinkling holiday fairy-light motes dancing between the bulbs!
            let pulse_boost = pulse_wave.map(|(p, osc)| 0.35 * p + 0.35 * osc).unwrap_or(0.0);
            for (mi, mote) in self.motes.iter().enumerate() {
                let cell_i = mote_base + mi;
                if f < mote.start_frame {
                    self.cells[cell_i].visible = false;
                    continue;
                }
                let tw = ((t_secs * mote.speed + mote.phase).sin() * 0.5 + 0.5).powf(4.5);
                let lvl = (tw + pulse_boost * 0.65).clamp(0.0, 1.0);
                if lvl > 0.22 {
                    let sym = if lvl > 0.58 { mote.sym_peak } else { "'" };
                    let rgb = lerp_rgb_arr(self.warm_rgb, self.flash_rgb, lvl);
                    let scaled = lerp_rgb_arr([24, 18, 10], rgb, lvl);
                    self.cells[cell_i].sym = sym;
                    self.cells[cell_i].visible = true;
                    self.cells[cell_i].color = Color::from_rgb(scaled[0], scaled[1], scaled[2]);
                } else {
                    self.cells[cell_i].visible = false;
                }
            }
        } else {
            // Phase 3: Each pulsing circle blooms outward — waves of bright white light
            // progressively wash from every circle center across the letters, while the
            // orbs and sparkles dissolve smoothly so there is zero hard cut!
            let expand_span = (self.bloom_end_frame - self.bloom_start_frame).max(1) as f64;
            let expand_t = ((f - self.bloom_start_frame) as f64 / expand_span).clamp(0.0, 1.0);
            let eased_expand = 1.0 - (1.0 - expand_t) * (1.0 - expand_t);
            let current_wave_r = eased_expand * (self.max_char_dist + 0.5);

            // Smoothly dissolve the orb overlays as the expanding wave of lit letters overtakes them.
            let orb_fade_t = (expand_t * 1.45).clamp(0.0, 1.0);
            for (i, spec) in self.specs.iter().enumerate() {
                // Outer rim cells fade out smoothly as light expands past them, then cores melt away.
                let cutoff = 1.0 - spec.radial * 0.55;
                if orb_fade_t < cutoff {
                    let local_fade = (orb_fade_t / cutoff.max(0.01)).clamp(0.0, 1.0);
                    let rgb = lerp_rgb_arr(self.flash_rgb, [24, 20, 14], local_fade * local_fade);
                    self.cells[i].visible = true;
                    self.cells[i].color = Color::from_rgb(rgb[0], rgb[1], rgb[2]);
                } else {
                    self.cells[i].visible = false;
                }
            }

            // Starburst rays & ambient sparkles twinkle out gracefully during the bloom!
            let sparkle_fade = (1.0 - expand_t * 1.15).clamp(0.0, 1.0);
            for (r_idx, ray) in self.rays.iter().enumerate() {
                let cell_i = ray_base + r_idx;
                let tw = ((t_secs * 6.5 + ray.phase_offset).sin() * 0.5 + 0.5).powf(2.0);
                let lvl = sparkle_fade * (0.45 + 0.55 * tw);
                if lvl > 0.14 {
                    let rgb = lerp_rgb_arr([24, 18, 10], self.flash_rgb, lvl);
                    self.cells[cell_i].sym = if lvl > 0.55 { ray.sym_peak } else { "'" };
                    self.cells[cell_i].visible = true;
                    self.cells[cell_i].color = Color::from_rgb(rgb[0], rgb[1], rgb[2]);
                } else {
                    self.cells[cell_i].visible = false;
                }
            }
            for (mi, mote) in self.motes.iter().enumerate() {
                let cell_i = mote_base + mi;
                let tw = ((t_secs * mote.speed * 1.3 + mote.phase).sin() * 0.5 + 0.5).powf(2.5);
                let lvl = sparkle_fade * tw;
                if lvl > 0.16 {
                    let rgb = lerp_rgb_arr([24, 18, 10], self.flash_rgb, lvl);
                    self.cells[cell_i].sym = if lvl > 0.55 { mote.sym_peak } else { "'" };
                    self.cells[cell_i].visible = true;
                    self.cells[cell_i].color = Color::from_rgb(rgb[0], rgb[1], rgb[2]);
                } else {
                    self.cells[cell_i].visible = false;
                }
            }

            // Light up every letter character smoothly as the expanding circular light waves reach it!
            for idx in 0..self.final_rgb.len() {
                if self.text_lit_at[idx].is_none()
                    && (self.char_min_dist[idx] <= current_wave_r || f >= self.bloom_end_frame)
                {
                    self.text_lit_at[idx] = Some(f);
                }

                if let Some(lit_at) = self.text_lit_at[idx] {
                    let age = f.saturating_sub(lit_at);
                    if age < self.text_cool_frames {
                        let t = age as f64 / self.text_cool_frames as f64;
                        let rgb = lerp_rgb_arr(self.flash_rgb, self.final_rgb[idx], t * t);
                        let color = Color::from_rgb(rgb[0], rgb[1], rgb[2]);
                        if self.text_rendered[idx] != Some(color) {
                            self.text_rendered[idx] = Some(color);
                            text_updates.push(TextUpdate::ShowColor(idx, color));
                        }
                    } else if self.text_rendered[idx].is_some() {
                        self.text_rendered[idx] = None;
                        text_updates.push(TextUpdate::RestoreFinal(idx));
                    }
                }
            }
        }

        let mut bulb_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .cells
            .iter()
            .zip(self.prev_cells.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                bulb_updates.push((i, cur));
            }
        }

        Some(CirclesFrame {
            bulb_updates,
            text_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Circles {
    config: CirclesConfig,
    chars: Vec<(CharId, ColorPair)>,
    bulb_ids: Vec<CharId>,
    plan: Option<CirclesPlan>,
}

impl Circles {
    pub fn new(config: CirclesConfig) -> Self {
        Circles {
            config,
            chars: Vec::new(),
            bulb_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Circles {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Circles {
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
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = CirclesPlan::build(
            &self.config,
            &canvas,
            &coords,
            &final_colors,
            frame_rate,
            &mut ctx.rng,
        );

        self.bulb_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.cell_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 1;
            ctx.terminal.set_character_visibility(id, false);
            self.bulb_ids.push(id);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let cf = self.plan.as_mut()?.step()?;

        for (i, cell) in cf.bulb_updates {
            let id = self.bulb_ids[i];
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            ch.motion.set_coordinate(cell.coord);
            ch.animation.set_appearance(
                cell.sym,
                false,
                Some(cell.sym),
                Some(ColorPair::new(Some(cell.color), None)),
            );
            ctx.terminal.set_character_visibility(id, cell.visible);
        }

        for upd in cf.text_updates {
            match upd {
                TextUpdate::ShowColor(idx, color) => {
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
                    ctx.terminal.set_character_visibility(id, true);
                }
                TextUpdate::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                    ctx.terminal.set_character_visibility(id, true);
                }
            }
        }

        Some(ctx.frame())
    }
}
