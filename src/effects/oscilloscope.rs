//! Oscilloscope effect: a phosphor-green analog CRT oscilloscope graticule
//! displays sweeping harmonic waves and rotating Lissajous curves before the
//! glowing electron beam traces out the logo in bright green phosphor.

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
pub struct OscilloscopeConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#10b981", "#22ff88", "#a7f3d0", "#34d399"],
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

pub(crate) struct OscilloscopeFrame {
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
        [34, 255, 136]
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

pub(crate) struct OscilloscopePlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    trace_order: Vec<usize>,
    show_crt: bool,
    cx: f64,
    cy: f64,
    fps: f64,
    lissajous_sec: f64,
    trace_start_sec: f64,
    trace_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl OscilloscopePlan {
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
                    .unwrap_or([34, 255, 136])
            })
            .collect();

        // Sort trace order left-to-right column by column (serpentine vertical sweep like an XY CRT beam!)
        let mut trace_order: Vec<usize> = (0..n).collect();
        trace_order.sort_by_key(|&i| {
            let c = coords[i];
            let snake_r = if c.column % 2 == 0 { c.row } else { -c.row };
            (c.column, snake_r)
        });

        let show_crt = canvas.height >= 12 && canvas.width >= 26;
        let cx = (canvas.left + canvas.right) as f64 * 0.5;
        let cy = (canvas.bottom + canvas.top) as f64 * 0.5;

        let (lissajous_sec, trace_start_sec, trace_end_sec, lock_sec, total_sec) = if show_crt {
            (1.75, 3.35, 5.15, 5.95, 7.25)
        } else {
            (0.0, 0.0, 1.35, 2.05, 3.15)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_crt { 1200 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(34, 255, 136),
            visible: false,
        };

        OscilloscopePlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            trace_order,
            show_crt,
            cx,
            cy,
            fps,
            lissajous_sec,
            trace_start_sec,
            trace_end_sec,
            lock_sec,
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

    pub fn step(&mut self) -> Option<OscilloscopeFrame> {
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
        let mut fx_map: HashMap<Coord, (&'static str, [u8; 3])> = HashMap::new();

        // ------------------------------------------------------------------
        // 1. CRT Graticule Grid, Sweeping Sine Waves & Lissajous Curves!
        // ------------------------------------------------------------------
        if self.show_crt && t < self.lock_sec {
            let fade = if t > self.trace_end_sec {
                1.0 - ((t - self.trace_end_sec) / (self.lock_sec - self.trace_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            let grid_c = scale_rgb([16, 74, 42], fade);
            let cx_i = self.cx.round() as i64;
            let cy_i = self.cy.round() as i64;

            // Crosshair axes with tick marks
            for col in (self.canvas.left + 1)..self.canvas.right {
                let sym = if (col - cx_i) % 8 == 0 { "┼" } else { "─" };
                fx_map.insert(Coord::new(col, cy_i), (sym, grid_c));
            }
            for row in (self.canvas.bottom + 1)..self.canvas.top {
                let sym = if (row - cy_i) % 4 == 0 { "┼" } else { "│" };
                fx_map.insert(Coord::new(cx_i, row), (sym, grid_c));
            }

            // Phase 1: Sweeping harmonic FM audio waveform!
            if t < self.lissajous_sec {
                let amp = (self.canvas.height as f64 * 0.34).clamp(3.0, 9.0);
                let mod_f = 1.0 + 0.6 * (t * 2.5).sin();
                for col in (self.canvas.left + 1)..self.canvas.right {
                    let xn = (col - self.canvas.left) as f64 / self.canvas.width.max(1) as f64;
                    let y1 = self.cy
                        + (xn * 4.0 * PI * mod_f - t * 9.0).sin() * amp * 0.72
                        + (xn * 11.0 * PI + t * 6.0).cos() * amp * 0.28;
                    let c = Coord::new(col, y1.round() as i64);
                    if self.canvas.coord_is_in_canvas(c) {
                        let sweep_head = ((t * 1.4).fract() - xn).abs();
                        let bright = if sweep_head < 0.04 {
                            [224, 255, 236]
                        } else {
                            [22, 248, 118]
                        };
                        fx_map.insert(c, ("█", bright));
                        let glow = Coord::new(col, c.row + 1);
                        if self.canvas.coord_is_in_canvas(glow) && !fx_map.contains_key(&glow) {
                            fx_map.insert(glow, ("░", [14, 134, 66]));
                        }
                    }
                }
            }
            // Phase 2: Rotating neon-phosphor Lissajous Curve!
            else if t < self.trace_start_sec {
                let rx = (self.canvas.width as f64 * 0.34).clamp(8.0, 32.0);
                let ry = (self.canvas.height as f64 * 0.38).clamp(4.0, 11.0);
                let phase = (t - self.lissajous_sec) * 2.6;
                let samples = 180usize;
                for s in 0..samples {
                    let u = s as f64 / samples as f64;
                    let a = u * 2.0 * PI;
                    let px = self.cx + (3.0 * a + phase).sin() * rx;
                    let py = self.cy + (4.0 * a).sin() * ry;
                    let c = Coord::new(px.round() as i64, py.round() as i64);
                    if self.canvas.coord_is_in_canvas(c) {
                        let is_head = ((t * 2.2).fract() - u).abs() < 0.03;
                        let col = if is_head { [230, 255, 240] } else { [28, 252, 124] };
                        fx_map.insert(c, (if is_head { "◆" } else { "▓" }, col));
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Glowing Electron Beam Traces Out OMARCHY in Phosphor Green!
        // ------------------------------------------------------------------
        if t < self.trace_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let n = self.trace_order.len().max(1);
            let trace_u = ((t - self.trace_start_sec) / (self.trace_end_sec - self.trace_start_sec).max(0.1))
                .clamp(0.0, 1.0);
            let lit_count = ((trace_u * n as f64).ceil() as usize)
                .max(if !self.show_crt { 1 } else { 0 });
            let cool_u = if t > self.trace_end_sec {
                ((t - self.trace_end_sec) / (self.lock_sec - self.trace_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };

            for (rank, &idx) in self.trace_order.iter().enumerate() {
                if rank >= lit_count {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let head_dist = lit_count.saturating_sub(rank);
                let phosphor = if head_dist <= 8 && trace_u < 1.0 {
                    [236, 255, 242] // sizzling white-hot CRT electron beam tip!
                } else {
                    [28, 250, 122]
                };
                let rgb = lerp_rgb(phosphor, self.final_rgb[idx], cool_u);
                let c = rgb_color(rgb);
                let target = Some(Some(c));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::ShowColor(idx, c));
                }
            }

            // Blazing beam-spot flare right on the active trace coordinate!
            if self.show_crt && lit_count > 0 && trace_u < 1.0 {
                let tip_idx = self.trace_order[(lit_count - 1).min(n - 1)];
                let tc = self.coords[tip_idx];
                for &(dx, dy, sym) in &[(-1, 0, "-"), (1, 0, "-"), (0, 1, "|"), (0, -1, "|")] {
                    let sc = Coord::new(tc.column + dx, tc.row + dy);
                    if self.canvas.coord_is_in_canvas(sc) {
                        fx_map.insert(sc, (sym, [214, 255, 228]));
                    }
                }
            }
        } else {
            for idx in 0..self.coords.len() {
                let target = Some(None);
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx));
                }
            }
        }

        let mut sorted: Vec<(Coord, (&'static str, [u8; 3]))> = fx_map.into_iter().collect();
        sorted.sort_by_key(|&(c, _)| (c.row, c.column));
        for (i, (coord, (sym, rgb))) in sorted.into_iter().take(self.pool_len).enumerate() {
            self.overlay[i] = OverlayCell {
                coord,
                sym,
                fg: rgb_color(rgb),
                visible: true,
            };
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

        Some(OscilloscopeFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Oscilloscope {
    config: OscilloscopeConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<OscilloscopePlan>,
}

impl Oscilloscope {
    pub fn new(config: OscilloscopeConfig) -> Self {
        Oscilloscope {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Oscilloscope {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Oscilloscope {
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
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = OscilloscopePlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let of = self.plan.as_mut()?.step()?;

        for act in of.text_actions {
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

        for (i, cell) in of.overlay_updates {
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
