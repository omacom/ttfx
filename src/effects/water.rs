//! Water effect: the logo undulates and wobbles like living liquid water with
//! traveling wave refraction, shimmering turquoise caustics, and gentle surface
//! ripples before calming smoothly into the crisp still logo.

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
pub struct WaterConfig {
    /// Colors for the resting aquatic logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#0284c7", "#06b6d4", "#67e8f9", "#e0f2fe"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "vertical", value_parser = parse_gradient_direction)]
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

pub(crate) struct WaterFrame {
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
        [96, 224, 248]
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

/// Deep ocean -> cerulean -> turquoise -> seafoam -> bright specular caustic ramp
fn water_ramp(v: f64) -> [u8; 3] {
    let v = v.clamp(0.0, 1.0);
    let stops: [(f64, [u8; 3]); 5] = [
        (0.00, [8, 62, 108]),
        (0.30, [16, 128, 186]),
        (0.60, [36, 204, 232]),
        (0.84, [138, 240, 255]),
        (1.00, [242, 252, 255]),
    ];
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if v <= t1 {
            let local = (v - t0) / (t1 - t0).max(1e-6);
            return lerp_rgb(c0, c1, local);
        }
    }
    stops[4].1
}

pub(crate) struct WaterPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    text_left: i64,
    text_bottom: i64,
    text_w: i64,
    text_h: i64,
    cx: f64,
    cy: f64,
    src_grid: Vec<Option<[u8; 3]>>,
    final_rgb: Vec<[u8; 3]>,
    show_pool: bool,
    use_overlay: bool,
    fps: f64,
    calm_start_sec: f64,
    still_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl WaterPlan {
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

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([96, 224, 248])
            })
            .collect();

        let text_left = canvas.text_left;
        let text_bottom = canvas.text_bottom;
        let text_w = (canvas.text_right - canvas.text_left + 1).max(1);
        let text_h = (canvas.text_top - canvas.text_bottom + 1).max(1);
        let cx = (canvas.text_left + canvas.text_right) as f64 * 0.5;
        let cy = (canvas.text_bottom + canvas.text_top) as f64 * 0.5;

        let mut src_grid = vec![None; (text_w * text_h) as usize];
        for (i, &c) in coords.iter().enumerate() {
            let gx = c.column - text_left;
            let gy = c.row - text_bottom;
            if gx >= 0 && gx < text_w && gy >= 0 && gy < text_h {
                src_grid[(gy * text_w + gx) as usize] = Some(final_rgb[i]);
            }
        }

        let show_pool = canvas.height >= text_h + 6 && canvas.width >= 20;

        // Timeline (~6.6 seconds):
        //   0.00s .. 4.45s: full lively fluid water wobble + caustic shimmer + surface ripples
        //   4.45s .. 5.55s: water waves damp smoothly to stillness
        //   5.55s .. 6.60s: crisp still final logo hold
        let calm_start_sec = 4.45;
        let still_sec = 5.55;
        let total_sec = 6.60;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let canvas_area =
            (canvas.width.max(1) as usize).saturating_mul(canvas.height.max(1) as usize);
        let est_w = (text_w + 12).min(canvas.width.max(1));
        let est_h = (text_h + 10).min(canvas.height.max(1));
        let needed_pool = ((est_w as usize).saturating_mul(est_h as usize))
            .saturating_add(if show_pool {
                (est_w as usize).saturating_mul(3)
            } else {
                0
            })
            .min(canvas_area);
        const MAX_WATER_POOL: usize = 16_384;
        let use_overlay = n > 0 && needed_pool <= MAX_WATER_POOL;
        let pool_len = if use_overlay { needed_pool } else { 0 };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(120, 232, 255),
            visible: false,
        };

        WaterPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            text_left,
            text_bottom,
            text_w,
            text_h,
            cx,
            cy,
            src_grid,
            final_rgb,
            show_pool,
            use_overlay,
            fps,
            calm_start_sec,
            still_sec,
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

    fn sample_src(&self, gx: i64, gy: i64) -> Option<[u8; 3]> {
        if gx < 0 || gx >= self.text_w || gy < 0 || gy >= self.text_h {
            return None;
        }
        self.src_grid[(gy * self.text_w + gx) as usize]
    }

    pub fn step(&mut self) -> Option<WaterFrame> {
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

        if t < self.still_sec && !self.final_rgb.is_empty() {
            // Wave amplitude envelope: splashy entry + lively wobble + second ripple swell + smooth calm!
            let intro = (t / 0.45).clamp(0.0, 1.0);
            let calm = if t > self.calm_start_sec {
                let u = ((t - self.calm_start_sec) / (self.still_sec - self.calm_start_sec).max(0.05))
                    .clamp(0.0, 1.0);
                (1.0 - u).powf(1.8)
            } else {
                1.0
            };

            if !self.use_overlay {
                // Fallback for very large images: preserve 100% of native characters with caustic shimmer.
                for (idx, &coord) in self.coords.iter().enumerate() {
                    let xf = coord.column as f64;
                    let yf = coord.row as f64;
                    let yn = ((coord.row - self.text_bottom) as f64 / self.text_h.max(1) as f64)
                        .clamp(0.0, 1.0);
                    let caustic = ((xf * 0.24 + yf * 0.54 - t * 3.8).sin()
                        * (xf * 0.18 - yf * 0.42 + t * 2.9).cos())
                        * 0.5
                        + 0.5;
                    let crest = (caustic.powf(2.2) * 0.58 + yn * 0.34 + 0.14).clamp(0.0, 1.0);
                    let liquid_rgb = water_ramp(crest);
                    let final_c = lerp_rgb(
                        self.final_rgb[idx],
                        liquid_rgb,
                        ((0.25 + 0.75 * calm) * (0.35 + 0.65 * intro)).clamp(0.0, 1.0),
                    );
                    let c = rgb_color(final_c);
                    let target = Some(Some(c));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::ShowColor(idx, c));
                    }
                }
            } else {
                // Hide underlying static characters while liquid inverse-warped water logo wobbles!
                for idx in 0..self.text_state.len() {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                }

                let swell = 1.0 + 0.25 * (t * 2.1).sin();
                let amp = (0.35 + 0.65 * intro) * calm * swell;

                let margin_x = (3.5 * amp).ceil() as i64 + 1;
                let margin_y = (2.5 * amp).ceil() as i64 + 1;
                let min_col = (self.text_left - margin_x).max(self.canvas.left);
                let max_col = (self.text_left + self.text_w - 1 + margin_x).min(self.canvas.right);
                let min_row = (self.text_bottom - margin_y).max(self.canvas.bottom);
                let max_row = (self.text_bottom + self.text_h - 1 + margin_y).min(self.canvas.top);

                let mut frame_map: HashMap<Coord, (&'static str, [u8; 3])> = HashMap::new();

                // 1. Gently undulating reflection pool waves right beneath the logo!
                if self.show_pool && calm > 0.05 {
                    let pool_top = (self.text_bottom - 2).max(self.canvas.bottom);
                    let pool_bot = (pool_top - 2).max(self.canvas.bottom);
                    for row in pool_bot..=pool_top {
                        let depth = (pool_top - row) as f64;
                        let row_alpha = (0.55 - depth * 0.14).max(0.15) * calm * intro;
                        for col in min_col..=max_col {
                            let w = (col as f64 * 0.34 - t * 4.2 + depth * 1.4).sin()
                                + 0.5 * (col as f64 * 0.17 + t * 2.6).cos();
                            if w > 0.35 {
                                let sym = if w > 1.05 {
                                    "≈"
                                } else if w > 0.72 {
                                    "~"
                                } else {
                                    "∼"
                                };
                                let c = scale_rgb(water_ramp(0.45 + 0.35 * (w - 0.35)), row_alpha);
                                frame_map.insert(Coord::new(col, row), (sym, c));
                            }
                        }
                    }
                }

                // 2. Inverse-warped wobbling liquid logo with animated underwater caustics!
                for row in min_row..=max_row {
                    for col in min_col..=max_col {
                        let xf = col as f64;
                        let yf = row as f64;

                        // Multi-harmonic liquid water displacement field
                        let dist_c = (((xf - self.cx) * 0.45).powi(2) + (yf - self.cy).powi(2)).sqrt();
                        let ripple = (dist_c * 0.65 - t * 5.6).sin() * (-dist_c * 0.045).exp() * 0.65;

                        let dx = amp
                            * (1.75 * (yf * 0.62 - t * 4.5).sin()
                                + 0.85 * (xf * 0.16 + yf * 0.36 + t * 3.1).cos()
                                + ripple * 1.1);
                        let dy = amp
                            * (0.95 * (xf * 0.22 - t * 3.9).sin()
                                + 0.48 * (xf * 0.38 - yf * 0.48 + t * 5.0).cos()
                                + ripple * 0.55);

                        let src_x = (xf - dx).round() as i64 - self.text_left;
                        let src_y = (yf - dy).round() as i64 - self.text_bottom;

                        let Some(orig_rgb) = self.sample_src(src_x, src_y) else {
                            continue;
                        };

                        // Shimmering underwater caustic light pattern + surface crest foam!
                        let yn = (src_y as f64 / self.text_h.max(1) as f64).clamp(0.0, 1.0);
                        let caustic = ((xf * 0.24 + yf * 0.54 - t * 3.8).sin()
                            * (xf * 0.18 - yf * 0.42 + t * 2.9).cos())
                            * 0.5
                            + 0.5;
                        let crest = (caustic.powf(2.2) * 0.58 + yn * 0.34 + 0.14).clamp(0.0, 1.0);
                        let liquid_rgb = water_ramp(crest);
                        // Blend smoothly from full liquid turquoise into final resting colors as water calms
                        let final_c = lerp_rgb(orig_rgb, liquid_rgb, (0.25 + 0.75 * calm).clamp(0.0, 1.0));

                        // Subtle translucent edge shimmer on wave crests
                        let sym = if calm > 0.35 && caustic > 0.88 && dy.abs() > 0.65 {
                            "▓"
                        } else {
                            "█"
                        };

                        frame_map.insert(Coord::new(col, row), (sym, final_c));
                    }
                }

                let mut sorted: Vec<(Coord, (&'static str, [u8; 3]))> = frame_map.into_iter().collect();
                sorted.sort_by_key(|&(c, _)| (c.row, c.column));
                for (i, (coord, (sym, rgb))) in sorted.into_iter().take(self.pool_len).enumerate() {
                    self.overlay[i] = OverlayCell {
                        coord,
                        sym,
                        fg: rgb_color(rgb),
                        visible: true,
                    };
                }
            }
        } else {
            // Still, calm water settled cleanly into crisp native logo!
            let age = t - self.still_sec;
            if age < 0.22 {
                let flash = (1.0 - (age / 0.22).clamp(0.0, 1.0)) * 0.25;
                for idx in 0..self.final_rgb.len() {
                    let c = rgb_color(lerp_rgb(self.final_rgb[idx], [220, 250, 255], flash));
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

        let _ = PI;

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

        Some(WaterFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Water {
    config: WaterConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<WaterPlan>,
}

impl Water {
    pub fn new(config: WaterConfig) -> Self {
        Water {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Water {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Water {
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
        let plan = WaterPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let wf = self.plan.as_mut()?.step()?;

        for act in wf.text_actions {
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

        for (i, cell) in wf.overlay_updates {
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
