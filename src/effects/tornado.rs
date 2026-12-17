//! Tornado effect: a spinning funnel cloud sweeps across the canvas vacuuming
//! loose characters up into helical vortex orbits before flinging them outward
//! to stick cleanly into the logo.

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
pub struct TornadoConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#94a3b8", "#38bdf8", "#e2e8f0", "#64748b"],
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

pub(crate) struct TornadoFrame {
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
        [226, 232, 240]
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
struct DebrisChar {
    ground_x: f64,
    pickup_sec: f64,
    fling_sec: f64,
    orbit_phase: f64,
    orbit_h: f64,
}

pub(crate) struct TornadoPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    debris: Vec<DebrisChar>,
    show_funnel: bool,
    fps: f64,
    fling_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl TornadoPlan {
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
                    .unwrap_or([226, 232, 240])
            })
            .collect();

        let show_funnel = canvas.height >= 12 && canvas.width >= 24;
        let fling_start_sec = 3.45;
        let lock_sec = 5.45;
        let total_sec = 6.75;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let mut debris = Vec::with_capacity(n);
        let w_f = canvas.width.max(1) as f64;
        for _ in 0..n {
            let gx = canvas.left as f64 + rng.random() * w_f;
            let pickup_sec = 0.25 + ((gx - canvas.left as f64) / w_f).clamp(0.0, 1.0) * 2.1;
            let fling_sec = fling_start_sec + rng.random() * 1.15;
            debris.push(DebrisChar {
                ground_x: gx,
                pickup_sec,
                fling_sec,
                orbit_phase: rng.random() * 2.0 * PI,
                orbit_h: 0.15 + rng.random() * 0.72,
            });
        }

        let pool_len = if show_funnel { 900 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(200, 210, 224),
            visible: false,
        };

        TornadoPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            debris,
            show_funnel,
            fps,
            fling_start_sec,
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

    /// Funnel center X sweeping left -> right -> center!
    fn funnel_x(&self, t: f64) -> f64 {
        let l = self.canvas.left as f64 + 6.0;
        let r = self.canvas.right as f64 - 6.0;
        let mid = (l + r) * 0.5;
        if t < 2.6 {
            let u = (t / 2.6).clamp(0.0, 1.0);
            l + (r - l) * u
        } else {
            let u = ((t - 2.6) / (self.fling_start_sec - 2.6).max(0.2)).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powi(2);
            r + (mid - r) * ease + ((t - 2.6) * 3.0).sin() * 3.0 * (1.0 - ease)
        }
    }

    pub fn step(&mut self) -> Option<TornadoFrame> {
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

        let fx = self.funnel_x(t);
        let h_f = self.canvas.height.max(1) as f64;

        // ------------------------------------------------------------------
        // 1. Loose ground characters -> sucked into vortex -> flung into logo!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, &home) in self.coords.iter().enumerate() {
                let d = self.debris[idx];
                let (cur_x, cur_y, rgb) = if t < d.pickup_sec {
                    // Sitting loose along the ground waiting to be vacuumed up
                    let dust_c = lerp_rgb([132, 146, 166], self.final_rgb[idx], 0.25);
                    (d.ground_x, (self.canvas.bottom + 1) as f64, dust_c)
                } else if t < d.fling_sec {
                    // Spiraling rapidly up and around the spinning tornado cone!
                    let age = t - d.pickup_sec;
                    let lift = (age / 0.85).clamp(0.0, 1.0);
                    let yn = d.orbit_h * lift;
                    let cone_r = 2.0 + yn * 11.0;
                    let ang = d.orbit_phase + age * 8.5;
                    let sway = (yn * 4.0 - t * 4.5).sin() * 2.2;
                    let ox = fx + sway + ang.cos() * cone_r;
                    let oy = self.canvas.bottom as f64 + 1.0 + yn * (h_f - 3.0);
                    let swirl_c = lerp_rgb([178, 198, 222], self.final_rgb[idx], 0.45);
                    (ox, oy, swirl_c)
                } else {
                    // Flung outward from the vortex straight onto exact home coordinate!
                    let u = ((t - d.fling_sec) / 0.65).clamp(0.0, 1.0);
                    let ease = 1.0 - (1.0 - u).powf(3.0);
                    let age = d.fling_sec - d.pickup_sec;
                    let cone_r = 2.0 + d.orbit_h * 11.0;
                    let ang = d.orbit_phase + age * 8.5;
                    let start_x = fx + ang.cos() * cone_r;
                    let start_y = self.canvas.bottom as f64 + 1.0 + d.orbit_h * (h_f - 3.0);
                    let ox = start_x + (home.column as f64 - start_x) * ease;
                    let oy = start_y + (home.row as f64 - start_y) * ease;
                    let flash = if u > 0.85 { (1.0 - u) / 0.15 * 0.45 } else { 0.0 };
                    let c = lerp_rgb(
                        lerp_rgb([204, 224, 244], self.final_rgb[idx], ease),
                        [255, 255, 255],
                        flash,
                    );
                    (ox, oy, c)
                };

                let coord = Coord::new(
                    (cur_x.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (cur_y.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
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

        // ------------------------------------------------------------------
        // 2. Spinning Storm Cloud & Swaying Funnel Vortex!
        // ------------------------------------------------------------------
        if self.show_funnel && t < self.lock_sec {
            let fade = if t > self.fling_start_sec + 0.4 {
                1.0 - ((t - (self.fling_start_sec + 0.4))
                    / (self.lock_sec - (self.fling_start_sec + 0.4)).max(0.1))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            if fade > 0.03 {
                for row in self.canvas.bottom..=self.canvas.top {
                    let yn = (row - self.canvas.bottom) as f64 / h_f.max(1.0);
                    let sway = (yn * 4.2 - t * 4.8).sin() * (2.4 * (1.0 - yn * 0.4));
                    let center = fx + sway;
                    let half_w = if yn > 0.84 {
                        // Broad churning thunderhead cloud canopy at top!
                        14.0 + (yn - 0.84) * 55.0
                    } else {
                        // Classic tapered tornado funnel widening toward the sky
                        (1.2 + yn.powf(1.55) * 12.5) * fade
                    };
                    let hw_i = half_w.round() as i64;
                    let c_i = center.round() as i64;
                    for dx in -hw_i..=hw_i {
                        let col = c_i + dx;
                        let coord = Coord::new(col, row);
                        if !self.canvas.coord_is_in_canvas(coord) {
                            continue;
                        }
                        let edge = (dx.abs() as f64 / half_w.max(1.0)).clamp(0.0, 1.0);
                        let spin = (dx as f64 * 0.55 - t * 14.0 + row as f64 * 0.9).sin() * 0.5 + 0.5;
                        let sym = if yn > 0.84 {
                            if edge > 0.78 { "░" } else if spin > 0.5 { "▓" } else { "▒" }
                        } else if edge > 0.82 {
                            if dx < 0 { "(" } else { ")" }
                        } else if spin > 0.62 {
                            "~"
                        } else if spin > 0.35 {
                            "▒"
                        } else {
                            "░"
                        };
                        let base = if yn > 0.84 {
                            lerp_rgb([62, 74, 96], [122, 138, 164], spin)
                        } else {
                            lerp_rgb([104, 122, 148], [216, 228, 244], spin * (1.0 - edge * 0.5))
                        };
                        fx_map.insert(coord, (sym, scale_rgb(base, fade)));
                    }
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

        Some(TornadoFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Tornado {
    config: TornadoConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<TornadoPlan>,
}

impl Tornado {
    pub fn new(config: TornadoConfig) -> Self {
        Tornado {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Tornado {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Tornado {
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
        let plan = TornadoPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let tf = self.plan.as_mut()?.step()?;

        for act in tf.text_actions {
            match act {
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

        for (i, cell) in tf.overlay_updates {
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
