//! Neon sign effect: splits the text into individual neon glass tubes that
//! buzz to life on cold startup and flicker randomly like a real electric sign.

use std::collections::{HashMap, VecDeque};

use clap::Args;

use crate::cli::parse_color;
use crate::effects::common::{
    parse_gradient_direction, parse_gradient_steps, parse_positive_float,
};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::character::CharId;
use crate::engine::ctx::{EffectHooks, EngineCtx};
use crate::engine::effect::Effect;
use crate::engine::error::EngineError;
use crate::engine::events::EffectCallback;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair, Gradient, GradientDirection};
use crate::utils::rng::Rng;

const MAX_NEON_DURATION_SECS: f64 = 3600.0;
const MAX_NEON_FRAMES: usize = 360_000;

fn parse_neon_duration(s: &str) -> Result<f64, String> {
    let v = parse_positive_float(s)?;
    if v <= MAX_NEON_DURATION_SECS {
        Ok(v)
    } else {
        Err(format!(
            "{v} is not a valid duration. Must be a finite float in (0, {MAX_NEON_DURATION_SECS}]."
        ))
    }
}

#[derive(Args, Debug, Clone)]
pub struct NeonConfig {
    /// Unlit dark glass color shown when a neon tube flickers off.
    #[arg(long = "off-color", default_value = "1B202C", value_parser = parse_color)]
    pub off_color: Color,

    /// Flicker frequency multiplier (higher = more frequent tube flickers).
    #[arg(long = "flicker-intensity", default_value_t = 1.0, value_parser = parse_positive_float)]
    pub flicker_intensity: f64,

    /// Total duration of the neon sign cycle in seconds.
    #[arg(long = "duration", default_value_t = 7.5, value_parser = parse_neon_duration)]
    pub duration: f64,

    /// Space separated, unquoted, list of neon tube colors across the sign.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        value_parser = parse_color,
        default_values = ["FF2A85", "B026FF", "00F5FF"]
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps to use.
    #[arg(
        long = "final-gradient-steps",
        num_args = 1..,
        value_parser = parse_gradient_steps,
        default_values = ["12"]
    )]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the neon sign color gradient.
    #[arg(
        long = "final-gradient-direction",
        default_value = "horizontal",
        value_parser = parse_gradient_direction
    )]
    pub final_gradient_direction: GradientDirection,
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
        [
            byte(hex[0], hex[1]),
            byte(hex[2], hex[3]),
            byte(hex[4], hex[5]),
        ]
    } else {
        [0, 245, 255]
    }
}

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        ((x as f64) + ((y as f64) - (x as f64)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color::from_rgb(mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]))
}

/// Apply tube brightness `b`:
/// - `0.0`: unlit dark glass (`off_rgb`)
/// - `0.0..1.0`: dim sputter between `off_rgb` and `lit_rgb`
/// - `1.0..1.35`: hot white-core ignition arc spike between `lit_rgb` and white
fn shade_tube(off_rgb: [u8; 3], lit_rgb: [u8; 3], brightness: f64) -> Color {
    if brightness <= 0.0 {
        Color::from_rgb(off_rgb[0], off_rgb[1], off_rgb[2])
    } else if brightness <= 1.0 {
        lerp_rgb(off_rgb, lit_rgb, brightness)
    } else {
        let over = ((brightness - 1.0) / 0.35).clamp(0.0, 1.0);
        lerp_rgb(lit_rgb, [255, 255, 255], over * 0.85)
    }
}

/// Segment input characters into individual neon tubes (connected letters;
/// wide single components are subdivided into vertical tube sections).
fn build_tubes(coords: &[Coord]) -> Vec<Vec<usize>> {
    let n = coords.len();
    if n == 0 {
        return Vec::new();
    }
    let mut coord_to_idx: HashMap<Coord, usize> = HashMap::with_capacity(n);
    for (i, &c) in coords.iter().enumerate() {
        coord_to_idx.insert(c, i);
    }

    let mut visited = vec![false; n];
    let mut raw_components: Vec<Vec<usize>> = Vec::new();
    let mut queue = VecDeque::new();

    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut comp = Vec::new();
        while let Some(u) = queue.pop_front() {
            comp.push(u);
            let c = coords[u];
            for dc in -1..=1 {
                for dr in -1..=1 {
                    if dc == 0 && dr == 0 {
                        continue;
                    }
                    let nb = Coord::new(c.column + dc, c.row + dr);
                    if let Some(&v) = coord_to_idx.get(&nb) {
                        if !visited[v] {
                            visited[v] = true;
                            queue.push_back(v);
                        }
                    }
                }
            }
        }
        raw_components.push(comp);
    }

    let mut tubes: Vec<Vec<usize>> = Vec::new();
    let single_comp = raw_components.len() == 1;
    for comp in raw_components {
        let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
        let max_c = comp.iter().map(|&i| coords[i].column).max().unwrap_or(0);
        let width = max_c - min_c + 1;
        let split_threshold = if single_comp { 8 } else { 18 };
        if width > split_threshold {
            let chunk_w = (width / ((width / 8).clamp(2, 8))).max(3);
            let num_buckets = ((width + chunk_w - 1) / chunk_w) as usize;
            let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); num_buckets];
            for idx in comp {
                let b = ((coords[idx].column - min_c) / chunk_w) as usize;
                buckets[b.min(num_buckets - 1)].push(idx);
            }
            for bucket in buckets {
                if !bucket.is_empty() {
                    tubes.push(bucket);
                }
            }
        } else {
            tubes.push(comp);
        }
    }

    tubes.sort_by_key(|tube| tube.iter().map(|&i| coords[i].column).min().unwrap_or(0));
    tubes
}

struct TubeState {
    members: Vec<usize>,
    /// Precomputed per-frame brightness curve across the whole animation.
    brightness: Vec<f64>,
}

pub(crate) enum NeonUpdate {
    SetColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct NeonPlan {
    tubes: Vec<TubeState>,
    off_rgb: [u8; 3],
    final_rgb: Vec<[u8; 3]>,
    last_quantized: Vec<i32>,
    steady_start_frame: usize,
    total_frames: usize,
    frame: usize,
}

fn push_segment(curve: &mut [f64], start: usize, len: usize, val: f64) {
    let end = (start + len).min(curve.len());
    for slot in curve.iter_mut().take(end).skip(start) {
        *slot = val;
    }
}

impl NeonPlan {
    pub fn build(
        config: &NeonConfig,
        coords: &[Coord],
        final_colors: &[ColorPair],
        frame_rate: i64,
        rng: &mut Rng,
    ) -> Self {
        let fps = if frame_rate > 0 {
            frame_rate as f64
        } else {
            60.0
        };
        let raw_duration = if config.duration.is_finite() && config.duration > 0.0 {
            config.duration.min(MAX_NEON_DURATION_SECS)
        } else {
            7.5
        };
        let total_frames = ((raw_duration * fps).round() as usize).clamp(24, MAX_NEON_FRAMES);
        let startup_span = ((1.45 * fps).round() as usize)
            .min(total_frames / 3)
            .max(4);
        let steady_frames = ((1.05 * fps).round() as usize)
            .min(total_frames / 4)
            .max(2);
        let steady_start_frame = total_frames.saturating_sub(steady_frames);

        let tube_groups = build_tubes(coords);
        let num_tubes = tube_groups.len();

        // Pick randomized ignition order across tubes.
        let mut order: Vec<usize> = (0..num_tubes).collect();
        if num_tubes > 1 {
            rng.shuffle(&mut order);
        }
        let mut ignite_start = vec![0usize; num_tubes];
        for (rank, &tube_idx) in order.iter().enumerate() {
            let base = if num_tubes <= 1 {
                (0.12 * fps).round() as usize
            } else {
                ((0.10 * fps).round() as usize) + (rank * startup_span) / num_tubes
            };
            let jitter = rng.randint(0, ((0.12 * fps).round() as i64).max(1)) as usize;
            ignite_start[tube_idx] = (base + jitter).min(steady_start_frame.saturating_sub(4));
        }

        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let mut curves: Vec<Vec<f64>> = Vec::with_capacity(num_tubes);
        for t_idx in 0..num_tubes {
            let mut curve = vec![1.0f64; total_frames];
            let start = ignite_start[t_idx];

            // Dark unlit glass before ballast triggers.
            push_segment(&mut curve, 0, start, 0.0);

            // Authentic cold-start ballast buzz ignition sequence.
            let mut cur = start;
            let bursts = rng.randint(2, 4) as usize;
            for b in 0..bursts {
                let flash_len = unit(0.03 + rng.random() * 0.045);
                let flash_val = if b + 1 == bursts {
                    1.32
                } else {
                    0.45 + rng.random() * 0.75
                };
                push_segment(&mut curve, cur, flash_len, flash_val);
                cur += flash_len;

                let dark_len = unit(0.035 + rng.random() * 0.075);
                let dark_val = if rng.random() < 0.75 { 0.0 } else { 0.18 };
                push_segment(&mut curve, cur, dark_len, dark_val);
                cur += dark_len;
            }
            // Final arc strike flash settling into steady glow.
            let strike_len = unit(0.06);
            push_segment(&mut curve, cur, strike_len, 1.34);
            cur += strike_len;

            // Subtle electrical hum while lit.
            let phase = rng.random() * std::f64::consts::TAU;
            let freq = 7.0 + rng.random() * 5.0;
            for (f, val) in curve
                .iter_mut()
                .enumerate()
                .take(steady_start_frame)
                .skip(cur)
            {
                let hum = (f as f64 / fps * freq + phase).sin() * 0.04;
                *val = (1.0 + hum).clamp(0.92, 1.06);
            }

            curves.push(curve);
        }

        // Schedule random live neon flickers during the middle phase.
        if num_tubes > 0 {
            let live_start = ignite_start.iter().copied().max().unwrap_or(0) + unit(0.25);
            let live_end = steady_start_frame.saturating_sub(unit(0.15));
            let mut cursor = live_start;
            let intensity = config.flicker_intensity.clamp(0.2, 5.0);

            while cursor < live_end {
                let wait_secs = (0.14 + rng.random() * 0.42) / intensity;
                cursor += unit(wait_secs);
                if cursor >= live_end {
                    break;
                }

                let tube_idx = rng.choice_index(num_tubes);
                let kind = rng.random();
                let curve = &mut curves[tube_idx];

                if kind < 0.35 {
                    // Quick voltage micro-dip
                    let d1 = unit(0.03 + rng.random() * 0.035);
                    let d2 = unit(0.025 + rng.random() * 0.03);
                    push_segment(curve, cursor, d1, 0.18 + rng.random() * 0.25);
                    push_segment(curve, cursor + d1, d2, 1.18);
                } else if kind < 0.72 {
                    // Classic chaotic fluorescent/neon ballast buzz stutter
                    let mut p = cursor;
                    let pulses = rng.randint(3, 6) as usize;
                    for _ in 0..pulses {
                        let off_len = unit(0.025 + rng.random() * 0.05);
                        let on_len = unit(0.025 + rng.random() * 0.045);
                        let off_v = if rng.random() < 0.7 { 0.0 } else { 0.22 };
                        let on_v = 0.7 + rng.random() * 0.6;
                        push_segment(curve, p, off_len, off_v);
                        p += off_len;
                        push_segment(curve, p, on_len, on_v);
                        p += on_len;
                    }
                    push_segment(curve, p, unit(0.05), 1.32);
                } else if kind < 0.90 {
                    // Dramatic blackout followed by white-hot arc re-strike
                    let dark_len = unit(0.28 + rng.random() * 0.42);
                    let pre_buzz = unit(0.035);
                    push_segment(curve, cursor, pre_buzz, 0.25);
                    push_segment(curve, cursor + pre_buzz, dark_len, 0.0);
                    let restrike = cursor + pre_buzz + dark_len;
                    let s1 = unit(0.035);
                    let s2 = unit(0.04);
                    let s3 = unit(0.06);
                    push_segment(curve, restrike, s1, 1.25);
                    push_segment(curve, restrike + s1, s2, 0.0);
                    push_segment(curve, restrike + s1 + s2, s3, 1.35);
                } else {
                    // Multi-tube power sag across 2-3 adjacent letters
                    let span = (rng.randint(2, 3) as usize).min(num_tubes);
                    let start_t = tube_idx.min(num_tubes.saturating_sub(span));
                    let dip_len = unit(0.05 + rng.random() * 0.05);
                    let surge_len = unit(0.04);
                    for offset in 0..span {
                        let t = start_t + offset;
                        let stagger = offset * unit(0.015);
                        push_segment(&mut curves[t], cursor + stagger, dip_len, 0.35);
                        push_segment(&mut curves[t], cursor + stagger + dip_len, surge_len, 1.18);
                    }
                }
            }
        }

        // Guarantee clean steady glow in the closing hold phase.
        for curve in &mut curves {
            push_segment(curve, steady_start_frame, total_frames - steady_start_frame, 1.0);
        }

        let tubes = tube_groups
            .into_iter()
            .zip(curves)
            .map(|(members, brightness)| TubeState {
                members,
                brightness,
            })
            .collect();

        let off_rgb = color_rgb(&config.off_color);
        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([0, 245, 255])
            })
            .collect();

        NeonPlan {
            tubes,
            off_rgb,
            final_rgb,
            last_quantized: vec![i32::MIN; num_tubes],
            steady_start_frame,
            total_frames,
            frame: 0,
        }
    }

    pub fn step(&mut self) -> Option<Vec<NeonUpdate>> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let mut updates = Vec::new();
        for (t_idx, tube) in self.tubes.iter().enumerate() {
            let b = tube.brightness[f];
            let quant = if f >= self.steady_start_frame {
                i32::MAX
            } else {
                (b * 64.0).round() as i32
            };
            if self.last_quantized[t_idx] == quant {
                continue;
            }
            self.last_quantized[t_idx] = quant;

            if f >= self.steady_start_frame {
                for &char_idx in &tube.members {
                    updates.push(NeonUpdate::RestoreFinal(char_idx));
                }
            } else {
                for &char_idx in &tube.members {
                    let color = shade_tube(self.off_rgb, self.final_rgb[char_idx], b);
                    updates.push(NeonUpdate::SetColor(char_idx, color));
                }
            }
        }

        Some(updates)
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Neon {
    config: NeonConfig,
    chars: Vec<(CharId, ColorPair)>,
    plan: Option<NeonPlan>,
}

impl Neon {
    pub fn new(config: NeonConfig) -> Self {
        Neon {
            config,
            chars: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Neon {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Neon {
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
        let off_pair = ColorPair::new(Some(self.config.off_color), None);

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
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                let sym = ch.input_symbol.clone();
                let uses_pre = ch.uses_input_preexisting_colors;
                ch.animation
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(off_pair));
            }
            ctx.terminal.set_character_visibility(id, true);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = NeonPlan::build(
            &self.config,
            &coords,
            &final_colors,
            frame_rate,
            &mut ctx.rng,
        );
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let updates = self.plan.as_mut()?.step()?;
        for upd in updates {
            match upd {
                NeonUpdate::SetColor(idx, color) => {
                    let (id, normal) = self.chars[idx];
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
                NeonUpdate::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                }
            }
        }
        Some(ctx.frame())
    }
}
