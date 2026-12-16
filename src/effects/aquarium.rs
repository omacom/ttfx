//! Aquarium effect: colorful pixel fish, rising bubbles, and swaying seaweed
//! drift across a cozy underwater tank while a shimmering school of fish swims
//! into tight formation to form the logo.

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
pub struct AquariumConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#06b6d4", "#38bdf8", "#34d399", "#fbbf24"],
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

pub(crate) struct AquariumFrame {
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
        [56, 189, 248]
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
struct Fish {
    start_x: f64,
    base_y: f64,
    speed: f64, // positive = right, negative = left
    bob_phase: f64,
    rgb: [u8; 3],
}

#[derive(Clone, Copy)]
struct Bubble {
    x: f64,
    base_y: f64,
    speed: f64,
    phase: f64,
}

#[derive(Clone, Copy)]
struct SchoolSwimmer {
    start_x: f64,
    start_y: f64,
    swim_start: f64,
    swim_dur: f64,
    phase: f64,
    rgb: [u8; 3],
}

pub(crate) struct AquariumPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    swimmers: Vec<SchoolSwimmer>,
    fish: Vec<Fish>,
    bubbles: Vec<Bubble>,
    seaweed_x: Vec<(i64, i64)>,
    show_tank: bool,
    fps: f64,
    dissolve_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<&'static str>, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl AquariumPlan {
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
                    .unwrap_or([56, 189, 248])
            })
            .collect();

        let show_tank = canvas.height >= 12 && canvas.width >= 26;
        let (dissolve_sec, lock_sec, total_sec) = if show_tank {
            (4.55, 5.65, 6.95)
        } else {
            (1.15, 1.85, 2.95)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let fish_colors: [[u8; 3]; 5] = [
            [251, 146, 60],  // clownfish orange
            [56, 189, 248],  // regal tang blue
            [250, 204, 21],  // lemon tang yellow
            [244, 114, 182], // coral pink
            [52, 211, 153],  // turquoise chromis
        ];

        let mut fish = Vec::new();
        let mut bubbles = Vec::new();
        let mut seaweed_x = Vec::new();
        if show_tank {
            for i in 0..8usize {
                let dir = if i % 2 == 0 { 1.0 } else { -1.0 };
                let sx = canvas.left as f64 + rng.random() * canvas.width.max(1) as f64;
                let by = canvas.bottom as f64 + 3.0 + rng.random() * (canvas.height.max(6) - 5) as f64;
                let spd = (7.0 + rng.random() * 7.0) * dir;
                fish.push(Fish {
                    start_x: sx,
                    base_y: by,
                    speed: spd,
                    bob_phase: rng.random() * 2.0 * PI,
                    rgb: fish_colors[i % fish_colors.len()],
                });
            }
            for _ in 0..18 {
                bubbles.push(Bubble {
                    x: canvas.left as f64 + 2.0 + rng.random() * (canvas.width.max(5) - 4) as f64,
                    base_y: canvas.bottom as f64 + rng.random() * canvas.height.max(1) as f64,
                    speed: 2.5 + rng.random() * 3.0,
                    phase: rng.random() * 2.0 * PI,
                });
            }
            let num_kelp = (canvas.width / 10).clamp(4, 12);
            for k in 0..num_kelp {
                let kx = canvas.left + 3 + (k * (canvas.width - 6)) / num_kelp.max(1);
                let kh = 3 + ((rng.random() * 4.0) as i64);
                seaweed_x.push((kx, kh));
            }
        }

        // School of fish swimming from left & right in fluid S-curves into the logo coordinates!
        let mut swimmers = Vec::with_capacity(n);
        let min_y = (canvas.bottom as f64 + 2.0).min(canvas.top as f64);
        let max_y = (canvas.top as f64 - 1.0).max(min_y);
        for (i, &home) in coords.iter().enumerate() {
            let from_left = i % 2 == 0;
            let sx = if show_tank {
                if from_left {
                    canvas.left as f64 - 4.0 - rng.random() * 14.0
                } else {
                    canvas.right as f64 + 4.0 + rng.random() * 14.0
                }
            } else if from_left {
                canvas.left as f64
            } else {
                canvas.right as f64
            };
            let sy = if show_tank {
                (home.row as f64 + (rng.random() - 0.5) * 8.0).clamp(min_y, max_y)
            } else {
                home.row as f64
            };
            let (swim_start, swim_dur) = if show_tank {
                (0.85 + rng.random() * 1.45, 1.65 + rng.random() * 0.55)
            } else {
                (if i == 0 { 0.0 } else { rng.random() * 0.35 }, 0.75)
            };
            swimmers.push(SchoolSwimmer {
                start_x: sx,
                start_y: sy,
                swim_start,
                swim_dur,
                phase: rng.random() * 2.0 * PI,
                rgb: fish_colors[i % fish_colors.len()],
            });
        }

        let pool_len = if show_tank { 640 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(56, 189, 248),
            visible: false,
        };

        AquariumPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            swimmers,
            fish,
            bubbles,
            seaweed_x,
            show_tank,
            fps,
            dissolve_sec,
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

    pub fn step(&mut self) -> Option<AquariumFrame> {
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
        // 1. Shimmering School of Fish Swims Into Exact Logo Formation!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            let morph_u = if t > self.dissolve_sec {
                ((t - self.dissolve_sec) / (self.lock_sec - self.dissolve_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };

            for (idx, &home) in self.coords.iter().enumerate() {
                let sw = self.swimmers[idx];
                if t < sw.swim_start {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let u = ((t - sw.swim_start) / sw.swim_dur).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - u).powf(2.6);
                let wiggle = if self.show_tank || self.canvas.height > 3 {
                    (1.0 - ease) * (t * 7.5 + sw.phase).sin() * 2.2
                } else {
                    0.0
                };
                let px = sw.start_x + (home.column as f64 - sw.start_x) * ease;
                let py = (sw.start_y + (home.row as f64 - sw.start_y) * ease + wiggle)
                    .clamp(self.canvas.bottom as f64, self.canvas.top as f64);
                let coord = Coord::new(px.round() as i64, py.round() as i64);
                if !self.canvas.coord_is_in_canvas(coord) {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                // While swimming, appear as glistening darting mini-fish, then dissolve into crisp logo!
                let sym_ov = if u < 0.92 {
                    Some(if sw.start_x < home.column as f64 { ">" } else { "<" })
                } else {
                    None
                };
                let blend = (u * 0.4 + morph_u * 0.6).clamp(0.0, 1.0);
                let col_c = rgb_color(lerp_rgb(sw.rgb, self.final_rgb[idx], blend));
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
        // 2. Cozy Aquarium Tank: Surface Ripples, Sand, Seaweed, Bubbles & Fish!
        // ------------------------------------------------------------------
        if self.show_tank && t < self.lock_sec {
            let fade = if t > self.dissolve_sec {
                1.0 - ((t - self.dissolve_sec) / (self.lock_sec - self.dissolve_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Shimmering turquoise water surface at canvas.top
            for col in self.canvas.left..=self.canvas.right {
                let wave = ((col as f64 * 0.35 - t * 3.8).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                let sym = if wave > 0.65 { "≈" } else { "~" };
                let c = lerp_rgb([16, 134, 186], [132, 240, 255], wave);
                fx_map.insert(Coord::new(col, self.canvas.top), (sym, scale_rgb(c, fade)));
            }

            // Warm sandy seabed along canvas.bottom
            for col in self.canvas.left..=self.canvas.right {
                let sc = if col % 3 == 0 { [196, 156, 88] } else { [158, 122, 64] };
                fx_map.insert(Coord::new(col, self.canvas.bottom), ("▓", scale_rgb(sc, fade)));
            }

            // Gently swaying green seaweed stalks!
            for &(kx, kh) in &self.seaweed_x {
                for dy in 1..=kh {
                    let sway = ((t * 2.6 + kx as f64 * 0.4 + dy as f64 * 0.7).sin() * 0.8).round() as i64;
                    let c = Coord::new(kx + sway, self.canvas.bottom + dy);
                    if self.canvas.coord_is_in_canvas(c) {
                        let sym = if sway >= 0 { ")" } else { "(" };
                        let gc = if dy == kh { [74, 222, 128] } else { [22, 163, 74] };
                        fx_map.insert(c, (sym, scale_rgb(gc, fade)));
                    }
                }
            }

            // Rising translucent bubbles!
            let h_f = (self.canvas.height - 2).max(1) as f64;
            for b in &self.bubbles {
                let raw_y = b.base_y + t * b.speed;
                let y = self.canvas.bottom + 1 + ((raw_y - self.canvas.bottom as f64).rem_euclid(h_f)).round() as i64;
                let x = (b.x + (t * 2.8 + b.phase).sin() * 0.9).round() as i64;
                let c = Coord::new(x, y);
                if self.canvas.coord_is_in_canvas(c) && y < self.canvas.top {
                    let sym = if (y as usize) % 3 == 0 { "O" } else { "o" };
                    fx_map.insert(c, (sym, scale_rgb([168, 238, 255], fade * 0.85)));
                }
            }

            // Colorful swimming tropical pixel fish (`><((>` / `<))><`)!
            let w_span = (self.canvas.width + 12) as f64;
            for fi in &self.fish {
                let raw_x = (fi.start_x - self.canvas.left as f64 + t * fi.speed).rem_euclid(w_span);
                let fx = self.canvas.left - 6 + raw_x.round() as i64;
                let fy = (fi.base_y + (t * 2.4 + fi.bob_phase).sin() * 1.1).round() as i64;
                let sprite: [&str; 5] = if fi.speed >= 0.0 {
                    [">", "<", "(", "(", ">"]
                } else {
                    ["<", ")", ")", ">", "<"]
                };
                for (dx, &sym) in sprite.iter().enumerate() {
                    let c = Coord::new(fx + dx as i64, fy);
                    if self.canvas.coord_is_in_canvas(c) && fy > self.canvas.bottom && fy < self.canvas.top {
                        let col = if dx == 2 {
                            lerp_rgb(fi.rgb, [255, 255, 255], 0.45)
                        } else {
                            fi.rgb
                        };
                        fx_map.insert(c, (sym, scale_rgb(col, fade)));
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

        Some(AquariumFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Aquarium {
    config: AquariumConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<AquariumPlan>,
}

impl Aquarium {
    pub fn new(config: AquariumConfig) -> Self {
        Aquarium {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Aquarium {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Aquarium {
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
        let plan = AquariumPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
