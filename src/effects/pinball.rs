//! Pinball effect: neon arcade pinball table with flashing round bumpers,
//! animated flippers, a blazing silver pinball ricocheting across bumpers with
//! rising score digits, hitting JACKPOT to light up the logo!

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
pub struct PinballConfig {
    /// Colors for the final arcade logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#ff2a85", "#facc15", "#00f0ff", "#a855f7"],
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

pub(crate) struct PinballFrame {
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
        [255, 42, 133]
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

fn char_static(ch: char) -> &'static str {
    match ch {
        '0' => "0", '1' => "1", '2' => "2", '3' => "3", '4' => "4",
        '5' => "5", '6' => "6", '7' => "7", '8' => "8", '9' => "9",
        'P' => "P", 'I' => "I", 'N' => "N", 'B' => "B", 'A' => "A",
        'L' => "L", 'S' => "S", 'C' => "C", 'O' => "O", 'R' => "R",
        'E' => "E", 'J' => "J", 'K' => "K", 'T' => "T", '!' => "!",
        ':' => ":",
        _ => " ",
    }
}

#[derive(Clone, Copy)]
struct Bumper {
    x: i64,
    y: i64,
    rgb: [u8; 3],
}

pub(crate) struct PinballPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    bumpers: Vec<Bumper>,
    waypoints: Vec<(f64, f64, f64, Option<usize>)>, // (time, x, y, hit_bumper_idx)
    show_table: bool,
    table_l: i64,
    table_r: i64,
    fps: f64,
    jackpot_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl PinballPlan {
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
                    .unwrap_or([255, 42, 133])
            })
            .collect();

        let show_table = canvas.height >= 12 && canvas.width >= 30;
        let cx = (canvas.left + canvas.right) / 2;
        let table_l = (canvas.left + 4).min(cx - 12).max(canvas.left);
        let table_r = (canvas.right - 4).max(cx + 12).min(canvas.right);
        let top_y = canvas.top - 2;
        let bot_y = canvas.bottom + 2;
        let mid_y = (top_y + bot_y) / 2;

        // 5 glowing neon arcade bumpers arranged in classic pinball triangle/pentagon!
        let mut bumpers = Vec::new();
        let mut waypoints = Vec::new();
        if show_table {
            let span_x = ((table_r - table_l) / 4).max(4);
            bumpers.push(Bumper { x: cx - span_x, y: top_y - 3, rgb: [255, 42, 133] });
            bumpers.push(Bumper { x: cx + span_x, y: top_y - 3, rgb: [0, 240, 255] });
            bumpers.push(Bumper { x: cx, y: mid_y + 2, rgb: [250, 204, 21] });
            bumpers.push(Bumper { x: cx - span_x / 2, y: mid_y - 2, rgb: [168, 85, 247] });
            bumpers.push(Bumper { x: cx + span_x / 2, y: mid_y - 2, rgb: [52, 211, 153] });

            // Fast energetic pinball ricochet path: plunger launch -> bumpers -> flippers -> JACKPOT!
            let b = &bumpers;
            waypoints = vec![
                (0.00, (table_r - 2) as f64, bot_y as f64, None),
                (0.55, (table_r - 2) as f64, top_y as f64, None),
                (0.95, b[1].x as f64, b[1].y as f64, Some(1)),
                (1.30, b[0].x as f64, b[0].y as f64, Some(0)),
                (1.62, b[2].x as f64, b[2].y as f64, Some(2)),
                (1.98, b[4].x as f64, b[4].y as f64, Some(4)),
                (2.38, (cx + 4) as f64, (bot_y + 1) as f64, None), // right flipper kick!
                (2.75, b[0].x as f64, b[0].y as f64, Some(0)),
                (3.05, b[2].x as f64, b[2].y as f64, Some(2)),
                (3.38, b[3].x as f64, b[3].y as f64, Some(3)),
                (3.72, (cx - 4) as f64, (bot_y + 1) as f64, None), // left flipper kick!
                (4.10, b[1].x as f64, b[1].y as f64, Some(1)),
                (4.35, b[2].x as f64, b[2].y as f64, Some(2)), // JACKPOT HIT!
            ];
        }

        let (jackpot_sec, lock_sec, total_sec) = if show_table {
            (4.35, 5.55, 6.85)
        } else {
            (0.0, 1.25, 2.40)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_table { 780 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 42, 133),
            visible: false,
        };

        PinballPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            bumpers,
            waypoints,
            show_table,
            table_l,
            table_r,
            fps,
            jackpot_sec,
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

    fn ball_pos(&self, t: f64) -> (f64, f64) {
        if self.waypoints.is_empty() {
            return (0.0, 0.0);
        }
        for w in self.waypoints.windows(2) {
            let (t0, x0, y0, _) = w[0];
            let (t1, x1, y1, _) = w[1];
            if t >= t0 && t <= t1 {
                let u = ((t - t0) / (t1 - t0).max(0.01)).clamp(0.0, 1.0);
                return (x0 + (x1 - x0) * u, y0 + (y1 - y0) * u);
            }
        }
        let last = self.waypoints.last().unwrap();
        (last.1, last.2)
    }

    pub fn step(&mut self) -> Option<PinballFrame> {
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
        // 1. Neon Pinball Cabinet, Flashing Bumpers, Flippers & Silver Ball!
        // ------------------------------------------------------------------
        if self.show_table && t < self.lock_sec {
            let fade = if t > self.jackpot_sec {
                1.0 - ((t - self.jackpot_sec) / (self.lock_sec - self.jackpot_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Neon magenta-cyan pinball rails
            let rail_c = scale_rgb([168, 85, 247], fade);
            for row in self.canvas.bottom..=(self.canvas.top - 1) {
                fx_map.insert(Coord::new(self.table_l, row), ("║", rail_c));
                fx_map.insert(Coord::new(self.table_r, row), ("║", rail_c));
            }
            for col in self.table_l..=self.table_r {
                fx_map.insert(Coord::new(col, self.canvas.top - 1), ("═", rail_c));
            }
            fx_map.insert(Coord::new(self.table_l, self.canvas.top - 1), ("╔", rail_c));
            fx_map.insert(Coord::new(self.table_r, self.canvas.top - 1), ("╗", rail_c));

            // Top live arcade SCORE HUD!
            let hits = self
                .waypoints
                .iter()
                .filter(|&&(wt, _, _, b)| wt <= t && b.is_some())
                .count();
            let hud = if t >= self.jackpot_sec {
                "PINBALL  JACKPOT!  999900".to_string()
            } else {
                format!("PINBALL  SCORE: {:06}", hits * 12500 + ((t * 420.0) as usize) * 10)
            };
            let hx = self.canvas.left + ((self.canvas.width - hud.len() as i64) / 2).max(0);
            let hc = scale_rgb(
                if t >= self.jackpot_sec { [255, 232, 84] } else { [72, 238, 255] },
                fade,
            );
            for (i, ch) in hud.chars().enumerate() {
                let sym = char_static(ch);
                if sym != " " {
                    fx_map.insert(Coord::new(hx + i as i64, self.canvas.top), (sym, hc));
                }
            }

            // Round glowing neon bumpers (flash white-hot right when struck!)
            for (bi, bm) in self.bumpers.iter().enumerate() {
                let mut flash = 0.0f64;
                for &(wt, _, _, opt_b) in &self.waypoints {
                    if opt_b == Some(bi) && t >= wt && (t - wt) < 0.35 {
                        flash = flash.max(1.0 - (t - wt) / 0.35);
                    }
                }
                let col = scale_rgb(lerp_rgb(bm.rgb, [255, 255, 255], flash), fade);
                let ring: [(i64, i64, &'static str); 9] = [
                    (-1, 1, "▄"), (0, 1, "█"), (1, 1, "▄"),
                    (-2, 0, "█"), (0, 0, "◆"), (2, 0, "█"),
                    (-1, -1, "▀"), (0, -1, "█"), (1, -1, "▀"),
                ];
                for &(dx, dy, sym) in &ring {
                    let c = Coord::new(bm.x + dx, bm.y + dy);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (sym, col));
                    }
                }
                if flash > 0.3 {
                    for &(dx, dy) in &[(-3, 0), (3, 0), (0, 2), (0, -2)] {
                        let sc = Coord::new(bm.x + dx, bm.y + dy);
                        if self.canvas.coord_is_in_canvas(sc) {
                            fx_map.insert(sc, ("*", scale_rgb([255, 250, 196], flash * fade)));
                        }
                    }
                }
            }

            // Bottom animated left & right arcade flippers!
            let cx = (self.table_l + self.table_r) / 2;
            let flip_y = self.canvas.bottom + 1;
            let r_kick = (t - 2.38).abs() < 0.16;
            let l_kick = (t - 3.72).abs() < 0.16;
            let flip_c = scale_rgb([255, 96, 132], fade);
            for k in 0..6i64 {
                let ly = flip_y + if l_kick { k / 2 } else { 1 - k / 3 };
                let ry = flip_y + if r_kick { k / 2 } else { 1 - k / 3 };
                fx_map.insert(Coord::new(cx - 8 + k, ly), ("═", flip_c));
                fx_map.insert(Coord::new(cx + 8 - k, ry), ("═", flip_c));
            }

            // Blazing silver pinball with glowing comet motion trail (oldest first so head wins)!
            if t < self.jackpot_sec {
                for step in (0..5).rev() {
                    let bt = (t - step as f64 * 0.035).max(0.0);
                    let (bx, by) = self.ball_pos(bt);
                    let c = Coord::new(bx.round() as i64, by.round() as i64);
                    if self.canvas.coord_is_in_canvas(c) {
                        let tf = 1.0 - step as f64 / 5.5;
                        let sym = if step == 0 { "O" } else if step < 3 { "*" } else { "'" };
                        let col = if step == 0 { [255, 255, 255] } else { [148, 226, 255] };
                        fx_map.insert(c, (sym, scale_rgb(col, tf * fade)));
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. JACKPOT Burst Illuminates the Arcade Neon Logo!
        // ------------------------------------------------------------------
        if t < self.jackpot_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.jackpot_sec) / (self.lock_sec - self.jackpot_sec).max(0.05))
                .clamp(0.0, 1.0);
            let flash = (1.0 - u).powi(2) * 0.85;
            let strobe = if (f / 3) % 2 == 0 { 0.25 * (1.0 - u) } else { 0.0 };
            for idx in 0..self.coords.len() {
                let c = rgb_color(lerp_rgb(self.final_rgb[idx], [255, 250, 196], (flash + strobe).min(1.0)));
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

        let _ = PI;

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

        Some(PinballFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Pinball {
    config: PinballConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<PinballPlan>,
}

impl Pinball {
    pub fn new(config: PinballConfig) -> Self {
        Pinball {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Pinball {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Pinball {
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
        let plan = PinballPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let pf = self.plan.as_mut()?.step()?;

        for act in pf.text_actions {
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

        for (i, cell) in pf.overlay_updates {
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
