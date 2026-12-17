//! Eclipse effect: a glowing golden sun is slowly eclipsed by a dark moon into
//! a dramatic total solar eclipse with a shimmering pearlescent corona ring,
//! culminating in a blazing diamond-ring flash that illuminates the logo.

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
pub struct EclipseConfig {
    /// Colors for the final illuminated logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#f59e0b", "#fde68a", "#ffffff", "#93c5fd"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "radial", value_parser = parse_gradient_direction)]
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

pub(crate) struct EclipseFrame {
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
        [255, 240, 180]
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

pub(crate) struct EclipsePlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    stars: Vec<(Coord, f64)>,
    show_eclipse: bool,
    cx: f64,
    cy: f64,
    sun_r: f64,
    fps: f64,
    totality_start: f64,
    diamond_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl EclipsePlan {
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
                    .unwrap_or([255, 240, 180])
            })
            .collect();

        let show_eclipse = canvas.height >= 12 && canvas.width >= 28;
        let cx = (canvas.left + canvas.right) as f64 * 0.5;
        let cy = (canvas.bottom + canvas.top) as f64 * 0.5;
        let sun_r = ((canvas.height as f64) * 0.30).clamp(4.0, 7.5);

        // Background stars that emerge dramatically as totality darkens the sky!
        let mut stars = Vec::new();
        if show_eclipse {
            for _ in 0..48 {
                let x = canvas.left + (rng.random() * canvas.width.max(1) as f64).floor() as i64;
                let y = canvas.bottom + (rng.random() * canvas.height.max(1) as f64).floor() as i64;
                let dx = (x as f64 - cx) / 2.0;
                let dy = y as f64 - cy;
                if (dx * dx + dy * dy).sqrt() > sun_r + 2.5 {
                    stars.push((Coord::new(x, y), rng.random() * 2.0 * PI));
                }
            }
        }

        // Timeline (~6.9 seconds):
        //   0.00s .. 2.35s: dark moon glides over blazing golden sun
        //   2.35s .. 3.75s: TOTAL SOLAR ECLIPSE — dark moon + shimmering pearlescent corona & stars!
        //   3.75s .. 5.25s: DIAMOND-RING FLASH sweeps outward illuminating OMARCHY!
        //   5.25s .. 6.90s: crisp final logo hold
        let (totality_start, diamond_sec, lock_sec, total_sec) = if show_eclipse {
            (2.35, 3.75, 5.35, 6.85)
        } else {
            (0.0, 0.0, 1.45, 2.65)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_eclipse { 1600 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 240, 180),
            visible: false,
        };

        EclipsePlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            stars,
            show_eclipse,
            cx,
            cy,
            sun_r,
            fps,
            totality_start,
            diamond_sec,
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

    pub fn step(&mut self) -> Option<EclipseFrame> {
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
        // 1. Golden Sun, Dark Moving Moon, Shimmering Corona & Diamond Ring!
        // ------------------------------------------------------------------
        if self.show_eclipse && t < self.lock_sec {
            let fade = if t > self.diamond_sec + 0.35 {
                1.0 - ((t - (self.diamond_sec + 0.35))
                    / (self.lock_sec - (self.diamond_sec + 0.35)).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Moon offset relative to sun center: glides from left -> exact 0.0 (totality) -> slightly right
            let moon_dx = if t < self.totality_start {
                let u = (t / self.totality_start).clamp(0.0, 1.0);
                let ease = 0.5 - 0.5 * (u * PI).cos();
                -self.sun_r * 2.4 * (1.0 - ease)
            } else if t < self.diamond_sec {
                0.0 // exact totality!
            } else {
                let u = ((t - self.diamond_sec) / (self.lock_sec - self.diamond_sec).max(0.1))
                    .clamp(0.0, 1.0);
                self.sun_r * 0.45 * u
            };
            let moon_cx = self.cx + moon_dx * 2.0;

            // Totality intensity (0.0 in full sun -> 1.0 during totality)
            let totality = (1.0 - (moon_dx.abs() / (self.sun_r * 0.9)).clamp(0.0, 1.0)).powf(1.5);

            // Background stars fade in during totality!
            if totality > 0.15 {
                for &(sc, ph) in &self.stars {
                    let tw = (0.45 + 0.55 * ((t * 3.5 + ph).sin() * 0.5 + 0.5)) * totality * fade;
                    if tw > 0.14 {
                        fx_map.insert(sc, (if tw > 0.65 { "*" } else { "+" }, scale_rgb([214, 232, 255], tw)));
                    }
                }
            }

            // Render Sun disc, Moon occultation & shimmering Solar Corona!
            let max_r = self.sun_r + 5.5;
            let min_x = (self.cx - max_r * 2.1).floor() as i64;
            let max_x = (self.cx + max_r * 2.1).ceil() as i64;
            let min_y = (self.cy - max_r).floor() as i64;
            let max_y = (self.cy + max_r).ceil() as i64;

            for row in min_y..=max_y {
                for col in min_x..=max_x {
                    let c = Coord::new(col, row);
                    if !self.canvas.coord_is_in_canvas(c) {
                        continue;
                    }
                    let sx = (col as f64 - self.cx) / 2.0;
                    let sy = row as f64 - self.cy;
                    let r_sun = (sx * sx + sy * sy).sqrt();

                    let mx = (col as f64 - moon_cx) / 2.0;
                    let r_moon = (mx * mx + sy * sy).sqrt();

                    // Inside the dark Moon disc: pitch obsidian shadow!
                    if r_moon <= self.sun_r * 0.97 {
                        if r_moon > self.sun_r * 0.86 && totality > 0.4 {
                            // Subtle dark lunar limb rim
                            fx_map.insert(c, ("░", scale_rgb([24, 30, 48], fade)));
                        }
                        continue;
                    }

                    // Visible blazing Golden Sun surface!
                    if r_sun <= self.sun_r {
                        let rn = r_sun / self.sun_r.max(1.0);
                        let limb = 1.0 - rn.powf(2.2);
                        let sun_c = if limb > 0.55 {
                            lerp_rgb([255, 224, 96], [255, 254, 232], (limb - 0.55) / 0.45)
                        } else {
                            lerp_rgb([248, 112, 24], [255, 224, 96], limb / 0.55)
                        };
                        fx_map.insert(c, ("█", scale_rgb(sun_c, fade)));
                    } else if r_sun <= max_r {
                        // Shimmering Solar Corona Streamers bursting brightly during totality!
                        let dist = r_sun - self.sun_r;
                        let ang = sy.atan2(sx);
                        let rays = ((ang * 6.0 + t * 1.4).sin() * 0.5 + 0.5) * 0.6
                            + ((ang * 11.0 - t * 2.2).cos() * 0.5 + 0.5) * 0.4;
                        let reach = 1.4 + (1.8 + 2.6 * rays) * (0.30 + 0.70 * totality);
                        if dist < reach {
                            let falloff = (1.0 - dist / reach).powf(1.5);
                            let corona_c = lerp_rgb(
                                [255, 178, 64],
                                lerp_rgb([168, 224, 255], [255, 255, 255], falloff),
                                totality,
                            );
                            let sym = if falloff > 0.72 {
                                "▓"
                            } else if falloff > 0.38 {
                                "▒"
                            } else {
                                "░"
                            };
                            fx_map.insert(c, (sym, scale_rgb(corona_c, falloff * fade)));
                        }
                    }
                }
            }

            // BLAZING DIAMOND RING FLARE right on the right solar limb at t = diamond_sec!
            if t >= self.diamond_sec && t < self.diamond_sec + 0.95 {
                let du = ((t - self.diamond_sec) / 0.95).clamp(0.0, 1.0);
                let flare = (du * PI).sin();
                let dx_pos = (self.cx + self.sun_r * 2.0).round() as i64;
                let dy_pos = self.cy.round() as i64;
                let ray_len = (flare * 10.0).round() as i64;
                fx_map.insert(Coord::new(dx_pos, dy_pos), ("◆", [255, 255, 255]));
                for k in 1..=ray_len {
                    let rf = (1.0 - k as f64 / (ray_len.max(1) as f64 + 1.0)) * flare;
                    let rc = scale_rgb([255, 250, 214], rf);
                    for (px, py, sym) in [
                        (dx_pos + k * 2, dy_pos, "─"),
                        (dx_pos - k * 2, dy_pos, "─"),
                        (dx_pos, dy_pos + k, "│"),
                        (dx_pos, dy_pos - k, "│"),
                    ] {
                        let c = Coord::new(px, py);
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, (sym, rc));
                        }
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Diamond-Ring Light Wave Sweeps Outward Illuminating OMARCHY!
        // ------------------------------------------------------------------
        if t < self.diamond_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.diamond_sec) / (self.lock_sec - self.diamond_sec).max(0.1))
                .clamp(0.0, 1.0);
            let max_dist = ((self.canvas.text_right - self.canvas.text_left) as f64 * 0.55).max(1.0);
            let min_d = if self.show_eclipse {
                0.0
            } else {
                self.coords
                    .iter()
                    .map(|c| {
                        let dx = (c.column as f64 - self.cx).abs();
                        let dy = (c.row as f64 - self.cy).abs() * 1.8;
                        (dx * dx + dy * dy).sqrt()
                    })
                    .fold(f64::INFINITY, f64::min)
                    .min(max_dist * 1.35)
            };
            let wave_r = min_d + u * (max_dist * 1.35 - min_d).max(1.0) + if self.show_eclipse { 0.0 } else { 0.05 };

            for (idx, &home) in self.coords.iter().enumerate() {
                let dx = (home.column as f64 - self.cx).abs();
                let dy = (home.row as f64 - self.cy).abs() * 1.8;
                let d = (dx * dx + dy * dy).sqrt();
                if d > wave_r {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let local = ((wave_r - d) / 14.0).clamp(0.0, 1.0);
                let flash = (1.0 - local).powi(2) * 0.90;
                let rgb = lerp_rgb(self.final_rgb[idx], [255, 253, 232], flash);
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

        Some(EclipseFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Eclipse {
    config: EclipseConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<EclipsePlan>,
}

impl Eclipse {
    pub fn new(config: EclipseConfig) -> Self {
        Eclipse {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Eclipse {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Eclipse {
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
        let plan = EclipsePlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let ef = self.plan.as_mut()?.step()?;

        for act in ef.text_actions {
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

        for (i, cell) in ef.overlay_updates {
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
