//! Magnet effect: giant red-and-blue horseshoe magnets glide along the flanks,
//! projecting curving magnetic field lines that pull scattered metallic filings
//! into tight swirling alignment to snap together into the logo.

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
pub struct MagnetConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#ef4444", "#cbd5e1", "#38bdf8", "#3b82f6"],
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

pub(crate) struct MagnetFrame {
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
struct Shaving {
    start_x: f64,
    start_y: f64,
    ctrl_x: f64,
    ctrl_y: f64,
    pull_start: f64,
    pull_dur: f64,
}

pub(crate) struct MagnetPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    shavings: Vec<Shaving>,
    show_magnets: bool,
    cy: f64,
    fps: f64,
    pull_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl MagnetPlan {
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

        let show_magnets = canvas.height >= 12 && canvas.width >= 32;
        let cy = (canvas.bottom + canvas.top) as f64 * 0.5;
        let pull_end_sec = 4.55;
        let lock_sec = 5.45;
        let total_sec = 6.75;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let mut shavings = Vec::with_capacity(n);
        for &home in coords {
            let sx = canvas.left as f64 + 4.0 + rng.random() * (canvas.width.max(9) - 8) as f64;
            let sy = canvas.bottom as f64 + 1.0 + rng.random() * (canvas.height.max(3) - 2) as f64;
            // Curved dipole-field control point arching smoothly toward the center
            let arch = if sy >= cy { 5.0 + rng.random() * 5.0 } else { -5.0 - rng.random() * 5.0 };
            let cx = (sx + home.column as f64) * 0.5;
            let ctrl_y = ((sy + home.row as f64) * 0.5 + arch)
                .clamp(canvas.bottom as f64, canvas.top as f64);
            let pull_start = 1.05 + rng.random() * 1.45;
            let pull_dur = 1.35 + rng.random() * 0.65;
            shavings.push(Shaving {
                start_x: sx,
                start_y: sy,
                ctrl_x: cx,
                ctrl_y,
                pull_start,
                pull_dur,
            });
        }

        let pool_len = if show_magnets { 520 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(220, 230, 244),
            visible: false,
        };

        MagnetPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            shavings,
            show_magnets,
            cy,
            fps,
            pull_end_sec,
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

    fn draw_horseshoe(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        x: i64,
        cy: i64,
        facing_right: bool,
        alpha: f64,
    ) {
        // 7-row-tall giant horseshoe magnet facing inward!
        let art_right: [&str; 7] = [
            " ████SS",
            "███  SS",
            "██     ",
            "██     ",
            "██     ",
            "███  SS",
            " ████SS",
        ];
        let body_rgb = if facing_right { [236, 54, 58] } else { [46, 128, 248] };
        let tip_rgb = [232, 240, 250];
        let pole_sym = if facing_right { "N" } else { "S" };

        for (ri, line) in art_right.iter().enumerate() {
            let dy = 3 - ri as i64;
            let y = cy + dy;
            let chars: Vec<char> = if facing_right {
                line.chars().collect()
            } else {
                line.chars().rev().collect()
            };
            for (ci, ch) in chars.iter().enumerate() {
                if *ch == ' ' {
                    continue;
                }
                let col = x + ci as i64;
                let c = Coord::new(col, y);
                if !self.canvas.coord_is_in_canvas(c) {
                    continue;
                }
                let (sym, rgb) = if *ch == 'S' {
                    ("█", tip_rgb)
                } else if ri == 3 && ((facing_right && ci == 0) || (!facing_right && ci == 6)) {
                    (pole_sym, [255, 255, 255])
                } else {
                    ("█", body_rgb)
                };
                map.insert(c, (sym, scale_rgb(rgb, alpha)));
            }
        }
    }

    pub fn step(&mut self) -> Option<MagnetFrame> {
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
        // 1. Iron filings pulled along curved magnetic field streamlines!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, &home) in self.coords.iter().enumerate() {
                let sh = self.shavings[idx];
                let (x, y, rgb) = if t < sh.pull_start {
                    // Subtle magnetic vibration before breaking free!
                    let vib = ((t * 18.0 + idx as f64).sin() * 0.45 * (t / sh.pull_start.max(0.1))).round();
                    (sh.start_x + vib, sh.start_y, [148, 162, 184])
                } else {
                    let u = ((t - sh.pull_start) / sh.pull_dur).clamp(0.0, 1.0);
                    // Accelerating magnetic snap into exact alignment!
                    let ease = if u < 0.7 {
                        let p = u / 0.7;
                        0.72 * p * p
                    } else {
                        let p = (u - 0.7) / 0.3;
                        0.72 + 0.28 * (1.0 - (1.0 - p).powi(3))
                    };
                    let inv = 1.0 - ease;
                    let bx = inv * inv * sh.start_x
                        + 2.0 * inv * ease * sh.ctrl_x
                        + ease * ease * home.column as f64;
                    let by = inv * inv * sh.start_y
                        + 2.0 * inv * ease * sh.ctrl_y
                        + ease * ease * home.row as f64;
                    let snap_flash = if u > 0.88 && u < 1.0 {
                        ((1.0 - u) / 0.12) * 0.7
                    } else {
                        0.0
                    };
                    let base = lerp_rgb([162, 178, 204], self.final_rgb[idx], ease);
                    let lit = lerp_rgb(base, [196, 236, 255], snap_flash);
                    (bx, by, lit)
                };

                let coord = Coord::new(
                    (x.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (y.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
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
        // 2. Giant Red/Blue Horseshoe Magnets & Pulsing Curved Field Lines!
        // ------------------------------------------------------------------
        if self.show_magnets && t < self.lock_sec {
            let enter = (t / 0.65).clamp(0.0, 1.0);
            let exit = if t > self.pull_end_sec {
                1.0 - ((t - self.pull_end_sec) / (self.lock_sec - self.pull_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let presence = enter * exit;
            let bob = (t * 2.4).sin() * 2.0;
            let mag_y = (self.cy + bob).round() as i64;
            let slide = ((1.0 - presence) * 9.0).round() as i64;
            let left_x = self.canvas.left + 1 - slide;
            let right_x = self.canvas.right - 7 + slide;

            self.draw_horseshoe(&mut fx_map, left_x, mag_y, true, presence);
            self.draw_horseshoe(&mut fx_map, right_x, mag_y, false, presence);

            // Glowing curved magnetic dipole arcs pulsing between the two poles!
            if presence > 0.25 {
                let x0 = (left_x + 7) as f64;
                let x1 = (right_x - 1) as f64;
                if x1 > x0 + 6.0 {
                    for arc_i in [-2i64, -1, 1, 2] {
                        let arch_h = arc_i as f64 * 3.8;
                        let steps = 28usize;
                        for s in 0..steps {
                            let u = (s as f64 / steps as f64 + (t * 0.65).fract()).fract();
                            let px = x0 + (x1 - x0) * u;
                            let py = mag_y as f64 + (u * PI).sin() * arch_h;
                            let c = Coord::new(px.round() as i64, py.round() as i64);
                            if self.canvas.coord_is_in_canvas(c) && (s % 2 == 0) {
                                let fc = lerp_rgb([236, 78, 92], [64, 168, 255], u);
                                let pulse = 0.35 + 0.55 * (u * PI).sin();
                                fx_map.insert(c, (if s % 4 == 0 { "~" } else { "-" }, scale_rgb(fc, pulse * presence)));
                            }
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

        Some(MagnetFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Magnet {
    config: MagnetConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<MagnetPlan>,
}

impl Magnet {
    pub fn new(config: MagnetConfig) -> Self {
        Magnet {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Magnet {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Magnet {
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
        let plan = MagnetPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let mf = self.plan.as_mut()?.step()?;

        for act in mf.text_actions {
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

        for (i, cell) in mf.overlay_updates {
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
