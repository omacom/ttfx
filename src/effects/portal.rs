//! Portal effect: glowing Aperture-style Blue and Orange portals open on
//! opposite sides of the screen; letter chunks drop into the blue portal,
//! rocket out of the orange portal with momentum, and land cleanly into place.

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
pub struct PortalConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#00b4ff", "#e2e8f0", "#ff7b00"],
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

pub(crate) struct PortalFrame {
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
struct FlungChar {
    drop_start: f64,
    warp_sec: f64,
    land_sec: f64,
    arc_boost: f64,
}

pub(crate) struct PortalPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    flung: Vec<FlungChar>,
    show_portals: bool,
    blue_x: f64,
    blue_y: f64,
    orange_x: f64,
    orange_y: f64,
    fps: f64,
    close_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl PortalPlan {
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

        let show_portals = canvas.height >= 12 && canvas.width >= 26;
        let cy = (canvas.bottom + canvas.top) as f64 * 0.5;
        let blue_x = (canvas.left + 4) as f64;
        let blue_y = (canvas.bottom + 4).min(canvas.top - 3) as f64;
        let orange_x = (canvas.right - 4) as f64;
        let orange_y = (cy + 2.0).min(canvas.top as f64 - 3.0);

        let (close_start_sec, lock_sec, total_sec) = if show_portals {
            (4.55, 5.35, 6.65)
        } else {
            (1.25, 1.95, 3.05)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let text_w = (canvas.text_right - canvas.text_left + 1).max(1) as f64;
        let mut flung = Vec::with_capacity(n);
        for &home in coords {
            let xn = (home.column - canvas.text_left) as f64 / text_w;
            let (drop_start, warp_sec, land_sec) = if show_portals {
                let d = 0.55 + xn * 1.95 + rng.random() * 0.25;
                (d, d + 0.55, d + 1.70)
            } else {
                let d = xn * 0.55;
                (d, d + 0.25, d + 0.90)
            };
            flung.push(FlungChar {
                drop_start,
                warp_sec,
                land_sec,
                arc_boost: 4.5 + rng.random() * 5.0,
            });
        }

        let pool_len = if show_portals { 360 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(0, 180, 255),
            visible: false,
        };

        PortalPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            flung,
            show_portals,
            blue_x,
            blue_y,
            orange_x,
            orange_y,
            fps,
            close_start_sec,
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

    fn draw_portal_ring(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        rim_rgb: [u8; 3],
        core_rgb: [u8; 3],
        scale: f64,
        t: f64,
    ) {
        if scale < 0.08 {
            return;
        }
        let eff_rx = (rx * scale).max(1.0);
        let eff_ry = (ry * scale).max(1.0);
        for deg in 0..40 {
            let a = (deg as f64 / 40.0) * 2.0 * PI;
            let swirl = ((a * 3.0 - t * 6.5).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            let px = (cx + a.cos() * eff_rx).round() as i64;
            let py = (cy + a.sin() * eff_ry).round() as i64;
            let c = Coord::new(px, py);
            if self.canvas.coord_is_in_canvas(c) {
                let lit = lerp_rgb(rim_rgb, [255, 255, 255], swirl * 0.45);
                map.insert(c, (if swirl > 0.55 { "█" } else { "▓" }, scale_rgb(lit, scale)));
            }
            // Inner glowing event horizon mist
            let ix = (cx + a.cos() * eff_rx * 0.55).round() as i64;
            let iy = (cy + a.sin() * eff_ry * 0.55).round() as i64;
            let ic = Coord::new(ix, iy);
            if self.canvas.coord_is_in_canvas(ic) && !map.contains_key(&ic) {
                map.insert(ic, ("░", scale_rgb(core_rgb, scale * 0.65)));
            }
        }
    }

    pub fn step(&mut self) -> Option<PortalFrame> {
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
        // 1. Characters Drop Into Blue Portal -> Shoot Out of Orange Portal!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, &home) in self.coords.iter().enumerate() {
                let fl = self.flung[idx];
                if t < fl.drop_start {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let (px, py, rgb) = if t < fl.warp_sec {
                    // Falling straight down into the glowing Blue Portal!
                    let u = ((t - fl.drop_start) / (fl.warp_sec - fl.drop_start).max(0.05))
                        .clamp(0.0, 1.0);
                    let start_y = self.canvas.top as f64 + 1.0;
                    let py = start_y + (self.blue_y - start_y) * (u * u);
                    let c = lerp_rgb(self.final_rgb[idx], [0, 210, 255], u * 0.85);
                    (self.blue_x + ((idx % 3) as f64 - 1.0), py, c)
                } else {
                    // Flung dynamically out of the Orange Portal along a parabolic momentum arc!
                    let u = ((t - fl.warp_sec) / (fl.land_sec - fl.warp_sec).max(0.1))
                        .clamp(0.0, 1.0);
                    let ease = 1.0 - (1.0 - u).powf(2.6);
                    let px = self.orange_x + (home.column as f64 - self.orange_x) * ease;
                    let py = self.orange_y
                        + (home.row as f64 - self.orange_y) * ease
                        + (u * PI).sin() * fl.arc_boost;
                    let c = lerp_rgb([255, 148, 36], self.final_rgb[idx], (u * 1.35).min(1.0));
                    (px, py, c)
                };

                let coord = Coord::new(
                    (px.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (py.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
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
        // 2. Glowing Blue (Left) & Orange (Right) Aperture Portals!
        // ------------------------------------------------------------------
        if self.show_portals && t < self.lock_sec {
            let open = (t / 0.50).clamp(0.0, 1.0);
            let close = if t > self.close_start_sec {
                1.0 - ((t - self.close_start_sec) / (self.lock_sec - self.close_start_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let s = open * close;
            // Blue horizontal/tilted floor-wall portal on the left
            self.draw_portal_ring(
                &mut fx_map,
                self.blue_x,
                self.blue_y,
                3.2,
                3.8,
                [0, 180, 255],
                [56, 224, 255],
                s,
                t,
            );
            // Orange vertical wall portal on the right
            self.draw_portal_ring(
                &mut fx_map,
                self.orange_x,
                self.orange_y,
                3.2,
                4.2,
                [255, 122, 0],
                [255, 196, 72],
                s,
                -t,
            );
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

        Some(PortalFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Portal {
    config: PortalConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<PortalPlan>,
}

impl Portal {
    pub fn new(config: PortalConfig) -> Self {
        Portal {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Portal {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Portal {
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
        let plan = PortalPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
