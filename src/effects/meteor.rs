//! Meteor effect: fiery bolides with glowing orange-white trails rain diagonally
//! across a starry night sky, each impact bursting into incandescent sparks that
//! forge and illuminate the logo.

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
pub struct MeteorConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#f97316", "#facc15", "#fef08a", "#38bdf8"],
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

pub(crate) struct MeteorFrame {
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
        [255, 196, 72]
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
struct Bolide {
    target_x: f64,
    target_y: f64,
    launch_sec: f64,
    impact_sec: f64,
}

pub(crate) struct MeteorPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_ignite: Vec<f64>,
    meteors: Vec<Bolide>,
    stars: Vec<(Coord, f64)>,
    show_sky: bool,
    fps: f64,
    shower_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl MeteorPlan {
    pub fn build(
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

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([255, 196, 72])
            })
            .collect();

        let show_sky = canvas.height >= 10 && canvas.width >= 24;
        let (shower_end_sec, lock_sec, total_sec) = if show_sky {
            (4.45, 5.45, 6.75)
        } else {
            (1.35, 2.05, 3.15)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let mut meteors = Vec::new();
        let mut stars = Vec::new();
        if show_sky {
            let text_w = (canvas.text_right - canvas.text_left + 1).max(1) as f64;
            let text_h = (canvas.text_top - canvas.text_bottom + 1).max(1) as f64;
            // 18 dramatic fiery bolides streaking down from upper-right to strike across the logo!
            for i in 0..18usize {
                let frac = (i as f64 + 0.5) / 18.0;
                let tx = canvas.text_left as f64 + frac * text_w + (rng.random() - 0.5) * 4.0;
                let ty = canvas.text_bottom as f64 + rng.random() * text_h;
                let impact_sec = 0.70 + (i as f64 / 18.0) * 3.15 + (rng.random() - 0.5) * 0.12;
                let launch_sec = (impact_sec - 0.58).max(0.0);
                meteors.push(Bolide {
                    target_x: tx,
                    target_y: ty,
                    launch_sec,
                    impact_sec,
                });
            }
            for _ in 0..42 {
                let x = canvas.left + (rng.random() * canvas.width.max(1) as f64).floor() as i64;
                let y = canvas.bottom + (rng.random() * canvas.height.max(1) as f64).floor() as i64;
                stars.push((Coord::new(x, y), rng.random() * 2.0 * PI));
            }
        }

        // Each logo character ignites right when the closest meteor strikes near it!
        let text_w_span = (canvas.text_right - canvas.text_left).max(1) as f64;
        let mut char_ignite = Vec::with_capacity(n);
        for &home in coords {
            let ig = meteors
                .iter()
                .min_by(|a, b| {
                    let da = (a.target_x - home.column as f64).hypot((a.target_y - home.row as f64) * 2.0);
                    let db = (b.target_x - home.column as f64).hypot((b.target_y - home.row as f64) * 2.0);
                    da.total_cmp(&db)
                })
                .map(|m| m.impact_sec)
                .unwrap_or_else(|| {
                    ((home.column - canvas.text_left) as f64 / text_w_span).clamp(0.0, 1.0) * 0.95
                });
            char_ignite.push(ig);
        }

        let pool_len = if show_sky { 620 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 196, 72),
            visible: false,
        };

        MeteorPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            char_ignite,
            meteors,
            stars,
            show_sky,
            fps,
            shower_end_sec,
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

    pub fn step(&mut self) -> Option<MeteorFrame> {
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
        // 1. Starfield, Blazing Diagonal Meteors & Crater Impact Spark Bursts!
        // ------------------------------------------------------------------
        if self.show_sky && t < self.lock_sec {
            let fade = if t > self.shower_end_sec {
                1.0 - ((t - self.shower_end_sec) / (self.lock_sec - self.shower_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            for &(sc, ph) in &self.stars {
                let tw = (0.3 + 0.7 * ((t * 3.2 + ph).sin() * 0.5 + 0.5)) * fade;
                fx_map.insert(sc, (if tw > 0.65 { "*" } else { "'" }, scale_rgb([196, 218, 255], tw * 0.65)));
            }

            for m in &self.meteors {
                if t >= m.launch_sec && t <= m.impact_sec {
                    let u = ((t - m.launch_sec) / (m.impact_sec - m.launch_sec).max(0.05))
                        .clamp(0.0, 1.0);
                    let start_x = m.target_x + 28.0;
                    let start_y = m.target_y + 15.0;
                    let hx = start_x + (m.target_x - start_x) * u;
                    let hy = start_y + (m.target_y - start_y) * u;

                    // Incandescent bolide head + glowing fiery diagonal trail!
                    for k in 0..10i64 {
                        let tx = (hx + k as f64 * 1.6).round() as i64;
                        let ty = (hy + k as f64 * 0.85).round() as i64;
                        let c = Coord::new(tx, ty);
                        if self.canvas.coord_is_in_canvas(c) {
                            let tf = (1.0 - k as f64 / 10.0).powf(1.3);
                            let (sym, col) = if k == 0 {
                                ("◆", [255, 255, 240])
                            } else if k < 3 {
                                ("/", [255, 224, 92])
                            } else if k < 6 {
                                ("/", [255, 118, 28])
                            } else {
                                ("'", [196, 48, 16])
                            };
                            fx_map.insert(c, (sym, scale_rgb(col, tf * fade)));
                        }
                    }
                } else if t > m.impact_sec && (t - m.impact_sec) < 0.45 {
                    // Radial incandescent impact shockwave & flying sparks!
                    let age = t - m.impact_sec;
                    let bf = (1.0 - age / 0.45).powf(1.2) * fade;
                    let r = 1.0 + age * 14.0;
                    for deg in 0..8 {
                        let a = (deg as f64 / 8.0) * 2.0 * PI;
                        let sx = (m.target_x + a.cos() * r * 1.5).round() as i64;
                        let sy = (m.target_y + a.sin() * r * 0.7).round() as i64;
                        let c = Coord::new(sx, sy);
                        if self.canvas.coord_is_in_canvas(c) {
                            let col = if deg % 2 == 0 { [255, 244, 152] } else { [255, 128, 36] };
                            fx_map.insert(c, (if deg % 2 == 0 { "*" } else { "+" }, scale_rgb(col, bf)));
                        }
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Impact-Forged Glowing Logo Letters Cool Into Final Colors!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, _) in self.coords.iter().enumerate() {
                let ig = self.char_ignite[idx];
                if t < ig {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let cool = ((t - ig) / 0.75).clamp(0.0, 1.0);
                let hot = lerp_rgb([255, 252, 224], [255, 128, 24], (cool * 1.8).min(1.0));
                let rgb = lerp_rgb(hot, self.final_rgb[idx], cool);
                let c = rgb_color(rgb);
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

        Some(MeteorFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Meteor {
    config: MeteorConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<MeteorPlan>,
}

impl Meteor {
    pub fn new(config: MeteorConfig) -> Self {
        Meteor {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Meteor {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Meteor {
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
        let plan = MeteorPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let mf = self.plan.as_mut()?.step()?;

        for act in mf.text_actions {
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

        for (i, cell) in mf.overlay_updates {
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
