//! Constellation effect: twinkling stars emerge across a deep night sky,
//! glowing celestial lines connect key star vertices into the outline of the
//! logo, and a shooting star streaks across to illuminate the full wordmark.

use std::collections::{HashMap, HashSet};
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
pub struct ConstellationConfig {
    /// Colors for the final starlit logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#60a5fa", "#a5f3fc", "#fef08a", "#e0e7ff"],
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

pub(crate) struct ConstellationFrame {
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
        [224, 242, 254]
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
struct BgStar {
    coord: Coord,
    phase: f64,
    rgb: [u8; 3],
    sym: &'static str,
}

#[derive(Clone, Copy)]
struct StarEdge {
    a: Coord,
    b: Coord,
    draw_start: f64,
    draw_dur: f64,
}

pub(crate) struct ConstellationPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    bg_stars: Vec<BgStar>,
    nodes: Vec<(Coord, f64)>,
    edges: Vec<StarEdge>,
    show_sky: bool,
    fps: f64,
    shoot_start_sec: f64,
    shoot_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl ConstellationPlan {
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
                    .unwrap_or([224, 242, 254])
            })
            .collect();

        let coord_set: HashSet<Coord> = coords.iter().copied().collect();
        let show_sky = canvas.height >= 10 && canvas.width >= 24;

        // Ambient twinkling background starfield (strictly outside input coords!)
        let mut bg_stars = Vec::new();
        if show_sky {
            let star_palette: [[u8; 3]; 4] = [
                [214, 234, 255],
                [254, 240, 168],
                [186, 206, 255],
                [255, 255, 255],
            ];
            let syms = ["*", "+", "'", "◇"];
            let count = ((canvas.width * canvas.height) as usize / 36).clamp(24, 90);
            for i in 0..count {
                let x = canvas.left + (rng.random() * canvas.width.max(1) as f64).floor() as i64;
                let y = canvas.bottom + (rng.random() * canvas.height.max(1) as f64).floor() as i64;
                let c = Coord::new(x, y);
                if coord_set.contains(&c) {
                    continue;
                }
                bg_stars.push(BgStar {
                    coord: c,
                    phase: rng.random() * 2.0 * PI,
                    rgb: star_palette[i % star_palette.len()],
                    sym: syms[i % syms.len()],
                });
            }
        }

        // Select well-spaced Constellation Star Vertices along the outer boundary of the logo!
        let mut nodes: Vec<(Coord, f64)> = Vec::new();
        let mut edges: Vec<StarEdge> = Vec::new();
        if show_sky && !coords.is_empty() {
            let mut boundary: Vec<Coord> = coords
                .iter()
                .copied()
                .filter(|&c| {
                    !coord_set.contains(&Coord::new(c.column, c.row + 1))
                        || !coord_set.contains(&Coord::new(c.column, c.row - 1))
                        || !coord_set.contains(&Coord::new(c.column - 1, c.row))
                        || !coord_set.contains(&Coord::new(c.column + 1, c.row))
                })
                .collect();
            boundary.sort_by_key(|c| (c.column, c.row));

            for c in boundary {
                let too_close = nodes.iter().any(|&(u, _)| {
                    (u.column - c.column).abs() <= 3 && (u.row - c.row).abs() <= 2
                });
                if !too_close {
                    let appear = 0.35 + rng.random() * 0.95;
                    nodes.push((c, appear));
                }
            }

            // Connect nearby star vertices into crisp constellation geometry!
            let total_n = nodes.len();
            for i in 0..total_n {
                let a = nodes[i].0;
                // Connect to closest 1-2 forward neighbors within the same/adjacent letter
                let mut best: Vec<(i64, usize)> = Vec::new();
                for j in (i + 1)..total_n {
                    let b = nodes[j].0;
                    let dx = (b.column - a.column).abs();
                    let dy = (b.row - a.row).abs();
                    let d2 = dx * dx + dy * dy * 4;
                    if dx <= 9 && dy <= 6 && d2 <= 110 {
                        best.push((d2, j));
                    }
                }
                best.sort_by_key(|&(d, _)| d);
                for &(_, j) in best.iter().take(2) {
                    let frac = i as f64 / total_n.max(1) as f64;
                    edges.push(StarEdge {
                        a,
                        b: nodes[j].0,
                        draw_start: 1.20 + frac * 1.90,
                        draw_dur: 0.45,
                    });
                }
            }
        }

        let (shoot_start_sec, shoot_end_sec, lock_sec, total_sec) = if show_sky {
            (3.70, 4.95, 5.85, 7.15)
        } else {
            (0.0, 1.25, 2.05, 3.15)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_sky { 950 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(224, 242, 254),
            visible: false,
        };

        ConstellationPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            bg_stars,
            nodes,
            edges,
            show_sky,
            fps,
            shoot_start_sec,
            shoot_end_sec,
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

    pub fn step(&mut self) -> Option<ConstellationFrame> {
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

        // Shooting star position sweeping diagonally left-top -> right-bottom!
        let shoot_u = ((t - self.shoot_start_sec) / (self.shoot_end_sec - self.shoot_start_sec).max(0.1))
            .clamp(0.0, 1.0);
        let star_x = self.canvas.left as f64 + shoot_u * (self.canvas.width as f64 + 6.0) - 3.0;
        let star_y = self.canvas.top as f64 - shoot_u * (self.canvas.height as f64 * 0.65);

        // ------------------------------------------------------------------
        // 1. Night Sky, Twinkling Stars, Constellation Lines & Shooting Star!
        // ------------------------------------------------------------------
        if self.show_sky && t < self.lock_sec {
            let fade = if t > self.shoot_end_sec {
                1.0 - ((t - self.shoot_end_sec) / (self.lock_sec - self.shoot_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };
            let intro = 0.25 + 0.75 * (t / 0.65).clamp(0.0, 1.0);

            // Background starfield
            for st in &self.bg_stars {
                let tw = (0.35 + 0.65 * ((t * 3.4 + st.phase).sin() * 0.5 + 0.5)) * intro * fade;
                if tw > 0.12 {
                    fx_map.insert(st.coord, (st.sym, scale_rgb(st.rgb, tw)));
                }
            }

            // Constellation connecting lines!
            let line_fade = if t > self.shoot_start_sec {
                (1.0 - shoot_u * 0.7) * fade
            } else {
                fade
            };
            for edge in &self.edges {
                if t < edge.draw_start {
                    continue;
                }
                let p = ((t - edge.draw_start) / edge.draw_dur).clamp(0.0, 1.0);
                let dx = edge.b.column - edge.a.column;
                let dy = edge.b.row - edge.a.row;
                let steps = dx.abs().max(dy.abs()).max(1);
                let drawn = (p * steps as f64).round() as i64;
                let sym = if dy.abs() * 2 < dx.abs() {
                    "─"
                } else if dx.abs() * 2 < dy.abs() {
                    "│"
                } else if (dx > 0) == (dy > 0) {
                    "/"
                } else {
                    "\\"
                };
                let lc = scale_rgb([96, 165, 250], 0.78 * line_fade);
                for s in 1..drawn {
                    let px = edge.a.column + (dx * s) / steps;
                    let py = edge.a.row + (dy * s) / steps;
                    let c = Coord::new(px, py);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (sym, lc));
                    }
                }
            }

            // Bright Constellation Star Vertices!
            for (ni, &(nc, appear)) in self.nodes.iter().enumerate() {
                if t < appear {
                    continue;
                }
                let pop = ((t - appear) / 0.35).clamp(0.0, 1.0);
                let tw = (0.65 + 0.35 * ((t * 5.0 + ni as f64).sin() * 0.5 + 0.5)) * pop * line_fade;
                let col = if ni % 3 == 0 {
                    [254, 240, 148]
                } else {
                    [236, 248, 255]
                };
                let sym = if tw > 0.75 { "◆" } else { "*" };
                fx_map.insert(nc, (sym, scale_rgb(col, tw)));
            }

            // Blazing Shooting Star streaking across the sky!
            if t >= self.shoot_start_sec && t <= self.shoot_end_sec {
                for tail in 0..14i64 {
                    let tx = (star_x - tail as f64 * 1.35).round() as i64;
                    let ty = (star_y + tail as f64 * 0.42).round() as i64;
                    let c = Coord::new(tx, ty);
                    if self.canvas.coord_is_in_canvas(c) {
                        let tf = (1.0 - tail as f64 / 14.0).powf(1.3);
                        let (sym, col) = if tail == 0 {
                            ("◆", [255, 255, 255])
                        } else if tail < 4 {
                            ("=", [254, 240, 152])
                        } else if tail < 9 {
                            ("-", [148, 226, 255])
                        } else {
                            ("'", [96, 165, 250])
                        };
                        fx_map.insert(c, (sym, scale_rgb(col, tf)));
                    }
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Shooting Star Ignites & Illuminates the Full OMARCHY Wordmark!
        // ------------------------------------------------------------------
        if t < self.shoot_start_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let text_w = (self.canvas.text_right - self.canvas.text_left + 1).max(1) as f64;
            for (idx, &home) in self.coords.iter().enumerate() {
                let xn = (home.column - self.canvas.text_left) as f64 / text_w;
                let trigger_t = self.shoot_start_sec
                    + xn * (self.shoot_end_sec - self.shoot_start_sec) * 0.88;
                if t < trigger_t {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let age = ((t - trigger_t) / 0.55).clamp(0.0, 1.0);
                let flash = (1.0 - age).powi(2) * 0.85;
                let rgb = lerp_rgb(self.final_rgb[idx], [255, 252, 232], flash);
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

        Some(ConstellationFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Constellation {
    config: ConstellationConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<ConstellationPlan>,
}

impl Constellation {
    pub fn new(config: ConstellationConfig) -> Self {
        Constellation {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Constellation {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Constellation {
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
        let plan =
            ConstellationPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let cf = self.plan.as_mut()?.step()?;

        for act in cf.text_actions {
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

        for (i, cell) in cf.overlay_updates {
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
