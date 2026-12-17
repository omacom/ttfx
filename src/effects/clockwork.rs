//! Clockwork effect: interlocking brass, copper, and silver steampunk gears
//! spin in synchronized counter-rotation across the screen before locking into
//! place and unveiling the gleaming logo.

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
pub struct ClockworkConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#b45309", "#f59e0b", "#fde68a", "#cbd5e1"],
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

pub(crate) struct ClockworkFrame {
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
        [245, 184, 52]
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

#[derive(Clone, Copy)]
struct Gear {
    cx: f64,
    cy: f64,
    radius: f64,
    teeth: f64,
    omega: f64,
    rgb: [u8; 3],
}

pub(crate) struct ClockworkPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    gears: Vec<Gear>,
    show_gears: bool,
    fps: f64,
    reveal_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl ClockworkPlan {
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
                    .unwrap_or([245, 184, 52])
            })
            .collect();

        let show_gears = canvas.height >= 12 && canvas.width >= 30;
        let cx = (canvas.left + canvas.right) as f64 * 0.5;
        let cy = (canvas.bottom + canvas.top) as f64 * 0.5;

        // Interlocking counter-rotating brass, copper, and steel steampunk gears!
        let mut gears = Vec::new();
        if show_gears {
            let r_big = ((canvas.height as f64) * 0.30).clamp(4.0, 6.8);
            let r_med = r_big * 0.72;
            let r_sm = r_big * 0.52;
            gears.push(Gear {
                cx,
                cy,
                radius: r_big,
                teeth: 12.0,
                omega: 1.4,
                rgb: [224, 168, 42], // polished brass
            });
            gears.push(Gear {
                cx: cx - (r_big + r_med + 0.4) * 1.95,
                cy: cy + 1.5,
                radius: r_med,
                teeth: 9.0,
                omega: -1.85,
                rgb: [198, 108, 48], // burnished copper
            });
            gears.push(Gear {
                cx: cx + (r_big + r_med + 0.4) * 1.95,
                cy: cy - 1.5,
                radius: r_med,
                teeth: 9.0,
                omega: -1.85,
                rgb: [164, 178, 198], // brushed steel
            });
            gears.push(Gear {
                cx: cx - (r_big + r_med * 2.0 + r_sm) * 1.8,
                cy: cy - 2.0,
                radius: r_sm,
                teeth: 7.0,
                omega: 2.4,
                rgb: [242, 204, 96], // bright gold pinion
            });
            gears.push(Gear {
                cx: cx + (r_big + r_med * 2.0 + r_sm) * 1.8,
                cy: cy + 2.0,
                radius: r_sm,
                teeth: 7.0,
                omega: 2.4,
                rgb: [212, 134, 62], // bronze escapement
            });
        }

        let (reveal_start_sec, lock_sec, total_sec) = if show_gears {
            (2.85, 5.35, 6.65)
        } else {
            (0.0, 1.45, 2.65)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_gears { 1600 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(224, 168, 42),
            visible: false,
        };

        ClockworkPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            gears,
            show_gears,
            fps,
            reveal_start_sec,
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

    pub fn step(&mut self) -> Option<ClockworkFrame> {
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
        // 1. Interlocking Spinning Brass & Copper Gears!
        // ------------------------------------------------------------------
        if self.show_gears && t < self.lock_sec {
            let fade = if t > self.reveal_start_sec + 0.6 {
                1.0 - ((t - (self.reveal_start_sec + 0.6))
                    / (self.lock_sec - (self.reveal_start_sec + 0.6)).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            // Subtle mechanical tick-tock stepping mixed with smooth rotation!
            let tick_t = t + (t * 4.0 * PI).sin() * 0.04;

            for g in &self.gears {
                let outer = g.radius + 1.1;
                let min_x = (g.cx - outer * 2.1).floor() as i64;
                let max_x = (g.cx + outer * 2.1).ceil() as i64;
                let min_y = (g.cy - outer).floor() as i64;
                let max_y = (g.cy + outer).ceil() as i64;
                let theta = tick_t * g.omega;

                for row in min_y..=max_y {
                    for col in min_x..=max_x {
                        let c = Coord::new(col, row);
                        if !self.canvas.coord_is_in_canvas(c) {
                            continue;
                        }
                        let dx = (col as f64 - g.cx) / 2.0;
                        let dy = row as f64 - g.cy;
                        let r = (dx * dx + dy * dy).sqrt();
                        if r > outer {
                            continue;
                        }
                        let ang = dy.atan2(dx) - theta;
                        // Gear tooth profile around outer rim
                        let tooth = if (ang * g.teeth).cos() > 0.15 { 0.85 } else { 0.0 };
                        let rim_r = g.radius - 0.15 + tooth;
                        if r > rim_r {
                            continue;
                        }
                        // Hollow cut-out spokes between hub and rim!
                        let in_hub = r < g.radius * 0.30;
                        let in_rim = r > g.radius * 0.68;
                        let on_spoke = (ang * 4.0).cos().abs() > 0.86;
                        if !in_hub && !in_rim && !on_spoke {
                            continue;
                        }
                        // Metallic bevel glint from upper-left
                        let light = (0.55 - dx * 0.05 + dy * 0.08).clamp(0.25, 1.0);
                        let col_c = if r < 0.85 {
                            [68, 74, 88] // dark center axle
                        } else if tooth > 0.5 && r > g.radius - 0.2 {
                            lerp_rgb(g.rgb, [255, 248, 210], 0.42)
                        } else {
                            scale_rgb(g.rgb, light)
                        };
                        let sym = if in_hub && r < 0.85 {
                            "O"
                        } else if r > g.radius - 0.1 {
                            "▓"
                        } else {
                            "█"
                        };
                        fx_map.insert(c, (sym, scale_rgb(col_c, fade)));
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Clockwork Locks Into Place & Unveils the Gleaming Logo!
        // ------------------------------------------------------------------
        if t < self.reveal_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.reveal_start_sec) / (self.lock_sec - self.reveal_start_sec).max(0.1))
                .clamp(0.0, 1.0);
            let cx = (self.canvas.text_left + self.canvas.text_right) as f64 * 0.5;
            let max_dx = ((self.canvas.text_right - self.canvas.text_left) as f64 * 0.55).max(1.0);
            let min_dn = if self.show_gears {
                0.0
            } else {
                self.coords
                    .iter()
                    .map(|c| ((c.column as f64 - cx).abs() / max_dx).clamp(0.0, 1.0))
                    .fold(f64::INFINITY, f64::min)
                    .min(1.0)
            };
            let reach = if self.show_gears {
                u * 1.25
            } else {
                min_dn + u * (1.25 - min_dn).max(0.25)
            };
            for (idx, &home) in self.coords.iter().enumerate() {
                let dn = ((home.column as f64 - cx).abs() / max_dx).clamp(0.0, 1.0);
                if reach < dn {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let local = ((reach - dn) / 0.35).clamp(0.0, 1.0);
                let brass = lerp_rgb([255, 224, 112], self.final_rgb[idx], local);
                let c = rgb_color(brass);
                let target = Some(Some(c));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::ShowColor(idx, c));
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

        Some(ClockworkFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Clockwork {
    config: ClockworkConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<ClockworkPlan>,
}

impl Clockwork {
    pub fn new(config: ClockworkConfig) -> Self {
        Clockwork {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Clockwork {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Clockwork {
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
        let plan = ClockworkPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let cf = self.plan.as_mut()?.step()?;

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
