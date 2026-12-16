//! DNA effect: a rotating 3D-shaded double helix with cyan and magenta
//! sugar-phosphate backbones and colorful base-pair rungs unwinds and
//! transcribes smoothly into the logo.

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
pub struct DnaConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#00e5ff", "#38bdf8", "#c084fc", "#ff3b9a"],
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

pub(crate) struct DnaFrame {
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

pub(crate) struct DnaPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_reveal: Vec<f64>,
    motes: Vec<(Coord, f64, usize)>,
    show_helix: bool,
    fps: f64,
    unwind_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl DnaPlan {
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

        let show_helix = canvas.height >= 10 && canvas.width >= 24;
        let (unwind_start_sec, lock_sec, total_sec) = if show_helix {
            (3.20, 5.45, 6.75)
        } else {
            (0.0, 1.55, 2.75)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let text_w = (canvas.text_right - canvas.text_left).max(1) as f64;
        let mut char_reveal = Vec::with_capacity(n);
        for &home in coords {
            let frac = ((home.column - canvas.text_left) as f64 / text_w).clamp(0.0, 1.0);
            let rev = if show_helix {
                unwind_start_sec + frac * 1.45 + (rng.random() - 0.5) * 0.08
            } else {
                frac * 0.85
            };
            char_reveal.push(rev);
        }

        let mut motes = Vec::new();
        if show_helix {
            for i in 0..34usize {
                let x = canvas.left + (rng.random() * canvas.width.max(1) as f64).floor() as i64;
                let y = canvas.bottom + (rng.random() * canvas.height.max(1) as f64).floor() as i64;
                motes.push((Coord::new(x, y), rng.random() * 2.0 * PI, i % 4));
            }
        }

        let pool_len = if show_helix { 1400 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(0, 229, 255),
            visible: false,
        };

        DnaPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            char_reveal,
            motes,
            show_helix,
            fps,
            unwind_start_sec,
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

    pub fn step(&mut self) -> Option<DnaFrame> {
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
        let mut fx_map: HashMap<Coord, (f64, &'static str, [u8; 3])> = HashMap::new();

        // Helper: insert with z-buffer depth comparison (larger z is closer to viewer)
        let put_z = |map: &mut HashMap<Coord, (f64, &'static str, [u8; 3])>,
                     canvas: &Canvas,
                     x: i64,
                     y: i64,
                     z: f64,
                     sym: &'static str,
                     rgb: [u8; 3]| {
            let c = Coord::new(x, y);
            if !canvas.coord_is_in_canvas(c) {
                return;
            }
            match map.get(&c) {
                Some(&(old_z, _, _)) if old_z > z => {}
                _ => {
                    map.insert(c, (z, sym, rgb));
                }
            }
        };

        // ------------------------------------------------------------------
        // 1. Rotating 3D Double Helix with Base-Pair Rungs & Bio-Motes
        // ------------------------------------------------------------------
        if self.show_helix && t < self.lock_sec {
            let global_fade = if t > 4.65 {
                1.0 - ((t - 4.65) / (self.lock_sec - 4.65).max(0.05)).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let cx = self.canvas.center.column as f64;
            let cy = self.canvas.center.row as f64;

            // Subtle ambient floating bio-luminescent motes in the background
            let mote_cols: [[u8; 3]; 4] = [
                [0, 229, 255],
                [255, 59, 154],
                [74, 222, 128],
                [250, 204, 21],
            ];
            for &(mc, ph, ci) in &self.motes {
                let tw = (0.25 + 0.75 * ((t * 2.8 + ph).sin() * 0.5 + 0.5)) * global_fade;
                let dy = ((t * 1.4 + ph).sin() * 1.2).round() as i64;
                put_z(
                    &mut fx_map,
                    &self.canvas,
                    mc.column,
                    mc.row + dy,
                    -2.0,
                    if tw > 0.68 { "+" } else { "'" },
                    scale_rgb(mote_cols[ci], tw * 0.45),
                );
            }

            // Helix geometry spanning comfortably across the logo width
            let half_w = ((self.canvas.text_right - self.canvas.text_left) / 2 + 12)
                .clamp(12, (self.canvas.width / 2 - 2).max(12));
            let x_min = (self.canvas.center.column - half_w).max(self.canvas.left + 1);
            let x_max = (self.canvas.center.column + half_w).min(self.canvas.right - 1);
            let span_x = (x_max - x_min).max(1) as f64;

            let base_amp = ((self.canvas.height as f64) * 0.28).clamp(3.2, 8.5);
            let phase_speed = 3.1;
            let freq = 2.0 * PI / 26.0;

            // Transcription unzip wave sweeps from left to right starting at unwind_start_sec
            let wave_x = if t < self.unwind_start_sec {
                x_min as f64 - 20.0
            } else {
                let u = ((t - self.unwind_start_sec) / 1.75).clamp(0.0, 1.35);
                x_min as f64 - 4.0 + u * (span_x + 14.0)
            };

            let rung_pairs: [([u8; 3], [u8; 3], &'static str, &'static str); 4] = [
                ([250, 204, 21], [74, 222, 128], "A", "T"),
                ([74, 222, 128], [250, 204, 21], "T", "A"),
                ([56, 189, 248], [251, 146, 60], "C", "G"),
                ([251, 146, 60], [56, 189, 248], "G", "C"),
            ];

            for x in x_min..=x_max {
                let xf = x as f64;
                // Local unzip progress: 0 before wave passes, ramps to 1 behind wave
                let unzip = ((wave_x - xf) / 14.0).clamp(0.0, 1.0);
                let col_fade = (1.0 - unzip * 0.92) * global_fade;
                if col_fade <= 0.04 {
                    continue;
                }

                // Slight vertical breathing + unzipping spread outward
                let amp = base_amp * (1.0 + unzip * 0.55);
                let theta = (xf - cx) * freq - t * phase_speed;

                let y1_f = cy + theta.sin() * amp;
                let z1 = theta.cos(); // +1 in front, -1 in back

                let y2_f = cy + (theta + PI).sin() * amp;
                let z2 = (theta + PI).cos();

                let y1 = y1_f.round() as i64;
                let y2 = y2_f.round() as i64;

                // Draw base-pair rungs every 4 columns when strands are still paired
                if (x - x_min) % 4 == 0 && unzip < 0.55 {
                    let pair_idx = (((x - x_min) / 4) as usize) % rung_pairs.len();
                    let (col_a, col_b, lbl_a, lbl_b) = rung_pairs[pair_idx];
                    let rung_fade = (1.0 - unzip / 0.55) * col_fade;
                    let lo = y1.min(y2);
                    let hi = y1.max(y2);
                    let mid = (y1 + y2) / 2;
                    let depth_rung = (z1.abs().max(z2.abs()) * 0.4 + 0.55) * rung_fade;

                    for ry in (lo + 1)..hi {
                        let frac_y = if hi > lo {
                            (ry - lo) as f64 / (hi - lo) as f64
                        } else {
                            0.5
                        };
                        let near_s1 = (ry - y1).abs() <= (ry - y2).abs();
                        let col = if near_s1 { col_a } else { col_b };
                        let sym = if ry == mid {
                            "┼"
                        } else if (ry - y1).abs() == 1 {
                            lbl_a
                        } else if (ry - y2).abs() == 1 {
                            lbl_b
                        } else {
                            "│"
                        };
                        let z_r = z1 * (1.0 - frac_y) + z2 * frac_y - 0.15;
                        put_z(
                            &mut fx_map,
                            &self.canvas,
                            x,
                            ry,
                            z_r,
                            sym,
                            scale_rgb(col, depth_rung),
                        );
                    }
                }

                // Draw Strand 1 (Electric Cyan) with 3D depth shading and thickness
                let shade1 = (0.35 + 0.65 * (z1 * 0.5 + 0.5)) * col_fade;
                let sym1 = if z1 > 0.45 {
                    "█"
                } else if z1 > -0.10 {
                    "▓"
                } else if z1 > -0.55 {
                    "▒"
                } else {
                    "░"
                };
                let c1 = lerp_rgb([0, 140, 210], [180, 250, 255], (z1 * 0.5 + 0.5).clamp(0.0, 1.0));
                put_z(&mut fx_map, &self.canvas, x, y1, z1, sym1, scale_rgb(c1, shade1));
                if z1 > 0.15 {
                    put_z(
                        &mut fx_map,
                        &self.canvas,
                        x,
                        y1 + 1,
                        z1 - 0.05,
                        "▄",
                        scale_rgb([0, 229, 255], shade1 * 0.8),
                    );
                }

                // Draw Strand 2 (Hot Magenta) with 3D depth shading and thickness
                let shade2 = (0.35 + 0.65 * (z2 * 0.5 + 0.5)) * col_fade;
                let sym2 = if z2 > 0.45 {
                    "█"
                } else if z2 > -0.10 {
                    "▓"
                } else if z2 > -0.55 {
                    "▒"
                } else {
                    "░"
                };
                let c2 = lerp_rgb([180, 24, 110], [255, 190, 232], (z2 * 0.5 + 0.5).clamp(0.0, 1.0));
                put_z(&mut fx_map, &self.canvas, x, y2, z2, sym2, scale_rgb(c2, shade2));
                if z2 > 0.15 {
                    put_z(
                        &mut fx_map,
                        &self.canvas,
                        x,
                        y2 + 1,
                        z2 - 0.05,
                        "▄",
                        scale_rgb([255, 59, 154], shade2 * 0.8),
                    );
                }

                // Bright shimmering polymerase spark right on the unzip wave front!
                if t >= self.unwind_start_sec && (xf - wave_x).abs() < 2.2 {
                    let spark_f = (1.0 - (xf - wave_x).abs() / 2.2) * global_fade;
                    put_z(
                        &mut fx_map,
                        &self.canvas,
                        x,
                        cy.round() as i64,
                        2.0,
                        "◆",
                        scale_rgb([255, 255, 230], spark_f),
                    );
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Transcribed Logo Letters Illuminate Behind the Unwind Wave
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            for (idx, _) in self.coords.iter().enumerate() {
                let rev = self.char_reveal[idx];
                if t < rev {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let u = ((t - rev) / 0.72).clamp(0.0, 1.0);
                let bio_flash = if idx % 2 == 0 {
                    [160, 252, 255]
                } else {
                    [255, 175, 232]
                };
                let rgb = lerp_rgb(bio_flash, self.final_rgb[idx], u);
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

        let mut sorted: Vec<(Coord, (&'static str, [u8; 3]))> = fx_map
            .into_iter()
            .map(|(c, (_, sym, rgb))| (c, (sym, rgb)))
            .collect();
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

        Some(DnaFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Dna {
    config: DnaConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<DnaPlan>,
}

impl Dna {
    pub fn new(config: DnaConfig) -> Self {
        Dna {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Dna {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Dna {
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
        let plan = DnaPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
