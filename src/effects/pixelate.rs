//! Pixelate effect: starts as an ultra-chunky, almost unreadable retro mosaic
//! with quantized CRT colors and scanline shading, then acceleratingly steps
//! through sharper resolutions until locking cleanly into the crisp final logo.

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
pub struct PixelateConfig {
    /// Colors for the final crisp logo gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#ff6b9d", "#ffd166", "#06d6a0", "#38bdf8"],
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
pub(crate) struct MosaicCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct PixelateFrame {
    pub text_actions: Vec<TextAction>,
    pub mosaic_updates: Vec<(usize, MosaicCell)>,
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

fn lerp_rgb_arr(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8
    };
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]
}

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

/// Quantize an RGB color into a punchy retro 8-bit/16-bit palette (fewer steps
/// at coarser pixelation levels so the image looks genuinely retro and chunky).
fn retro_quantize(rgb: [u8; 3], levels: u8) -> [u8; 3] {
    let lv = levels.max(2) as f64;
    let q = |c: u8| -> u8 {
        let step = ((c as f64 / 255.0) * (lv - 1.0)).round() / (lv - 1.0);
        (step * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [q(rgb[0]), q(rgb[1]), q(rgb[2])]
}

struct MosaicStage {
    start_frame: usize,
    end_frame: usize,
    cells: Vec<(Coord, &'static str, [u8; 3])>,
}

pub(crate) struct PixelatePlan {
    stages: Vec<MosaicStage>,
    mosaic_pool_len: usize,
    final_rgb: Vec<[u8; 3]>,
    quant_rgb: Vec<[u8; 3]>,
    reveal_frame: usize,
    dequant_frames: usize,
    total_frames: usize,
    fps: f64,
    text_state: Vec<Option<Option<Color>>>, // None = hidden, Some(Some(c)) = tint, Some(None) = final
    mosaic: Vec<MosaicCell>,
    prev_mosaic: Vec<MosaicCell>,
    frame: usize,
}

impl PixelatePlan {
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
        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([240, 244, 248])
            })
            .collect();
        let quant_rgb: Vec<[u8; 3]> = final_rgb.iter().map(|&c| retro_quantize(c, 4)).collect();

        // Accelerating retro pixelation ladder:
        // (block_w, block_h, duration_secs, color_levels, scanline_darken, min_coverage)
        // Starts ultra-chunky & almost unreadable, then accelerates faster and faster
        // while coverage-thresholded downsampling reveals the real letterforms!
        let raw_ladder: [(i64, i64, f64, u8, bool, f64); 7] = [
            (12, 5, 1.05, 3, true, 0.24),
            (8, 4, 0.74, 3, true, 0.30),
            (6, 3, 0.52, 4, true, 0.34),
            (4, 2, 0.36, 4, true, 0.38),
            (3, 2, 0.25, 5, false, 0.40),
            (2, 2, 0.17, 6, false, 0.42),
            (2, 1, 0.11, 8, false, 0.45),
        ];

        let mut stages: Vec<MosaicStage> = Vec::new();
        let mut cursor = 0usize;
        let mut max_cells = 0usize;

        if n > 0 {
            let text_w = (canvas.text_right - canvas.text_left + 1).max(1);
            let text_h = (canvas.text_top - canvas.text_bottom + 1).max(1);

            for &(bw, bh, secs, color_levels, scanline, min_cov) in &raw_ladder {
                // Clamp macro-block dimensions to fit gracefully on small/tight canvases too.
                let eff_bw = bw.min(canvas.width.max(1));
                let eff_bh = bh.min(canvas.height.max(1));
                if eff_bw <= 1 && eff_bh <= 1 {
                    continue;
                }
                // Skip redundant huge stages on tiny single-word inputs if a smaller block already covers everything.
                if eff_bw > text_w * 2 && eff_bh > text_h * 2 && !stages.is_empty() {
                    continue;
                }

                // Group input chars into coarse macro-pixel buckets anchored to the text origin.
                let mut buckets: HashMap<(i64, i64), (u64, u64, u64, u64)> = HashMap::new();
                for (idx, &c) in coords.iter().enumerate() {
                    let bx = (c.column - canvas.text_left).div_euclid(eff_bw);
                    let by = (c.row - canvas.text_bottom).div_euclid(eff_bh);
                    let rgb = final_rgb[idx];
                    buckets
                        .entry((bx, by))
                        .and_modify(|acc| {
                            acc.0 += rgb[0] as u64;
                            acc.1 += rgb[1] as u64;
                            acc.2 += rgb[2] as u64;
                            acc.3 += 1;
                        })
                        .or_insert((rgb[0] as u64, rgb[1] as u64, rgb[2] as u64, 1));
                }

                // Expand each macro-pixel into coarse terminal cells with true coverage
                // thresholding & luminance scaling (like real retro pixel downsampling!).
                let mut cell_map: HashMap<Coord, (&'static str, [u8; 3])> = HashMap::new();
                let mut sorted_buckets: Vec<((i64, i64), (u64, u64, u64, u64))> =
                    buckets.into_iter().collect();
                sorted_buckets.sort_by_key(|&(k, _)| k);

                let block_area = (eff_bw * eff_bh).max(1) as f64;
                let max_bucket_density = sorted_buckets
                    .iter()
                    .map(|&(_, (_, _, _, cnt))| cnt as f64 / block_area)
                    .fold(0.0f64, f64::max);
                // Ensure tiny sparse inputs never drop all buckets.
                let eff_min_cov = min_cov.min(max_bucket_density * 0.75);

                for ((bx, by), (sr, sg, sb, cnt)) in sorted_buckets {
                    let density = cnt as f64 / block_area;
                    if density < eff_min_cov {
                        continue;
                    }
                    let avg = [
                        (sr / cnt) as u8,
                        (sg / cnt) as u8,
                        (sb / cnt) as u8,
                    ];
                    let qrgb = retro_quantize(avg, color_levels);
                    // Scale edge macro-pixels slightly dimmer by their true coverage!
                    let cov_norm = ((density - eff_min_cov) / (1.0 - eff_min_cov).max(0.05)).clamp(0.0, 1.0);
                    let lit_rgb = lerp_rgb_arr(lerp_rgb_arr([0, 0, 0], qrgb, 0.48), qrgb, cov_norm);

                    let base_x = canvas.text_left + bx * eff_bw;
                    let base_y = canvas.text_bottom + by * eff_bh;

                    for dy in 0..eff_bh {
                        for dx in 0..eff_bw {
                            let coord = Coord::new(base_x + dx, base_y + dy);
                            if !canvas.coord_is_in_canvas(coord) {
                                continue;
                            }
                            // Subtle retro CRT scanline + pixel-grid shading between macro-pixels!
                            let is_scan = scanline && (coord.row % 2 == 0);
                            let is_seam = eff_bw >= 4 && dx == eff_bw - 1;
                            let rgb = if is_scan {
                                lerp_rgb_arr(lit_rgb, [12, 10, 22], 0.26)
                            } else if is_seam {
                                lerp_rgb_arr(lit_rgb, [16, 14, 28], 0.18)
                            } else {
                                lit_rgb
                            };
                            let sym = if density < eff_min_cov + 0.12 { "▓" } else { "█" };
                            cell_map.insert(coord, (sym, rgb));
                        }
                    }
                }

                let mut cells: Vec<(Coord, &'static str, [u8; 3])> = cell_map
                    .into_iter()
                    .map(|(coord, (sym, rgb))| (coord, sym, rgb))
                    .collect();
                cells.sort_by_key(|&(c, _, _)| (c.row, c.column));

                // Skip consecutive identical mosaic layouts on tiny canvases.
                if let Some(prev) = stages.last() {
                    if prev.cells.len() == cells.len()
                        && prev
                            .cells
                            .iter()
                            .zip(cells.iter())
                            .all(|(a, b)| a.0 == b.0 && a.1 == b.1)
                    {
                        continue;
                    }
                }

                let dur = unit(secs);
                max_cells = max_cells.max(cells.len());
                stages.push(MosaicStage {
                    start_frame: cursor,
                    end_frame: cursor + dur,
                    cells,
                });
                cursor += dur;
            }
        }

        // Guarantee at least one brief retro stage on 1x1 tiny canvases where all blocks collapsed.
        let reveal_frame = cursor.max(unit(0.18));
        let dequant_frames = unit(0.32);
        let final_hold = unit(1.70);
        let total_frames = reveal_frame + dequant_frames + final_hold;

        let blank = MosaicCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        PixelatePlan {
            stages,
            mosaic_pool_len: max_cells,
            final_rgb,
            quant_rgb,
            reveal_frame,
            dequant_frames,
            total_frames,
            fps,
            text_state: vec![None; n],
            mosaic: vec![blank; max_cells],
            prev_mosaic: vec![blank; max_cells],
            frame: 0,
        }
    }

    pub fn mosaic_count(&self) -> usize {
        self.mosaic_pool_len
    }

    pub fn step(&mut self) -> Option<PixelateFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;
        let t_sec = f as f64 / self.fps;

        for cell in &mut self.mosaic {
            cell.visible = false;
        }

        let mut text_actions = Vec::new();

        if f < self.reveal_frame {
            // Keep crisp underlying text hidden while the retro pixelated mosaic plays!
            for idx in 0..self.text_state.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }

            if let Some(stage) = self
                .stages
                .iter()
                .find(|s| f >= s.start_frame && f < s.end_frame)
            {
                // Brief crisp retro CRT flash on the first 2 frames of each resolution snap!
                let snap_age = f - stage.start_frame;
                let snap_flash = if snap_age < 3 {
                    (1.0 - snap_age as f64 / 3.0) * 0.28
                } else {
                    0.0
                };
                // Subtle scrolling retro CRT scanline shimmer!
                let scan_row = ((t_sec * 16.0).floor() as i64).rem_euclid(12);

                for (i, &(coord, sym, base_rgb)) in stage.cells.iter().enumerate() {
                    let mut rgb = base_rgb;
                    if (coord.row.rem_euclid(12) - scan_row).abs() == 0 {
                        rgb = lerp_rgb_arr(rgb, [255, 255, 255], 0.14);
                    }
                    if snap_flash > 0.01 {
                        rgb = lerp_rgb_arr(rgb, [255, 255, 255], snap_flash);
                    }
                    self.mosaic[i] = MosaicCell {
                        coord,
                        sym,
                        fg: rgb_color(rgb),
                        visible: true,
                    };
                }
            }
        } else {
            // Native 1x1 resolution! Crisp normal logo snaps into focus and smoothly de-quantizes.
            let age = f - self.reveal_frame;
            if age < self.dequant_frames {
                let t = age as f64 / self.dequant_frames as f64;
                let ease = 1.0 - (1.0 - t) * (1.0 - t);
                let flash = (1.0 - (t * 3.0).min(1.0)) * 0.42;
                for idx in 0..self.final_rgb.len() {
                    let base = lerp_rgb_arr(self.quant_rgb[idx], self.final_rgb[idx], ease);
                    let rgb = lerp_rgb_arr(base, [255, 255, 255], flash);
                    let c = rgb_color(rgb);
                    let target = Some(Some(c));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::ShowColor(idx, c));
                    }
                }
            } else {
                for idx in 0..self.final_rgb.len() {
                    let target = Some(None);
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::RestoreFinal(idx));
                    }
                }
            }
        }

        let mut mosaic_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .mosaic
            .iter()
            .zip(self.prev_mosaic.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                mosaic_updates.push((i, cur));
            }
        }

        Some(PixelateFrame {
            text_actions,
            mosaic_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Pixelate {
    config: PixelateConfig,
    chars: Vec<(CharId, ColorPair)>,
    mosaic_ids: Vec<CharId>,
    plan: Option<PixelatePlan>,
}

impl Pixelate {
    pub fn new(config: PixelateConfig) -> Self {
        Pixelate {
            config,
            chars: Vec::new(),
            mosaic_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Pixelate {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Pixelate {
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
            ctx.terminal.arena[id.0 as usize].layer = 1;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = PixelatePlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

        self.mosaic_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.mosaic_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.mosaic_ids.push(id);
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

        for (i, cell) in pf.mosaic_updates {
            let id = self.mosaic_ids[i];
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
