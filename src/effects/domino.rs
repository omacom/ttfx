//! Domino effect: a row of standing domino tiles tips in a cascading chain
//! reaction across the screen, flipping each letter of the logo upright like
//! stadium cards as the wave sweeps past.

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
pub struct DominoConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#f8fafc", "#fbbf24", "#f97316", "#ef4444"],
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
    PlaceAppearance(usize, Coord, Option<&'static str>, Color),
    RestoreFinal(usize, Coord),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct DominoFrame {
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
        [248, 250, 252]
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
struct Tile {
    x: i64,
    tip_sec: f64,
    pip_top: bool,
}

pub(crate) struct DominoPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_trigger: Vec<f64>,
    tiles: Vec<Tile>,
    show_tiles: bool,
    base_y: i64,
    fps: f64,
    wave_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<&'static str>, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl DominoPlan {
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
                    .unwrap_or([248, 250, 252])
            })
            .collect();

        let show_tiles = canvas.height >= 12 && canvas.width >= 24;
        let base_y = (canvas.text_bottom - 3).max(canvas.bottom + 1);
        let wave_start_sec = 0.70;
        let wave_end_sec = 4.45;
        let lock_sec = 5.35;
        let total_sec = 6.65;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let left_x = (canvas.left + 3).min(canvas.text_left);
        let right_x = (canvas.right - 3).max(canvas.text_right);
        let span = (right_x - left_x).max(1) as f64;

        let mut tiles = Vec::new();
        if show_tiles {
            let mut x = left_x;
            let mut idx = 0usize;
            while x <= right_x {
                let frac = (x - left_x) as f64 / span;
                // Slightly accelerating chain reaction!
                let tip_sec = wave_start_sec + frac.powf(0.88) * (wave_end_sec - wave_start_sec - 0.5);
                tiles.push(Tile {
                    x,
                    tip_sec,
                    pip_top: idx % 2 == 0,
                });
                x += 4;
                idx += 1;
            }
        }

        // Each logo column flips upright right as the domino wave sweeps under it!
        let mut char_trigger = Vec::with_capacity(n);
        for &c in coords {
            let frac = ((c.column - left_x) as f64 / span).clamp(0.0, 1.0);
            let trig = wave_start_sec + frac.powf(0.88) * (wave_end_sec - wave_start_sec - 0.4);
            char_trigger.push(trig);
        }

        let pool_len = if show_tiles { (tiles.len() * 12 + 120).min(800) } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(245, 245, 245),
            visible: false,
        };

        DominoPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            char_trigger,
            tiles,
            show_tiles,
            base_y,
            fps,
            wave_end_sec,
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

    pub fn step(&mut self) -> Option<DominoFrame> {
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
        // 1. Stadium-card letter flip triggered by the sweeping domino wave!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, &home) in self.coords.iter().enumerate() {
                let trig = self.char_trigger[idx];
                if t < trig {
                    // Lying flat on the baseline before the wave flips this letter upright!
                    let flat_coord = Coord::new(home.column, self.canvas.text_bottom);
                    let dim = rgb_color(scale_rgb(self.final_rgb[idx], 0.28));
                    let target = Some((flat_coord, Some("▄"), Some(dim)));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::PlaceAppearance(idx, flat_coord, Some("▄"), dim));
                    }
                    continue;
                }
                let u = ((t - trig) / 0.36).clamp(0.0, 1.0);
                // Crisp vertical card-flip rise with tiny bouncy overshoot!
                let rise = if u < 0.78 {
                    let p = u / 0.78;
                    1.0 - (1.0 - p).powi(3)
                } else {
                    1.0 + ((u - 0.78) / 0.22 * PI).sin() * 0.08
                };
                let cur_y = self.canvas.text_bottom as f64
                    + (home.row - self.canvas.text_bottom) as f64 * rise;
                let coord = Coord::new(
                    home.column,
                    (cur_y.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
                let sym_ov = if u < 0.22 {
                    Some("▄")
                } else if u < 0.48 {
                    Some("▒")
                } else {
                    None
                };
                let pop = (1.0 - u).powi(2) * 0.65;
                let col_c = rgb_color(lerp_rgb(self.final_rgb[idx], [255, 250, 224], pop));
                let target = Some((coord, sym_ov, Some(col_c)));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::PlaceAppearance(idx, coord, sym_ov, col_c));
                }
            }
        } else {
            for (idx, &home) in self.coords.iter().enumerate() {
                let target = Some((home, None, None));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx, home));
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Cascading Standing -> Tipping -> Fallen Ivory Domino Tiles!
        // ------------------------------------------------------------------
        if self.show_tiles && t < self.lock_sec {
            let fade = if t > self.wave_end_sec {
                1.0 - ((t - self.wave_end_sec) / (self.lock_sec - self.wave_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Subtle slate runway track under the dominoes
            let track_y = (self.base_y - 1).max(self.canvas.bottom);
            for col in (self.canvas.left + 2)..=(self.canvas.right - 2) {
                let c = Coord::new(col, track_y);
                if self.canvas.coord_is_in_canvas(c) {
                    fx_map.insert(c, ("─", scale_rgb([74, 84, 108], fade)));
                }
            }

            let ivory = scale_rgb([244, 240, 228], fade);
            let shade = scale_rgb([168, 174, 192], fade);
            let accent = scale_rgb([255, 196, 64], fade);

            for tile in &self.tiles {
                let age = t - tile.tip_sec;
                if age < 0.0 {
                    // Standing tall upright domino (3 rows high, 2 cols wide)
                    for dy in 0..3i64 {
                        let y = self.base_y + dy;
                        let sym = if dy == 1 { "─" } else if (dy == 2) == tile.pip_top { "▓" } else { "█" };
                        let col = if dy == 1 { shade } else { ivory };
                        for dx in 0..2i64 {
                            let c = Coord::new(tile.x + dx, y);
                            if self.canvas.coord_is_in_canvas(c) {
                                fx_map.insert(c, (sym, col));
                            }
                        }
                    }
                } else if age < 0.24 {
                    // Actively tipping forward diagonally!
                    let p = age / 0.24;
                    let tilt = if p < 0.5 { 1 } else { 2 };
                    let c0 = Coord::new(tile.x, self.base_y);
                    let c1 = Coord::new(tile.x + 1, self.base_y + 1);
                    let c2 = Coord::new(tile.x + tilt, self.base_y + if p < 0.5 { 2 } else { 1 });
                    for c in [c0, c1, c2] {
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, ("\\", accent));
                        }
                    }
                    // Impact click spark as it knocks into the next tile!
                    let sp = Coord::new(tile.x + 2, self.base_y + 2);
                    if self.canvas.coord_is_in_canvas(sp) {
                        fx_map.insert(sp, ("*", scale_rgb([255, 244, 180], fade)));
                    }
                } else {
                    // Fallen flat in a neat overlapping stack!
                    for dx in 0..3i64 {
                        let c = Coord::new(tile.x + dx, self.base_y);
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, ("▄", shade));
                        }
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

        Some(DominoFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Domino {
    config: DominoConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<DominoPlan>,
}

impl Domino {
    pub fn new(config: DominoConfig) -> Self {
        Domino {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Domino {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Domino {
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
        let plan = DominoPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let df = self.plan.as_mut()?.step()?;

        for act in df.text_actions {
            match act {
                TextAction::PlaceAppearance(idx, coord, sym_override, color) => {
                    let (id, normal) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, true);
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    ch.motion.current_coord = coord;
                    let input_sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    let sym_str = sym_override.unwrap_or(&input_sym);
                    ch.animation.set_appearance(
                        &input_sym,
                        uses_pre,
                        Some(sym_str),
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

        for (i, cell) in df.overlay_updates {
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
