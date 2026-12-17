//! Soda splash effect: a tilted soda can pours precise parabolic arcs of fizzy
//! soda that land and splash into the empty letter-shaped glasses, filling them
//! from bottom to top with sparkling liquid and frothy foam.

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
pub struct SodaConfig {
    /// Translucent tint of the empty letter-shaped glasses before filling.
    #[arg(long = "glass-color", default_value = "384C66", value_parser = parse_color)]
    pub glass_color: Color,

    /// Color of the frothy cola foam and fizzy carbonation bubbles.
    #[arg(long = "foam-color", default_value = "EFE0C6", value_parser = parse_color)]
    pub foam_color: Color,

    /// Primary color of the soda can body.
    #[arg(long = "can-color", default_value = "DC2626", value_parser = parse_color)]
    pub can_color: Color,

    /// Space separated, unquoted, list of colors for the filled soda gradient (bottom to top).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        value_parser = parse_color,
        default_values = ["4A200B", "7B3412", "A64B1A"]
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

    /// Direction of the filled soda color gradient.
    #[arg(
        long = "final-gradient-direction",
        default_value = "vertical",
        value_parser = parse_gradient_direction
    )]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ParticleCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub bg: Option<Color>,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GlassUpdate {
    SetColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct SodaFrame {
    pub glass_updates: Vec<GlassUpdate>,
    pub overlay_updates: Vec<(usize, ParticleCell)>,
}

const CAN_CELL_COUNT: usize = 240;
const STREAM_POOL_COUNT: usize = 32;
const SPLASH_POOL_COUNT: usize = 26;
pub(crate) const OVERLAY_COUNT: usize = CAN_CELL_COUNT + STREAM_POOL_COUNT + SPLASH_POOL_COUNT;

/// Layer ordering for overlay cells: the 3D can renders cleanly in front of
/// the cola stream and splash droplets so upward splashes never punch holes
/// through the can silhouette.
pub(crate) fn overlay_layer(i: usize) -> i64 {
    if i < CAN_CELL_COUNT {
        4
    } else if i < CAN_CELL_COUNT + STREAM_POOL_COUNT {
        3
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
        [
            byte(hex[0], hex[1]),
            byte(hex[2], hex[3]),
            byte(hex[4], hex[5]),
        ]
    } else {
        [255, 170, 50]
    }
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f64) + ((y as f64) - (x as f64)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::from_rgb(mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]))
}

/// Segment input characters into letter-shaped glass vessels (8-connected, left-to-right).
fn build_letter_glasses(coords: &[Coord]) -> Vec<Vec<usize>> {
    let n = coords.len();
    if n == 0 {
        return Vec::new();
    }
    let mut coord_to_idx: HashMap<Coord, usize> = HashMap::with_capacity(n);
    for (i, &c) in coords.iter().enumerate() {
        coord_to_idx.insert(c, i);
    }

    let mut visited = vec![false; n];
    let mut raw: Vec<Vec<usize>> = Vec::new();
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
            let c = coords[u];
            for dc in -1..=1 {
                for dr in -1..=1 {
                    if dc == 0 && dr == 0 {
                        continue;
                    }
                    let nb = Coord::new(c.column + dc, c.row + dr);
                    if let Some(&v) = coord_to_idx.get(&nb) {
                        if !visited[v] {
                            visited[v] = true;
                            queue.push_back(v);
                        }
                    }
                }
            }
        }
        raw.push(comp);
    }

    let mut glasses: Vec<Vec<usize>> = Vec::new();
    let single = raw.len() == 1;
    for comp in raw {
        let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
        let max_c = comp.iter().map(|&i| coords[i].column).max().unwrap_or(0);
        let width = max_c - min_c + 1;
        if single && width > 10 {
            let parts = (width / 7).clamp(2, 7) as usize;
            let chunk_w = ((width as usize) + parts - 1) / parts;
            let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); parts];
            for idx in comp {
                let b = ((coords[idx].column - min_c) as usize / chunk_w).min(parts - 1);
                buckets[b].push(idx);
            }
            for b in buckets {
                if !b.is_empty() {
                    glasses.push(b);
                }
            }
        } else {
            glasses.push(comp);
        }
    }

    glasses.sort_by_key(|g| g.iter().map(|&i| coords[i].column).min().unwrap_or(0));
    glasses
}

struct GlassVessel {
    members: Vec<usize>,
    center_x: f64,
    min_row: i64,
    max_row: i64,
    pour_start: usize,
    pour_end: usize,
    fill_start: usize,
    fill_end: usize,
    can_x: f64,
}

struct SplashDrop {
    active: bool,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    age: usize,
    max_age: usize,
    sym: &'static str,
    is_foam: bool,
}

/// Spout offset from `(can_x, can_y)` in cell coordinates for the large 3D
/// tilted cylindrical aluminum soda can.
const SPOUT_DX: f64 = 10.5;
const SPOUT_DY: f64 = -3.5;

/// Large (~25x13 cells), realistically shaped 3D-shaded cylindrical aluminum
/// soda can with continuous Phong specular lighting, elliptical metallic lid
/// with recessed opening & pull-tab, tapered brushed-aluminum neck, rounded
/// base bevel, and half-block anti-aliased edges.
fn tilted_can_cells(
    can_x: i64,
    can_y: i64,
    pouring: bool,
    can_color: Color,
    canvas: &Canvas,
) -> [ParticleCell; CAN_CELL_COUNT] {
    let base_rgb = color_rgb(&can_color);
    let silver_base = [194u8, 206, 220];
    let white_rgb = [255u8, 255, 255];
    let dark_steel = [68u8, 80, 96];
    let opening = Color::from_rgb(20, 14, 12);

    let blank = ParticleCell {
        coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
        sym: " ",
        fg: Color::from_rgb(203, 213, 225),
        bg: None,
        visible: false,
    };
    let mut out = [blank; CAN_CELL_COUNT];
    let mut count = 0usize;

    let angle = if pouring { -0.62f64 } else { -0.48f64 };
    let cos_a = angle.cos();
    let sin_a = angle.sin();
    let half_len = 11.4f64;
    let body_r = 5.65f64;

    // Helper: sample whether point `(px, py)` (aspect-corrected) lies inside the can silhouette,
    // returning `(u, v, max_r)` if inside.
    let eval = |px: f64, py: f64| -> Option<(f64, f64, f64)> {
        let u = px * cos_a + py * sin_a;
        let v = -px * sin_a + py * cos_a;
        if u < -half_len || u > half_len + 1.2 {
            return None;
        }
        // Elliptical curved end-cap at bottom (-half_len) and visible 3D elliptical lid at top (+half_len)!
        let max_r = if u < -half_len + 1.9 {
            // Rounded tucked-in bottom aluminum base bevel
            let t = ((u + half_len) / 1.9).clamp(0.0, 1.0);
            body_r * (0.70 + 0.30 * t.sqrt())
        } else if u <= half_len - 2.8 {
            // Straight cylindrical body
            body_r
        } else if u <= half_len - 0.6 {
            // Smoothly tapered aluminum shoulder/neck narrowing toward the top rim!
            let t = ((u - (half_len - 2.8)) / 2.2).clamp(0.0, 1.0);
            body_r * (1.0 - 0.22 * t * t)
        } else {
            // Visible 3D elliptical lid rim face facing down-right!
            let t = ((u - (half_len - 0.6)) / 1.8).clamp(0.0, 1.0);
            let lid_r = body_r * 0.78;
            lid_r * (1.0 - t * t).max(0.0).sqrt()
        };
        if v.abs() <= max_r && max_r > 0.1 {
            Some((u, v, max_r))
        } else {
            None
        }
    };

    // Shade an interior point `(u, v, max_r)` using true 3D cylindrical surface normals!
    let shade = |u: f64, v: f64, max_r: f64| -> Color {
        let vn = (v / max_r.max(0.1)).clamp(-1.0, 1.0);
        // Surface normal angle on cylinder cross-section: nz faces viewer, ny faces up-left.
        let nz = (1.0 - vn * vn).max(0.0).sqrt();
        // Light source above-front-left gives a glossy curved cylindrical highlight + bounce light!
        let ndotl = (vn * 0.62 + nz * 0.78).clamp(0.0, 1.0);
        let spec = (vn * 0.80 + nz * 0.60).clamp(0.0, 1.0).powf(10.0);
        // Subtle rim bounce light at bottom underside so the cylinder visibly wraps in 3D.
        let bounce = ((-vn - 0.55).max(0.0) / 0.45).clamp(0.0, 1.0) * 0.18;

        let is_lid_face = u > half_len - 0.6;
        let is_lid_rim = u > half_len - 0.95 && u <= half_len - 0.45;
        let is_neck = u > half_len - 2.8 && u <= half_len - 0.6;
        let is_bottom_rim = u < -half_len + 1.85;

        if is_lid_face {
            // Recessed metallic lid interior with dark oval drinking spout near the lower edge + pull-tab!
            let spout_dist = ((u - (half_len + 0.15)) / 0.75).hypot((vn + 0.44) / 0.34);
            let tab_dist = ((u - (half_len + 0.05)) / 0.55).hypot((vn - 0.25) / 0.28);
            if spout_dist < 1.0 {
                return opening;
            }
            if tab_dist < 0.75 {
                return Color::from_rgb(245, 249, 255);
            }
            let rim_edge = (v.abs() / max_r.max(0.1)) > 0.76 || is_lid_rim;
            if rim_edge {
                lerp_rgb(dark_steel, white_rgb, (0.55 + ndotl * 0.45).min(1.0))
            } else {
                lerp_rgb(dark_steel, silver_base, 0.35 + ndotl * 0.55)
            }
        } else if is_neck || is_bottom_rim {
            // Brushed aluminum neck & base bevel with sharp metallic specular streak!
            let lit = lerp_rgb(dark_steel, silver_base, (0.25 + ndotl * 0.75 + bounce).min(1.0));
            lerp_rgb(color_rgb(&lit), white_rgb, spec * 0.92)
        } else {
            // Cylindrical crimson soda label with wrapped white wave ribbon & 3D shading!
            let wave_v = (u * 0.42).sin() * 1.35 * nz.max(0.45);
            let on_ribbon = (v - wave_v).abs() < 0.85;
            let on_pin = (v - (wave_v - 1.75)).abs() < 0.26;
            let surface_rgb = if on_ribbon || on_pin {
                white_rgb
            } else {
                base_rgb
            };
            let shadow_rgb = if on_ribbon || on_pin {
                [135u8, 140, 152]
            } else {
                [38u8, 5, 6]
            };
            let diffuse = lerp_rgb(shadow_rgb, surface_rgb, (0.18 + ndotl * 0.82 + bounce).min(1.0));
            lerp_rgb(color_rgb(&diffuse), white_rgb, spec * 0.72)
        }
    };

    // Anti-aliased sub-row sampling: each cell tests its upper half (dy*2 + 0.5) and lower half (dy*2 - 0.5)!
    for dy in -6i64..=7i64 {
        for dx in -13i64..=13i64 {
            if count >= CAN_CELL_COUNT {
                break;
            }
            let coord = Coord::new(can_x + dx, can_y + dy);
            if !canvas.coord_is_in_canvas(coord) {
                continue;
            }
            let px = dx as f64;
            let top_hit = eval(px, dy as f64 * 2.0 + 0.5);
            let bot_hit = eval(px, dy as f64 * 2.0 - 0.5);

            let (sym, fg, bg) = match (top_hit, bot_hit) {
                (Some((ut, vt, rt)), Some((ub, vb, rb))) => {
                    let ct = shade(ut, vt, rt);
                    let cb = shade(ub, vb, rb);
                    if ct == cb {
                        ("█", ct, None)
                    } else {
                        ("▀", ct, Some(cb))
                    }
                }
                (Some((ut, vt, rt)), None) => ("▀", shade(ut, vt, rt), None),
                (None, Some((ub, vb, rb))) => ("▄", shade(ub, vb, rb), None),
                (None, None) => continue,
            };

            out[count] = ParticleCell {
                coord,
                sym,
                fg,
                bg,
                visible: true,
            };
            count += 1;
        }
    }

    out
}

pub(crate) struct SodaPlan {
    coords: Vec<Coord>,
    vessels: Vec<GlassVessel>,
    final_rgb: Vec<[u8; 3]>,
    glass_rgb: [u8; 3],
    foam_rgb: [u8; 3],
    soda_stream_rgb: [u8; 3],
    can_color: Color,
    can_y: f64,
    entry_x: f64,
    exit_x: f64,
    flight_frames: usize,
    exit_end_frame: usize,
    total_frames: usize,
    fps: f64,
    /// Per-char last rendered color (None = restored to final ColorPair).
    rendered_color: Vec<Option<Color>>,
    /// Per-char sparkle phase for carbonation fizz.
    fizz_seed: Vec<f64>,
    overlay: Vec<ParticleCell>,
    prev_overlay: Vec<ParticleCell>,
    splashes: Vec<SplashDrop>,
    rng_stream: Vec<f64>,
    rng_cursor: usize,
    frame: usize,
}

impl SodaPlan {
    pub fn build(
        config: &SodaConfig,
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

        let raw_glasses = build_letter_glasses(coords);
        let num_glasses = raw_glasses.len().max(1);

        let can_y = (canvas.text_top + 10)
            .min(canvas.top - 5)
            .max(canvas.text_top + 4) as f64;
        let can_lead_x = 18.5f64;

        let entry_frames = ((0.45 * fps).round() as usize).max(4);
        let flight_frames = ((0.20 * fps).round() as usize).max(3);
        let move_frames = ((0.18 * fps).round() as usize).max(2);
        let target_pour_secs = (2.2 + num_glasses as f64 * 0.42).clamp(2.6, 5.2);
        let per_glass_pour =
            (((target_pour_secs * fps) / num_glasses as f64).round() as usize).max(flight_frames + 6);
        let exit_frames = ((0.55 * fps).round() as usize).max(5);
        let fizz_hold_frames = ((1.45 * fps).round() as usize).max(4);

        let mut vessels = Vec::with_capacity(raw_glasses.len());
        let mut cursor = entry_frames;
        for (i, members) in raw_glasses.into_iter().enumerate() {
            let min_c = members.iter().map(|&idx| coords[idx].column).min().unwrap_or(1);
            let max_c = members.iter().map(|&idx| coords[idx].column).max().unwrap_or(1);
            let min_row = members.iter().map(|&idx| coords[idx].row).min().unwrap_or(1);
            let max_row = members.iter().map(|&idx| coords[idx].row).max().unwrap_or(1);
            let center_x = (min_c + max_c) as f64 * 0.5;
            let can_x = (center_x - can_lead_x).max((canvas.left + 10) as f64);

            let pour_start = cursor;
            let pour_end = pour_start + per_glass_pour;
            let fill_start = pour_start + flight_frames;
            let fill_end = pour_end + (flight_frames / 2);

            vessels.push(GlassVessel {
                members,
                center_x,
                min_row,
                max_row,
                pour_start,
                pour_end,
                fill_start,
                fill_end,
                can_x,
            });
            cursor = pour_end + if i + 1 < num_glasses { move_frames } else { 0 };
        }

        let last_fill_end = vessels.last().map(|v| v.fill_end).unwrap_or(entry_frames);
        let exit_start = vessels.last().map(|v| v.pour_end).unwrap_or(entry_frames);
        let exit_end_frame = (exit_start + exit_frames).max(last_fill_end);
        let total_frames = exit_end_frame + fizz_hold_frames;

        let entry_x = (canvas.left - 14) as f64;
        let exit_x = (canvas.right + 14) as f64;

        let glass_rgb = color_rgb(&config.glass_color);
        let foam_rgb = color_rgb(&config.foam_color);
        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([255, 165, 36])
            })
            .collect();
        let soda_stream_rgb = config
            .final_gradient_stops
            .get(config.final_gradient_stops.len() / 2)
            .map(color_rgb)
            .unwrap_or([255, 165, 36]);

        let mut fizz_seed = Vec::with_capacity(n);
        for _ in 0..n {
            fizz_seed.push(rng.random() * 100.0);
        }

        // Pre-draw deterministic RNG values for splash velocities.
        let mut rng_stream = Vec::with_capacity(1024);
        for _ in 0..1024 {
            rng_stream.push(rng.random());
        }

        let blank = ParticleCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.foam_color,
            bg: None,
            visible: false,
        };
        let overlay = vec![blank; OVERLAY_COUNT];
        let prev_overlay = vec![blank; OVERLAY_COUNT];

        let splashes = (0..SPLASH_POOL_COUNT)
            .map(|_| SplashDrop {
                active: false,
                x: 0.0,
                y: 0.0,
                vx: 0.0,
                vy: 0.0,
                age: 0,
                max_age: 1,
                sym: "'",
                is_foam: false,
            })
            .collect();

        SodaPlan {
            coords: coords.to_vec(),
            vessels,
            final_rgb,
            glass_rgb,
            foam_rgb,
            soda_stream_rgb,
            can_color: config.can_color,
            can_y,
            entry_x,
            exit_x,
            flight_frames,
            exit_end_frame,
            total_frames,
            fps,
            rendered_color: vec![Some(config.glass_color); n],
            fizz_seed,
            overlay,
            prev_overlay,
            splashes,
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

    fn smoothstep(t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<SodaFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        // Clear transient overlay cells; we'll write active can, stream, splashes below.
        for cell in &mut self.overlay {
            cell.visible = false;
        }

        // Determine can position and whether it is currently pouring into a vessel.
        let mut can_pos: Option<(f64, f64)> = None;
        let mut pouring_vessel: Option<usize> = None;

        if !self.vessels.is_empty() {
            let first = &self.vessels[0];
            let last = &self.vessels[self.vessels.len() - 1];
            if f < first.pour_start {
                let t = Self::smoothstep((f + 1) as f64 / first.pour_start.max(1) as f64);
                let x = self.entry_x + (first.can_x - self.entry_x) * t;
                can_pos = Some((x, self.can_y));
            } else if f >= last.pour_end {
                if f < self.exit_end_frame {
                    let span = (self.exit_end_frame - last.pour_end).max(1);
                    let t = Self::smoothstep((f - last.pour_end + 1) as f64 / span as f64);
                    let x = last.can_x + (self.exit_x - last.can_x) * t;
                    let y = self.can_y + t * 2.0;
                    can_pos = Some((x, y));
                }
            } else {
                for (i, v) in self.vessels.iter().enumerate() {
                    if f >= v.pour_start && f < v.pour_end {
                        let bob = ((f - v.pour_start) as f64 / self.fps * 9.0).sin() * 0.25;
                        can_pos = Some((v.can_x, self.can_y + bob));
                        pouring_vessel = Some(i);
                        break;
                    }
                    if i + 1 < self.vessels.len() {
                        let next_v = &self.vessels[i + 1];
                        if f >= v.pour_end && f < next_v.pour_start {
                            let span = (next_v.pour_start - v.pour_end).max(1);
                            let t = Self::smoothstep((f - v.pour_end + 1) as f64 / span as f64);
                            let x = v.can_x + (next_v.can_x - v.can_x) * t;
                            let hop = (t * std::f64::consts::PI).sin() * 1.2;
                            can_pos = Some((x, self.can_y + hop));
                            break;
                        }
                    }
                }
            }
        }

        // 1. Render tilted soda can sprite.
        if let Some((cx, cy)) = can_pos {
            let can_cells = tilted_can_cells(
                cx.round() as i64,
                cy.round() as i64,
                pouring_vessel.is_some(),
                self.can_color,
                canvas,
            );
            for (i, cell) in can_cells.into_iter().enumerate() {
                self.overlay[i] = cell;
            }
        }

        // 2. Render precise parabolic soda stream from the can's spout into the target glass.
        let mut active_splash_origin: Option<(f64, f64)> = None;
        for (v_idx, v) in self.vessels.iter().enumerate() {
            let stream_end = v.pour_end + self.flight_frames;
            if f < v.pour_start || f >= stream_end {
                continue;
            }
            let spout_x = v.can_x + SPOUT_DX;
            let spout_y = self.can_y + SPOUT_DY;

            let fill_frac = if f < v.fill_start {
                0.0
            } else {
                ((f - v.fill_start) as f64 / (v.fill_end - v.fill_start).max(1) as f64)
                    .clamp(0.0, 1.0)
            };
            let target_x = v.center_x;
            let target_y = v.min_row as f64 + (v.max_row - v.min_row) as f64 * fill_frac;

            let head_u = ((f - v.pour_start + 1) as f64 / self.flight_frames.max(1) as f64)
                .clamp(0.0, 1.0);
            let tail_u = if f >= v.pour_end {
                ((f - v.pour_end) as f64 / self.flight_frames.max(1) as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };

            if head_u >= 0.95 && tail_u < 0.85 {
                active_splash_origin = Some((target_x, target_y));
            }

            let arc_lift = 1.6f64;
            let phase = (f as f64 * 0.35) % 1.0;
            let stream_syms = ["█", "▓", "▒", "▓", "░"];

            if pouring_vessel == Some(v_idx) || tail_u < 1.0 {
                for s in 0..STREAM_POOL_COUNT {
                    let frac = (s as f64 + phase) / STREAM_POOL_COUNT as f64;
                    let u = tail_u + frac * (head_u - tail_u);
                    if u < tail_u || u > head_u || head_u <= tail_u {
                        continue;
                    }
                    let sx = spout_x + (target_x - spout_x) * u;
                    let sy = spout_y + (target_y - spout_y) * u + arc_lift * 4.0 * u * (1.0 - u);
                    let coord = Coord::new(sx.round() as i64, sy.round() as i64);
                    if !canvas.coord_is_in_canvas(coord) {
                        continue;
                    }
                    let sym = stream_syms[(s + f / 2) % stream_syms.len()];
                    let fg = if s % 5 == 0 || u > 0.88 {
                        lerp_rgb(self.soda_stream_rgb, self.foam_rgb, 0.72)
                    } else {
                        Color::from_rgb(
                            self.soda_stream_rgb[0],
                            self.soda_stream_rgb[1],
                            self.soda_stream_rgb[2],
                        )
                    };
                    self.overlay[CAN_CELL_COUNT + s] = ParticleCell {
                        coord,
                        sym,
                        fg,
                        bg: None,
                        visible: true,
                    };
                }
            }
        }

        // 3. Spawn & step fizzy splash droplets bursting from the glass rim on impact.
        let dt = 1.0 / self.fps;
        if let Some((ox, oy)) = active_splash_origin {
            let spawn_cadence = ((0.025 * self.fps).round() as usize).max(1);
            if f % spawn_cadence == 0 {
                let mut spawned = 0;
                for i in 0..self.splashes.len() {
                    if !self.splashes[i].active {
                        let r1 = self.next_rand();
                        let r2 = self.next_rand();
                        let r3 = self.next_rand();
                        let r4 = self.next_rand();
                        let sym = if r3 < 0.35 {
                            "'"
                        } else if r3 < 0.7 {
                            ","
                        } else {
                            "."
                        };
                        self.splashes[i] = SplashDrop {
                            active: true,
                            x: ox + (r1 - 0.5) * 3.0,
                            y: oy + 0.4,
                            vx: (r1 - 0.5) * 26.0,
                            vy: 7.0 + r2 * 9.5,
                            age: 0,
                            max_age: ((0.22 + r4 * 0.22) * self.fps).round().max(3.0) as usize,
                            sym,
                            is_foam: r4 > 0.42,
                        };
                        spawned += 1;
                        if spawned >= 2 {
                            break;
                        }
                    }
                }
            }
        }

        let gravity = 38.0;
        for (i, drop) in self.splashes.iter_mut().enumerate() {
            if !drop.active {
                continue;
            }
            drop.age += 1;
            if drop.age >= drop.max_age {
                drop.active = false;
                continue;
            }
            drop.x += drop.vx * dt;
            drop.y += drop.vy * dt;
            drop.vy -= gravity * dt;
            let coord = Coord::new(drop.x.round() as i64, drop.y.round() as i64);
            if canvas.coord_is_in_canvas(coord) {
                let fg = if drop.is_foam {
                    Color::from_rgb(self.foam_rgb[0], self.foam_rgb[1], self.foam_rgb[2])
                } else {
                    Color::from_rgb(
                        self.soda_stream_rgb[0],
                        self.soda_stream_rgb[1],
                        self.soda_stream_rgb[2],
                    )
                };
                self.overlay[CAN_CELL_COUNT + STREAM_POOL_COUNT + i] = ParticleCell {
                    coord,
                    sym: drop.sym,
                    fg,
                    bg: None,
                    visible: true,
                };
            }
        }

        // 4. Update each letter-shaped glass's liquid fill level, frothy foam top, and rising fizz!
        let mut glass_updates = Vec::new();
        let t_secs = f as f64 / self.fps;
        let final_settle_start = self.total_frames.saturating_sub(((0.35 * self.fps).round() as usize).max(2));

        for v in &self.vessels {
            let span_rows = (v.max_row - v.min_row + 1).max(1) as f64;
            let fill_frac = if f < v.fill_start {
                0.0
            } else if f >= v.fill_end {
                1.0
            } else {
                (f - v.fill_start) as f64 / (v.fill_end - v.fill_start).max(1) as f64
            };
            let surface_row = v.min_row as f64 + fill_frac * span_rows;

            for &char_idx in &v.members {
                let row = self.coords[char_idx].row as f64;
                let target_color = if f >= final_settle_start {
                    None
                } else if fill_frac <= 0.0 || row > surface_row {
                    // Empty frosted glass above the liquid level.
                    Some(Color::from_rgb(
                        self.glass_rgb[0],
                        self.glass_rgb[1],
                        self.glass_rgb[2],
                    ))
                } else {
                    let depth_below_surface = surface_row - row;
                    if fill_frac < 1.0 && depth_below_surface <= 1.25 {
                        // Frothy white-cream foam riding the rising soda surface!
                        let foam_mix = (1.0 - depth_below_surface / 1.25).clamp(0.0, 1.0);
                        Some(lerp_rgb(
                            self.final_rgb[char_idx],
                            self.foam_rgb,
                            0.55 + foam_mix * 0.45,
                        ))
                    } else if row as i64 == v.max_row && f < v.fill_end + ((0.45 * self.fps).round() as usize) {
                        // Brief frothy foam head settling at the top rim once filled!
                        let age = f.saturating_sub(v.fill_end) as f64;
                        let settle = (age / (0.45 * self.fps).max(1.0)).clamp(0.0, 1.0);
                        Some(lerp_rgb(self.foam_rgb, self.final_rgb[char_idx], settle))
                    } else {
                        // Sparkling carbonation bubbles rising inside the filled soda!
                        let wave = ((t_secs * 7.5 - row * 0.9 + self.fizz_seed[char_idx]).sin() * 0.5 + 0.5).powf(9.0);
                        if wave > 0.25 {
                            Some(lerp_rgb(self.final_rgb[char_idx], self.foam_rgb, wave * 0.8))
                        } else {
                            Some(Color::from_rgb(
                                self.final_rgb[char_idx][0],
                                self.final_rgb[char_idx][1],
                                self.final_rgb[char_idx][2],
                            ))
                        }
                    }
                };

                match target_color {
                    Some(color) => {
                        if self.rendered_color[char_idx] != Some(color) {
                            self.rendered_color[char_idx] = Some(color);
                            glass_updates.push(GlassUpdate::SetColor(char_idx, color));
                        }
                    }
                    None => {
                        if self.rendered_color[char_idx].is_some() {
                            self.rendered_color[char_idx] = None;
                            glass_updates.push(GlassUpdate::RestoreFinal(char_idx));
                        }
                    }
                }
            }
        }

        // Diff overlay cells.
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

        Some(SodaFrame {
            glass_updates,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Soda {
    config: SodaConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<SodaPlan>,
}

impl Soda {
    pub fn new(config: SodaConfig) -> Self {
        Soda {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Soda {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Soda {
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
        let glass_pair = ColorPair::new(Some(self.config.glass_color), None);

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
                let sym = ch.input_symbol.clone();
                let uses_pre = ch.uses_input_preexisting_colors;
                ch.animation
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(glass_pair));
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
        let plan = SodaPlan::build(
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

        for upd in sf.glass_updates {
            match upd {
                GlassUpdate::SetColor(idx, color) => {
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
                GlassUpdate::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                }
            }
        }

        for (i, cell) in sf.overlay_updates {
            let id = self.overlay_ids[i];
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            ch.motion.set_coordinate(cell.coord);
            ch.animation.set_appearance(
                cell.sym,
                false,
                Some(cell.sym),
                Some(ColorPair::new(Some(cell.fg), cell.bg)),
            );
            ctx.terminal.set_character_visibility(id, cell.visible);
        }

        Some(ctx.frame())
    }
}
