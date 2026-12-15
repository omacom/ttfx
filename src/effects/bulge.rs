//! Bulge effect: the logo starts very small in the center, acceleratingly
//! scales up past normal size, puffs outward in a glossy radial barrel bulge,
//! and elastically bounces back to its crisp normal size.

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
pub struct BulgeConfig {
    /// Colors for the final logo gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#38bdf8", "#818cf8", "#f472b6", "#fb923c"],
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
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct BulgeFrame {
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

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

pub(crate) struct BulgePlan {
    canvas: Canvas,
    text_left: i64,
    text_bottom: i64,
    text_w: i64,
    text_h: i64,
    cx: f64,
    cy: f64,
    hw: f64,
    hh: f64,
    /// Dense source bitmap: row-major [0..text_h][0..text_w] -> Option<rgb>
    coords: Vec<Coord>,
    src_grid: Vec<Option<[u8; 3]>>,
    final_rgb: Vec<[u8; 3]>,
    use_overlay: bool,
    pool_len: usize,
    fps: f64,
    tiny_end: usize,
    grow_end: usize,
    bulge_end: usize,
    bounce_end: usize,
    flash_frames: usize,
    total_frames: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl BulgePlan {
    pub fn build(
        canvas: &Canvas,
        coords: &[Coord],
        final_colors: &[ColorPair],
        frame_rate: i64,
        _rng: &mut Rng,
    ) -> Self {
        let n = coords.len();
        let fps = if frame_rate > 0 {
            frame_rate as f64
        } else {
            60.0
        };
        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([240, 244, 248])
            })
            .collect();

        let text_left = canvas.text_left;
        let text_bottom = canvas.text_bottom;
        let text_w = (canvas.text_right - canvas.text_left + 1).max(1);
        let text_h = (canvas.text_top - canvas.text_bottom + 1).max(1);
        let cx = (canvas.text_left + canvas.text_right) as f64 * 0.5;
        let cy = (canvas.text_bottom + canvas.text_top) as f64 * 0.5;
        let hw = (text_w as f64 * 0.5).max(0.5);
        let hh = (text_h as f64 * 0.5).max(0.5);

        let grid_len = (text_w * text_h) as usize;
        let mut src_grid = vec![None; grid_len];
        for (i, &c) in coords.iter().enumerate() {
            let gx = c.column - text_left;
            let gy = c.row - text_bottom;
            if gx >= 0 && gx < text_w && gy >= 0 && gy < text_h {
                src_grid[(gy * text_w + gx) as usize] = Some(final_rgb[i]);
            }
        }

        let tiny_end = unit(0.40);
        let grow_end = tiny_end + unit(2.15);
        let bulge_end = grow_end + unit(0.45);
        let bounce_end = bulge_end + unit(1.55);
        let flash_frames = unit(0.24);
        let hold_frames = unit(1.55);
        let total_frames = bounce_end + flash_frames + hold_frames;

        // Compute exact safe overlay pool capacity from the peak oversized bulge footprint.
        let canvas_area =
            (canvas.width.max(1) as usize).saturating_mul(canvas.height.max(1) as usize);
        let max_eff_x = 1.40 * (1.0 + 0.50 * 0.65);
        let max_eff_y = 1.46 * (1.0 + 0.50 * 0.65);
        let est_w = ((2.0 * (hw * max_eff_x + 1.0)).ceil() as i64 + 3).min(canvas.width.max(1));
        let est_h = ((2.0 * (hh * max_eff_y + 1.0)).ceil() as i64 + 3).min(canvas.height.max(1));
        let needed_pool = ((est_w as usize).saturating_mul(est_h as usize)).min(canvas_area);
        const MAX_BULGE_POOL: usize = 16_384;
        let use_overlay = n > 0 && needed_pool <= MAX_BULGE_POOL;
        let pool_len = if use_overlay { needed_pool } else { 0 };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        BulgePlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            text_left,
            text_bottom,
            text_w,
            text_h,
            cx,
            cy,
            hw,
            hh,
            src_grid,
            final_rgb,
            use_overlay,
            pool_len,
            fps,
            tiny_end,
            grow_end,
            bulge_end,
            bounce_end,
            flash_frames,
            total_frames,
            text_state: vec![None; n],
            overlay: vec![blank; pool_len],
            prev_overlay: vec![blank; pool_len],
            frame: 0,
        }
    }

    pub fn overlay_count(&self) -> usize {
        self.pool_len
    }

    fn sample_src(&self, gx: i64, gy: i64) -> Option<[u8; 3]> {
        if gx < 0 || gx >= self.text_w || gy < 0 || gy >= self.text_h {
            return None;
        }
        self.src_grid[(gy * self.text_w + gx) as usize]
    }

    /// Compute (scale_x, scale_y, bulge_k, sheen_strength) at frame `f`.
    fn kinematics(&self, f: usize) -> (f64, f64, f64, f64) {
        let min_scale = 0.14;
        if f < self.tiny_end {
            // Very small logo gently pulsing in place before launching into acceleration.
            let t = f as f64 / self.tiny_end.max(1) as f64;
            let pulse = 0.015 * (t * 2.0 * PI).sin();
            (min_scale + pulse, min_scale + pulse, 0.0, 0.0)
        } else if f < self.grow_end {
            // Acceleratingly grows larger and larger past normal size (1.0) into oversized bulge!
            let u = (f - self.tiny_end) as f64 / (self.grow_end - self.tiny_end).max(1) as f64;
            let accel = u.powf(2.75);
            let s = min_scale + (1.32 - min_scale) * accel;
            let bulge = ((s - 0.96) / 0.36).clamp(0.0, 1.0).powf(1.4) * 0.34;
            let sheen = ((s - 1.0) / 0.32).clamp(0.0, 1.0) * 0.30;
            (s, s, bulge, sheen)
        } else if f < self.bulge_end {
            // Peak oversized puff & barrel bulge swelling slightly more before snapping back!
            let u = (f - self.grow_end) as f64 / (self.bulge_end - self.grow_end).max(1) as f64;
            let swell = (u * PI).sin();
            let sx = 1.32 + 0.08 * swell;
            let sy = 1.32 + 0.14 * swell;
            let bulge = 0.34 + 0.16 * swell;
            let sheen = 0.30 + 0.25 * swell;
            (sx, sy, bulge, sheen)
        } else {
            // Elastic spring bounce back to normal size: undershoot squash -> mini bulge -> lock!
            let u = (f - self.bulge_end) as f64 / (self.bounce_end - self.bulge_end).max(1) as f64;
            let env = (-4.5 * u).exp();
            let wave = (u * 2.5 * PI).cos();
            let damp = env * wave;
            // Subtle squash/stretch coupling: when height squashes slightly, width stretches a bit.
            let s_base = 1.0 + 0.34 * damp;
            let sy = (s_base + 0.06 * env * (u * 2.5 * PI).sin()).max(0.65);
            let sx = (s_base - 0.03 * env * (u * 2.5 * PI).sin()).max(0.65);
            let bulge = 0.34 * damp;
            let sheen = (damp.max(0.0) * 0.32).clamp(0.0, 0.35);
            (sx, sy, bulge, sheen)
        }
    }

    pub fn step(&mut self) -> Option<BulgeFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let mut text_actions = Vec::new();

        if f < self.bounce_end && !self.final_rgb.is_empty() {
            let (sx, sy, bulge_k, sheen) = self.kinematics(f);

            if !self.use_overlay {
                // Fallback for very large images: preserve 100% of native characters with radial inflation sheen.
                let bright_scale = (sx / 1.32).clamp(0.25, 1.15);
                for (idx, &coord) in self.coords.iter().enumerate() {
                    let dx = (coord.column as f64 - self.cx) / self.hw;
                    let dy = (coord.row as f64 - self.cy) / self.hh;
                    let r2 = (dx * dx + dy * dy).min(2.6);
                    let bulge_gloss = (sheen + 0.18 * (bright_scale - 0.5).max(0.0))
                        * (1.0 - 0.55 * r2).clamp(0.0, 1.0);
                    let rim_shade = if bulge_k > 0.05 {
                        ((r2 - 0.55).max(0.0) * 0.25 * bulge_k).clamp(0.0, 0.25)
                    } else {
                        0.0
                    };
                    let base = lerp_rgb(
                        [24, 20, 42],
                        self.final_rgb[idx],
                        (0.45 + 0.55 * bright_scale.min(1.0)).clamp(0.0, 1.0),
                    );
                    let shaded = lerp_rgb(base, [24, 20, 42], rim_shade);
                    let final_c = lerp_rgb(shaded, [255, 252, 240], bulge_gloss.clamp(0.0, 0.65));
                    let c = rgb_color(final_c);
                    let target = Some(Some(c));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::ShowColor(idx, c));
                    }
                }
            } else {
                // Hide real text while the scaled/bulged rasterized logo animates.
                for idx in 0..self.text_state.len() {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                }

                let eff_max_x = sx * (1.0 + bulge_k.max(0.0) * 0.65);
                let eff_max_y = sy * (1.0 + bulge_k.max(0.0) * 0.65);

                let min_col = ((self.cx - self.hw * eff_max_x - 1.0).floor() as i64)
                    .max(self.canvas.left);
                let max_col = ((self.cx + self.hw * eff_max_x + 1.0).ceil() as i64)
                    .min(self.canvas.right);
                let min_row = ((self.cy - self.hh * eff_max_y - 1.0).floor() as i64)
                    .max(self.canvas.bottom);
                let max_row = ((self.cy + self.hh * eff_max_y + 1.0).ceil() as i64)
                    .min(self.canvas.top);

                let mut out_idx = 0usize;

                if sx < 0.88 && sy < 0.88 {
                    // Downsampling mode (miniature -> growing logo):
                    // Area-sample each target cell's source footprint so tiny scales stay crisp & readable.
                    let inv_x = 1.0 / sx.max(0.08);
                    let inv_y = 1.0 / sy.max(0.08);
                    for row in min_row..=max_row {
                        for col in min_col..=max_col {
                            if out_idx >= self.pool_len {
                                break;
                            }
                            let src_cx = self.cx + (col as f64 - self.cx) * inv_x;
                            let src_cy = self.cy + (row as f64 - self.cy) * inv_y;
                            let half_fx = (inv_x * 0.5).max(0.5);
                            let half_fy = (inv_y * 0.5).max(0.5);

                            let x0 = (src_cx - half_fx).floor() as i64 - self.text_left;
                            let x1 = (src_cx + half_fx).ceil() as i64 - self.text_left;
                            let y0 = (src_cy - half_fy).floor() as i64 - self.text_bottom;
                            let y1 = (src_cy + half_fy).ceil() as i64 - self.text_bottom;

                            let mut sr = 0u64;
                            let mut sg = 0u64;
                            let mut sb = 0u64;
                            let mut hits = 0u64;
                            let mut total = 0u64;
                            let mut top_hits = 0u64;
                            let mut bot_hits = 0u64;
                            let mid_y = (y0 + y1) / 2;

                            for gy in y0..=y1 {
                                for gx in x0..=x1 {
                                    total += 1;
                                    if let Some(rgb) = self.sample_src(gx, gy) {
                                        sr += rgb[0] as u64;
                                        sg += rgb[1] as u64;
                                        sb += rgb[2] as u64;
                                        hits += 1;
                                        if gy >= mid_y {
                                            top_hits += 1;
                                        } else {
                                            bot_hits += 1;
                                        }
                                    }
                                }
                            }

                            if hits == 0 {
                                continue;
                            }
                            let density = hits as f64 / total.max(1) as f64;
                            let threshold = if sx < 0.30 { 0.14 } else { 0.22 };
                            if density < threshold {
                                continue;
                            }
                            let avg = [(sr / hits) as u8, (sg / hits) as u8, (sb / hits) as u8];
                            // Gentle warm glow when very small so the tiny logo pops cleanly.
                            let tiny_boost = ((0.35 - sx) / 0.25).clamp(0.0, 1.0) * 0.25;
                            let lit = lerp_rgb(avg, [255, 255, 255], tiny_boost);
                            let sym = if density > 0.52 {
                                "█"
                            } else if top_hits > bot_hits * 2 {
                                "▀"
                            } else if bot_hits > top_hits * 2 {
                                "▄"
                            } else if density > 0.32 {
                                "▓"
                            } else {
                                "▒"
                            };

                            self.overlay[out_idx] = OverlayCell {
                                coord: Coord::new(col, row),
                                sym,
                                fg: rgb_color(lit),
                                visible: true,
                            };
                            out_idx += 1;
                        }
                    }
                } else {
                    // Full-size, oversized bulge, and elastic bounce mode:
                    // Inverse radial barrel-bulge mapping for solid, gap-free balloon inflation!
                    for row in min_row..=max_row {
                        for col in min_col..=max_col {
                            if out_idx >= self.pool_len {
                                break;
                            }
                            let dx = (col as f64 - self.cx) / (self.hw * sx);
                            let dy = (row as f64 - self.cy) / (self.hh * sy);
                            let r2 = (dx * dx + dy * dy).min(2.6);

                            // Barrel distortion: positive bulge_k puffs the center outward roundly,
                            // negative bulge_k pinches gently during the elastic undershoot bounce.
                            let radial_profile = (1.0 - 0.38 * r2).max(0.0);
                            let warp = if bulge_k >= 0.0 {
                                1.0 / (1.0 + bulge_k * 0.62 * radial_profile)
                            } else {
                                1.0 + (-bulge_k) * 0.40 * radial_profile
                            };

                            let src_x = (self.cx + dx * warp * self.hw).round() as i64 - self.text_left;
                            let src_y = (self.cy + dy * warp * self.hh).round() as i64 - self.text_bottom;

                            let Some(base_rgb) = self.sample_src(src_x, src_y) else {
                                continue;
                            };

                            // Glossy taut specular sheen across the puffed center at peak bulge!
                            let bulge_gloss = sheen * (1.0 - 0.55 * r2).clamp(0.0, 1.0);
                            // Slight rim darkening on the outer stretched edge for 3D balloon depth.
                            let rim_shade = if bulge_k > 0.05 {
                                ((r2 - 0.55).max(0.0) * 0.25 * bulge_k).clamp(0.0, 0.25)
                            } else {
                                0.0
                            };
                            let shaded = lerp_rgb(base_rgb, [24, 20, 42], rim_shade);
                            let final_c = lerp_rgb(shaded, [255, 252, 240], bulge_gloss);

                            self.overlay[out_idx] = OverlayCell {
                                coord: Coord::new(col, row),
                                sym: "█",
                                fg: rgb_color(final_c),
                                visible: true,
                            };
                            out_idx += 1;
                        }
                    }
                }
            }
        } else {
            // Settled at exact normal size! Brief snap-in sheen then crisp native logo.
            let age = f.saturating_sub(self.bounce_end);
            if age < self.flash_frames {
                let t = age as f64 / self.flash_frames.max(1) as f64;
                let flash = (1.0 - t) * (1.0 - t) * 0.35;
                for idx in 0..self.final_rgb.len() {
                    let c = rgb_color(lerp_rgb(self.final_rgb[idx], [255, 255, 255], flash));
                    let target = Some(Some(c));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::ShowColor(idx, c));
                    }
                }
            } else {
                for idx in 0..self.final_rgb.len() {
                    let target = Some(None);
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::RestoreFinal(idx));
                    }
                }
            }
        }

        let _ = self.fps;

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

        Some(BulgeFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Bulge {
    config: BulgeConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<BulgePlan>,
}

impl Bulge {
    pub fn new(config: BulgeConfig) -> Self {
        Bulge {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Bulge {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Bulge {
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
            ctx.terminal.arena[id.0 as usize].layer = 1;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = BulgePlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let bf = self.plan.as_mut()?.step()?;

        for act in bf.text_actions {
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

        for (i, cell) in bf.overlay_updates {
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
