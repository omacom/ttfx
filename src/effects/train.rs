//! Train effect: a chugging steam locomotive puffing clouds of smoke rides
//! across railroad tracks pulling letter-shaped freight cars, uncoupling each
//! car cleanly into place before whistling off-screen.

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
pub struct TrainConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#ef4444", "#f59e0b", "#fbbf24", "#e2e8f0"],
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

pub(crate) struct TrainFrame {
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

pub(crate) struct TrainPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    show_train: bool,
    track_y: i64,
    start_train_x: f64,
    train_speed: f64,
    fps: f64,
    exit_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl TrainPlan {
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
                    .unwrap_or([240, 244, 248])
            })
            .collect();

        let show_train = canvas.height >= 12 && canvas.width >= 28;
        let track_y = (canvas.text_bottom - 2).max(canvas.bottom);
        let text_w = (canvas.text_right - canvas.text_left + 1).max(1) as f64;

        // Locomotive starts just off left edge and pulls the entire wordmark across the screen,
        // uncoupling each character smoothly as it reaches its exact home column!
        let (exit_sec, lock_sec, total_sec) = if show_train {
            (4.65, 5.45, 6.75)
        } else {
            (1.55, 2.25, 3.35)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let (start_train_x, end_train_x) = if show_train {
            (canvas.left as f64 - 4.0, canvas.right as f64 + 18.0)
        } else {
            (canvas.left as f64 + 15.0, canvas.right as f64 + 16.0)
        };
        let train_speed = ((end_train_x - start_train_x).max(text_w + 1.0)) / exit_sec;

        let pool_len = if show_train { 640 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(240, 244, 248),
            visible: false,
        };

        TrainPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            show_train,
            track_y,
            start_train_x,
            train_speed,
            fps,
            exit_sec,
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

    /// Draw a classic chugging steam locomotive facing right with brass stack & cowcatcher!
    fn draw_locomotive(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        front_x: i64,
        base_y: i64,
        f: usize,
        t: f64,
    ) {
        // Locomotive is 14 cols wide (from front_x - 13 ..= front_x) x 5 rows tall above track!
        let art: [&str; 5] = [
            "      ██  ▄   ", // cab roof + brass smokestack top (dy = 4)
            " ████ ██  █   ", // cab window + boiler chimney (dy = 3)
            " ████████████ ", // steam boiler body + gold trim (dy = 2)
            "█████████████\\", // red chassis + cowcatcher (dy = 1)
            "  O  O   O  O ", // rotating spoked wheels (dy = 0)
        ];
        let wheel_sym = if (f / 4) % 2 == 0 { "O" } else { "0" };
        for (ri, line) in art.iter().enumerate() {
            let dy = (4 - ri) as i64;
            let y = base_y + dy;
            for (ci, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                let x = front_x - 13 + ci as i64;
                let c = Coord::new(x, y);
                if !self.canvas.coord_is_in_canvas(c) {
                    continue;
                }
                let (sym, rgb) = match ch {
                    'O' => (wheel_sym, [232, 184, 52]),
                    '\\' => ("\\", [236, 56, 56]),
                    '▄' => ("▄", [244, 196, 62]),
                    _ => {
                        if dy == 4 && ci >= 10 {
                            ("█", [244, 196, 62]) // brass smokestack crown
                        } else if dy == 3 && ci == 10 {
                            ("█", [214, 162, 42]) // brass chimney
                        } else if dy == 3 && (ci == 2 || ci == 3) {
                            ("▓", [255, 224, 108]) // warm glowing cab window!
                        } else if dy == 1 {
                            ("█", [220, 44, 48]) // classic crimson steam engine chassis
                        } else {
                            ("█", [58, 66, 84]) // cast-iron boiler
                        }
                    }
                };
                map.insert(c, (sym, rgb));
            }
        }

        // Golden headlamp beam shining ahead of the locomotive!
        for beam in 1..=4i64 {
            let bc = Coord::new(front_x + beam, base_y + 2);
            if self.canvas.coord_is_in_canvas(bc) {
                let fade = 1.0 - beam as f64 / 5.0;
                map.insert(bc, (">", scale_rgb([255, 238, 128], fade)));
            }
        }

        // Rising puffs of chugging white steam clouds trailing behind the smokestack!
        let stack_x = front_x - 3;
        let stack_y = base_y + 5;
        for p in 0..8i64 {
            let age = (t * 2.6 + p as f64 * 0.35).fract();
            let px = stack_x - (age * 14.0).round() as i64;
            let py = stack_y + (age * 5.0).round() as i64 + ((age * PI * 2.0).sin() * 0.6).round() as i64;
            let c = Coord::new(px, py);
            if self.canvas.coord_is_in_canvas(c) {
                let sym = if age < 0.25 {
                    "O"
                } else if age < 0.55 {
                    "▒"
                } else {
                    "░"
                };
                let sf = (1.0 - age).powf(1.2);
                map.insert(c, (sym, scale_rgb([228, 236, 246], sf)));
            }
        }
    }

    pub fn step(&mut self) -> Option<TrainFrame> {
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

        let loco_front = self.start_train_x + t * self.train_speed;
        let car_head = loco_front - 15.0; // right behind the locomotive's tender!

        // ------------------------------------------------------------------
        // 1. Logo Freight Cars Ride Behind the Locomotive & Uncouple In Place!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, &home) in self.coords.iter().enumerate() {
                // Distance from rightmost logo edge determines its position in the trailing train
                let trail_offset = (self.canvas.text_right - home.column) as f64;
                let car_x = car_head - trail_offset;
                // Once the freight car reaches its exact home column, it uncouples and parks!
                let parked = car_x >= home.column as f64;
                let draw_x = if parked {
                    home.column
                } else {
                    car_x.round() as i64
                };
                // Tiny rhythmic rail-joint chug bounce while rolling!
                let chug_y = if !parked && self.show_train && (f / 6) % 2 == 0 { 0 } else { 0 };
                let coord = Coord::new(draw_x, home.row + chug_y);

                if coord.column < self.canvas.left || coord.column > self.canvas.right {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }

                // Bright brass uncoupling flash right as each car locks into home!
                let just_parked = (car_x - home.column as f64).clamp(0.0, 6.0);
                let flash = if parked && just_parked < 5.0 {
                    (1.0 - just_parked / 5.0) * 0.55
                } else {
                    0.0
                };
                let col_c = rgb_color(lerp_rgb(self.final_rgb[idx], [255, 244, 188], flash));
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
        // 2. Railroad Tracks, Freight Flatbeds & Chugging Steam Locomotive!
        // ------------------------------------------------------------------
        if self.show_train && t < self.lock_sec {
            let fade = if t > self.exit_sec {
                1.0 - ((t - self.exit_sec) / (self.lock_sec - self.exit_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Steel rail + timber railroad ties stretching full width
            for col in self.canvas.left..=self.canvas.right {
                let c = Coord::new(col, self.track_y);
                if self.canvas.coord_is_in_canvas(c) {
                    let is_tie = col % 3 == 0;
                    let sym = if is_tie { "╤" } else { "═" };
                    let col_c = if is_tie { [146, 98, 52] } else { [148, 162, 184] };
                    fx_map.insert(c, (sym, scale_rgb(col_c, fade)));
                }
            }

            // Tiny flatbed bogie wheels rolling underneath the moving freight cars
            let wheel_y = self.track_y + 1;
            let train_tail = (car_head - (self.canvas.text_right - self.canvas.text_left) as f64)
                .round() as i64;
            let train_front = car_head.round() as i64;
            for col in train_tail.max(self.canvas.left)..=train_front.min(self.canvas.right) {
                if col < self.canvas.text_right + 1 {
                    let sym = if (col - train_tail).rem_euclid(5) == 1
                        || (col - train_tail).rem_euclid(5) == 3
                    {
                        "O"
                    } else {
                        "─"
                    };
                    let c = Coord::new(col, wheel_y);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (sym, scale_rgb([184, 152, 92], fade * 0.85)));
                    }
                }
            }

            // Steam locomotive chugging ahead of the cars!
            self.draw_locomotive(&mut fx_map, loco_front.round() as i64, self.track_y + 1, f, t);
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

        Some(TrainFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Train {
    config: TrainConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<TrainPlan>,
}

impl Train {
    pub fn new(config: TrainConfig) -> Self {
        Train {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Train {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Train {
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
        let plan = TrainPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
