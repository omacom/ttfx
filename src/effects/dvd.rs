//! DVD effect: a glowing mini `OMARCHY` box ricochets around the screen
//! changing neon colors on every wall bounce, building tension before nailing
//! the exact corner pixel-perfectly and exploding into the full-size logo!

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
pub struct DvdConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#38bdf8", "#a855f7", "#f43f5e", "#facc15"],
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

pub(crate) struct DvdFrame {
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

const DVD_PALETTE: [[u8; 3]; 7] = [
    [0, 238, 255],   // neon cyan
    [255, 56, 168],  // hot magenta
    [72, 244, 128],  // electric lime
    [255, 212, 48],  // bright gold
    [168, 92, 255],  // ultraviolet
    [255, 112, 56],  // coral orange
    [64, 164, 255],  // sky blue
];

#[derive(Clone, Copy)]
struct Confetti {
    vx: f64,
    vy: f64,
    sym: &'static str,
    rgb: [u8; 3],
}

fn tri_bounce(pos: f64, max_v: f64) -> (f64, i64) {
    if max_v <= 0.5 {
        return (0.0, 0);
    }
    let period = 2.0 * max_v;
    let m = pos.rem_euclid(period);
    let val = if m <= max_v { m } else { period - m };
    let bounces = (pos / max_v).floor() as i64;
    (val, bounces)
}

pub(crate) struct DvdPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    confetti: Vec<Confetti>,
    show_dvd: bool,
    box_w: i64,
    box_h: i64,
    max_x: f64,
    max_y: f64,
    x0: f64,
    y0: f64,
    vx: f64,
    vy: f64,
    corner_x: f64,
    corner_y: f64,
    fps: f64,
    hit_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl DvdPlan {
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
                    .unwrap_or([240, 244, 248])
            })
            .collect();

        let box_w = 13i64;
        let box_h = 3i64;
        let show_dvd = canvas.height >= 10 && canvas.width >= 26;
        let max_x = (canvas.width - box_w).max(2) as f64;
        let max_y = (canvas.height - box_h).max(2) as f64;

        // Solve backwards from exact corner hit (3*max_x, 4*max_y) at hit_sec = 5.05s!
        // When canvas is too small for the DVD box, skip the bounce wait and launch into the burst.
        let (hit_sec, lock_sec, total_sec) = if show_dvd {
            (5.05, 6.45, 7.75)
        } else {
            (0.0, 1.35, 2.55)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        // Give ~3.2x horizontal bounces and ~4.3x vertical bounces at classic 45-degree speed
        let (vx, vy, x0, y0, corner_x, corner_y) = if show_dvd {
            let vx = (max_x * 2.55) / hit_sec;
            let vy = (max_y * 3.45) / hit_sec;
            let target_ux = 3.0 * max_x; // tri_bounce = max_x (exact right wall)
            let target_uy = 4.0 * max_y; // tri_bounce = 0.0   (exact bottom wall)
            let x0 = target_ux - vx * hit_sec;
            let y0 = target_uy - vy * hit_sec;
            let corner_x = canvas.left as f64 + max_x + box_w as f64 * 0.5;
            let corner_y = canvas.bottom as f64 + 1.0;
            (vx, vy, x0, y0, corner_x, corner_y)
        } else {
            (
                0.0,
                0.0,
                0.0,
                0.0,
                canvas.right as f64,
                canvas.bottom as f64,
            )
        };

        let mut confetti = Vec::with_capacity(64);
        let syms = ["*", "+", "◆", "▓", "░", "'"];
        for i in 0..64usize {
            // Burst upward-and-leftward out of the bottom-right corner across the entire screen!
            let ang = PI * 0.52 + (i as f64 / 64.0) * (PI * 0.46);
            let spd = 16.0 + rng.random() * 38.0;
            confetti.push(Confetti {
                vx: ang.cos() * spd * 1.9,
                vy: ang.sin() * spd * 0.95,
                sym: syms[i % syms.len()],
                rgb: DVD_PALETTE[i % DVD_PALETTE.len()],
            });
        }

        let pool_len = if show_dvd { 260 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        DvdPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            confetti,
            show_dvd,
            box_w,
            box_h,
            max_x,
            max_y,
            x0,
            y0,
            vx,
            vy,
            corner_x,
            corner_y,
            fps,
            hit_sec,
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

    fn draw_dvd_box(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        bx: i64,
        by: i64,
        rgb: [u8; 3],
    ) {
        let rows: [[&'static str; 13]; 3] = [
            ["╔", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "╗"],
            ["║", " ", " ", "O", "M", "A", "R", "C", "H", "Y", " ", " ", "║"],
            ["╚", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "╝"],
        ];
        let text_rgb = lerp_rgb(rgb, [255, 255, 255], 0.45);
        for (ri, row_syms) in rows.iter().enumerate() {
            let y = by + (2 - ri) as i64;
            for (ci, &sym) in row_syms.iter().enumerate() {
                if sym == " " {
                    continue;
                }
                let c = Coord::new(bx + ci as i64, y);
                if self.canvas.coord_is_in_canvas(c) {
                    let col = if ri == 1 && ci >= 3 && ci <= 9 { text_rgb } else { rgb };
                    map.insert(c, (sym, col));
                }
            }
        }
    }

    pub fn step(&mut self) -> Option<DvdFrame> {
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

        if t < self.hit_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }

            if self.show_dvd {
                let (rx, bx_cnt) = tri_bounce(self.x0 + self.vx * t, self.max_x);
                let (ry, by_cnt) = tri_bounce(self.y0 + self.vy * t, self.max_y);
                let bounces = (bx_cnt + by_cnt).unsigned_abs() as usize;
                let rgb = DVD_PALETTE[bounces % DVD_PALETTE.len()];
                let bx = self.canvas.left + rx.round() as i64;
                let by = self.canvas.bottom + ry.round() as i64;
                self.draw_dvd_box(&mut fx_map, bx, by, rgb);
            }
        } else if t < self.lock_sec {
            // CORNER HIT! Celebratory rainbow burst from the exact corner into the full-size logo!
            let age = t - self.hit_sec;
            let u = (age / (self.lock_sec - self.hit_sec).max(0.1)).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powf(3.0);
            let flash = (1.0 - u).powi(2) * 0.75;

            for (idx, &home) in self.coords.iter().enumerate() {
                let px = self.corner_x + (home.column as f64 - self.corner_x) * ease;
                let py = self.corner_y + (home.row as f64 - self.corner_y) * ease;
                let coord = Coord::new(
                    (px.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (py.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
                let burst_c = DVD_PALETTE[idx % DVD_PALETTE.len()];
                let base = lerp_rgb(burst_c, self.final_rgb[idx], ease);
                let lit = lerp_rgb(base, [255, 255, 255], flash);
                let col_c = rgb_color(lit);
                let target = Some((coord, Some(col_c)));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::PlaceColor(idx, coord, col_c));
                }
            }

            if self.show_dvd {
                // Brief blinding corner flash box + confetti fountain!
                if age < 0.25 {
                    let bx = self.canvas.left + self.max_x.round() as i64;
                    let by = self.canvas.bottom;
                    self.draw_dvd_box(&mut fx_map, bx, by, [255, 255, 255]);
                }
                let fade = (1.0 - u).powf(1.3);
                for cf in &self.confetti {
                    let cx = (self.corner_x + cf.vx * age).round() as i64;
                    let cy = (self.corner_y + cf.vy * age - 8.0 * age * age).round() as i64;
                    let c = Coord::new(cx, cy);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, (cf.sym, scale_rgb(cf.rgb, fade)));
                    }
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

        let _ = (self.box_w, self.box_h);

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

        Some(DvdFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Dvd {
    config: DvdConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<DvdPlan>,
}

impl Dvd {
    pub fn new(config: DvdConfig) -> Self {
        Dvd {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Dvd {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Dvd {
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
        let plan = DvdPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
