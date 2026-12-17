//! Vinyl effect: a spinning retro vinyl turntable with a moving tonearm drives
//! pulsing spectrum equalizer bars across the screen before the EQ peaks freeze
//! and morph cleanly into the logo.

use std::collections::HashMap;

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
pub struct VinylConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#22d3ee", "#34d399", "#facc15", "#f43f5e"],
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

pub(crate) struct VinylFrame {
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

pub(crate) struct VinylPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    show_turntable: bool,
    fps: f64,
    morph_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl VinylPlan {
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

        let show_turntable = canvas.height >= 14 && canvas.width >= 36;
        let (morph_start_sec, lock_sec, total_sec) = if show_turntable {
            (3.85, 5.35, 6.75)
        } else {
            (0.0, 1.40, 2.60)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_turntable { 1500 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        VinylPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            show_turntable,
            fps,
            morph_start_sec,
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

    pub fn step(&mut self) -> Option<VinylFrame> {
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
        // 1. Spinning Retro Vinyl Record + Moving Tonearm + Dancing EQ Bars!
        // ------------------------------------------------------------------
        if self.show_turntable && t < self.lock_sec {
            let fade = if t > self.morph_start_sec {
                1.0 - ((t - self.morph_start_sec) / (self.lock_sec - self.morph_start_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Vinyl turntable positioned cleanly on the left side!
            let disc_r = ((self.canvas.height as f64) * 0.34).clamp(4.0, 8.0);
            let disc_cx = self.canvas.left as f64 + disc_r * 2.1 + 4.0;
            let disc_cy = (self.canvas.bottom + self.canvas.top) as f64 * 0.5;
            let spin_ang = t * 4.2;

            let min_x = (disc_cx - disc_r * 2.1 - 1.0).floor() as i64;
            let max_x = (disc_cx + disc_r * 2.1 + 1.0).ceil() as i64;
            let min_y = (disc_cy - disc_r - 1.0).floor() as i64;
            let max_y = (disc_cy + disc_r + 1.0).ceil() as i64;

            for row in min_y..=max_y {
                for col in min_x..=max_x {
                    let c = Coord::new(col, row);
                    if !self.canvas.coord_is_in_canvas(c) {
                        continue;
                    }
                    // Aspect-corrected circle (terminal cells are ~2x taller than wide)
                    let dx = (col as f64 - disc_cx) / 2.0;
                    let dy = row as f64 - disc_cy;
                    let r = (dx * dx + dy * dy).sqrt();
                    if r > disc_r {
                        continue;
                    }
                    let rn = r / disc_r.max(1.0);
                    let ang = dy.atan2(dx);
                    // Rotating specular light sheen across the spinning vinyl grooves!
                    let sheen = ((ang - spin_ang) * 2.0).cos().max(0.0).powi(3);

                    let (sym, base) = if rn < 0.10 {
                        ("█", [236, 240, 248]) // silver spindle
                    } else if rn < 0.34 {
                        // Iconic crimson-gold spinning record label!
                        let marker = ((ang - spin_ang).cos() > 0.72) && rn > 0.18;
                        if marker {
                            ("▓", [255, 220, 84])
                        } else {
                            ("█", [220, 44, 58])
                        }
                    } else {
                        // Concentric vinyl grooves with rotating sheen!
                        let groove = ((r * 2.4).sin() * 0.5 + 0.5) * 0.25;
                        let dark = lerp_rgb([26, 30, 42], [74, 86, 114], groove);
                        let lit = lerp_rgb(dark, [196, 214, 242], sheen * 0.72);
                        (if sheen > 0.45 { "▓" } else { "█" }, lit)
                    };
                    fx_map.insert(c, (sym, scale_rgb(base, fade)));
                }
            }

            // Articulated metallic silver tonearm resting onto the spinning vinyl!
            let arm_drop = (t / 0.65).clamp(0.0, 1.0);
            let pivot_x = (disc_cx + disc_r * 2.05 + 2.0).round() as i64;
            let pivot_y = (disc_cy + disc_r * 0.85).round() as i64;
            let tip_x = (disc_cx + disc_r * (1.25 - 0.35 * arm_drop)).round() as i64;
            let tip_y = (disc_cy - disc_r * (0.20 + 0.25 * arm_drop)).round() as i64;
            let steps = 14i64;
            for s in 0..=steps {
                let u = s as f64 / steps as f64;
                let ax = pivot_x + ((tip_x - pivot_x) as f64 * u).round() as i64;
                let ay = pivot_y + ((tip_y - pivot_y) as f64 * u).round() as i64;
                let c = Coord::new(ax, ay);
                if self.canvas.coord_is_in_canvas(c) {
                    let sym = if s == 0 { "█" } else if s == steps { "◆" } else { "/" };
                    let col = if s == steps { [255, 214, 72] } else { [214, 224, 240] };
                    fx_map.insert(c, (sym, scale_rgb(col, fade)));
                }
            }

            // Pulsing Multi-Band Spectrum Equalizer Bars across the right side!
            let eq_left = (pivot_x + 4).min(self.canvas.right - 10);
            let eq_right = self.canvas.right - 2;
            let eq_bot = (self.canvas.bottom + 3).min(self.canvas.top - 4);
            let eq_max_h = (self.canvas.top - eq_bot - 2).clamp(5, 16);
            if eq_right > eq_left + 4 {
                let bar_w = 3i64;
                let num_bars = ((eq_right - eq_left) / (bar_w + 1)).max(1);
                let beat = (t * 6.4).sin().abs().powf(0.7);
                for b in 0..num_bars {
                    let bx = eq_left + b * (bar_w + 1);
                    let freq = 0.35
                        + 0.45 * ((t * 5.2 + b as f64 * 0.85).sin() * 0.5 + 0.5)
                        + 0.20 * beat * ((b as f64 * 1.7 + t * 3.1).cos() * 0.5 + 0.5);
                    let bh = ((freq.clamp(0.12, 1.0)) * eq_max_h as f64).round() as i64;
                    for dy in 0..bh {
                        let hn = dy as f64 / eq_max_h.max(1) as f64;
                        let col = if hn > 0.78 {
                            [244, 63, 94]
                        } else if hn > 0.52 {
                            [250, 204, 21]
                        } else if hn > 0.26 {
                            [52, 211, 153]
                        } else {
                            [34, 211, 238]
                        };
                        for dx in 0..bar_w {
                            let c = Coord::new(bx + dx, eq_bot + dy);
                            if self.canvas.coord_is_in_canvas(c) {
                                fx_map.insert(c, ("█", scale_rgb(col, fade)));
                            }
                        }
                    }
                    // Bright floating white EQ peak cap!
                    for dx in 0..bar_w {
                        let pc = Coord::new(bx + dx, eq_bot + bh + 1);
                        if self.canvas.coord_is_in_canvas(pc) {
                            fx_map.insert(pc, ("▀", scale_rgb([255, 255, 255], fade)));
                        }
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. EQ morphs seamlessly into the glowing intact logo!
        // ------------------------------------------------------------------
        if t < self.morph_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.morph_start_sec) / (self.lock_sec - self.morph_start_sec).max(0.05))
                .clamp(0.0, 1.0);
            let text_h = (self.canvas.text_top - self.canvas.text_bottom + 1).max(1) as f64;
            for (idx, &home) in self.coords.iter().enumerate() {
                let yn = (home.row - self.canvas.text_bottom) as f64 / text_h;
                // Bars rise up from bottom to top locking into each letter!
                if u * 1.25 < yn {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let local = ((u * 1.25 - yn) / 0.35).clamp(0.0, 1.0);
                let pulse = (1.0 - local) * 0.65;
                let rgb = lerp_rgb(self.final_rgb[idx], [255, 252, 232], pulse);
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

        Some(VinylFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Vinyl {
    config: VinylConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<VinylPlan>,
}

impl Vinyl {
    pub fn new(config: VinylConfig) -> Self {
        Vinyl {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Vinyl {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Vinyl {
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
        let plan = VinylPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let vf = self.plan.as_mut()?.step()?;

        for act in vf.text_actions {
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

        for (i, cell) in vf.overlay_updates {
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
