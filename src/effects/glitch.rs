//! Glitch effect: heavily glitches and tears the logo with chromatic aberration
//! and bitflips, then launches into a rapid-fire 6-second montage of random
//! alternate versions and mini-animations of the logo (~0.1s each) before
//! snapping cleanly back into the crisp normal logo.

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
pub struct GlitchConfig {
    /// Colors for the final normal logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#00f5d4", "#38bdf8", "#a855f7", "#f43f5e"],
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

pub(crate) struct GlitchFrame {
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

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

/// Fast deterministic hash for reproducible glitch noise per frame/cell.
fn hash_u64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58476d1ce4e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

const GLITCH_GLYPHS: &[&str] = &[
    "#", "%", "@", "$", "&", "▓", "▒", "░", "/", "\\", "=", "!", "?", "0", "1", "X", "+", "*",
];
const HEX_GLYPHS: &[&str] = &[
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "F",
];

#[derive(Clone, Copy)]
enum ClipStyle {
    Gold24k,
    InfernoBlaze,
    LiquidWater,
    ChunkyPixel,
    OversizedBulge,
    MatrixRain,
    BlueProphecy,
    NeonSign,
    XrayOutline,
    GameBoyGreen,
    VaporwaveItalic,
    ShatterBurst,
    RainbowBounce,
    UpsideDownCrimson,
    BlueprintWireframe,
    UndertaleSoul,
    HackerHex,
    ChromaticTriple,
}

const ALL_STYLES: [ClipStyle; 18] = [
    ClipStyle::Gold24k,
    ClipStyle::InfernoBlaze,
    ClipStyle::LiquidWater,
    ClipStyle::ChunkyPixel,
    ClipStyle::OversizedBulge,
    ClipStyle::MatrixRain,
    ClipStyle::BlueProphecy,
    ClipStyle::NeonSign,
    ClipStyle::XrayOutline,
    ClipStyle::GameBoyGreen,
    ClipStyle::VaporwaveItalic,
    ClipStyle::ShatterBurst,
    ClipStyle::RainbowBounce,
    ClipStyle::UpsideDownCrimson,
    ClipStyle::BlueprintWireframe,
    ClipStyle::UndertaleSoul,
    ClipStyle::HackerHex,
    ClipStyle::ChromaticTriple,
];

#[derive(Clone, Copy)]
struct MontageClip {
    start_sec: f64,
    end_sec: f64,
    style: ClipStyle,
    seed: u64,
    dx_nudge: i64,
    dy_nudge: i64,
}

pub(crate) struct GlitchPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    is_edge: Vec<bool>,
    final_rgb: Vec<[u8; 3]>,
    text_left: i64,
    text_bottom: i64,
    text_w: i64,
    text_h: i64,
    cx: f64,
    cy: f64,
    hw: f64,
    hh: f64,
    src_grid: Vec<Option<[u8; 3]>>,
    clips: Vec<MontageClip>,
    seed: u64,
    fps: f64,
    glitch_end_sec: f64,
    montage_end_sec: f64,
    reconverge_end_sec: f64,
    total_frames: usize,
    allow_full_replacement: bool,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<&'static str>, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl GlitchPlan {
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

        let coord_set: HashSet<Coord> = coords.iter().copied().collect();
        let is_edge: Vec<bool> = coords
            .iter()
            .map(|&c| {
                !coord_set.contains(&Coord::new(c.column - 1, c.row))
                    || !coord_set.contains(&Coord::new(c.column + 1, c.row))
                    || !coord_set.contains(&Coord::new(c.column, c.row - 1))
                    || !coord_set.contains(&Coord::new(c.column, c.row + 1))
            })
            .collect();

        let text_left = canvas.text_left;
        let text_bottom = canvas.text_bottom;
        let text_w = (canvas.text_right - canvas.text_left + 1).max(1);
        let text_h = (canvas.text_top - canvas.text_bottom + 1).max(1);
        let cx = (canvas.text_left + canvas.text_right) as f64 * 0.5;
        let cy = (canvas.text_bottom + canvas.text_top) as f64 * 0.5;
        let hw = (text_w as f64 * 0.5).max(0.5);
        let hh = (text_h as f64 * 0.5).max(0.5);

        let mut src_grid = vec![None; (text_w * text_h) as usize];
        for (i, &c) in coords.iter().enumerate() {
            let gx = c.column - text_left;
            let gy = c.row - text_bottom;
            if gx >= 0 && gx < text_w && gy >= 0 && gy < text_h {
                src_grid[(gy * text_w + gx) as usize] = Some(final_rgb[i]);
            }
        }

        // Timeline (~9.80 seconds total):
        //   0.00s .. 2.20s : heavy glitching storm (tears, RGB ghosts, bitflips, static)
        //   2.20s .. 8.20s : 6.0 seconds of rapid random alternate logo versions/animations (~0.10s each!)
        //   8.20s .. 8.55s : crisp glitch snap-back into alignment
        //   8.55s .. 9.80s : clean intact normal logo hold
        let glitch_end_sec = 2.20;
        let montage_end_sec = 8.20;
        let reconverge_end_sec = 8.55;
        let total_sec = 9.80;
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let seed = ((rng.random() * 1_000_000_000.0) as u64).wrapping_add(0x9e3779b9);

        // Build ~60 randomized 0.1-second clips spanning 2.20s .. 8.20s with zero back-to-back repeats!
        let mut clips = Vec::new();
        let mut cursor = glitch_end_sec;
        let mut prev_idx: Option<usize> = None;
        let mut clip_num = 0u64;
        while cursor < montage_end_sec {
            let dur = (0.092 + rng.random() * 0.018).min(montage_end_sec - cursor);
            let mut idx = (rng.random() * ALL_STYLES.len() as f64).floor() as usize;
            idx %= ALL_STYLES.len();
            if prev_idx == Some(idx) {
                idx = (idx + 1 + ((rng.random() * 5.0) as usize)) % ALL_STYLES.len();
            }
            prev_idx = Some(idx);
            let dx_nudge = if canvas.width >= text_w + 8 {
                ((rng.random() * 5.0).floor() as i64) - 2
            } else {
                0
            };
            let dy_nudge = if canvas.height >= text_h + 6 {
                ((rng.random() * 3.0).floor() as i64) - 1
            } else {
                0
            };
            clips.push(MontageClip {
                start_sec: cursor,
                end_sec: cursor + dur,
                style: ALL_STYLES[idx],
                seed: hash_u64(seed ^ clip_num.wrapping_mul(0x517cc1b727220a95)),
                dx_nudge,
                dy_nudge,
            });
            cursor += dur;
            clip_num += 1;
        }

        // Overlay pool supports RGB chromatic ghosts, static bars, macro-pixels, bulged raster, flames & rain!
        // Ensure full-image replacement clips (`ChunkyPixel`, `OversizedBulge`) never truncate rows.
        let canvas_area =
            (canvas.width.max(1) as usize).saturating_mul(canvas.height.max(1) as usize);
        let bulge_w = ((2.0 * (hw * 1.38 + 1.0)).ceil() as i64 + 3)
            .min(canvas.width.max(1)) as usize;
        let bulge_h = ((2.0 * (hh * 1.44 + 1.0)).ceil() as i64 + 3)
            .min(canvas.height.max(1)) as usize;
        let pix_w = (((text_w + 4) / 5) * 5).min(canvas.width.max(1)) as usize;
        let pix_h = (((text_h + 2) / 3) * 3).min(canvas.height.max(1)) as usize;
        let replacement_need = bulge_w
            .saturating_mul(bulge_h)
            .max(pix_w.saturating_mul(pix_h))
            .min(canvas_area);
        let full_need = replacement_need
            .saturating_add((canvas.width.max(0) as usize) / 2)
            .min(canvas_area);
        const MAX_GLITCH_POOL: usize = 16_384;
        let allow_full_replacement = n > 0 && full_need <= MAX_GLITCH_POOL;
        let pool_len = if n == 0 {
            0
        } else if allow_full_replacement {
            let base_fx = (canvas_area / 2).clamp(240, 2600).min(canvas_area);
            full_need.max(base_fx)
        } else {
            (canvas_area / 2).clamp(240, 2600).min(canvas_area)
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        GlitchPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            is_edge,
            final_rgb,
            text_left,
            text_bottom,
            text_w,
            text_h,
            cx,
            cy,
            hw,
            hh,
            src_grid,
            clips,
            seed,
            fps,
            glitch_end_sec,
            montage_end_sec,
            reconverge_end_sec,
            total_frames,
            allow_full_replacement,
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

    fn sample_src(&self, gx: i64, gy: i64) -> Option<[u8; 3]> {
        if gx < 0 || gx >= self.text_w || gy < 0 || gy >= self.text_h {
            return None;
        }
        self.src_grid[(gy * self.text_w + gx) as usize]
    }

    fn hide_all_text(&mut self, actions: &mut Vec<TextAction>) {
        for idx in 0..self.text_state.len() {
            if self.text_state[idx].is_some() {
                self.text_state[idx] = None;
                actions.push(TextAction::Hide(idx));
            }
        }
    }

    fn set_text(
        &mut self,
        idx: usize,
        coord: Coord,
        sym: Option<&'static str>,
        rgb: [u8; 3],
        actions: &mut Vec<TextAction>,
    ) {
        if !self.canvas.coord_is_in_canvas(coord) {
            if self.text_state[idx].is_some() {
                self.text_state[idx] = None;
                actions.push(TextAction::Hide(idx));
            }
            return;
        }
        let c = rgb_color(rgb);
        let target = Some((coord, sym, Some(c)));
        if self.text_state[idx] != target {
            self.text_state[idx] = target;
            actions.push(TextAction::PlaceAppearance(idx, coord, sym, c));
        }
    }

    pub fn step(&mut self) -> Option<GlitchFrame> {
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
        // PHASE 1: HEAVY GLITCHING STORM (0.00s .. 2.20s)
        // ------------------------------------------------------------------
        if t < self.glitch_end_sec {
            let p = (t / self.glitch_end_sec).clamp(0.0, 1.0);
            // Ramp up glitch violence across 3 escalating bursts!
            let burst_wave = 0.45 + 0.55 * ((t * 9.5).sin().abs());
            let intensity = (0.28 + 0.72 * p.powf(1.3)) * burst_wave;
            let tick = (t * 24.0).floor() as u64;

            for idx in 0..self.coords.len() {
                let home = self.coords[idx];
                let row_h = hash_u64(self.seed ^ (tick.wrapping_mul(31)) ^ (home.row as u64 * 131));
                let cell_h = hash_u64(self.seed ^ (tick.wrapping_mul(97)) ^ (idx as u64 * 911));

                // Violent horizontal scan-band tearing!
                let tear_chance = (row_h % 100) as f64 / 100.0;
                let shear = if tear_chance < intensity * 0.72 {
                    let mag = ((row_h >> 8) % 13) as i64 - 6;
                    (mag as f64 * (0.6 + 0.9 * p)).round() as i64
                } else {
                    0
                };

                // Random cell dropout flicker
                if ((cell_h % 100) as f64 / 100.0) < intensity * 0.14 {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }

                let cur_col = (home.column + shear).clamp(self.canvas.left, self.canvas.right);
                let cur_row = home.row;
                let coord = Coord::new(cur_col, cur_row);

                // Bitflip symbol corruption
                let corrupt_sym = if ((cell_h >> 12) % 100) as f64 / 100.0 < intensity * 0.36 {
                    Some(GLITCH_GLYPHS[((cell_h >> 20) as usize) % GLITCH_GLYPHS.len()])
                } else {
                    None
                };

                // Chromatic tint spikes (cyan / hot magenta / blinding white)
                let color_roll = (cell_h >> 28) % 100;
                let rgb = if color_roll < (intensity * 26.0) as u64 {
                    [0, 245, 255]
                } else if color_roll < (intensity * 52.0) as u64 {
                    [255, 32, 138]
                } else if color_roll < (intensity * 64.0) as u64 {
                    [255, 255, 255]
                } else {
                    self.final_rgb[idx]
                };

                self.set_text(idx, coord, corrupt_sym, rgb, &mut text_actions);

                // RGB Chromatic Aberration ghosts flanking sheared rows!
                if shear.abs() >= 2 && idx % 3 == 0 {
                    let ghost_l = Coord::new(cur_col - 2, cur_row);
                    let ghost_r = Coord::new(cur_col + 2, cur_row);
                    if self.canvas.coord_is_in_canvas(ghost_l) {
                        fx_map.insert(ghost_l, ("▓", [0, 224, 255]));
                    }
                    if self.canvas.coord_is_in_canvas(ghost_r) {
                        fx_map.insert(ghost_r, ("▓", [255, 24, 128]));
                    }
                }
            }

            // Corrupted horizontal static artifact bars across the screen
            if self.canvas.height >= 8 && self.canvas.width >= 20 {
                let num_bars = (3.0 + intensity * 7.0) as usize;
                for b in 0..num_bars {
                    let bh = hash_u64(self.seed ^ (tick * 53) ^ (b as u64 * 7919));
                    let row = self.canvas.bottom + ((bh % self.canvas.height as u64) as i64);
                    let len = 4 + ((bh >> 10) % 14) as i64;
                    let start_c = self.canvas.left + (((bh >> 18) % self.canvas.width as u64) as i64);
                    let bar_c = match (bh >> 28) % 3 {
                        0 => [0, 245, 255],
                        1 => [255, 32, 140],
                        _ => [236, 242, 255],
                    };
                    for dx in 0..len {
                        let c = Coord::new(start_c + dx, row);
                        if self.canvas.coord_is_in_canvas(c) {
                            let sym = GLITCH_GLYPHS[((bh as usize) + dx as usize) % GLITCH_GLYPHS.len()];
                            fx_map.insert(c, (sym, bar_c));
                        }
                    }
                }
            }
        }
        // ------------------------------------------------------------------
        // PHASE 2: 6 SECONDS OF RANDOM VERSIONS & ANIMATIONS (~0.1s EACH!)
        // ------------------------------------------------------------------
        else if t < self.montage_end_sec {
            let clip = self
                .clips
                .iter()
                .find(|c| t >= c.start_sec && t < c.end_sec)
                .copied()
                .unwrap_or_else(|| *self.clips.last().expect("montage clips non-empty"));
            let local_u = ((t - clip.start_sec) / (clip.end_sec - clip.start_sec).max(0.01))
                .clamp(0.0, 1.0);
            let n = self.coords.len();
            let text_w_f = self.text_w.max(1) as f64;
            let text_h_f = self.text_h.max(1) as f64;

            match clip.style {
                ClipStyle::Gold24k => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let xn = (h.column - self.text_left) as f64 / text_w_f;
                        let yn = (h.row - self.text_bottom) as f64 / text_h_f;
                        let beam = ((xn * 0.8 + yn * 0.2 - local_u).abs() * 6.0).min(1.0);
                        let lum = (0.35 + 0.45 * yn + (1.0 - beam) * 0.45).clamp(0.0, 1.0);
                        let rgb = lerp_rgb([152, 98, 12], [255, 246, 176], lum);
                        self.set_text(
                            idx,
                            Coord::new(h.column + clip.dx_nudge, h.row + clip.dy_nudge),
                            None,
                            rgb,
                            &mut text_actions,
                        );
                    }
                    // Luxury golden star glints
                    for g in 0..10u64 {
                        let gh = hash_u64(clip.seed ^ g.wrapping_mul(997));
                        let gx = self.text_left + (gh % self.text_w as u64) as i64;
                        let gy = self.text_bottom + ((gh >> 12) % (self.text_h as u64 + 2)) as i64;
                        let c = Coord::new(gx + clip.dx_nudge, gy + clip.dy_nudge);
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, (if g % 2 == 0 { "*" } else { "+" }, [255, 250, 200]));
                        }
                    }
                }
                ClipStyle::InfernoBlaze => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let yn = (h.row - self.text_bottom) as f64 / text_h_f;
                        let flick = ((h.column as f64 * 0.7 + local_u * 12.0).sin() * 0.5 + 0.5) * 0.35;
                        let rgb = lerp_rgb([255, 232, 82], [220, 32, 8], (yn * 0.8 + flick).clamp(0.0, 1.0));
                        self.set_text(idx, h, None, rgb, &mut text_actions);
                        if self.is_edge[idx] && (idx + (local_u * 6.0) as usize) % 3 == 0 {
                            let flame = Coord::new(h.column, h.row + 1 + ((idx % 2) as i64));
                            if self.canvas.coord_is_in_canvas(flame) {
                                fx_map.insert(flame, (if idx % 2 == 0 { "▓" } else { "░" }, [255, 112, 20]));
                            }
                        }
                    }
                }
                ClipStyle::LiquidWater => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let wave_x = ((h.row as f64 * 0.75 + local_u * 2.0 * PI).sin() * 2.2).round() as i64;
                        let wave_y = ((h.column as f64 * 0.28 - local_u * 2.0 * PI).cos() * 1.1).round() as i64;
                        let caustic = ((h.column as f64 * 0.25 + h.row as f64 * 0.5).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                        let rgb = lerp_rgb([12, 116, 184], [148, 246, 255], caustic);
                        self.set_text(
                            idx,
                            Coord::new(h.column + wave_x, h.row + wave_y),
                            None,
                            rgb,
                            &mut text_actions,
                        );
                    }
                }
                ClipStyle::ChunkyPixel => {
                    let bw = 5i64.min(self.canvas.width.max(1));
                    let bh = 3i64.min(self.canvas.height.max(1));
                    let pal: [[u8; 3]; 4] = [
                        [255, 84, 148],
                        [255, 212, 64],
                        [48, 232, 168],
                        [56, 184, 255],
                    ];
                    if !self.allow_full_replacement {
                        // Fallback for very large images: recolor native cells by macro-pixel bucket.
                        for idx in 0..n {
                            let h = self.coords[idx];
                            let bx = (h.column - self.text_left).div_euclid(bw);
                            let by = (h.row - self.text_bottom).div_euclid(bh);
                            let col = pal[((bx.unsigned_abs() + by.unsigned_abs()) as usize) % pal.len()];
                            self.set_text(idx, h, Some("█"), col, &mut text_actions);
                        }
                    } else {
                        self.hide_all_text(&mut text_actions);
                        let mut buckets: HashMap<(i64, i64), [u8; 3]> = HashMap::new();
                        for &c in &self.coords {
                            let bx = (c.column - self.text_left).div_euclid(bw);
                            let by = (c.row - self.text_bottom).div_euclid(bh);
                            let col = pal[((bx.unsigned_abs() + by.unsigned_abs()) as usize) % pal.len()];
                            buckets.insert((bx, by), col);
                        }
                        for ((bx, by), col) in buckets {
                            for dy in 0..bh {
                                for dx in 0..bw {
                                    let c = Coord::new(self.text_left + bx * bw + dx, self.text_bottom + by * bh + dy);
                                    if self.canvas.coord_is_in_canvas(c) {
                                        fx_map.insert(c, ("█", col));
                                    }
                                }
                            }
                        }
                    }
                }
                ClipStyle::OversizedBulge => {
                    if !self.allow_full_replacement {
                        // Fallback for very large images: preserve complete native shape with radial gloss.
                        for idx in 0..n {
                            let h = self.coords[idx];
                            let dx = (h.column as f64 - self.cx) / self.hw;
                            let dy = (h.row as f64 - self.cy) / self.hh;
                            let r2 = (dx * dx + dy * dy).min(2.5);
                            let gloss = (1.0 - 0.55 * r2).clamp(0.0, 1.0) * 0.45;
                            let c = lerp_rgb([168, 85, 247], [255, 240, 255], gloss);
                            self.set_text(idx, h, Some("█"), c, &mut text_actions);
                        }
                    } else {
                        self.hide_all_text(&mut text_actions);
                        let sx = 1.24 + 0.14 * (local_u * PI).sin();
                        let sy = 1.28 + 0.16 * (local_u * PI).sin();
                        let min_c = ((self.cx - self.hw * sx - 1.0).floor() as i64).max(self.canvas.left);
                        let max_c = ((self.cx + self.hw * sx + 1.0).ceil() as i64).min(self.canvas.right);
                        let min_r = ((self.cy - self.hh * sy - 1.0).floor() as i64).max(self.canvas.bottom);
                        let max_r = ((self.cy + self.hh * sy + 1.0).ceil() as i64).min(self.canvas.top);
                        for row in min_r..=max_r {
                            for col in min_c..=max_c {
                                let dx = (col as f64 - self.cx) / (self.hw * sx);
                                let dy = (row as f64 - self.cy) / (self.hh * sy);
                                let r2 = (dx * dx + dy * dy).min(2.5);
                                let warp = 1.0 / (1.0 + 0.34 * (1.0 - 0.38 * r2).max(0.0));
                                let gx = (self.cx + dx * warp * self.hw).round() as i64 - self.text_left;
                                let gy = (self.cy + dy * warp * self.hh).round() as i64 - self.text_bottom;
                                if self.sample_src(gx, gy).is_some() {
                                    let gloss = (1.0 - 0.55 * r2).clamp(0.0, 1.0) * 0.45;
                                    let c = lerp_rgb([168, 85, 247], [255, 240, 255], gloss);
                                    fx_map.insert(Coord::new(col, row), ("█", c));
                                }
                            }
                        }
                    }
                }
                ClipStyle::MatrixRain => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let hval = hash_u64(clip.seed ^ idx as u64 ^ ((local_u * 4.0) as u64));
                        let bright = (hval % 5) == 0;
                        let rgb = if bright { [196, 255, 206] } else { [0, 224, 68] };
                        let sym = if hval % 3 == 0 {
                            Some(if hval % 2 == 0 { "1" } else { "0" })
                        } else {
                            None
                        };
                        self.set_text(idx, h, sym, rgb, &mut text_actions);
                    }
                    // Falling phosphor digital rain trails
                    for col_i in 0..14u64 {
                        let rh = hash_u64(clip.seed ^ col_i.wrapping_mul(313));
                        let x = self.canvas.left + (rh % self.canvas.width.max(1) as u64) as i64;
                        let head_y = self.canvas.top
                            - (((rh >> 8) % self.canvas.height.max(1) as u64) as i64)
                            - (local_u * 4.0).round() as i64;
                        for dy in 0..5i64 {
                            let c = Coord::new(x, head_y + dy);
                            if self.canvas.coord_is_in_canvas(c) {
                                let gc = if dy == 0 { [220, 255, 226] } else { [0, 168 - (dy * 24) as u8, 48] };
                                fx_map.insert(c, (if (rh + dy as u64) % 2 == 0 { "0" } else { "1" }, gc));
                            }
                        }
                    }
                }
                ClipStyle::BlueProphecy => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let xn = (h.column - self.text_left) as f64 / text_w_f;
                        let yn = (h.row - self.text_bottom) as f64 / text_h_f;
                        let flow = ((xn * 7.0 - yn * 4.0 + local_u * 2.0 * PI).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                        let rgb = lerp_rgb([18, 46, 168], [132, 220, 255], flow);
                        self.set_text(idx, h, None, rgb, &mut text_actions);
                    }
                }
                ClipStyle::NeonSign => {
                    let flicker = if (hash_u64(clip.seed ^ (local_u * 8.0) as u64) % 5) == 0 {
                        0.45
                    } else {
                        1.0
                    };
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let xn = (h.column - self.text_left) as f64 / text_w_f;
                        let base = if xn < 0.5 { [255, 42, 168] } else { [0, 240, 255] };
                        let rgb = lerp_rgb([24, 14, 38], base, flicker);
                        self.set_text(idx, h, None, rgb, &mut text_actions);
                    }
                }
                ClipStyle::XrayOutline => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        if self.is_edge[idx] {
                            self.set_text(idx, h, Some("█"), [228, 250, 255], &mut text_actions);
                        } else {
                            self.set_text(idx, h, Some("░"), [38, 64, 92], &mut text_actions);
                        }
                    }
                }
                ClipStyle::GameBoyGreen => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let shade = if self.is_edge[idx] {
                            [155, 188, 15]
                        } else if (h.row + h.column) % 2 == 0 {
                            [139, 172, 15]
                        } else {
                            [48, 98, 48]
                        };
                        self.set_text(idx, h, Some("█"), shade, &mut text_actions);
                    }
                }
                ClipStyle::VaporwaveItalic => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let yn = (h.row - self.text_bottom) as f64 / text_h_f;
                        let italic = ((h.row as f64 - self.cy) * 0.55).round() as i64;
                        let rgb = if yn > 0.55 {
                            lerp_rgb([255, 158, 0], [255, 42, 138], (yn - 0.55) / 0.45)
                        } else {
                            lerp_rgb([0, 240, 255], [255, 42, 138], yn / 0.55)
                        };
                        self.set_text(
                            idx,
                            Coord::new(h.column + italic, h.row),
                            None,
                            rgb,
                            &mut text_actions,
                        );
                    }
                }
                ClipStyle::ShatterBurst => {
                    let spread = 0.22 + 0.30 * local_u;
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let dx = (h.column as f64 - self.cx) * spread;
                        let dy = (h.row as f64 - self.cy) * spread;
                        let coord = Coord::new(
                            (h.column as f64 + dx).round() as i64,
                            (h.row as f64 + dy).round() as i64,
                        );
                        let rgb = if idx % 3 == 0 { [214, 250, 255] } else { [92, 208, 255] };
                        self.set_text(idx, coord, None, rgb, &mut text_actions);
                    }
                }
                ClipStyle::RainbowBounce => {
                    let rainbow: [[u8; 3]; 6] = [
                        [255, 68, 88],
                        [255, 168, 48],
                        [255, 232, 64],
                        [68, 232, 128],
                        [56, 198, 255],
                        [184, 96, 255],
                    ];
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let band = ((h.column - self.text_left) / 6).max(0) as usize;
                        let bounce = ((band as f64 * 1.1 + local_u * 2.0 * PI).sin() * 2.4).round() as i64;
                        let rgb = rainbow[(band + (clip.seed as usize)) % rainbow.len()];
                        self.set_text(
                            idx,
                            Coord::new(h.column, h.row + bounce),
                            None,
                            rgb,
                            &mut text_actions,
                        );
                    }
                }
                ClipStyle::UpsideDownCrimson => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let flipped_y = (2.0 * self.cy - h.row as f64).round() as i64;
                        let rgb = if self.is_edge[idx] { [255, 64, 86] } else { [172, 18, 44] };
                        self.set_text(idx, Coord::new(h.column, flipped_y), None, rgb, &mut text_actions);
                    }
                }
                ClipStyle::BlueprintWireframe => {
                    let scan_x = self.text_left + (local_u * text_w_f).round() as i64;
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let near_scan = (h.column - scan_x).abs() <= 2;
                        let (sym, rgb) = if near_scan {
                            (Some("█"), [220, 252, 255])
                        } else if self.is_edge[idx] {
                            (Some("▒"), [42, 196, 232])
                        } else {
                            (Some("░"), [18, 78, 108])
                        };
                        self.set_text(idx, h, sym, rgb, &mut text_actions);
                    }
                }
                ClipStyle::UndertaleSoul => {
                    for idx in 0..n {
                        let h = self.coords[idx];
                        self.set_text(idx, h, None, [255, 255, 255], &mut text_actions);
                    }
                    // Iconic bright red Determination SOUL heart right at center!
                    let hx = self.cx.round() as i64;
                    let hy = self.cy.round() as i64;
                    for &(dx, dy, sym) in &[
                        (-1i64, 1i64, "█"),
                        (0, 1, "▄"),
                        (1, 1, "█"),
                        (-1, 0, "▀"),
                        (0, 0, "█"),
                        (1, 0, "▀"),
                    ] {
                        let c = Coord::new(hx + dx, hy + dy);
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, (sym, [255, 0, 0]));
                        }
                    }
                }
                ClipStyle::HackerHex => {
                    let step = (local_u * 4.0) as u64;
                    for idx in 0..n {
                        let h = self.coords[idx];
                        let hv = hash_u64(clip.seed ^ (idx as u64 * 17) ^ step);
                        let sym = HEX_GLYPHS[(hv as usize) % HEX_GLYPHS.len()];
                        let rgb = if hv % 4 == 0 { [255, 212, 64] } else { [56, 242, 136] };
                        self.set_text(idx, h, Some(sym), rgb, &mut text_actions);
                    }
                }
                ClipStyle::ChromaticTriple => {
                    let shift = 2 + ((local_u * 3.0).round() as i64);
                    for idx in 0..n {
                        let h = self.coords[idx];
                        self.set_text(idx, h, None, [248, 252, 255], &mut text_actions);
                        if idx % 2 == 0 {
                            let l = Coord::new(h.column - shift, h.row);
                            let r = Coord::new(h.column + shift, h.row);
                            if self.canvas.coord_is_in_canvas(l) {
                                fx_map.insert(l, ("▓", [0, 245, 255]));
                            }
                            if self.canvas.coord_is_in_canvas(r) {
                                fx_map.insert(r, ("▓", [255, 24, 128]));
                            }
                        }
                    }
                }
            }

            // Crisp 1-frame VHS static snap at the boundary of occasional cuts!
            if local_u < 0.16 && (clip.seed % 4 == 0) && self.canvas.width >= 20 {
                let row = self.canvas.bottom + ((clip.seed % self.canvas.height.max(1) as u64) as i64);
                for dx in 0..(self.canvas.width / 2) {
                    let x = self.canvas.left + dx * 2;
                    let c = Coord::new(x, row);
                    if self.canvas.coord_is_in_canvas(c) {
                        fx_map.insert(c, ("─", [210, 245, 255]));
                    }
                }
            }
        }
        // ------------------------------------------------------------------
        // PHASE 3: GLITCH SNAP-BACK & CRISP FINAL LOGO (8.20s .. 9.80s)
        // ------------------------------------------------------------------
        else if t < self.reconverge_end_sec {
            let u = ((t - self.montage_end_sec)
                / (self.reconverge_end_sec - self.montage_end_sec).max(0.05))
                .clamp(0.0, 1.0);
            let rem = (1.0 - u).powi(2);
            let tick = (t * 30.0).floor() as u64;
            for idx in 0..self.coords.len() {
                let home = self.coords[idx];
                let rh = hash_u64(self.seed ^ (tick * 41) ^ (home.row as u64 * 19));
                let jitter = ((((rh % 9) as i64) - 4) as f64 * rem).round() as i64;
                let coord = Coord::new(
                    (home.column + jitter).clamp(self.canvas.left, self.canvas.right),
                    home.row,
                );
                let flash = rem * 0.65;
                let rgb = lerp_rgb(self.final_rgb[idx], [255, 255, 255], flash);
                self.set_text(idx, coord, None, rgb, &mut text_actions);
            }
        } else {
            // Crisp, intact normal logo (restores dynamic fg/bg cleanly)!
            for (idx, &home) in self.coords.iter().enumerate() {
                let target = Some((home, None, None));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx, home));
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

        Some(GlitchFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Glitch {
    config: GlitchConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<GlitchPlan>,
}

impl Glitch {
    pub fn new(config: GlitchConfig) -> Self {
        Glitch {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Glitch {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Glitch {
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
        let plan = GlitchPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
