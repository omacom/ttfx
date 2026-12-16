//! Pac-Man effect: neon-blue arcade maze corridors with chomping Pac-Man,
//! four classic colorful ghosts (Blinky, Pinky, Inky, Clyde), a Power Pellet
//! reversal chase, and a luminous finale revealing the logo.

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
pub struct PacmanConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#facc15", "#38bdf8", "#f472b6", "#fb923c"],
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

pub(crate) struct PacmanFrame {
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
        [250, 204, 21]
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

pub(crate) struct PacmanPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    show_maze: bool,
    lane_y: i64,
    fps: f64,
    pellet_sec: f64,
    reveal_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl PacmanPlan {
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
                    .unwrap_or([250, 204, 21])
            })
            .collect();

        let show_maze = canvas.height >= 10 && canvas.width >= 26;
        let lane_y = (canvas.bottom + canvas.top) / 2;

        // 0.00..2.25s: Ghosts chase Pac-Man right-to-left across the neon maze
        // 2.25..4.35s: Pac-Man grabs Power Pellet! Reverses left-to-right chomping scared blue ghosts!
        // 4.35..5.65s: Maze walls glow and illuminate the full OMARCHY logo!
        let (pellet_sec, reveal_start_sec, lock_sec, total_sec) = if show_maze {
            (2.25, 4.35, 5.65, 6.95)
        } else {
            (0.0, 0.0, 1.35, 2.55)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_maze {
            ((canvas.width * 6) as usize + 300).min(1200)
        } else {
            0
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(250, 204, 21),
            visible: false,
        };

        PacmanPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            show_maze,
            lane_y,
            fps,
            pellet_sec,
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

    fn draw_pacman(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        cx: i64,
        cy: i64,
        facing_right: bool,
        mouth_open: bool,
        alpha: f64,
    ) {
        let yellow = scale_rgb([255, 224, 32], alpha);
        let art: [&str; 3] = if !mouth_open {
            ["▄███▄", "█████", "▀███▀"]
        } else if facing_right {
            ["▄███▀", "███  ", "▀███▄"]
        } else {
            ["▀███▄", "  ███", "▄███▀"]
        };
        for (ri, line) in art.iter().enumerate() {
            let y = cy + (1 - ri as i64);
            for (ci, ch) in line.chars().enumerate() {
                if ch == ' ' {
                    continue;
                }
                let c = Coord::new(cx - 2 + ci as i64, y);
                if self.canvas.coord_is_in_canvas(c) {
                    let sym = match ch {
                        '█' => "█",
                        '▄' => "▄",
                        '▀' => "▀",
                        _ => "█",
                    };
                    map.insert(c, (sym, yellow));
                }
            }
        }
    }

    fn draw_ghost(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        cx: i64,
        cy: i64,
        body_rgb: [u8; 3],
        scared: bool,
        wiggle: bool,
        alpha: f64,
    ) {
        let body = scale_rgb(if scared { [42, 84, 248] } else { body_rgb }, alpha);
        let eye = scale_rgb(if scared { [255, 224, 180] } else { [255, 255, 255] }, alpha);
        let skirt = if wiggle { "▀▄▀▄" } else { "▄▀▄▀" };
        let rows = ["▄██▄", "████", skirt];
        for (ri, line) in rows.iter().enumerate() {
            let y = cy + (1 - ri as i64);
            for (ci, ch) in line.chars().enumerate() {
                let c = Coord::new(cx - 2 + ci as i64, y);
                if !self.canvas.coord_is_in_canvas(c) {
                    continue;
                }
                let is_eye = ri == 1 && (ci == 1 || ci == 2);
                let (sym, col) = if is_eye {
                    ("o", eye)
                } else {
                    (
                        match ch {
                            '█' => "█",
                            '▄' => "▄",
                            '▀' => "▀",
                            _ => "█",
                        },
                        body,
                    )
                };
                map.insert(c, (sym, col));
            }
        }
    }

    pub fn step(&mut self) -> Option<PacmanFrame> {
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
        // 1. Neon Blue Maze, Pellets, Pac-Man & 4 Classic Ghosts!
        // ------------------------------------------------------------------
        if self.show_maze && t < self.lock_sec {
            let fade = if t > self.reveal_start_sec {
                1.0 - ((t - self.reveal_start_sec) / (self.lock_sec - self.reveal_start_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            let wall_top = (self.lane_y + 3).min(self.canvas.top - 1);
            let wall_bot = (self.lane_y - 3).max(self.canvas.bottom + 1);
            let wall_c = scale_rgb([38, 96, 255], fade);
            let inner_c = scale_rgb([24, 62, 184], fade);

            // Neon double-line Pac-Man maze corridor walls
            for col in (self.canvas.left + 1)..self.canvas.right {
                fx_map.insert(Coord::new(col, wall_top), ("═", wall_c));
                fx_map.insert(Coord::new(col, wall_bot), ("═", wall_c));
                if wall_top + 2 <= self.canvas.top && (col % 14 >= 2 && col % 14 <= 11) {
                    fx_map.insert(Coord::new(col, wall_top + 2), ("─", inner_c));
                }
                if wall_bot - 2 >= self.canvas.bottom && (col % 14 >= 2 && col % 14 <= 11) {
                    fx_map.insert(Coord::new(col, wall_bot - 2), ("─", inner_c));
                }
            }

            let left_x = (self.canvas.left + 5) as f64;
            let right_x = (self.canvas.right - 5) as f64;
            let span = (right_x - left_x).max(6.0);

            let (pac_x, facing_right, scared) = if t < self.pellet_sec {
                // Phase 1: Pac-Man races right -> left chased by all 4 ghosts!
                let u = (t / self.pellet_sec).clamp(0.0, 1.0);
                (right_x - u * span, false, false)
            } else {
                // Phase 2: Power Pellet grabbed! Pac-Man charges left -> right chomping scared blue ghosts!
                let u = ((t - self.pellet_sec) / (self.reveal_start_sec - self.pellet_sec).max(0.1))
                    .clamp(0.0, 1.0);
                (left_x + u * (span + 16.0), true, true)
            };

            // Glowing arcade pellets along the corridor (eaten as Pac-Man passes!)
            if t < self.pellet_sec {
                let mut px = left_x as i64 + 4;
                while px < pac_x.round() as i64 - 2 {
                    fx_map.insert(
                        Coord::new(px, self.lane_y),
                        ("o", scale_rgb([255, 212, 168], fade)),
                    );
                    px += 4;
                }
                // Flashing Giant Power Pellet waiting on the far left!
                if (f / 5) % 2 == 0 {
                    fx_map.insert(
                        Coord::new(left_x.round() as i64, self.lane_y),
                        ("◆", scale_rgb([255, 248, 172], fade)),
                    );
                }
            }

            let mouth_open = (f / 5) % 2 == 0;
            let wiggle = (f / 6) % 2 == 0;
            let ghost_colors: [[u8; 3]; 4] = [
                [255, 42, 42],   // Blinky (red)
                [255, 168, 216], // Pinky (pink)
                [36, 232, 255],  // Inky (cyan)
                [255, 168, 42],  // Clyde (orange)
            ];

            // Draw the 4 ghosts (chasing behind Pac-Man in Phase 1, fleeing ahead & getting chomped in Phase 2!)
            for (gi, &gc) in ghost_colors.iter().enumerate() {
                let offset = 9.0 + gi as f64 * 7.5;
                if !scared {
                    let gx = (pac_x + offset).round() as i64;
                    if gx >= self.canvas.left + 2 && gx <= self.canvas.right - 2 {
                        self.draw_ghost(&mut fx_map, gx, self.lane_y, gc, false, wiggle, fade);
                    }
                } else {
                    let u2 = ((t - self.pellet_sec) / (self.reveal_start_sec - self.pellet_sec).max(0.1))
                        .clamp(0.0, 1.0);
                    let flee_x = (left_x + offset + u2 * (span * 0.72)).round() as i64;
                    if pac_x < flee_x as f64 - 1.5 {
                        if flee_x <= self.canvas.right - 2 {
                            self.draw_ghost(&mut fx_map, flee_x, self.lane_y, gc, true, wiggle, fade);
                        }
                    } else if (pac_x - flee_x as f64) < 8.0 {
                        // Just chomped ghost! Flash bright cyan "+2" score sparkle!
                        let sc = Coord::new(flee_x, self.lane_y + 2);
                        if self.canvas.coord_is_in_canvas(sc) {
                            fx_map.insert(sc, ("*", scale_rgb([72, 248, 255], fade)));
                        }
                    }
                }
            }

            // Draw Pac-Man himself!
            let px_i = pac_x.round() as i64;
            if px_i >= self.canvas.left + 2 && px_i <= self.canvas.right - 2 {
                self.draw_pacman(&mut fx_map, px_i, self.lane_y, facing_right, mouth_open, fade);
            }
        }

        // ------------------------------------------------------------------
        // 2. Power-Up Sweep Illuminates the Full OMARCHY Logo!
        // ------------------------------------------------------------------
        if t < self.reveal_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.reveal_start_sec) / (self.lock_sec - self.reveal_start_sec).max(0.05))
                .clamp(0.0, 1.0);
            let text_w = (self.canvas.text_right - self.canvas.text_left + 1).max(1) as f64;
            for (idx, &home) in self.coords.iter().enumerate() {
                let xn = (home.column - self.canvas.text_left) as f64 / text_w;
                if u * 1.2 < xn {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let local = ((u * 1.2 - xn) / 0.35).clamp(0.0, 1.0);
                let flash = (local * PI).sin() * 0.55;
                let c = rgb_color(lerp_rgb(self.final_rgb[idx], [255, 246, 152], flash));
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

        Some(PacmanFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Pacman {
    config: PacmanConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<PacmanPlan>,
}

impl Pacman {
    pub fn new(config: PacmanConfig) -> Self {
        Pacman {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Pacman {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Pacman {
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
        let plan = PacmanPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
