//! Aurora effect: shimmering curtains of emerald, turquoise, violet, and
//! magenta Northern Lights ripple gracefully above snowy Arctic mountain peaks
//! before condensing into the glowing logo.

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
pub struct AuroraConfig {
    /// Colors for the final aurora logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#10b981", "#22d3ee", "#818cf8", "#e879f9"],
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

pub(crate) struct AuroraFrame {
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
        [34, 211, 238]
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

fn aurora_ramp(v: f64) -> [u8; 3] {
    let v = v.clamp(0.0, 1.0);
    let stops: [(f64, [u8; 3]); 5] = [
        (0.00, [16, 185, 129]),   // deep aurora green
        (0.28, [34, 245, 168]),   // electric emerald
        (0.55, [48, 218, 248]),   // icy turquoise
        (0.80, [138, 92, 246]),   // polar violet
        (1.00, [232, 114, 248]),  // magenta crown
    ];
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if v <= t1 {
            return lerp_rgb(c0, c1, (v - t0) / (t1 - t0).max(1e-6));
        }
    }
    stops[4].1
}

pub(crate) struct AuroraPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    show_sky: bool,
    fps: f64,
    reveal_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl AuroraPlan {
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
                    .unwrap_or([34, 211, 238])
            })
            .collect();

        let show_sky = canvas.height >= 12 && canvas.width >= 24;
        let (reveal_start_sec, lock_sec, total_sec) = if show_sky {
            (2.65, 5.35, 6.65)
        } else {
            (0.0, 1.55, 2.75)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_sky {
            ((canvas.width * canvas.height) as usize / 2).clamp(600, 2200)
        } else {
            0
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(34, 245, 168),
            visible: false,
        };

        AuroraPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            show_sky,
            fps,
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

    pub fn step(&mut self) -> Option<AuroraFrame> {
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
        // 1. Rippling Curtains of Aurora Borealis + Snowy Mountain Horizon!
        // ------------------------------------------------------------------
        if self.show_sky && t < self.lock_sec {
            let intro = (t / 0.65).clamp(0.0, 1.0);
            let fade = if t > self.reveal_start_sec + 0.8 {
                1.0 - ((t - (self.reveal_start_sec + 0.8))
                    / (self.lock_sec - (self.reveal_start_sec + 0.8)).max(0.1))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let alpha = intro * fade;
            let h_f = self.canvas.height.max(1) as f64;
            let w_f = self.canvas.width.max(1) as f64;

            if alpha > 0.03 {
                // Snowy Arctic peaks silhouette along the very bottom 4 rows
                let mtn_max_h = 4i64.min(self.canvas.height / 4);
                for col in self.canvas.left..=self.canvas.right {
                    let xn = (col - self.canvas.left) as f64 / w_f;
                    let ridge = (((xn * 9.0).sin() * 0.5 + 0.5) * 0.65
                        + ((xn * 21.0 + 1.2).cos() * 0.5 + 0.5) * 0.35)
                        * mtn_max_h as f64;
                    let rh = ridge.round() as i64;
                    for dy in 0..=rh {
                        let y = self.canvas.bottom + dy;
                        let is_snow = dy == rh && rh >= 2;
                        let col_c = if is_snow {
                            [208, 232, 250]
                        } else {
                            [24, 38, 58]
                        };
                        fx_map.insert(Coord::new(col, y), (if is_snow { "▀" } else { "█" }, scale_rgb(col_c, alpha)));
                    }
                }

                // Shimmering vertical Aurora Borealis ribbon curtains across the sky!
                for col in self.canvas.left..=self.canvas.right {
                    let xn = (col - self.canvas.left) as f64 / w_f;
                    // Undulating ribbon height & brightness wave
                    let wave1 = (xn * 7.5 - t * 1.45).sin();
                    let wave2 = (xn * 13.0 + t * 0.95).cos();
                    let band_bot = self.canvas.bottom as f64
                        + h_f * (0.28 + 0.14 * wave1 + 0.08 * wave2);
                    let curtain_h = h_f * (0.42 + 0.16 * (xn * 5.0 + t * 1.8).sin().abs());
                    let ray_intensity = (0.45 + 0.55 * ((xn * 22.0 - t * 3.1).sin() * 0.5 + 0.5)) * alpha;

                    let y0 = (band_bot.round() as i64).max(self.canvas.bottom + mtn_max_h + 1);
                    let y1 = ((band_bot + curtain_h).round() as i64).min(self.canvas.top);
                    for row in y0..=y1 {
                        let yn = (row - y0) as f64 / (y1 - y0).max(1) as f64;
                        // Brightest along the glowing lower green edge, fading upward into violet/magenta!
                        let env = (1.0 - (yn - 0.18).abs() * 1.35).clamp(0.0, 1.0);
                        let lum = env * ray_intensity;
                        if lum < 0.14 {
                            continue;
                        }
                        let sym = if lum > 0.72 {
                            "▓"
                        } else if lum > 0.44 {
                            "▒"
                        } else {
                            "░"
                        };
                        let c = aurora_ramp((yn * 0.95 + 0.08 * wave1).clamp(0.0, 1.0));
                        fx_map.insert(Coord::new(col, row), (sym, scale_rgb(c, lum)));
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Aurora Light Condenses Into the Luminous OMARCHY Logo!
        // ------------------------------------------------------------------
        if t < self.reveal_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.reveal_start_sec) / (self.lock_sec - self.reveal_start_sec).max(0.1))
                .clamp(0.0, 1.0);
            let text_w = (self.canvas.text_right - self.canvas.text_left + 1).max(1) as f64;
            let text_h = (self.canvas.text_top - self.canvas.text_bottom + 1).max(1) as f64;
            for (idx, &home) in self.coords.iter().enumerate() {
                let xn = (home.column - self.canvas.text_left) as f64 / text_w;
                let yn = (home.row - self.canvas.text_bottom) as f64 / text_h;
                let trig = if self.show_sky {
                    xn * 0.55 + (1.0 - yn) * 0.20
                } else {
                    xn * 0.55
                };
                if u < trig {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let local = ((u - trig) / 0.35).clamp(0.0, 1.0);
                let shimmer = aurora_ramp((yn + (xn * 4.0 - t * 2.0).sin() * 0.2).clamp(0.0, 1.0));
                let rgb = lerp_rgb(shimmer, self.final_rgb[idx], local);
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

        Some(AuroraFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Aurora {
    config: AuroraConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<AuroraPlan>,
}

impl Aurora {
    pub fn new(config: AuroraConfig) -> Self {
        Aurora {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Aurora {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Aurora {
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
        let plan = AuroraPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let af = self.plan.as_mut()?.step()?;

        for act in af.text_actions {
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
