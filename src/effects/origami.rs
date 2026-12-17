//! Origami effect: a folded glowing sheet of paper unfolds step-by-step along
//! sharp geometric horizontal, vertical, and diagonal creases into the crisp logo.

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
pub struct OrigamiConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#fef3c7", "#fda4af", "#a5f3fc", "#f8fafc"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "diagonal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextAction {
    Hide(usize),
    PlaceColor(usize, Coord, Color),
    RestoreFinal(usize, Coord),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct OrigamiFrame {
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
        [248, 244, 232]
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

pub(crate) struct OrigamiPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    cx: f64,
    cy: f64,
    hw: f64,
    hh: f64,
    show_paper: bool,
    fps: f64,
    unfold_x_end: f64,
    unfold_y_end: f64,
    unfold_diag_end: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl OrigamiPlan {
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
                    .unwrap_or([248, 244, 232])
            })
            .collect();

        let cx = (canvas.text_left + canvas.text_right) as f64 * 0.5;
        let cy = (canvas.text_bottom + canvas.text_top) as f64 * 0.5;
        let hw = ((canvas.text_right - canvas.text_left + 1) as f64 * 0.5 + 3.0).max(4.0);
        let hh = ((canvas.text_top - canvas.text_bottom + 1) as f64 * 0.5 + 2.0).max(3.0);
        let show_paper = canvas.height >= 10 && canvas.width >= 20;

        let (unfold_x_end, unfold_y_end, unfold_diag_end, lock_sec, total_sec) = if show_paper {
            (1.40, 2.75, 4.20, 5.15, 6.45)
        } else {
            (0.55, 1.05, 1.55, 2.05, 3.15)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_paper { 1400 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(248, 244, 232),
            visible: false,
        };

        OrigamiPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            cx,
            cy,
            hw,
            hh,
            show_paper,
            fps,
            unfold_x_end,
            unfold_y_end,
            unfold_diag_end,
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

    pub fn step(&mut self) -> Option<OrigamiFrame> {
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

        // Smooth 3-stage hinge unfolding angles!
        let ux = (t / self.unfold_x_end).clamp(0.0, 1.0);
        let uy = ((t - self.unfold_x_end) / (self.unfold_y_end - self.unfold_x_end)).clamp(0.0, 1.0);
        let ud = ((t - self.unfold_y_end) / (self.unfold_diag_end - self.unfold_y_end)).clamp(0.0, 1.0);

        let ease = |u: f64| -> f64 { 0.5 - 0.5 * (u * PI).cos() };
        let ex = ease(ux);
        let ey = ease(uy);
        let ed = ease(ud);

        // ------------------------------------------------------------------
        // 1. Folded geometric paper sheet & crisp glowing fold creases!
        // ------------------------------------------------------------------
        if self.show_paper && t < self.lock_sec {
            let paper_fade = if t > self.unfold_diag_end {
                1.0 - ((t - self.unfold_diag_end) / (self.lock_sec - self.unfold_diag_end).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Current unfolded half-width & half-height of the glowing washi sheet
            let cur_hw = (self.hw * (0.24 + 0.76 * ex)).round() as i64;
            let cur_hh = (self.hh * (0.34 + 0.66 * ey)).round() as i64;
            let cx_i = self.cx.round() as i64;
            let cy_i = self.cy.round() as i64;
            let x0 = (cx_i - cur_hw).max(self.canvas.left);
            let x1 = (cx_i + cur_hw).min(self.canvas.right);
            let y0 = (cy_i - cur_hh).max(self.canvas.bottom);
            let y1 = (cy_i + cur_hh).min(self.canvas.top);

            let paper_light = scale_rgb([246, 240, 224], paper_fade);
            let paper_shade = scale_rgb([176, 184, 204], paper_fade);
            let crease_gold = scale_rgb([255, 220, 124], paper_fade);

            // Paper border & subtle translucent body before logo takes over
            for col in x0..=x1 {
                fx_map.insert(Coord::new(col, y1), ("─", paper_light));
                fx_map.insert(Coord::new(col, y0), ("─", paper_shade));
            }
            for row in y0..=y1 {
                fx_map.insert(Coord::new(x0, row), ("│", paper_light));
                fx_map.insert(Coord::new(x1, row), ("│", paper_shade));
            }
            fx_map.insert(Coord::new(x0, y1), ("┌", paper_light));
            fx_map.insert(Coord::new(x1, y1), ("┐", paper_light));
            fx_map.insert(Coord::new(x0, y0), ("└", paper_shade));
            fx_map.insert(Coord::new(x1, y0), ("┘", paper_shade));

            // Center vertical crease & horizontal crease lines
            for row in (y0 + 1)..y1 {
                fx_map.insert(Coord::new(cx_i, row), ("│", crease_gold));
            }
            for col in (x0 + 1)..x1 {
                fx_map.insert(Coord::new(col, cy_i), ("─", crease_gold));
            }

            // Diagonal origami diamond fold lines!
            let diag_steps = cur_hh.max(1);
            for s in 1..diag_steps {
                let frac = s as f64 / diag_steps as f64;
                let dx = (frac * cur_hw as f64).round() as i64;
                let dy = s;
                let pts = [
                    (cx_i - dx, cy_i + dy, "/"),
                    (cx_i + dx, cy_i + dy, "\\"),
                    (cx_i - dx, cy_i - dy, "\\"),
                    (cx_i + dx, cy_i - dy, "/"),
                ];
                for (px, py, sym) in pts {
                    let c = Coord::new(px, py);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (sym, scale_rgb([214, 222, 238], paper_fade)));
                    }
                }
            }

            // Fill inner folded paper facet shading early in the fold
            if t < self.unfold_y_end + 0.3 {
                let fill_alpha = (1.0 - ((t - self.unfold_x_end) / 1.5).clamp(0.0, 1.0)) * 0.55;
                if fill_alpha > 0.05 {
                    for row in (y0 + 1)..y1 {
                        for col in (x0 + 1)..x1 {
                            let c = Coord::new(col, row);
                            if !fx_map.contains_key(&c) {
                                let quad = (col >= cx_i) ^ (row >= cy_i);
                                let fc = if quad {
                                    scale_rgb([142, 152, 178], fill_alpha)
                                } else {
                                    scale_rgb([216, 210, 194], fill_alpha)
                                };
                                fx_map.insert(c, ("░", fc));
                            }
                        }
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Logo unfolds cleanly along the geometric origami hinges!
        // ------------------------------------------------------------------
        if self.show_paper && t < self.unfold_x_end * 0.65 {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let color_u = ((t - self.unfold_y_end) / (self.lock_sec - self.unfold_y_end).max(0.1))
                .clamp(0.0, 1.0);
            for (idx, &home) in self.coords.iter().enumerate() {
                // Hinge-fold projection along X, then Y, then diagonal corner pleat!
                let dx = home.column as f64 - self.cx;
                let dy = home.row as f64 - self.cy;
                let fold_x = 0.25 + 0.75 * ex;
                let fold_y = 0.28 + 0.72 * ey;
                // Diagonal corner tuck unfolds during stage 3!
                let corner_dist = ((dx.abs() / self.hw) + (dy.abs() / self.hh) - 1.0).max(0.0);
                let tuck = 1.0 - (1.0 - ed) * corner_dist * 0.45;
                let px = self.cx + dx * fold_x * tuck;
                let py = self.cy + dy * fold_y * tuck;
                let coord = Coord::new(
                    (px.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (py.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
                let paper_tone = if (dx >= 0.0) ^ (dy >= 0.0) {
                    [236, 232, 220]
                } else {
                    [204, 212, 228]
                };
                let rgb = lerp_rgb(paper_tone, self.final_rgb[idx], color_u);
                let col_c = rgb_color(rgb);
                let target = Some((coord, Some(col_c)));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::PlaceColor(idx, coord, col_c));
                }
            }
        } else {
            for (idx, &home) in self.coords.iter().enumerate() {
                let target = Some((home, None));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx, home));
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

        Some(OrigamiFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Origami {
    config: OrigamiConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<OrigamiPlan>,
}

impl Origami {
    pub fn new(config: OrigamiConfig) -> Self {
        Origami {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Origami {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Origami {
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
        let plan = OrigamiPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
                TextAction::PlaceColor(idx, coord, color) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    ch.motion.current_coord = coord;
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation.set_appearance(
                        &sym,
                        uses_pre,
                        Some(&sym),
                        Some(ColorPair::new(Some(color), normal.bg_color)),
                    );
                }
                TextAction::RestoreFinal(idx, home) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    ch.motion.current_coord = home;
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
