//! Blaze effect: the text catches fire with roaring procedural block-art flames,
//! molten heated lettering, rising embers, and smoke wisps — then the fire
//! dies down, extinguishes completely, and the letters cool back to their clean
//! final colors.

use std::collections::{HashMap, HashSet};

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
pub struct BlazeConfig {
    /// Colors for the final cooled text gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#7dd3fc", "#a5b4fc", "#f0abfc"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "horizontal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Incandescent inner flame core color.
    #[arg(long = "flame-core-color", default_value = "#fff6b3", value_parser = parse_color)]
    pub flame_core_color: Color,

    /// Mid-flame bright orange color.
    #[arg(long = "flame-mid-color", default_value = "#ff6a00", value_parser = parse_color)]
    pub flame_mid_color: Color,

    /// Outer flame crimson tip color.
    #[arg(long = "flame-tip-color", default_value = "#b91c1c", value_parser = parse_color)]
    pub flame_tip_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FlameCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextHeatUpdate {
    SetColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct BlazeFrame {
    pub text_updates: Vec<TextHeatUpdate>,
    pub flame_updates: Vec<(usize, FlameCell)>,
}

const FLAME_POOL: usize = 680;
const EMBER_POOL: usize = 36;
pub(crate) const OVERLAY_COUNT: usize = FLAME_POOL + EMBER_POOL;

pub(crate) fn overlay_layer(i: usize) -> i64 {
    if i < FLAME_POOL { 2 } else { 3 }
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
        [255, 140, 24]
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

struct FireColumn {
    col: i64,
    base_row: i64,
    top_row: i64,
    ignite_delay: f64,
    extinguish_delay: f64,
    phase: f64,
    height_bias: f64,
}

struct RisingEmber {
    active: bool,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    age: usize,
    max_age: usize,
    sym: &'static str,
}

pub(crate) struct BlazePlan {
    coords: Vec<Coord>,
    text_set: HashSet<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_ignite_delay: Vec<f64>,
    char_extinguish_delay: Vec<f64>,
    char_norm_y: Vec<f64>,
    char_phase: Vec<f64>,
    fire_cols: Vec<FireColumn>,
    max_flame_h: i64,
    core_rgb: [u8; 3],
    mid_rgb: [u8; 3],
    tip_rgb: [u8; 3],
    ignite_start: usize,
    peak_start: usize,
    die_start: usize,
    die_end: usize,
    total_frames: usize,
    fps: f64,
    text_rendered: Vec<Option<Color>>,
    overlay: Vec<FlameCell>,
    prev_overlay: Vec<FlameCell>,
    embers: Vec<RisingEmber>,
    rng_stream: Vec<f64>,
    rng_cursor: usize,
    frame: usize,
}

impl BlazePlan {
    pub fn build(
        config: &BlazeConfig,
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

        let ignite_start = unit(0.45);
        let peak_start = ignite_start + unit(0.95);
        let die_start = peak_start + unit(2.15);
        let die_end = die_start + unit(1.65);
        let total_frames = die_end + unit(1.55);

        let text_set: HashSet<Coord> = coords.iter().copied().collect();

        // Build per-column fire emitters from occupied text columns.
        let mut col_bounds: HashMap<i64, (i64, i64)> = HashMap::new();
        for &c in coords {
            col_bounds
                .entry(c.column)
                .and_modify(|(lo, hi)| {
                    *lo = (*lo).min(c.row);
                    *hi = (*hi).max(c.row);
                })
                .or_insert((c.row, c.row));
        }
        let mut cols_sorted: Vec<(i64, (i64, i64))> = col_bounds.into_iter().collect();
        cols_sorted.sort_by_key(|&(c, _)| c);

        let text_w = (canvas.text_right - canvas.text_left).max(1) as f64;
        let text_h = (canvas.text_top - canvas.text_bottom).max(1) as f64;
        let center_x = canvas.text_center_column as f64;

        let mut col_delays: HashMap<i64, (f64, f64, f64)> = HashMap::new();
        let mut fire_cols = Vec::with_capacity(cols_sorted.len());
        for (col, (base_row, top_row)) in cols_sorted {
            // Fire ignites from the center-bottom and races outward across the wordmark,
            // then dies down from the edges inward so the center embers fade last!
            let dist_from_center = ((col as f64 - center_x).abs() / (text_w * 0.5).max(1.0)).clamp(0.0, 1.0);
            let jitter_in = rng.random() * 0.18;
            let jitter_out = rng.random() * 0.22;
            let ignite_delay = dist_from_center * 0.42 + jitter_in;
            let extinguish_delay = (1.0 - dist_from_center) * 0.36 + jitter_out;
            let phase = rng.random() * std::f64::consts::TAU;
            let height_bias = 0.72 + rng.random() * 0.56;
            col_delays.insert(col, (ignite_delay, extinguish_delay, phase));
            fire_cols.push(FireColumn {
                col,
                base_row,
                top_row,
                ignite_delay,
                extinguish_delay,
                phase,
                height_bias,
            });
        }

        let mut char_ignite_delay = Vec::with_capacity(n);
        let mut char_extinguish_delay = Vec::with_capacity(n);
        let mut char_norm_y = Vec::with_capacity(n);
        let mut char_phase = Vec::with_capacity(n);
        for &c in coords {
            let &(ig, ex, ph) = col_delays.get(&c.column).unwrap_or(&(0.0, 0.0, 0.0));
            let yn = ((c.row - canvas.text_bottom) as f64 / text_h).clamp(0.0, 1.0);
            char_ignite_delay.push((ig + yn * 0.28).min(0.85));
            char_extinguish_delay.push((ex + (1.0 - yn) * 0.24).min(0.85));
            char_norm_y.push(yn);
            char_phase.push(ph + c.row as f64 * 0.45);
        }

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([125, 211, 252])
            })
            .collect();

        let headroom = (canvas.top - canvas.text_top).max(2);
        let max_flame_h = headroom.min(9);

        let blank = FlameCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.flame_mid_color,
            visible: false,
        };

        let mut rng_stream = Vec::with_capacity(1024);
        for _ in 0..1024 {
            rng_stream.push(rng.random());
        }

        let embers = (0..EMBER_POOL)
            .map(|_| RisingEmber {
                active: false,
                x: 0.0,
                y: 0.0,
                vx: 0.0,
                vy: 0.0,
                age: 0,
                max_age: 1,
                sym: "'",
            })
            .collect();

        BlazePlan {
            coords: coords.to_vec(),
            text_set,
            final_rgb,
            char_ignite_delay,
            char_extinguish_delay,
            char_norm_y,
            char_phase,
            fire_cols,
            max_flame_h,
            core_rgb: color_rgb(&config.flame_core_color),
            mid_rgb: color_rgb(&config.flame_mid_color),
            tip_rgb: color_rgb(&config.flame_tip_color),
            ignite_start,
            peak_start,
            die_start,
            die_end,
            total_frames,
            fps,
            text_rendered: vec![None; n],
            overlay: vec![blank; OVERLAY_COUNT],
            prev_overlay: vec![blank; OVERLAY_COUNT],
            embers,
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

    fn flame_envelope(&self, f: usize, ignite_delay: f64, extinguish_delay: f64) -> f64 {
        if f < self.ignite_start || f >= self.die_end {
            return 0.0;
        }
        let ramp_in_len = (self.peak_start - self.ignite_start).max(1) as f64;
        let ramp_out_len = (self.die_end - self.die_start).max(1) as f64;

        let in_t = ((f - self.ignite_start) as f64 / ramp_in_len - ignite_delay * 0.55) / 0.55;
        let in_env = smoothstep(in_t);

        let out_env = if f < self.die_start {
            1.0
        } else {
            let out_t = ((f - self.die_start) as f64 / ramp_out_len - extinguish_delay * 0.45) / 0.62;
            1.0 - smoothstep(out_t)
        };

        (in_env * out_env).clamp(0.0, 1.0)
    }

    fn fire_color_and_glyph(&self, heat: f64, flicker: f64) -> (&'static str, Color) {
        let smoke_rgb = [76u8, 66, 68];
        let dark_smoke = [42u8, 37, 40];
        if heat >= 0.78 {
            let t = (heat - 0.78) / 0.22;
            let rgb = lerp_rgb_arr(self.mid_rgb, self.core_rgb, t);
            ("█", rgb_color(rgb))
        } else if heat >= 0.52 {
            let t = (heat - 0.52) / 0.26;
            let rgb = lerp_rgb_arr(self.tip_rgb, self.mid_rgb, t);
            let sym = if heat > 0.66 || flicker > 0.2 { "█" } else { "▓" };
            (sym, rgb_color(rgb))
        } else if heat >= 0.28 {
            let t = (heat - 0.28) / 0.24;
            let rgb = lerp_rgb_arr([130, 20, 10], self.tip_rgb, t);
            let sym = if heat > 0.40 { "▓" } else { "▒" };
            (sym, rgb_color(rgb))
        } else {
            let t = (heat / 0.28).clamp(0.0, 1.0);
            let rgb = lerp_rgb_arr(dark_smoke, smoke_rgb, t);
            ("░", rgb_color(rgb))
        }
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<BlazeFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;
        let t_sec = f as f64 / self.fps;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let mut text_updates = Vec::new();
        let charcoal_rgb = [54u8, 42, 40];
        let ember_glow_rgb = [190u8, 42, 12];

        // 1. Update heated/cooling letter colors.
        for idx in 0..self.coords.len() {
            let env = self.flame_envelope(f, self.char_ignite_delay[idx], self.char_extinguish_delay[idx]);
            // Slight cooling tail after flames die down so the letters visibly cool from embers back to crisp gradient.
            let cool_tail = if f >= self.die_start && f < self.die_end + (self.fps * 0.55) as usize {
                let cool_dur = (self.fps * 0.55).max(1.0);
                let after = (f as f64 - self.die_end as f64).max(0.0);
                let tail = (1.0 - smoothstep(after / cool_dur)) * 0.42;
                tail * (1.0 - self.char_norm_y[idx] * 0.35)
            } else {
                0.0
            };

            let heat_env = env.max(cool_tail);
            if heat_env > 0.01 {
                let wave = 0.5
                    + 0.30 * (t_sec * 11.5 - self.char_norm_y[idx] * 4.0 + self.char_phase[idx]).sin()
                    + 0.20 * (t_sec * 18.0 + self.coords[idx].column as f64 * 0.6).cos();
                // Lower parts of letters burn hotter (white-gold/orange), upper parts glow fiery orange-red.
                let base_heat = (1.0 - self.char_norm_y[idx] * 0.48) * env + wave * 0.24 * env;
                let rgb = if env > 0.15 {
                    let molten = if base_heat > 0.68 {
                        lerp_rgb_arr(self.mid_rgb, self.core_rgb, (base_heat - 0.68) / 0.32)
                    } else if base_heat > 0.30 {
                        lerp_rgb_arr(self.tip_rgb, self.mid_rgb, (base_heat - 0.30) / 0.38)
                    } else {
                        lerp_rgb_arr(charcoal_rgb, self.tip_rgb, base_heat / 0.30)
                    };
                    lerp_rgb_arr(self.final_rgb[idx], molten, smoothstep(env))
                } else {
                    // Cooling embers fading smoothly back to the crisp final gradient.
                    let glow = lerp_rgb_arr(charcoal_rgb, ember_glow_rgb, (heat_env * 1.8).clamp(0.0, 1.0));
                    lerp_rgb_arr(self.final_rgb[idx], glow, (heat_env * 1.5).clamp(0.0, 1.0))
                };
                let color = rgb_color(rgb);
                if self.text_rendered[idx] != Some(color) {
                    self.text_rendered[idx] = Some(color);
                    text_updates.push(TextHeatUpdate::SetColor(idx, color));
                }
            } else if self.text_rendered[idx].is_some() {
                self.text_rendered[idx] = None;
                text_updates.push(TextHeatUpdate::RestoreFinal(idx));
            }
        }

        // 2. Render procedural roaring flame tongues licking above (and through gaps of) the letters!
        let mut flame_idx = 0usize;
        if f >= self.ignite_start && f < self.die_end && !self.fire_cols.is_empty() {
            let max_h = self.max_flame_h;
            for fc in &self.fire_cols {
                let env = self.flame_envelope(f, fc.ignite_delay, fc.extinguish_delay);
                if env <= 0.02 {
                    continue;
                }
                let lick = 0.62
                    + 0.24 * (t_sec * 9.5 + fc.phase).sin()
                    + 0.18 * (t_sec * 16.2 + fc.col as f64 * 0.55).cos();
                let col_flame_h = ((max_h as f64) * fc.height_bias * env * lick)
                    .round()
                    .clamp(0.0, max_h as f64) as i64;

                // Flames lick upward from just below top_row up to top_row + col_flame_h,
                // plus tiny licking flames inside hollow interiors of letters (like O, A, R, H).
                let start_row = fc.base_row + 1;
                let end_row = (fc.top_row + col_flame_h).min(canvas.top);
                for row in start_row..=end_row {
                    if flame_idx >= FLAME_POOL {
                        break;
                    }
                    let above_top = row - fc.top_row;
                    let sway_x = if above_top > 0 {
                        ((t_sec * 7.0 - above_top as f64 * 0.65 + fc.phase).sin()
                            * (above_top as f64 * 0.22))
                            .round() as i64
                    } else {
                        0
                    };
                    let coord = Coord::new(fc.col + sway_x, row);
                    if !canvas.coord_is_in_canvas(coord) {
                        continue;
                    }
                    // Never overwrite the actual solid letter glyphs (they already glow molten!);
                    // draw flames in empty interior gaps and roaring above the letters.
                    if self.text_set.contains(&coord) {
                        continue;
                    }

                    let height_frac = if above_top <= 0 {
                        // Interior gap flame: hot orange-yellow!
                        0.18
                    } else {
                        above_top as f64 / (col_flame_h.max(1) as f64 + 0.5)
                    };
                    let turb = 0.5
                        + 0.30 * (t_sec * 13.0 - row as f64 * 0.9 + fc.phase).sin()
                        + 0.20 * (t_sec * 20.5 + coord.column as f64 * 0.7 - row as f64 * 0.5).cos();
                    let heat = ((1.0 - height_frac * 0.92) * env * (0.76 + turb * 0.36)).clamp(0.0, 1.0);
                    if heat < 0.14 {
                        continue;
                    }
                    let (sym, color) = self.fire_color_and_glyph(heat, turb);
                    self.overlay[flame_idx] = FlameCell {
                        coord,
                        sym,
                        fg: color,
                        visible: true,
                    };
                    flame_idx += 1;
                }
            }
        }

        // 3. Spawn & advance rising fire embers while burning (stop spawning before fire dies!).
        let global_env = self.flame_envelope(f, 0.2, 0.2);
        let spawn_rate = if f >= self.ignite_start && f < self.die_end.saturating_sub((self.fps * 0.35) as usize) {
            (global_env * 0.65).clamp(0.0, 0.65)
        } else {
            0.0
        };
        if spawn_rate > 0.0 && !self.fire_cols.is_empty() && self.next_rand() < spawn_rate {
            let pick = (self.next_rand() * self.fire_cols.len() as f64) as usize % self.fire_cols.len();
            let fc = &self.fire_cols[pick];
            let sx = fc.col as f64;
            let sy = (fc.top_row + 1) as f64;
            let vx = (self.next_rand() - 0.5) * 9.0;
            let vy = 6.5 + self.next_rand() * 8.5;
            let max_age = ((0.45 + self.next_rand() * 0.55) * self.fps).round().max(4.0) as usize;
            let sym = if self.next_rand() < 0.35 {
                "*"
            } else if self.next_rand() < 0.65 {
                "+"
            } else {
                "'"
            };
            for em in &mut self.embers {
                if !em.active {
                    *em = RisingEmber {
                        active: true,
                        x: sx,
                        y: sy,
                        vx,
                        vy,
                        age: 0,
                        max_age,
                        sym,
                    };
                    break;
                }
            }
        }

        let dt = 1.0 / self.fps;
        for (i, em) in self.embers.iter_mut().enumerate() {
            if !em.active {
                continue;
            }
            em.age += 1;
            if em.age >= em.max_age || f >= self.die_end + (self.fps * 0.25) as usize {
                em.active = false;
                continue;
            }
            em.x += em.vx * dt + (t_sec * 5.0 + i as f64).sin() * 1.4 * dt;
            em.y += em.vy * dt;
            em.vy *= 0.992;

            let coord = Coord::new(em.x.round() as i64, em.y.round() as i64);
            if !canvas.coord_is_in_canvas(coord) || self.text_set.contains(&coord) {
                continue;
            }
            let life = em.age as f64 / em.max_age as f64;
            let rgb = if life < 0.35 {
                lerp_rgb_arr(self.core_rgb, self.mid_rgb, life / 0.35)
            } else {
                lerp_rgb_arr(self.mid_rgb, self.tip_rgb, (life - 0.35) / 0.65)
            };
            self.overlay[FLAME_POOL + i] = FlameCell {
                coord,
                sym: em.sym,
                fg: rgb_color(rgb),
                visible: true,
            };
        }

        let mut flame_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .overlay
            .iter()
            .zip(self.prev_overlay.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                flame_updates.push((i, cur));
            }
        }

        Some(BlazeFrame {
            text_updates,
            flame_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Blaze {
    config: BlazeConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<BlazePlan>,
}

impl Blaze {
    pub fn new(config: BlazeConfig) -> Self {
        Blaze {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Blaze {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Blaze {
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
        self.overlay_ids.clear();
        for i in 0..OVERLAY_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = overlay_layer(i);
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = BlazePlan::build(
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
        let bf = self.plan.as_mut()?.step(&canvas)?;

        for upd in bf.text_updates {
            match upd {
                TextHeatUpdate::SetColor(idx, color) => {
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
                TextHeatUpdate::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                }
            }
        }

        for (i, cell) in bf.flame_updates {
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
