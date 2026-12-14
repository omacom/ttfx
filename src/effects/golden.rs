//! Golden effect: forges the logo in molten 24K gold with 3D beveled metallic
//! shading, sweeping diagonal specular light ribbons, twinkling luxury star
//! glints, and drifting golden dust motes.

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
pub struct GoldenConfig {
    /// Colors for the resting golden logo gradient (ignored when existing-color-handling=dynamic).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#9e690c", "#e5a91a", "#ffd700", "#fff0a0", "#d49b1a"],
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

pub(crate) struct GoldenFrame {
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
        [255, 215, 0]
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

/// Sample a continuous metallic 24K gold ramp from 0.0 (deep burnished bronze) to 1.0 (white-gold specular).
fn gold_ramp(v: f64) -> [u8; 3] {
    let v = v.clamp(0.0, 1.0);
    let stops: [(f64, [u8; 3]); 6] = [
        (0.00, [72, 42, 4]),      // deep burnished bronze
        (0.24, [152, 100, 12]),   // antique gold
        (0.50, [224, 168, 28]),   // rich 24K gold
        (0.74, [255, 218, 68]),   // bright sunlit gold
        (0.90, [255, 244, 174]),  // champagne highlight
        (1.00, [255, 254, 244]),  // dazzling white-gold glint
    ];
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if v <= t1 {
            let local = (v - t0) / (t1 - t0).max(1e-6);
            return lerp_rgb(c0, c1, local);
        }
    }
    stops[5].1
}

#[derive(Clone, Copy)]
struct GlintStar {
    coord: Coord,
    period_sec: f64,
    phase_sec: f64,
    has_cross: bool,
}

#[derive(Clone, Copy)]
struct GoldMote {
    base_x: f64,
    base_y: f64,
    rise_speed: f64,
    sway_amp: f64,
    phase: f64,
    bright: bool,
}

pub(crate) struct GoldenPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    coord_set: HashSet<Coord>,
    /// Precomputed 3D beveled metallic luminance (0.0..1.0) per input char.
    base_metal: Vec<f64>,
    /// Normalized diagonal reveal position (0.0..1.0) per input char.
    diag_pos: Vec<f64>,
    final_rgb: Vec<[u8; 3]>,
    dynamic_mode: bool,
    glints: Vec<GlintStar>,
    motes: Vec<GoldMote>,
    fps: f64,
    forge_sec: f64,
    shimmer_end_sec: f64,
    settle_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl GoldenPlan {
    pub fn build(
        canvas: &Canvas,
        coords: &[Coord],
        final_colors: &[ColorPair],
        dynamic_mode: bool,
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
                    .unwrap_or([255, 215, 0])
            })
            .collect();

        let coord_set: HashSet<Coord> = coords.iter().copied().collect();
        let text_w = (canvas.text_right - canvas.text_left).max(1) as f64;
        let text_h = (canvas.text_top - canvas.text_bottom).max(1) as f64;

        let mut base_metal = Vec::with_capacity(n);
        let mut diag_pos = Vec::with_capacity(n);
        let mut glint_candidates = Vec::new();

        for &c in coords {
            let xn = (c.column - canvas.text_left) as f64 / text_w;
            let yn = (c.row - canvas.text_bottom) as f64 / text_h;

            let open_top = !coord_set.contains(&Coord::new(c.column, c.row + 1));
            let open_bot = !coord_set.contains(&Coord::new(c.column, c.row - 1));
            let open_left = !coord_set.contains(&Coord::new(c.column - 1, c.row));
            let open_right = !coord_set.contains(&Coord::new(c.column + 1, c.row));

            // 3D chiseled metallic gold bevel lighting (lit from upper-left)!
            let mut lum = 0.34 + 0.30 * yn + 0.08 * (1.0 - (xn - 0.5).abs() * 1.4).max(0.0);
            if open_top {
                lum += 0.22;
            }
            if open_left {
                lum += 0.11;
            }
            if open_bot {
                lum -= 0.20;
            }
            if open_right {
                lum -= 0.08;
            }
            // Subtle horizontal brushed-gold grain
            lum += if c.row % 2 == 0 { 0.03 } else { -0.02 };
            base_metal.push(lum.clamp(0.08, 0.88));

            // Diagonal sweep coordinate (left-bottom -> right-top) for molten forging
            diag_pos.push((xn * 0.78 + (1.0 - yn) * 0.22).clamp(0.0, 1.0));

            // Candidate positions right above top edges for twinkling 4-point star glints
            // (strictly outside `coord_set` so input letters are never overwritten).
            if open_top {
                let above = Coord::new(c.column, c.row + 1);
                if canvas.coord_is_in_canvas(above) && !coord_set.contains(&above) {
                    glint_candidates.push(above);
                }
            }
        }

        // Select well-spaced luxury star glints around the logo perimeter.
        let mut glints = Vec::new();
        let mut used_glint: Vec<Coord> = Vec::new();
        let target_glints = (glint_candidates.len() / 6).clamp(0, 18);
        if !glint_candidates.is_empty() && target_glints > 0 {
            let step = (glint_candidates.len() / target_glints).max(1);
            for i in (0..glint_candidates.len()).step_by(step) {
                let cand = glint_candidates[i];
                let too_close = used_glint.iter().any(|u| {
                    (u.column - cand.column).abs() <= 4 && (u.row - cand.row).abs() <= 2
                });
                if too_close {
                    continue;
                }
                used_glint.push(cand);
                let period_sec = 1.15 + rng.random() * 0.95;
                let phase_sec = rng.random() * period_sec;
                let has_cross = canvas.height >= 8 && (used_glint.len() % 2 == 0);
                glints.push(GlintStar {
                    coord: cand,
                    period_sec,
                    phase_sec,
                    has_cross,
                });
                if glints.len() >= target_glints {
                    break;
                }
            }
        }

        // Ambient rising golden dust motes around the logo (only when canvas has ambient space).
        let mut motes = Vec::new();
        let has_ambient_room = canvas.height >= 6 && canvas.width >= 16;
        if has_ambient_room {
            let mote_count = ((canvas.width * canvas.height) as usize / 70).clamp(14, 48);
            for _ in 0..mote_count {
                let base_x = canvas.left as f64 + rng.random() * (canvas.width.max(1) as f64);
                let base_y = canvas.bottom as f64 + rng.random() * (canvas.height.max(1) as f64);
                let rise_speed = 1.4 + rng.random() * 2.2;
                let sway_amp = 0.6 + rng.random() * 1.4;
                let phase = rng.random() * 2.0 * PI;
                let bright = rng.random() > 0.45;
                motes.push(GoldMote {
                    base_x,
                    base_y,
                    rise_speed,
                    sway_amp,
                    phase,
                    bright,
                });
            }
        }

        // Timeline (~6.4 seconds):
        //   0.00s .. 1.65s: molten liquid gold forging wave reveals beveled 24K letters
        //   1.65s .. 5.25s: animated sweeping specular ribbons, metallic luster, twinkling star glints & gold dust
        //   5.25s .. 6.40s: graceful settle into gleaming solid gold (or restores dynamic input colors)
        let forge_sec = 1.65;
        let shimmer_end_sec = 5.25;
        let settle_sec = 5.85;
        let total_sec = 6.45;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        // Pool capacity: star glints (up to 5 cells each) + motes + molten forging sparks.
        let pool_len = (glints.len() * 5 + motes.len() + 36).min(320);

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 224, 120),
            visible: false,
        };

        GoldenPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            coord_set,
            base_metal,
            diag_pos,
            final_rgb,
            dynamic_mode,
            glints,
            motes,
            fps,
            forge_sec,
            shimmer_end_sec,
            settle_sec,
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

    pub fn step(&mut self) -> Option<GoldenFrame> {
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
        let mut overlay_map: HashMap<Coord, (&'static str, [u8; 3])> = HashMap::new();

        let text_w = (self.canvas.text_right - self.canvas.text_left + 1).max(1) as f64;
        let text_h = (self.canvas.text_top - self.canvas.text_bottom + 1).max(1) as f64;

        // Two diagonal mirror-polish specular sheen beams sweeping cleanly across the emblem!
        let beam_period = 1.95;
        let beam_phase = ((t - 1.05).max(0.0) % beam_period) / beam_period;
        let beam_pos = -0.35 + beam_phase * 1.70; // sweeps from -0.35 to +1.35 across diag_pos

        // Settle blend toward final frame
        let settle_u = if t > self.shimmer_end_sec {
            ((t - self.shimmer_end_sec) / (self.settle_sec - self.shimmer_end_sec).max(0.05))
                .clamp(0.0, 1.0)
        } else {
            0.0
        };
        let ambient_fade = 1.0 - settle_u;

        // ------------------------------------------------------------------
        // 1. Update every logo character with molten forging + 3D 24K gold sheen
        // ------------------------------------------------------------------
        if t >= self.settle_sec {
            for idx in 0..self.coords.len() {
                if self.dynamic_mode {
                    let target = Some(None);
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::RestoreFinal(idx));
                    }
                } else {
                    // Rest in lush gleaming 24K beveled gold!
                    let lum = (self.base_metal[idx] + 0.06).clamp(0.10, 0.94);
                    let rest_rgb = lerp_rgb(gold_ramp(lum), self.final_rgb[idx], 0.28);
                    let c = rgb_color(rest_rgb);
                    let target = Some(Some(c));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::ShowColor(idx, c));
                    }
                }
            }
        } else {
            let forge_front = (t / self.forge_sec.max(0.05)).clamp(0.0, 1.15);

            for (idx, &coord) in self.coords.iter().enumerate() {
                let dp = self.diag_pos[idx];
                if forge_front < dp {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }

                // Molten white-gold flash right behind the forging wave!
                let forge_age = (forge_front - dp).clamp(0.0, 1.0);
                let molten_heat = (1.0 - (forge_age / 0.24).min(1.0)).powi(2);

                let xn = (coord.column - self.canvas.text_left) as f64 / text_w;
                let yn = (coord.row - self.canvas.text_bottom) as f64 / text_h;

                // Continuous brushed-gold satin shimmer
                let satin = 0.09 * (xn * 9.0 - yn * 3.5 - t * 3.2).sin()
                    + 0.05 * (xn * 15.0 + yn * 5.0 + t * 2.1).cos();

                // Sharp sweeping diagonal mirror-polish specular beam
                let diag_coord = xn * 0.80 + yn * 0.20;
                let dist_beam = (diag_coord - beam_pos).abs();
                let spec_beam = if t > 1.05 {
                    ((-dist_beam * dist_beam) / 0.0045).exp() * 0.44 * ambient_fade
                } else {
                    0.0
                };
                // Secondary softer wide champagne reflection trailing the beam
                let trail_dist = (diag_coord - (beam_pos - 0.14)).abs();
                let spec_trail = if t > 1.05 {
                    ((-trail_dist * trail_dist) / 0.018).exp() * 0.16 * ambient_fade
                } else {
                    0.0
                };

                let lum = (self.base_metal[idx]
                    + satin * ambient_fade
                    + spec_beam
                    + spec_trail
                    + molten_heat * 0.58)
                    .clamp(0.04, 1.0);
                let mut rgb = gold_ramp(lum);

                // Gently blend into final colors during settle
                if settle_u > 0.0 {
                    let target_rgb = if self.dynamic_mode {
                        self.final_rgb[idx]
                    } else {
                        lerp_rgb(
                            gold_ramp((self.base_metal[idx] + 0.06).clamp(0.10, 0.94)),
                            self.final_rgb[idx],
                            0.28,
                        )
                    };
                    rgb = lerp_rgb(rgb, target_rgb, settle_u);
                }

                let c = rgb_color(rgb);
                let target = Some(Some(c));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::ShowColor(idx, c));
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Luxury twinkling star glints & drifting golden dust motes
        //    (never overwrite any input logo character!)
        // ------------------------------------------------------------------
        if ambient_fade > 0.02 && self.pool_len > 0 {
            let mut put_fx = |coord: Coord, sym: &'static str, rgb: [u8; 3]| {
                if self.canvas.coord_is_in_canvas(coord) && !self.coord_set.contains(&coord) {
                    overlay_map.insert(coord, (sym, rgb));
                }
            };

            // 2a. Ambient rising golden dust motes
            let intro_alpha = (t / 0.75).clamp(0.0, 1.0);
            let h_f = self.canvas.height.max(1) as f64;
            for (mi, mote) in self.motes.iter().enumerate() {
                let raw_y = mote.base_y + t * mote.rise_speed;
                let wrapped_y = self.canvas.bottom as f64
                    + (raw_y - self.canvas.bottom as f64).rem_euclid(h_f);
                let cur_x = mote.base_x + (t * 1.8 + mote.phase).sin() * mote.sway_amp;
                let twinkle = ((t * 4.2 + mote.phase * 2.0).sin() * 0.5 + 0.5).powf(1.6);
                let alpha = twinkle * intro_alpha * ambient_fade;
                if alpha < 0.20 {
                    continue;
                }
                let base_c = if mote.bright {
                    [255, 232, 132]
                } else {
                    [224, 170, 38]
                };
                let sym = if alpha > 0.72 {
                    "*"
                } else if alpha > 0.48 {
                    "+"
                } else if mi % 2 == 0 {
                    "'"
                } else {
                    "◇"
                };
                put_fx(
                    Coord::new(cur_x.round() as i64, wrapped_y.round() as i64),
                    sym,
                    scale_rgb(base_c, alpha),
                );
            }

            // 2b. Twinkling 4-point luxury star glints perched along letter highlights!
            let forge_front = (t / self.forge_sec.max(0.05)).clamp(0.0, 1.2);
            for glint in &self.glints {
                let g_xn = (glint.coord.column - self.canvas.text_left) as f64 / text_w;
                if forge_front < g_xn * 0.85 {
                    continue;
                }
                let cyc = ((t + glint.phase_sec) % glint.period_sec) / glint.period_sec;
                // Crisp sparkle burst occupying ~42% of each cycle
                if cyc > 0.42 {
                    continue;
                }
                let pulse = (cyc / 0.42 * PI).sin();
                let strength = pulse * ambient_fade;
                if strength < 0.15 {
                    continue;
                }
                let core_rgb = lerp_rgb([255, 212, 72], [255, 255, 246], strength);
                let core_sym = if strength > 0.78 {
                    "◆"
                } else if strength > 0.46 {
                    "*"
                } else {
                    "+"
                };
                put_fx(glint.coord, core_sym, scale_rgb(core_rgb, (strength + 0.25).min(1.0)));

                // Radiating 4-point cross flares at peak sparkle intensity!
                if glint.has_cross && strength > 0.62 {
                    let ray_rgb = scale_rgb([255, 238, 152], (strength - 0.35) * 1.4);
                    put_fx(Coord::new(glint.coord.column - 1, glint.coord.row), "-", ray_rgb);
                    put_fx(Coord::new(glint.coord.column + 1, glint.coord.row), "-", ray_rgb);
                    put_fx(Coord::new(glint.coord.column, glint.coord.row + 1), "|", ray_rgb);
                }
            }
        }

        let mut sorted_fx: Vec<(Coord, (&'static str, [u8; 3]))> = overlay_map.into_iter().collect();
        sorted_fx.sort_by_key(|&(c, _)| (c.row, c.column));
        for (i, (coord, (sym, rgb))) in sorted_fx.into_iter().take(self.pool_len).enumerate() {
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

        Some(GoldenFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Golden {
    config: GoldenConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<GoldenPlan>,
}

impl Golden {
    pub fn new(config: GoldenConfig) -> Self {
        Golden {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Golden {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Golden {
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
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = GoldenPlan::build(
            &canvas,
            &coords,
            &final_colors,
            dynamic,
            frame_rate,
            &mut ctx.rng,
        );

        self.overlay_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.overlay_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let gf = self.plan.as_mut()?.step()?;

        for act in gf.text_actions {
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

        for (i, cell) in gf.overlay_updates {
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
