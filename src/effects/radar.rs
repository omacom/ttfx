//! Radar effect: a phosphor-green submarine/aviation sonar scope with
//! concentric range rings, crosshairs, and a rotating sweep beam pings target
//! blips across the logo until locking onto the final wordmark.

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
pub struct RadarConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#00ff66", "#22c55e", "#4ade80", "#bbf7d0"],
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

pub(crate) struct RadarFrame {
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
        [34, 197, 94]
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

/// Returns clockwise angular distance in `[0, 2*PI)` from `beam_angle` back to `target_angle`.
fn trail_angle_diff(beam_angle: f64, target_angle: f64) -> f64 {
    let mut d = (beam_angle - target_angle) % (2.0 * PI);
    if d < 0.0 {
        d += 2.0 * PI;
    }
    d
}

fn ascii_static(ch: char) -> &'static str {
    match ch {
        'A' => "A",
        'B' => "B",
        'C' => "C",
        'D' => "D",
        'E' => "E",
        'F' => "F",
        'G' => "G",
        'H' => "H",
        'I' => "I",
        'J' => "J",
        'K' => "K",
        'L' => "L",
        'M' => "M",
        'N' => "N",
        'O' => "O",
        'P' => "P",
        'Q' => "Q",
        'R' => "R",
        'S' => "S",
        'T' => "T",
        'U' => "U",
        'V' => "V",
        'W' => "W",
        'X' => "X",
        'Y' => "Y",
        'Z' => "Z",
        '0' => "0",
        '1' => "1",
        '2' => "2",
        '3' => "3",
        '4' => "4",
        '5' => "5",
        '6' => "6",
        '7' => "7",
        '8' => "8",
        '9' => "9",
        ':' => ":",
        '-' => "-",
        '.' => ".",
        '[' => "[",
        ']' => "]",
        '/' => "/",
        _ => " ",
    }
}

pub(crate) struct RadarPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_angle: Vec<f64>,
    blips: Vec<(f64, f64)>, // (angle, radius_frac)
    show_scope: bool,
    fps: f64,
    sweep_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl RadarPlan {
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
                    .unwrap_or([34, 197, 94])
            })
            .collect();

        let show_scope = canvas.height >= 10 && canvas.width >= 24;
        let sweep_end_sec = 4.50;
        let lock_sec = 5.55;
        let total_sec = 6.85;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let cx = canvas.center.column as f64;
        let cy = canvas.center.row as f64;

        // Clockwise angle starting from 12 o'clock (top) in [0, 2*PI)
        let mut char_angle = Vec::with_capacity(n);
        for &home in coords {
            let dx = (home.column as f64 - cx) * 0.5;
            let dy = home.row as f64 - cy;
            // In terminal coords row increases upward; 12 o'clock is (0, +1), 3 o'clock is (+1, 0)
            let mut a = dx.atan2(dy);
            if a < 0.0 {
                a += 2.0 * PI;
            }
            char_angle.push(a);
        }

        // Extra ambient sonar contacts outside/around the logo
        let mut blips = Vec::new();
        if show_scope {
            for _ in 0..10 {
                let a = rng.random() * 2.0 * PI;
                let rf = 0.45 + rng.random() * 0.48;
                blips.push((a, rf));
            }
        }

        let pool_len = if show_scope { 1500 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(0, 255, 102),
            visible: false,
        };

        RadarPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            char_angle,
            blips,
            show_scope,
            fps,
            sweep_end_sec,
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

    pub fn step(&mut self) -> Option<RadarFrame> {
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

        // 1 revolution every ~2.25s -> 2 full clockwise sweeps by sweep_end_sec
        let omega = 2.0 * PI / 2.25;
        let total_swept = t * omega;
        let beam_angle = total_swept % (2.0 * PI);

        // ------------------------------------------------------------------
        // 1. Phosphor-Green Sonar Scope: Range Rings, Crosshairs & Sweep Beam
        // ------------------------------------------------------------------
        if self.show_scope && t < self.lock_sec {
            let fade = if t > self.sweep_end_sec {
                1.0 - ((t - self.sweep_end_sec) / (self.lock_sec - self.sweep_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            let cx = self.canvas.center.column;
            let cy = self.canvas.center.row;

            // Aspect-corrected radar radius (terminal cells are ~2x taller than wide)
            let max_ry = ((self.canvas.height - 4) / 2).max(4) as f64;
            let max_rx = ((self.canvas.width - 4) / 2).max(8) as f64;
            let r_outer = max_ry.min(max_rx * 0.5);

            // Crosshair axes with range ticks
            let rx_span = (r_outer * 2.0).round() as i64;
            let ry_span = r_outer.round() as i64;
            let axis_col = scale_rgb([18, 96, 48], fade);
            for dx in -rx_span..=rx_span {
                let c = Coord::new(cx + dx, cy);
                if self.canvas.coord_is_in_canvas(c) {
                    let sym = if dx == 0 {
                        "┼"
                    } else if dx % 6 == 0 {
                        "+"
                    } else {
                        "─"
                    };
                    fx_map.insert(c, (sym, axis_col));
                }
            }
            for dy in -ry_span..=ry_span {
                let c = Coord::new(cx, cy + dy);
                if self.canvas.coord_is_in_canvas(c) {
                    let sym = if dy == 0 {
                        "┼"
                    } else if dy % 3 == 0 {
                        "+"
                    } else {
                        "│"
                    };
                    fx_map.insert(c, (sym, axis_col));
                }
            }

            // 3 Concentric range rings + cardinal markers
            for ring_i in 1..=3 {
                let r = r_outer * (ring_i as f64 / 3.0);
                let steps = ((r * 16.0).round() as usize).clamp(36, 220);
                let ring_col = if ring_i == 3 {
                    scale_rgb([36, 175, 86], fade)
                } else {
                    scale_rgb([22, 118, 58], fade)
                };
                for s in 0..steps {
                    let a = (s as f64 / steps as f64) * 2.0 * PI;
                    let x = (cx as f64 + a.sin() * r * 2.0).round() as i64;
                    let y = (cy as f64 + a.cos() * r).round() as i64;
                    let c = Coord::new(x, y);
                    if self.canvas.coord_is_in_canvas(c) {
                        let sym = if ring_i == 3 {
                            if a.cos().abs() > 0.82 {
                                "─"
                            } else if a.sin().abs() > 0.82 {
                                "│"
                            } else if a.sin() * a.cos() > 0.0 {
                                "\\"
                            } else {
                                "/"
                            }
                        } else {
                            "."
                        };
                        fx_map.insert(c, (sym, ring_col));
                    }
                }
            }

            // Cardinal compass bearings around the outer bezel
            let cardinals = [
                (cx, cy + ry_span + 1, "N"),
                (cx, cy - ry_span - 1, "S"),
                (cx + rx_span + 2, cy, "E"),
                (cx - rx_span - 2, cy, "W"),
            ];
            for (x, y, lbl) in cardinals {
                let c = Coord::new(x, y);
                if self.canvas.coord_is_in_canvas(c) {
                    fx_map.insert(c, (lbl, scale_rgb([120, 255, 168], fade)));
                }
            }

            // Trailing luminous phosphor wedge behind the rotating beam!
            let trail_rad = 0.72;
            let r_steps = (r_outer * 1.9).round().max(8.0) as i64;
            for back_i in 1..=14 {
                let da = (back_i as f64 / 14.0) * trail_rad;
                let a = beam_angle - da;
                let intensity = (1.0 - da / trail_rad).powf(2.1) * fade;
                let sym = if intensity > 0.55 {
                    "▓"
                } else if intensity > 0.28 {
                    "▒"
                } else {
                    "░"
                };
                let col = scale_rgb([24, 215, 96], intensity * 0.65);
                for rs in 2..=r_steps {
                    let rr = (rs as f64 / r_steps as f64) * r_outer;
                    let x = (cx as f64 + a.sin() * rr * 2.0).round() as i64;
                    let y = (cy as f64 + a.cos() * rr).round() as i64;
                    let c = Coord::new(x, y);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (sym, col));
                    }
                }
            }

            // Crisp glowing leading sweep ray
            let ray_steps = (r_outer * 2.4).round().max(10.0) as i64;
            for rs in 0..=ray_steps {
                let rr = (rs as f64 / ray_steps as f64) * r_outer;
                let x = (cx as f64 + beam_angle.sin() * rr * 2.0).round() as i64;
                let y = (cy as f64 + beam_angle.cos() * rr).round() as i64;
                let c = Coord::new(x, y);
                if self.canvas.coord_is_in_canvas(c) {
                    let head_col = if rs == ray_steps {
                        [225, 255, 232]
                    } else {
                        [64, 255, 128]
                    };
                    fx_map.insert(c, (if rs == 0 { "◆" } else { "█" }, scale_rgb(head_col, fade)));
                }
            }

            // Ambient sonar contacts that ping bright when swept!
            for &(ba, rf) in &self.blips {
                if total_swept >= ba {
                    let d = trail_angle_diff(beam_angle, ba);
                    let ping = (-d * 1.45).exp() * fade;
                    if ping > 0.14 {
                        let rr = rf * r_outer;
                        let x = (cx as f64 + ba.sin() * rr * 2.0).round() as i64;
                        let y = (cy as f64 + ba.cos() * rr).round() as i64;
                        let c = Coord::new(x, y);
                        if self.canvas.coord_is_in_canvas(c) {
                            let col = lerp_rgb([20, 175, 78], [220, 255, 228], ping);
                            fx_map.insert(c, (if ping > 0.65 { "◆" } else { "+" }, scale_rgb(col, ping)));
                        }
                    }
                }
            }

            // Subtle military telemetry HUD at top-left
            let deg = ((beam_angle.to_degrees().round() as i64) % 360 + 360) % 360;
            let hud = if t >= self.sweep_end_sec - 0.35 {
                "SONAR: TARGET LOCKED".to_string()
            } else {
                format!("SONAR AZM {:03}  SCANNING", deg)
            };
            let hy = (self.canvas.top - 1).max(self.canvas.bottom);
            let hx = self.canvas.left + 2;
            let hud_col = if t >= self.sweep_end_sec - 0.35 {
                scale_rgb([180, 255, 200], fade)
            } else {
                scale_rgb([64, 224, 118], fade)
            };
            for (k, ch) in hud.chars().enumerate() {
                let c = Coord::new(hx + k as i64, hy);
                if self.canvas.coord_is_in_canvas(c) {
                    fx_map.insert(c, (ascii_static(ch), hud_col));
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Radar-Pinged Logo Letters Glow Phosphor-Green & Lock On
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, _) in self.coords.iter().enumerate() {
                let ang = self.char_angle[idx];
                if total_swept < ang {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }

                // Second revolution locks every character bright; first revolution decays like phosphor
                let sweeps_hit = ((total_swept - ang) / (2.0 * PI)).floor() as i64 + 1;
                let d = trail_angle_diff(beam_angle, ang);
                let ping = (-d * 1.8).exp();

                let rgb = if t >= self.sweep_end_sec {
                    let u = ((t - self.sweep_end_sec)
                        / (self.lock_sec - self.sweep_end_sec).max(0.05))
                    .clamp(0.0, 1.0);
                    lerp_rgb([120, 255, 160], self.final_rgb[idx], u)
                } else if sweeps_hit >= 2 {
                    let base = lerp_rgb([28, 175, 82], self.final_rgb[idx], 0.45);
                    lerp_rgb(base, [225, 255, 232], ping * 0.85)
                } else {
                    let phos = (0.32 + 0.68 * ping).clamp(0.0, 1.0);
                    let raw = lerp_rgb([18, 128, 56], [220, 255, 230], ping);
                    scale_rgb(raw, phos)
                };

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

        Some(RadarFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Radar {
    config: RadarConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<RadarPlan>,
}

impl Radar {
    pub fn new(config: RadarConfig) -> Self {
        Radar {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Radar {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Radar {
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
        let plan = RadarPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let rf = self.plan.as_mut()?.step()?;

        for act in rf.text_actions {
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

        for (i, cell) in rf.overlay_updates {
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
