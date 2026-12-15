//! Anvil effect: a heavy blacksmith anvil drops three times onto a white-hot
//! molten iron bar with showers of glowing forging sparks, progressively
//! flattening and stamping it out into the crisp cooling logo.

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
pub struct AnvilConfig {
    /// Colors for the final cooled logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#f97316", "#f59e0b", "#cbd5e1", "#94a3b8"],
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

pub(crate) struct AnvilFrame {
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
struct Spark {
    vx: f64,
    vy: f64,
    sym: &'static str,
    rgb: [u8; 3],
}

pub(crate) struct AnvilPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    sparks: Vec<Spark>,
    cx: f64,
    cy: f64,
    show_anvil: bool,
    fps: f64,
    strike_times: [f64; 3],
    cool_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl AnvilPlan {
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

        let show_anvil = canvas.height >= 12 && canvas.width >= 26;
        let cx = (canvas.text_left + canvas.text_right) as f64 * 0.5;
        let cy = (canvas.text_bottom + canvas.text_top) as f64 * 0.5;

        let mut sparks = Vec::with_capacity(56);
        let syms = ["*", "+", "'", "▓", "░"];
        for i in 0..56usize {
            let ang = (i as f64 / 56.0) * PI * 1.1 - PI * 0.05;
            let spd = 12.0 + rng.random() * 26.0;
            let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
            let c = match i % 3 {
                0 => [255, 250, 196],
                1 => [255, 196, 56],
                _ => [255, 108, 24],
            };
            sparks.push(Spark {
                vx: ang.cos().abs() * spd * 1.45 * dir,
                vy: ang.sin() * spd * 0.85 + 4.0,
                sym: syms[i % syms.len()],
                rgb: c,
            });
        }

        // 3 heavy drops: t = 1.05s, 2.45s, 3.85s -> forged & cooled by 5.60s!
        let strike_times = [1.05, 2.45, 3.85];
        let cool_start_sec = 4.55;
        let lock_sec = 5.65;
        let total_sec = 6.95;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_anvil { 420 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        AnvilPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            sparks,
            cx,
            cy,
            show_anvil,
            fps,
            strike_times,
            cool_start_sec,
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

    /// Compute anvil bottom-edge height & strike flash for time `t`.
    fn anvil_kinematics(&self, t: f64) -> (Option<i64>, f64, f64, usize) {
        let rest_y = self.canvas.text_top + 1;
        let high_y = self.canvas.top + 2;
        let mut active_strike_age = 99.0f64;
        let mut strikes_done = 0usize;
        for &st in &self.strike_times {
            if t >= st {
                strikes_done += 1;
                active_strike_age = active_strike_age.min(t - st);
            }
        }

        // Determine anvil vertical position across the 3 drop-and-lift cycles
        for (idx, &st) in self.strike_times.iter().enumerate() {
            let drop_start = st - 0.50;
            let lift_end = st + 0.72;
            if t >= drop_start && t <= lift_end {
                if t < st {
                    // Accelerating gravity drop!
                    let u = ((t - drop_start) / 0.50).clamp(0.0, 1.0);
                    let y = high_y as f64 - (high_y - rest_y) as f64 * (u * u * u);
                    return (Some(y.round() as i64), 0.0, active_strike_age, strikes_done);
                } else {
                    // Brief squash hold on impact then hydraulic lift back up!
                    let post = t - st;
                    let impact = (1.0 - (post / 0.25).min(1.0)).powi(2);
                    let lift_u = ((post - 0.14) / 0.58).clamp(0.0, 1.0);
                    let lift_ease = lift_u * lift_u;
                    let target_top = if idx == 2 { high_y + 5 } else { high_y };
                    let y = rest_y as f64 + (target_top - rest_y) as f64 * lift_ease;
                    return (Some(y.round() as i64), impact, active_strike_age, strikes_done);
                }
            }
        }
        (None, 0.0, active_strike_age, strikes_done)
    }

    fn draw_anvil(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        cx: i64,
        bot_y: i64,
    ) {
        // Classic iconic blacksmith anvil silhouette (17 cols wide x 6 rows tall)!
        let rows: [&str; 6] = [
            "  █████████████  ", // top flat striking face (dy = 5)
            "▄███████████████▀", // horn left + broad body (dy = 4)
            "  ▀███████████▀  ", // tapered shoulder (dy = 3)
            "     ███████     ", // sturdy waist (dy = 2)
            "   ▄█████████▄   ", // flared base (dy = 1)
            "  █████████████  ", // heavy feet (dy = 0)
        ];
        for (ri, line) in rows.iter().enumerate() {
            let dy = (5 - ri) as i64;
            let y = bot_y + dy;
            for (ci, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                let x = cx - 8 + ci as i64;
                let c = Coord::new(x, y);
                if !self.canvas.coord_is_in_canvas(c) {
                    continue;
                }
                let sym = match ch {
                    '█' => "█",
                    '▄' => "▄",
                    '▀' => "▀",
                    _ => "█",
                };
                // 3D metallic steel bevel shading
                let rgb = if dy == 5 {
                    [204, 214, 228] // bright polished top face
                } else if dy == 4 && ci < 4 {
                    [172, 184, 202] // metallic horn highlight
                } else if ci > 12 {
                    [62, 72, 92]    // right shadow edge
                } else if dy == 0 {
                    [78, 88, 108]
                } else {
                    [116, 128, 152]
                };
                map.insert(c, (sym, rgb));
            }
        }
    }

    pub fn step(&mut self) -> Option<AnvilFrame> {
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

        let (anvil_y, impact, strike_age, strikes_done) = self.anvil_kinematics(t);
        let shake_y = if impact > 0.25 {
            if f % 2 == 0 { -1 } else { 0 }
        } else {
            0
        };

        // ------------------------------------------------------------------
        // 1. Molten metal ingot -> progressively flattened & stamped into logo!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            // Horizontal & vertical compression factor shrinks toward 1.0 with each strike!
            let (sx, sy, heat): (f64, f64, f64) = match strikes_done {
                0 => (0.28, 0.38, 1.0), // compact glowing raw iron ingot
                1 => {
                    let u = (strike_age / 0.30).clamp(0.0, 1.0);
                    let e = 1.0 - (1.0 - u).powi(3);
                    (0.28 + 0.34 * e, 0.38 + 0.28 * e, 0.95)
                }
                2 => {
                    let u = (strike_age / 0.30).clamp(0.0, 1.0);
                    let e = 1.0 - (1.0 - u).powi(3);
                    (0.62 + 0.26 * e, 0.66 + 0.22 * e, 0.88)
                }
                _ => {
                    let u = (strike_age / 0.26).clamp(0.0, 1.0);
                    let e = 1.0 - (1.0 - u).powi(3);
                    let cool = if t > self.cool_start_sec {
                        ((t - self.cool_start_sec) / (self.lock_sec - self.cool_start_sec).max(0.05))
                            .clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    (0.88 + 0.12 * e, 0.88 + 0.12 * e, (0.92 * (1.0 - cool)).max(0.0))
                }
            };

            let molten = |h: f64| -> [u8; 3] {
                if h > 0.7 {
                    lerp_rgb([255, 168, 32], [255, 250, 210], (h - 0.7) / 0.3)
                } else if h > 0.35 {
                    lerp_rgb([236, 62, 16], [255, 168, 32], (h - 0.35) / 0.35)
                } else {
                    lerp_rgb([138, 34, 18], [236, 62, 16], h / 0.35)
                }
            };

            for (idx, &home) in self.coords.iter().enumerate() {
                let x = self.cx + (home.column as f64 - self.cx) * sx;
                let y = self.cy + (home.row as f64 - self.cy) * sy + shake_y as f64;
                let coord = Coord::new(
                    (x.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (y.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
                let pulse = 0.08 * (t * 6.0 + idx as f64 * 0.2).sin();
                let hot_c = molten((heat + pulse + impact * 0.35).clamp(0.0, 1.0));
                let rgb = if strikes_done >= 3 {
                    lerp_rgb(self.final_rgb[idx], hot_c, heat)
                } else {
                    hot_c
                };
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
        // 2. Forge pedestal, falling Blacksmith Anvil & glowing spark bursts!
        // ------------------------------------------------------------------
        if self.show_anvil && t < self.lock_sec {
            let ped_fade = if t > self.cool_start_sec {
                1.0 - ((t - self.cool_start_sec) / (self.lock_sec - self.cool_start_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Sturdy forge hearth line beneath the ingot
            let floor_y = (self.canvas.text_bottom - 1).max(self.canvas.bottom);
            let fl = (self.canvas.text_left - 2).max(self.canvas.left);
            let fr = (self.canvas.text_right + 2).min(self.canvas.right);
            for col in fl..=fr {
                let c = scale_rgb(
                    lerp_rgb([86, 94, 114], [255, 180, 72], impact * 0.6),
                    ped_fade,
                );
                fx_map.insert(Coord::new(col, floor_y), ("▀", c));
            }

            // Shower of incandescent blacksmith sparks on every strike!
            if strike_age < 0.72 {
                let sf = (1.0 - strike_age / 0.72).powf(1.3);
                let origin_y = (self.cy + 1.0).round();
                for sp in &self.sparks {
                    let sx = (self.cx + sp.vx * strike_age).round() as i64;
                    let sy = (origin_y + sp.vy * strike_age - 16.0 * strike_age * strike_age).round() as i64;
                    let c = Coord::new(sx, sy);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (sp.sym, scale_rgb(sp.rgb, sf)));
                    }
                }
            }

            // Heavy falling blacksmith anvil
            if let Some(ay) = anvil_y {
                self.draw_anvil(&mut fx_map, self.cx.round() as i64, ay + shake_y);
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

        Some(AnvilFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Anvil {
    config: AnvilConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<AnvilPlan>,
}

impl Anvil {
    pub fn new(config: AnvilConfig) -> Self {
        Anvil {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Anvil {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Anvil {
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
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = AnvilPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

        self.overlay_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.overlay_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let af = self.plan.as_mut()?.step()?;

        for act in af.text_actions {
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

        for (i, cell) in af.overlay_updates {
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
