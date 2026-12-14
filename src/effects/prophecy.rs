//! Prophecy effect: inspired by Deltarune's animated stained-glass prophecy
//! panels. Glowing azure stained-glass waves and arcane motes shimmer across
//! the framed panel and text, gradually decelerate to a complete halt, spiderweb
//! with luminous cracks as the entire glass turns pale icy blue, and shatter
//! gracefully into sparkling crystalline shards before the wordmark resolves.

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
    /// Colors for the final resolved text gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#bae6fd", "#7dd3fc", "#e0f2fe"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "vertical", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Deep Deltarune prophecy stained-glass azure base color.
    #[arg(long = "panel-blue", default_value = "#1d4ed8", value_parser = parse_color)]
    pub panel_blue: Color,

    /// Luminous pale ice-blue color the panel turns as it cracks and shatters.
    #[arg(long = "pale-blue", default_value = "#dff6ff", value_parser = parse_color)]
    pub pale_blue: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextCellState {
    pub coord: Coord,
    pub fg: Option<Color>, // None = restore final ColorPair
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PanelOverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct ProphecyFrame {
    pub text_updates: Vec<(usize, TextCellState)>,
    pub overlay_updates: Vec<(usize, PanelOverlayCell)>,
}

const FRAME_POOL: usize = 960; // stained-glass panel border, interior shimmer, cracks, and shattered panel shards
const MOTE_POOL: usize = 64; // drifting prophecy motes + shimmering shatter dust
pub(crate) const OVERLAY_COUNT: usize = FRAME_POOL + MOTE_POOL;

pub(crate) fn overlay_layer(_i: usize) -> i64 {
    // Panel glass + motes sit on layer 1 (motes at higher slot indices so they
    // sparkle above the stained glass without punching holes over layer-2 letters).
    1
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
        [29, 78, 216]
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

#[derive(Clone, Copy)]
enum PanelCellKind {
    Border(&'static str),
    Glass,
    CrackLine(&'static str),
}

struct PanelCellSpec {
    coord: Coord,
    kind: PanelCellKind,
    shard_id: usize,
    crack_threshold: f64,
    shatter_vx: f64,
    shatter_vy: f64,
    shatter_delay: usize,
    shatter_life: usize,
    glint_phase: f64,
    shard_sym: &'static str,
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
    // Post-shatter stardust burst
    burst_vx: f64,
    burst_vy: f64,
    burst_life: usize,
}

pub(crate) struct ProphecyPlan {
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    is_text_seam: Vec<bool>,
    text_shards: Vec<TextShard>,
    panel_cells: Vec<PanelCellSpec>,
    motes: Vec<ProphecyMote>,
    panel_blue: [u8; 3],
    panel_deep: [u8; 3],
    panel_glow: [u8; 3],
    pale_blue: [u8; 3],
    crack_white: [u8; 3],
    /// Pre-integrated animation phase `anim_phase[f]` that flows smoothly,
    /// decelerates smoothly to 0, and stays completely frozen at stop!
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
    overlay: Vec<PanelOverlayCell>,
    prev_overlay: Vec<PanelOverlayCell>,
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

        // Dramatic Deltarune prophecy timeline:
        // 1. Animated glowing panel (0.0 -> 2.35s)
        // 2. Animation slows down smoothly (2.35s -> 3.60s)
        // 3. Complete frozen stillness (3.60s -> 4.20s)
        // 4. Cracks spread all over & panel + letters turn very light blue (4.20s -> 5.45s)
        // 5. Beautiful crystalline shatter drifting & sparkling away (5.45s -> 7.65s)
        // 6. Quiet pale-blue wordmark resolves cleanly at end (7.65s -> 9.05s)
        let slow_start = unit(2.35);
        let stop_frame = slow_start + unit(1.25);
        let crack_start = stop_frame + unit(0.60);
        let shatter_frame = crack_start + unit(1.25);
        let shatter_dur = unit(2.20);
        let shatter_end = shatter_frame + shatter_dur;
        let resolve_start = shatter_end;
        let resolve_end = resolve_start + unit(0.95);
        let total_frames = resolve_end + unit(1.10);

        // Pre-integrate animation phase so deceleration is 100% smooth with zero jump!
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

        // Frame geometry around the text (stained-glass prophecy plaque).
        let pad_x = if canvas.width >= canvas.text_width + 14 { 5 } else { 2 };
        let pad_y = if canvas.height >= canvas.text_height + 10 { 4 } else { 1 };
        let p_left = (canvas.text_left - pad_x).max(canvas.left);
        let p_right = (canvas.text_right + pad_x).min(canvas.right);
        let p_bottom = (canvas.text_bottom - pad_y).max(canvas.bottom);
        let p_top = (canvas.text_top + pad_y).min(canvas.top);
        let center_x = (p_left + p_right) as f64 * 0.5;
        let center_y = (p_bottom + p_top) as f64 * 0.5;
        let half_w = ((p_right - p_left) as f64 * 0.5).max(1.0);
        let half_h = ((p_top - p_bottom) as f64 * 0.5).max(1.0);

        // Build Voronoi shard seeds for the text so letters shatter into crisp crystalline chunks!
        let shard_count = if n == 0 {
            0
        } else {
            (n / 10).clamp(3, 38).min(n)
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
                if seeds.is_empty() || min_d2 >= 7.0 {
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
            // Ethereal graceful outward crystalline burst (drifts + floats downward beautifully!)
            let vx = nx * (14.0 + rng.random() * 14.0) + (rng.random() - 0.5) * 8.0;
            let vy = ny * (6.0 + rng.random() * 6.0) + 4.0 + rng.random() * 6.5;
            let omega = (rng.random() - 0.5) * 4.5;
            let delay = ((crack_dist * 0.16 + rng.random() * 0.10) * fps).round() as usize;
            let life = ((1.25 + rng.random() * 0.85) * fps).round().max(8.0) as usize;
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

        // Build the stained-glass prophecy panel cells:
        // 1. Ornate double-line stained-glass border with diamond corner accents.
        // 2. Interior stained-glass lattice & spiderweb crack lines that appear during cracking!
        let mut panel_cells = Vec::new();
        let shard_syms = ["▓", "▒", "░", "▄", "▀", "/", "\\", "*", "+"];
        let mut push_panel_cell = |coord: Coord, kind: PanelCellKind, rng: &mut Rng| {
            if panel_cells.len() >= FRAME_POOL || !canvas.coord_is_in_canvas(coord) {
                return;
            }
            if text_map.contains_key(&coord) {
                return;
            }
            let nx = (coord.column as f64 - center_x) / half_w;
            let ny = (coord.row as f64 - center_y) / half_h;
            let dist = ((nx * nx + ny * ny).sqrt() * 0.68).clamp(0.0, 1.0);
            let crack_threshold = (dist * 0.80 + rng.random() * 0.18).clamp(0.02, 0.96);
            let shard_id = ((coord.column / 5).abs() * 7 + (coord.row / 3).abs()) as usize;
            let vx = nx * (15.0 + rng.random() * 16.0) + (rng.random() - 0.5) * 7.0;
            let vy = ny * (6.5 + rng.random() * 6.0) + 3.0 + rng.random() * 7.5;
            let delay = ((dist * 0.22 + rng.random() * 0.12) * fps).round() as usize;
            let life = ((1.10 + rng.random() * 0.95) * fps).round().max(6.0) as usize;
            let shard_sym = shard_syms[(rng.random() * shard_syms.len() as f64) as usize % shard_syms.len()];
            panel_cells.push(PanelCellSpec {
                coord,
                kind,
                shard_id,
                crack_threshold,
                shatter_vx: vx,
                shatter_vy: vy,
                shatter_delay: delay,
                shatter_life: life,
                glint_phase: rng.random() * std::f64::consts::TAU,
                shard_sym,
            });
        };

        // Top & bottom ornate stained-glass borders.
        if p_right > p_left + 1 && p_top > p_bottom + 1 {
            let mid_c = (p_left + p_right) / 2;
            for col in p_left..=p_right {
                let top_sym = if col == p_left {
                    "╔"
                } else if col == p_right {
                    "╗"
                } else if col == mid_c {
                    "◆"
                } else if (col - mid_c).abs() == 2 {
                    "◇"
                } else {
                    "═"
                };
                let bot_sym = if col == p_left {
                    "╚"
                } else if col == p_right {
                    "╝"
                } else if col == mid_c {
                    "◆"
                } else if (col - mid_c).abs() == 2 {
                    "◇"
                } else {
                    "═"
                };
                push_panel_cell(Coord::new(col, p_top), PanelCellKind::Border(top_sym), rng);
                push_panel_cell(Coord::new(col, p_bottom), PanelCellKind::Border(bot_sym), rng);
            }
            for row in (p_bottom + 1)..p_top {
                let mid_r = (p_bottom + p_top) / 2;
                let side_sym = if row == mid_r { "◆" } else { "║" };
                push_panel_cell(Coord::new(p_left, row), PanelCellKind::Border(side_sym), rng);
                push_panel_cell(Coord::new(p_right, row), PanelCellKind::Border(side_sym), rng);
            }

            // Inner glowing stained-glass filigree + radiating crack rays across the glass interior!
            let ray_angles: [f64; 10] = [0.22, 0.78, 1.38, 1.95, 2.52, 3.05, 3.68, 4.25, 4.92, 5.65];
            let mut used_interior: HashMap<Coord, bool> = HashMap::new();
            for &ang in &ray_angles {
                let dx = ang.cos();
                let dy = ang.sin() * 0.48;
                let max_steps = ((p_right - p_left).max(p_top - p_bottom)) as usize;
                let crack_sym = if dx.abs() > dy.abs() * 2.4 {
                    "─"
                } else if dy.abs() > dx.abs() * 1.4 {
                    "│"
                } else if dx * dy > 0.0 {
                    "/"
                } else {
                    "\\"
                };
                for s in 1..max_steps {
                    let jitter = ((s as f64 * 0.9 + ang * 3.0).sin() * 0.7).round();
                    let col = (center_x + dx * s as f64 * 1.3 + jitter).round() as i64;
                    let row = (center_y + dy * s as f64 * 1.1).round() as i64;
                    if col <= p_left || col >= p_right || row <= p_bottom || row >= p_top {
                        break;
                    }
                    let coord = Coord::new(col, row);
                    if !used_interior.contains_key(&coord) {
                        used_interior.insert(coord, true);
                        push_panel_cell(coord, PanelCellKind::CrackLine(crack_sym), rng);
                    }
                }
            }

            // Fill remaining glass budget with stained-glass texture bands inside the panel!
            let step_c = if (p_right - p_left) > 50 { 3 } else { 2 };
            for row in (p_bottom + 1)..p_top {
                let offset = if row % 2 == 0 { 0 } else { 1 };
                let mut col = p_left + 1 + offset;
                while col < p_right {
                    let coord = Coord::new(col, row);
                    if !used_interior.contains_key(&coord) && !text_map.contains_key(&coord) {
                        used_interior.insert(coord, true);
                        push_panel_cell(coord, PanelCellKind::Glass, rng);
                    }
                    col += step_c;
                }
            }
        }

        // Drifting arcane prophecy motes that slow, freeze, then burst into pale-blue crystal dust!
        let mote_syms = ["*", "+", "'", "◇"];
        let mut motes = Vec::with_capacity(MOTE_POOL);
        for i in 0..MOTE_POOL {
            let bx = p_left as f64 + 1.0 + rng.random() * ((p_right - p_left - 2).max(1) as f64);
            let by = p_bottom as f64 + 1.0 + rng.random() * ((p_top - p_bottom - 2).max(1) as f64);
            let ang = rng.random() * std::f64::consts::TAU;
            let spd = 8.0 + rng.random() * 20.0;
            motes.push(ProphecyMote {
                base_x: bx,
                base_y: by,
                drift_x: (rng.random() - 0.5) * 4.0,
                drift_y: 1.5 + rng.random() * 2.8,
                phase: rng.random() * std::f64::consts::TAU,
                sym: mote_syms[i % mote_syms.len()],
                burst_vx: ang.cos() * spd,
                burst_vy: ang.sin() * spd * 0.5 + 3.5,
                burst_life: ((1.10 + rng.random() * 0.95) * fps).round().max(6.0) as usize,
            });
        }

        let panel_blue = color_rgb(&config.panel_blue);
        let panel_deep = lerp_rgb_arr(panel_blue, [8, 18, 62], 0.65);
        let panel_glow = lerp_rgb_arr(panel_blue, [125, 224, 255], 0.58);
        let pale_blue = color_rgb(&config.pale_blue);
        let crack_white = [245u8, 252, 255];

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([186, 230, 253])
            })
            .collect();

        let init_text: Vec<TextCellState> = coords
            .iter()
            .map(|&coord| TextCellState {
                coord,
                fg: Some(rgb_color(panel_glow)),
                visible: true,
            })
            .collect();
        let prev_text = init_text.clone();

        let blank_overlay = PanelOverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.panel_blue,
            visible: false,
        };

        ProphecyPlan {
            coords: coords.to_vec(),
            final_rgb,
            is_text_seam,
            text_shards,
            panel_cells,
            motes,
            panel_blue,
            panel_deep,
            panel_glow,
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
            // Phases 1–4: Animated glowing stained-glass prophecy -> slows -> freezes -> cracks & turns pale blue!
            let crack_t = if f < self.crack_start {
                0.0
            } else {
                smoothstep(
                    (f - self.crack_start) as f64
                        / (self.shatter_frame - self.crack_start).max(1) as f64,
                )
            };
            let tremble_x = if crack_t > 0.74 && (f % 3 == 0) {
                if f % 2 == 0 { 1 } else { -1 }
            } else {
                0
            };

            // 1. Update stained-glass prophecy panel cells.
            for (i, pc) in self.panel_cells.iter().enumerate() {
                let c = pc.coord;
                let wave = 0.5
                    + 0.32 * (c.column as f64 * 0.14 - c.row as f64 * 0.28 + phase * 3.8).sin()
                    + 0.18 * (c.column as f64 * 0.08 + c.row as f64 * 0.45 - phase * 2.3).cos();
                let cracked = crack_t > pc.crack_threshold;

                let coord = Coord::new(
                    (c.column + if cracked { tremble_x } else { 0 }).clamp(canvas.left, canvas.right),
                    c.row,
                );

                match pc.kind {
                    PanelCellKind::Border(sym) => {
                        let base = lerp_rgb_arr(self.panel_blue, self.panel_glow, wave);
                        let pale = lerp_rgb_arr(base, self.pale_blue, crack_t);
                        let col = if cracked && (pc.shard_id + i) % 4 == 0 {
                            lerp_rgb_arr(pale, self.crack_white, 0.85)
                        } else {
                            pale
                        };
                        self.overlay[i] = PanelOverlayCell {
                            coord,
                            sym,
                            fg: rgb_color(col),
                            visible: true,
                        };
                    }
                    PanelCellKind::CrackLine(csym) => {
                        if cracked {
                            let intensity = ((crack_t - pc.crack_threshold) * 3.5).clamp(0.0, 1.0);
                            let col = lerp_rgb_arr(self.pale_blue, self.crack_white, intensity);
                            self.overlay[i] = PanelOverlayCell {
                                coord,
                                sym: csym,
                                fg: rgb_color(col),
                                visible: true,
                            };
                        } else {
                            // Before cracking: soft shimmering stained-glass tile!
                            let base = lerp_rgb_arr(self.panel_deep, self.panel_blue, wave * 0.85);
                            let col = lerp_rgb_arr(base, self.pale_blue, crack_t * 0.75);
                            let sym = if wave > 0.72 { "▒" } else { "░" };
                            self.overlay[i] = PanelOverlayCell {
                                coord,
                                sym,
                                fg: rgb_color(col),
                                visible: true,
                            };
                        }
                    }
                    PanelCellKind::Glass => {
                        let base = lerp_rgb_arr(self.panel_deep, self.panel_blue, wave * 0.90);
                        let col = lerp_rgb_arr(base, self.pale_blue, crack_t * 0.92);
                        let sym = if crack_t > 0.65 && wave > 0.55 {
                            "▒"
                        } else if wave > 0.68 {
                            "▒"
                        } else {
                            "░"
                        };
                        self.overlay[i] = PanelOverlayCell {
                            coord,
                            sym,
                            fg: rgb_color(col),
                            visible: true,
                        };
                    }
                }
            }

            // 2. Update glowing prophecy letters inside the panel!
            for shard in &self.text_shards {
                let reached = crack_t * 1.15 >= shard.crack_dist;
                for &idx in &shard.members {
                    let c = self.coords[idx];
                    let wave = 0.5
                        + 0.34 * (c.column as f64 * 0.16 - c.row as f64 * 0.30 + phase * 4.2).sin()
                        + 0.16 * (c.row as f64 * 0.50 - phase * 2.8).cos();
                    let prophecy_text = lerp_rgb_arr(self.panel_glow, [224, 245, 255], wave * 0.75);
                    let pale_shifted = lerp_rgb_arr(prophecy_text, self.pale_blue, crack_t);
                    let rgb = if reached && self.is_text_seam[idx] {
                        let flash = ((crack_t * 1.15 - shard.crack_dist) * 3.0).clamp(0.0, 1.0);
                        lerp_rgb_arr(pale_shifted, self.crack_white, flash)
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

            // 3. Drifting arcane motes (visibly slow down and stop completely at `stop_frame`!).
            for (mi, m) in self.motes.iter().enumerate() {
                if mi % 2 == 1 && crack_t < 0.25 {
                    continue;
                }
                let mx = m.base_x + (phase * 1.8 + m.phase).sin() * m.drift_x;
                let my = m.base_y + (phase * m.drift_y) % 6.0 - 2.0;
                let coord = Coord::new(mx.round() as i64, my.round() as i64);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let pulse = 0.5 + 0.5 * (phase * 5.2 + m.phase).sin();
                let base = lerp_rgb_arr(self.panel_glow, self.pale_blue, 0.45 + 0.55 * crack_t);
                let col = lerp_rgb_arr(base, self.crack_white, pulse * 0.65);
                self.overlay[FRAME_POOL + mi] = PanelOverlayCell {
                    coord,
                    sym: m.sym,
                    fg: rgb_color(col),
                    visible: true,
                };
            }
        } else if f < self.shatter_end {
            // Phase 5: BEAUTIFUL CRYSTALLINE SHATTER!!
            // Both the pale-blue glass panel and the crystalline letter shards break apart,
            // sparkle with starlight glints, drift outward, and dissolve softly like glass snow!
            let s_age = f - self.shatter_frame;

            // 5a. Shattering glass panel shards.
            for (i, pc) in self.panel_cells.iter().enumerate() {
                if s_age < pc.shatter_delay {
                    // Brief micro-stagger right at break moment: pure pale crystalline flash!
                    self.overlay[i] = PanelOverlayCell {
                        coord: pc.coord,
                        sym: match pc.kind {
                            PanelCellKind::Border(s) | PanelCellKind::CrackLine(s) => s,
                            PanelCellKind::Glass => "▒",
                        },
                        fg: rgb_color(self.crack_white),
                        visible: true,
                    };
                    continue;
                }
                let age = s_age - pc.shatter_delay;
                if age >= pc.shatter_life {
                    continue;
                }
                let t = age as f64 * dt;
                let life = age as f64 / pc.shatter_life as f64;
                // Gentle ethereal gravity + air drag so crystal shards float gracefully!
                let drag = 1.0 - (-t * 1.4).exp();
                let x = pc.coord.column as f64 + pc.shatter_vx * drag * 0.78;
                let y = pc.coord.row as f64 + pc.shatter_vy * drag * 0.70 - 9.5 * t * t;
                let coord = Coord::new(x.round() as i64, y.round() as i64);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let sparkle = 0.5 + 0.5 * (t * 16.0 + pc.glint_phase).sin();
                let bright = lerp_rgb_arr(self.pale_blue, self.crack_white, sparkle * 0.78);
                let fade = (1.0 - smoothstep((life - 0.45) / 0.55)).clamp(0.0, 1.0);
                let col = lerp_rgb_arr([0, 0, 0], bright, fade);
                let sym = if life > 0.72 {
                    "'"
                } else if sparkle > 0.88 {
                    "*"
                } else {
                    pc.shard_sym
                };
                self.overlay[i] = PanelOverlayCell {
                    coord,
                    sym,
                    fg: rgb_color(col),
                    visible: fade > 0.06,
                };
            }

            // 5b. Shattering pale-blue letter shards tumbling gracefully!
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
                let drag = 1.0 - (-t * 1.35).exp();
                let cx = shard.home_cx + shard.vx * drag * 0.82;
                let cy = shard.home_cy + shard.vy * drag * 0.72 - 10.5 * t * t;
                let vis_ang = (shard.omega * t).sin() * 0.55;
                let cos_a = vis_ang.cos();
                let sin_a = vis_ang.sin();
                let sparkle = 0.5 + 0.5 * (t * 15.0 + shard.glint_phase).sin();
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
                        lerp_rgb_arr(self.pale_blue, self.crack_white, 0.55 + sparkle * 0.45)
                    } else {
                        lerp_rgb_arr([148, 226, 255], self.pale_blue, 0.45 + sparkle * 0.45)
                    };
                    let faded = lerp_rgb_arr([0, 0, 0], base, fade);
                    self.text_states[idx] = TextCellState {
                        coord,
                        fg: Some(rgb_color(faded)),
                        visible: true,
                    };
                }
            }

            // 5c. Sparkling pale-blue crystal dust motes blooming outward!
            for (mi, m) in self.motes.iter().enumerate() {
                if s_age >= m.burst_life {
                    continue;
                }
                let t = s_age as f64 * dt;
                let life = s_age as f64 / m.burst_life as f64;
                let x = m.base_x + m.burst_vx * t;
                let y = m.base_y + m.burst_vy * t - 7.5 * t * t;
                let coord = Coord::new(x.round() as i64, y.round() as i64);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let fade = (1.0 - smoothstep(life)).clamp(0.0, 1.0);
                let twinkle = 0.5 + 0.5 * (t * 20.0 + m.phase).sin();
                let bright = lerp_rgb_arr(self.pale_blue, self.crack_white, twinkle);
                let col = lerp_rgb_arr([0, 0, 0], bright, fade);
                self.overlay[FRAME_POOL + mi] = PanelOverlayCell {
                    coord,
                    sym: if twinkle > 0.7 { "*" } else { m.sym },
                    fg: rgb_color(col),
                    visible: fade > 0.05,
                };
            }
        } else {
            // Phase 6: After the glass shatters away into darkness, the serene pale-blue title resolves cleanly!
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
        let init_color = rgb_color(lerp_rgb_arr(color_rgb(&self.config.panel_blue), [125, 224, 255], 0.58));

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
