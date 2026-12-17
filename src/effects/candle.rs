//! Candle effect: each letter becomes an independent beeswax candle with its
//! own wick, swaying flame, dripping molten wax, and melt rate. As each candle
//! burns down and snuffs out in a wisp of smoke, the final title smoothly fades
//! in from darkness.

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
pub struct CandleConfig {
    /// Colors for the final title that fades in at the end.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#fde68a", "#fca5a5", "#c4b5fd"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "horizontal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Base beeswax color of the unmelted candle letters.
    #[arg(long = "wax-color", default_value = "#efe3c8", value_parser = parse_color)]
    pub wax_color: Color,

    /// Bright inner core color of each candle flame.
    #[arg(long = "flame-core-color", default_value = "#fffbe0", value_parser = parse_color)]
    pub flame_core_color: Color,

    /// Warm outer amber-orange color of each candle flame.
    #[arg(long = "flame-outer-color", default_value = "#ff8c1a", value_parser = parse_color)]
    pub flame_outer_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAction {
    Hide(usize),
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CandleOverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct CandleFrame {
    pub text_actions: Vec<TextAction>,
    pub overlay_updates: Vec<(usize, CandleOverlayCell)>,
}

const POOL_CELLS: usize = 220; // melted wax puddles at candle bases (layer 1)
const DRIP_CELLS: usize = 120; // dripping molten wax trails along candle sides (layer 2)
const FLAME_SMOKE_CELLS: usize = 260; // wicks, swaying candle flames, and post-snuff smoke wisps (layer 3)
pub(crate) const OVERLAY_COUNT: usize = POOL_CELLS + DRIP_CELLS + FLAME_SMOKE_CELLS;

pub(crate) fn overlay_layer(i: usize) -> i64 {
    if i < POOL_CELLS {
        1
    } else if i < POOL_CELLS + DRIP_CELLS {
        2
    } else {
        3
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
        [239, 227, 200]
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

/// Group characters into independent letter candles (left-to-right).
fn build_candle_letters(coords: &[Coord]) -> Vec<Vec<usize>> {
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

struct WaxDripSpec {
    col: i64,
    start_progress: f64, // fraction of candle melt when this drip starts
    speed: f64,          // rows per second
    length: i64,
}

struct CandleLetter {
    members: Vec<usize>,
    min_col: i64,
    max_col: i64,
    min_row: i64,
    max_row: i64,
    /// Per row (offset from min_row), best column near wick_col that still has wax
    row_wick_cols: Vec<i64>,
    light_frame: usize,
    melt_start: usize,
    melt_end: usize,
    smoke_end: usize,
    phase: f64,
    flicker_speed: f64,
    drips: Vec<WaxDripSpec>,
}

pub(crate) struct CandlePlan {
    coords: Vec<Coord>,
    candles: Vec<CandleLetter>,
    final_rgb: Vec<[u8; 3]>,
    wax_rgb: [u8; 3],
    wax_shade_rgb: [u8; 3],
    wax_glow_rgb: [u8; 3],
    flame_core_rgb: [u8; 3],
    flame_outer_rgb: [u8; 3],
    flame_tip_rgb: [u8; 3],
    puddle_fade_start: usize,
    puddle_fade_end: usize,
    fade_in_start: usize,
    fade_in_end: usize,
    total_frames: usize,
    fps: f64,
    text_state: Vec<Option<Option<Color>>>, // None = hidden, Some(Some(c)) = tint, Some(None) = final
    overlay: Vec<CandleOverlayCell>,
    prev_overlay: Vec<CandleOverlayCell>,
    frame: usize,
}

impl CandlePlan {
    pub fn build(
        config: &CandleConfig,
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

        let groups = build_candle_letters(coords);
        let mut candles = Vec::with_capacity(groups.len());

        let base_melt_secs = 3.05;
        let smoke_secs = 0.85;
        let mut max_melt_end = unit(1.5);
        let mut max_smoke_end = unit(2.0);

        for (i, members) in groups.into_iter().enumerate() {
            let min_col = members.iter().map(|&idx| coords[idx].column).min().unwrap_or(canvas.text_left);
            let max_col = members.iter().map(|&idx| coords[idx].column).max().unwrap_or(canvas.text_right);
            let min_row = members.iter().map(|&idx| coords[idx].row).min().unwrap_or(canvas.text_bottom);
            let max_row = members.iter().map(|&idx| coords[idx].row).max().unwrap_or(canvas.text_top);
            let center_col = (min_col + max_col) / 2;

            // Choose wick column from the top-most occupied cells closest to center_col.
            let top_cols: Vec<i64> = members
                .iter()
                .filter(|&&idx| coords[idx].row == max_row)
                .map(|&idx| coords[idx].column)
                .collect();
            let wick_col = top_cols
                .iter()
                .copied()
                .min_by_key(|&c| (c - center_col).abs())
                .unwrap_or(center_col);

            let h = (max_row - min_row + 1).max(1) as usize;
            let mut row_wick_cols = Vec::with_capacity(h);
            for r_off in 0..h {
                let row = min_row + r_off as i64;
                let best = members
                    .iter()
                    .filter(|&&idx| coords[idx].row == row)
                    .map(|&idx| coords[idx].column)
                    .min_by_key(|&c| (c - wick_col).abs())
                    .unwrap_or(wick_col);
                row_wick_cols.push(best);
            }

            // Independent stagger & melt speed per letter candle!
            let light_delay = 0.08 + rng.random() * 0.36;
            let light_frame = unit(light_delay);
            let burn_warmup = unit(0.28 + rng.random() * 0.25);
            let melt_start = light_frame + burn_warmup;
            let speed_mult = 0.78 + rng.random() * 0.50;
            let melt_dur = unit(base_melt_secs / speed_mult);
            let melt_end = melt_start + melt_dur;
            let smoke_end = melt_end + unit(smoke_secs * (0.85 + rng.random() * 0.30));

            max_melt_end = max_melt_end.max(melt_end);
            max_smoke_end = max_smoke_end.max(smoke_end);

            // Generate 3–5 independent wax drips sliding down the outer edges of each letter.
            let mut edge_cols: Vec<i64> = vec![min_col, max_col];
            if max_col - min_col >= 4 {
                edge_cols.push(min_col + 1);
                edge_cols.push(max_col - 1);
                edge_cols.push(wick_col);
            }
            let drip_count = if h >= 3 { 4 } else { 2 };
            let mut drips = Vec::with_capacity(drip_count);
            for d in 0..drip_count {
                let col = edge_cols[(d + i) % edge_cols.len()];
                drips.push(WaxDripSpec {
                    col,
                    start_progress: 0.08 + (d as f64 * 0.20) + rng.random() * 0.10,
                    speed: 2.2 + rng.random() * 1.8,
                    length: 2 + (d as i64 % 2),
                });
            }

            candles.push(CandleLetter {
                members,
                min_col,
                max_col,
                min_row,
                max_row,
                row_wick_cols,
                light_frame,
                melt_start,
                melt_end,
                smoke_end,
                phase: i as f64 * 1.9 + rng.random() * std::f64::consts::TAU,
                flicker_speed: 6.5 + rng.random() * 4.5,
                drips,
            });
        }

        let puddle_fade_start = max_melt_end + unit(0.15);
        let puddle_fade_end = max_smoke_end + unit(0.15);
        let fade_in_start = puddle_fade_end + unit(0.28);
        let fade_in_end = fade_in_start + unit(1.35);
        let total_frames = fade_in_end + unit(1.55);

        let wax_rgb = color_rgb(&config.wax_color);
        let wax_shade_rgb = lerp_rgb_arr(wax_rgb, [162, 134, 96], 0.42);
        let wax_glow_rgb = lerp_rgb_arr(wax_rgb, [255, 198, 92], 0.65);
        let flame_core_rgb = color_rgb(&config.flame_core_color);
        let flame_outer_rgb = color_rgb(&config.flame_outer_color);
        let flame_tip_rgb = lerp_rgb_arr(flame_outer_rgb, [205, 48, 12], 0.62);

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([253, 230, 138])
            })
            .collect();

        let blank = CandleOverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.wax_color,
            visible: false,
        };

        CandlePlan {
            coords: coords.to_vec(),
            candles,
            final_rgb,
            wax_rgb,
            wax_shade_rgb,
            wax_glow_rgb,
            flame_core_rgb,
            flame_outer_rgb,
            flame_tip_rgb,
            puddle_fade_start,
            puddle_fade_end,
            fade_in_start,
            fade_in_end,
            total_frames,
            fps,
            text_state: vec![Some(Some(config.wax_color)); n],
            overlay: vec![blank; OVERLAY_COUNT],
            prev_overlay: vec![blank; OVERLAY_COUNT],
            frame: 0,
        }
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<CandleFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;
        let t_sec = f as f64 / self.fps;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let mut text_actions = Vec::new();
        let mut pool_idx = 0usize;
        let mut drip_idx = 0usize;
        let mut fs_idx = 0usize;

        if f < self.fade_in_start {
            // Phase 1 & 2: independent candle letters burning, melting, dripping, and snuffing out!
            let puddle_fade = if f < self.puddle_fade_start {
                1.0
            } else if f < self.puddle_fade_end {
                1.0 - smoothstep(
                    (f - self.puddle_fade_start) as f64
                        / (self.puddle_fade_end - self.puddle_fade_start).max(1) as f64,
                )
            } else {
                0.0
            };

            let mut puddle_coords: HashMap<Coord, (f64, bool)> = HashMap::new();

            for candle in &self.candles {
                let height = (candle.max_row - candle.min_row + 1).max(1) as f64;
                let melt_progress = if f < candle.melt_start {
                    0.0
                } else if f >= candle.melt_end {
                    1.0
                } else {
                    let raw = (f - candle.melt_start) as f64
                        / (candle.melt_end - candle.melt_start).max(1) as f64;
                    // Gentle organic melt acceleration near the final stub.
                    raw * 0.85 + raw * raw * 0.15
                };

                // Current top wax row (f64 for smooth rim glow & flame tracking).
                // Burns all the way down past min_row so the candle melts completely away.
                let top_wax_f = candle.max_row as f64 - melt_progress * (height + 0.25);
                let top_wax_row = top_wax_f.floor() as i64;
                let lit = f >= candle.light_frame && f < candle.melt_end;

                // Update every character cell belonging to this candle letter.
                for &idx in &candle.members {
                    let c = self.coords[idx];
                    if f >= candle.melt_end || c.row > top_wax_row {
                        if self.text_state[idx].is_some() {
                            self.text_state[idx] = None;
                            text_actions.push(TextAction::Hide(idx));
                        }
                    } else {
                        let dist_from_top = (top_wax_f - c.row as f64).max(0.0);
                        let wax_color = if lit && dist_from_top < 2.2 {
                            // Translucent molten wax glowing warmly right beneath the flame!
                            let glow_t = (1.0 - dist_from_top / 2.2).clamp(0.0, 1.0);
                            let flicker = 0.85 + 0.15 * (t_sec * candle.flicker_speed + candle.phase).sin();
                            rgb_color(lerp_rgb_arr(self.wax_rgb, self.wax_glow_rgb, glow_t * flicker))
                        } else {
                            // Subtle cylindrical beeswax shading (slightly warmer on left, shaded on right).
                            let xn = ((c.column - candle.min_col) as f64
                                / (candle.max_col - candle.min_col).max(1) as f64)
                                .clamp(0.0, 1.0);
                            rgb_color(lerp_rgb_arr(self.wax_rgb, self.wax_shade_rgb, xn * 0.72))
                        };
                        let target = Some(Some(wax_color));
                        if self.text_state[idx] != target {
                            self.text_state[idx] = target;
                            text_actions.push(TextAction::ShowColor(idx, wax_color));
                        }
                    }
                }

                // Dripping wax trails oozing down the sides while melting.
                if melt_progress > 0.05 && f < candle.melt_end {
                    for drip in &candle.drips {
                        if melt_progress < drip.start_progress {
                            continue;
                        }
                        let elapsed_frac = melt_progress - drip.start_progress;
                        let melt_secs = (candle.melt_end - candle.melt_start).max(1) as f64 / self.fps;
                        let drop_dist = elapsed_frac * melt_secs * drip.speed;
                        let start_y = (candle.max_row as f64 - drip.start_progress * height)
                            .min(top_wax_f);
                        let head_y = (start_y - drop_dist).max(candle.min_row as f64);
                        if head_y >= top_wax_f + 0.5 {
                            continue;
                        }
                        let head_row = head_y.round() as i64;
                        for seg in 0..drip.length {
                            if drip_idx >= DRIP_CELLS {
                                break;
                            }
                            let r = head_row + seg;
                            if r > top_wax_row || r < candle.min_row {
                                continue;
                            }
                            let coord = Coord::new(drip.col, r);
                            if !canvas.coord_is_in_canvas(coord) {
                                continue;
                            }
                            let sym = if seg == 0 { "█" } else { "▓" };
                            let col_rgb = if seg == 0 {
                                lerp_rgb_arr(self.wax_rgb, self.wax_glow_rgb, 0.35)
                            } else {
                                self.wax_rgb
                            };
                            self.overlay[POOL_CELLS + drip_idx] = CandleOverlayCell {
                                coord,
                                sym,
                                fg: rgb_color(col_rgb),
                                visible: true,
                            };
                            drip_idx += 1;
                        }
                    }
                }

                // Growing melted wax puddle at the base of this candle letter!
                if melt_progress > 0.12 && puddle_fade > 0.02 {
                    let puddle_row = (candle.min_row - 1).max(canvas.bottom);
                    let spread = ((melt_progress * 1.8).round() as i64).min(2);
                    let p_left = (candle.min_col - spread).max(canvas.left);
                    let p_right = (candle.max_col + spread).min(canvas.right);
                    let p_mid = (p_left + p_right) as f64 * 0.5;
                    let half_w = ((p_right - p_left) as f64 * 0.5).max(1.0);
                    for col in p_left..=p_right {
                        let coord = Coord::new(col, puddle_row);
                        if !canvas.coord_is_in_canvas(coord) {
                            continue;
                        }
                        let edge = ((col as f64 - p_mid).abs() / half_w).clamp(0.0, 1.0);
                        let thickness = ((1.0 - edge * 0.72) * melt_progress * puddle_fade).clamp(0.0, 1.0);
                        if thickness > 0.08 {
                            let is_core = edge < 0.65;
                            puddle_coords
                                .entry(coord)
                                .and_modify(|e| {
                                    if thickness > e.0 {
                                        *e = (thickness, is_core);
                                    }
                                })
                                .or_insert((thickness, is_core));
                        }
                    }
                }

                // Active wick & flickering teardrop candle flame tracking the current top wax row!
                let cur_row_off = (top_wax_row - candle.min_row)
                    .clamp(0, candle.row_wick_cols.len().saturating_sub(1) as i64)
                    as usize;
                let active_wick_col = candle.row_wick_cols[cur_row_off];

                if lit {
                    let remain = (candle.melt_end - f) as f64 / (candle.melt_end - candle.melt_start).max(1) as f64;
                    let flame_base_y = top_wax_row.max(candle.min_row) + 1;

                    // Brief guttering flicker right before snuffing out.
                    let gutter_on = if remain < 0.08 {
                        ((f / 3) % 2 == 0) || remain > 0.04
                    } else {
                        true
                    };

                    // Dark wick right at flame_base_y.
                    let wick_coord = Coord::new(active_wick_col, flame_base_y);
                    if fs_idx < FLAME_SMOKE_CELLS && canvas.coord_is_in_canvas(wick_coord) {
                        let wick_rgb = if gutter_on { [120, 88, 62] } else { [85, 72, 66] };
                        self.overlay[POOL_CELLS + DRIP_CELLS + fs_idx] = CandleOverlayCell {
                            coord: wick_coord,
                            sym: "|",
                            fg: rgb_color(wick_rgb),
                            visible: true,
                        };
                        fs_idx += 1;
                    }

                    if gutter_on {
                        let sway = (t_sec * candle.flicker_speed + candle.phase).sin();
                        let sway_col = if sway > 0.55 {
                            1
                        } else if sway < -0.55 {
                            -1
                        } else {
                            0
                        };
                        let stretch = (t_sec * (candle.flicker_speed * 1.45) + candle.phase * 1.3).cos();
                        let flame_h = if remain < 0.12 {
                            2
                        } else if stretch > 0.25 {
                            4
                        } else {
                            3
                        };

                        // Draw teardrop candle flame rising above the wick!
                        for dy in 1..=flame_h {
                            let row = flame_base_y + dy;
                            let dx = if dy >= 2 { sway_col } else { 0 };
                            let col = active_wick_col + dx;
                            let coord = Coord::new(col, row);
                            if fs_idx < FLAME_SMOKE_CELLS && canvas.coord_is_in_canvas(coord) {
                                let (sym, rgb) = match dy {
                                    1 => ("█", self.flame_core_rgb),
                                    2 => ("█", lerp_rgb_arr(self.flame_core_rgb, self.flame_outer_rgb, 0.52)),
                                    3 => ("▓", self.flame_outer_rgb),
                                    _ => ("▒", self.flame_tip_rgb),
                                };
                                self.overlay[POOL_CELLS + DRIP_CELLS + fs_idx] = CandleOverlayCell {
                                    coord,
                                    sym,
                                    fg: rgb_color(rgb),
                                    visible: true,
                                };
                                fs_idx += 1;
                            }
                            // Soft warm halo flanking the bright base of the flame on wide letters.
                            if dy == 1 && (candle.max_col - candle.min_col) >= 4 {
                                for side in [-1i64, 1] {
                                    let sc = Coord::new(active_wick_col + side, row);
                                    if fs_idx < FLAME_SMOKE_CELLS && canvas.coord_is_in_canvas(sc) {
                                        self.overlay[POOL_CELLS + DRIP_CELLS + fs_idx] = CandleOverlayCell {
                                            coord: sc,
                                            sym: "░",
                                            fg: rgb_color(self.flame_outer_rgb),
                                            visible: true,
                                        };
                                        fs_idx += 1;
                                    }
                                }
                            }
                        }
                    }
                } else if f >= candle.melt_end && f < candle.smoke_end {
                    // Curling pale smoke wisp rising from the snuffed candle!
                    let sp = (f - candle.melt_end) as f64
                        / (candle.smoke_end - candle.melt_end).max(1) as f64;
                    let base_y = candle.min_row as f64 + 1.0 + sp * 5.2;
                    let fade = (1.0 - sp).clamp(0.0, 1.0);
                    let wisp_count = 4usize;
                    for w in 0..wisp_count {
                        if fs_idx >= FLAME_SMOKE_CELLS {
                            break;
                        }
                        let wy = base_y + w as f64 * 1.15;
                        let drift = ((t_sec * 3.8 + w as f64 * 1.1 + candle.phase).sin()
                            * (0.8 + sp * 1.6))
                            .round() as i64;
                        let coord = Coord::new(active_wick_col + drift, wy.round() as i64);
                        if !canvas.coord_is_in_canvas(coord) {
                            continue;
                        }
                        let alpha = fade * (1.0 - w as f64 * 0.22);
                        if alpha <= 0.08 {
                            continue;
                        }
                        let shade = lerp_rgb_arr([24, 24, 28], [150, 154, 166], alpha);
                        let sym = if alpha > 0.55 {
                            "▒"
                        } else if alpha > 0.28 {
                            "░"
                        } else {
                            "'"
                        };
                        self.overlay[POOL_CELLS + DRIP_CELLS + fs_idx] = CandleOverlayCell {
                            coord,
                            sym,
                            fg: rgb_color(shade),
                            visible: true,
                        };
                        fs_idx += 1;
                    }
                }
            }

            // Emit sorted melted wax puddle cells on layer 1.
            let mut puddle_list: Vec<(Coord, f64, bool)> = puddle_coords
                .into_iter()
                .map(|(c, (th, core))| (c, th, core))
                .collect();
            puddle_list.sort_by_key(|&(c, _, _)| (c.row, c.column));
            for (coord, thickness, is_core) in puddle_list {
                if pool_idx >= POOL_CELLS {
                    break;
                }
                let sym = if is_core && thickness > 0.45 {
                    "▄"
                } else if thickness > 0.28 {
                    "▒"
                } else {
                    "░"
                };
                let rgb = lerp_rgb_arr([20, 18, 16], self.wax_shade_rgb, thickness.clamp(0.0, 1.0));
                self.overlay[pool_idx] = CandleOverlayCell {
                    coord,
                    sym,
                    fg: rgb_color(rgb),
                    visible: true,
                };
                pool_idx += 1;
            }
        } else {
            // Phase 3: Smooth fade-in of the crisp final title from darkness!
            let fade_t = if f >= self.fade_in_end {
                1.0
            } else {
                smoothstep(
                    (f - self.fade_in_start) as f64
                        / (self.fade_in_end - self.fade_in_start).max(1) as f64,
                )
            };

            if f >= self.fade_in_end {
                for idx in 0..self.coords.len() {
                    if self.text_state[idx] != Some(None) {
                        self.text_state[idx] = Some(None);
                        text_actions.push(TextAction::RestoreFinal(idx));
                    }
                }
            } else {
                for idx in 0..self.coords.len() {
                    // Subtle warm-glow emergence from black into each character's final gradient color.
                    let warm_tint = lerp_rgb_arr(self.final_rgb[idx], self.wax_glow_rgb, (1.0 - fade_t) * 0.28);
                    let faded = lerp_rgb_arr([0, 0, 0], warm_tint, fade_t);
                    let color = rgb_color(faded);
                    let target = Some(Some(color));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::ShowColor(idx, color));
                    }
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

        Some(CandleFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Candle {
    config: CandleConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<CandlePlan>,
}

impl Candle {
    pub fn new(config: CandleConfig) -> Self {
        Candle {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Candle {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Candle {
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
        let wax_pair = ColorPair::new(Some(self.config.wax_color), None);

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
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(wax_pair));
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
        let plan = CandlePlan::build(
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
        let cf = self.plan.as_mut()?.step(&canvas)?;

        for act in cf.text_actions {
            match act {
                TextAction::Hide(idx) => {
                    let (id, _) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, false);
                }
                TextAction::ShowColor(idx, color) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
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
                TextAction::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                }
            }
        }

        for (i, cell) in cf.overlay_updates {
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
