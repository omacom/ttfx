//! Snake effect: a bright emerald retro arcade snake slithers around the arena
//! eating glowing crimson apples, growing longer until its body coils neatly
//! along every letter of the logo and flashes into the final wordmark.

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
pub struct SnakeConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#22c55e", "#4ade80", "#a3e635", "#facc15"],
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

pub(crate) struct SnakeFrame {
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
        [74, 222, 128]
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

pub(crate) struct SnakePlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    coil_order: Vec<usize>,
    hunt_path: Vec<Coord>,
    apples: Vec<(Coord, usize)>, // (coord, eaten_at_step)
    show_arena: bool,
    fps: f64,
    coil_start_sec: f64,
    coil_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl SnakePlan {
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
                    .unwrap_or([74, 222, 128])
            })
            .collect();

        // Serpentine coil order across the logo letters!
        let mut coil_order: Vec<usize> = (0..n).collect();
        coil_order.sort_by_key(|&i| {
            let c = coords[i];
            let snake_r = if c.column % 2 == 0 { c.row } else { -c.row };
            (c.column, snake_r)
        });

        let show_arena = canvas.height >= 10 && canvas.width >= 24;

        // Build a crisp rectilinear arcade path around the arena visiting 4 glowing apples!
        let mut hunt_path = Vec::new();
        let mut apples = Vec::new();
        if show_arena {
            let l = canvas.left + 3;
            let r = canvas.right - 3;
            let b = canvas.bottom + 2;
            let t = canvas.top - 2;
            let mid_y = (b + t) / 2;
            let mid_x = (l + r) / 2;
            let waypoints = [
                Coord::new(l, mid_y),
                Coord::new(mid_x, mid_y),
                Coord::new(mid_x, t),
                Coord::new(r, t),
                Coord::new(r, b),
                Coord::new(l + 6, b),
                Coord::new(l + 6, mid_y),
                Coord::new(canvas.text_left, canvas.text_bottom),
            ];
            let mut cur = waypoints[0];
            hunt_path.push(cur);
            for (wi, &target) in waypoints.iter().enumerate().skip(1) {
                while cur.column != target.column {
                    cur.column += (target.column - cur.column).signum();
                    hunt_path.push(cur);
                }
                while cur.row != target.row {
                    cur.row += (target.row - cur.row).signum();
                    hunt_path.push(cur);
                }
                if matches!(wi, 1 | 3 | 4 | 5) {
                    apples.push((target, hunt_path.len()));
                }
            }
        }

        let (coil_start_sec, coil_end_sec, lock_sec, total_sec) = if show_arena {
            (2.55, 4.95, 5.85, 7.15)
        } else {
            (0.0, 1.35, 2.05, 3.15)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_arena {
            ((canvas.width + canvas.height) as usize * 3 + 240).min(1200)
        } else {
            0
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(74, 222, 128),
            visible: false,
        };

        SnakePlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            coil_order,
            hunt_path,
            apples,
            show_arena,
            fps,
            coil_start_sec,
            coil_end_sec,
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

    pub fn step(&mut self) -> Option<SnakeFrame> {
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
        // 1. Arcade Arena Border, Glowing Apples & Slithering Snake!
        // ------------------------------------------------------------------
        if self.show_arena && t < self.lock_sec {
            let fade = if t > self.coil_end_sec {
                1.0 - ((t - self.coil_end_sec) / (self.lock_sec - self.coil_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Retro dark-green arcade border box
            let bc = scale_rgb([34, 132, 68], fade);
            for col in self.canvas.left..=self.canvas.right {
                fx_map.insert(Coord::new(col, self.canvas.top), ("─", bc));
                fx_map.insert(Coord::new(col, self.canvas.bottom), ("─", bc));
            }
            for row in self.canvas.bottom..=self.canvas.top {
                fx_map.insert(Coord::new(self.canvas.left, row), ("│", bc));
                fx_map.insert(Coord::new(self.canvas.right, row), ("│", bc));
            }
            fx_map.insert(Coord::new(self.canvas.left, self.canvas.top), ("┌", bc));
            fx_map.insert(Coord::new(self.canvas.right, self.canvas.top), ("┐", bc));
            fx_map.insert(Coord::new(self.canvas.left, self.canvas.bottom), ("└", bc));
            fx_map.insert(Coord::new(self.canvas.right, self.canvas.bottom), ("┘", bc));

            // Phase 1: Slither around hunting & eating apples!
            if t < self.coil_start_sec && !self.hunt_path.is_empty() {
                let u = (t / self.coil_start_sec).clamp(0.0, 1.0);
                let head_idx = ((u * (self.hunt_path.len() - 1) as f64).round() as usize)
                    .min(self.hunt_path.len() - 1);
                let eaten = self.apples.iter().filter(|&&(_, step)| head_idx >= step).count();
                let body_len = 14 + eaten * 14;

                // Draw uneaten glowing crimson apples
                for &(ac, step) in &self.apples {
                    if head_idx < step {
                        let pulse = 0.72 + 0.28 * (t * 8.0).sin().abs();
                        fx_map.insert(ac, ("◆", scale_rgb([255, 58, 72], pulse)));
                    }
                }

                // Draw segmented emerald snake body + bright lime head!
                let start = head_idx.saturating_sub(body_len);
                for i in start..=head_idx {
                    let frac = (i - start) as f64 / body_len.max(1) as f64;
                    let is_head = i == head_idx;
                    let col = if is_head {
                        [196, 255, 112]
                    } else {
                        lerp_rgb([22, 148, 62], [74, 242, 128], frac)
                    };
                    fx_map.insert(self.hunt_path[i], (if is_head { "█" } else { "▓" }, col));
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Snake Coils Into Exact Logo Letters & Flashes Into Final Colors!
        // ------------------------------------------------------------------
        if t < self.coil_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let n = self.coil_order.len().max(1);
            let u = ((t - self.coil_start_sec) / (self.coil_end_sec - self.coil_start_sec).max(0.1))
                .clamp(0.0, 1.0);
            let shown = ((u * n as f64).ceil() as usize)
                .max(if !self.show_arena { 1 } else { 0 });
            let flash_u = if t > self.coil_end_sec {
                ((t - self.coil_end_sec) / (self.lock_sec - self.coil_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };

            for (rank, &idx) in self.coil_order.iter().enumerate() {
                if rank >= shown {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let dist = shown.saturating_sub(rank);
                let snake_c = if dist <= 6 && u < 1.0 {
                    [216, 255, 138] // glowing snake head coiling the logo!
                } else {
                    let stripe = if rank % 4 == 0 { [48, 224, 108] } else { [34, 197, 94] };
                    stripe
                };
                let pop = (flash_u * PI).sin() * 0.55;
                let base = lerp_rgb(snake_c, self.final_rgb[idx], flash_u);
                let c = rgb_color(lerp_rgb(base, [255, 255, 255], pop));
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

        Some(SnakeFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Snake {
    config: SnakeConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<SnakePlan>,
}

impl Snake {
    pub fn new(config: SnakeConfig) -> Self {
        Snake {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Snake {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Snake {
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
        let plan = SnakePlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let sf = self.plan.as_mut()?.step()?;

        for act in sf.text_actions {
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

        for (i, cell) in sf.overlay_updates {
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
