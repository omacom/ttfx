//! Tetris effect: colorful tetrominoes fall, rotate, and stack inside a retro
//! playfield, clearing filler lines before tetromino-colored clusters drop in
//! to sculpt the logo cleanly.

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
pub struct TetrisConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#00f0f0", "#f0f000", "#a000f0", "#00f000", "#f0a000"],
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

pub(crate) struct TetrisFrame {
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

const TETROMINO_COLORS: [[u8; 3]; 7] = [
    [0, 240, 240],   // I - cyan
    [248, 232, 32],  // O - yellow
    [176, 64, 248],  // T - purple
    [48, 232, 72],   // S - green
    [244, 56, 68],   // Z - red
    [56, 112, 248],  // J - blue
    [248, 152, 32],  // L - orange
];

const SHAPES: [[(i64, i64); 4]; 7] = [
    [(-1, 0), (0, 0), (1, 0), (2, 0)],  // I
    [(0, 0), (1, 0), (0, 1), (1, 1)],   // O
    [(-1, 0), (0, 0), (1, 0), (0, 1)],  // T
    [(-1, 0), (0, 0), (0, 1), (1, 1)],  // S
    [(-1, 1), (0, 1), (0, 0), (1, 0)],  // Z
    [(-1, 1), (-1, 0), (0, 0), (1, 0)], // J
    [(1, 1), (-1, 0), (0, 0), (1, 0)],  // L
];

#[derive(Clone, Copy)]
struct FallingPiece {
    shape: usize,
    start_sec: f64,
    land_sec: f64,
    target_x: i64,
    target_y: i64,
    start_x: i64,
    rotations: i32,
}

#[derive(Clone, Copy)]
struct ClusterMeta {
    start_sec: f64,
    land_sec: f64,
    piece_rgb: [u8; 3],
    rot_wiggle: i64,
}

pub(crate) struct TetrisPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_cluster: Vec<usize>,
    clusters: Vec<ClusterMeta>,
    intro_pieces: Vec<FallingPiece>,
    show_frame: bool,
    well_left: i64,
    well_right: i64,
    well_bottom: i64,
    well_top: i64,
    fps: f64,
    clear_sec: f64,
    logo_done_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl TetrisPlan {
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

        let show_frame = canvas.height >= 12 && canvas.width >= 24;
        let min_half = 8i64;
        let center_x = (canvas.text_left + canvas.text_right) / 2;
        let well_left = (canvas.text_left - 2).min(center_x - min_half).max(canvas.left);
        let well_right = (canvas.text_right + 2).max(center_x + min_half).min(canvas.right);
        let well_bottom = (canvas.text_bottom - 2).max(canvas.bottom);
        let well_top = (canvas.top - 1).max(canvas.text_top);

        // Intro falling tetrominoes that stack along the well floor and trigger a crisp Line Clear!
        let mut intro_pieces = Vec::new();
        if show_frame && well_right > well_left + 6 {
            let lo = well_left + 2;
            let hi = (well_right - 3).max(lo);
            let span = (hi - lo).max(1);
            let count = (span / 6).clamp(3, 14) as usize;
            for i in 0..count {
                let shape = (i + (rng.random() * 7.0) as usize) % 7;
                let tx = lo + ((i as i64 * span) / count.max(1) as i64);
                let ty = well_bottom + 1 + (i as i64 % 2);
                let sx = (tx + if i % 2 == 0 { -6 } else { 6 }).clamp(lo, hi);
                let start_sec = i as f64 * 0.12;
                let land_sec = start_sec + 0.45;
                intro_pieces.push(FallingPiece {
                    shape,
                    start_sec,
                    land_sec,
                    target_x: tx,
                    target_y: ty,
                    start_x: sx,
                    rotations: 1 + (i as i32 % 2),
                });
            }
        }

        // Partition logo characters into tetromino-sized 3x2 clusters dropping bottom-up!
        let mut cluster_map: HashMap<(i64, i64), usize> = HashMap::new();
        let mut char_cluster = Vec::with_capacity(n);
        let mut cluster_rows: Vec<(i64, i64)> = Vec::new();
        for &c in coords {
            let bx = (c.column - canvas.text_left).div_euclid(3);
            let by = (c.row - canvas.text_bottom).div_euclid(2);
            let cid = *cluster_map.entry((bx, by)).or_insert_with(|| {
                let id = cluster_rows.len();
                cluster_rows.push((by, bx));
                id
            });
            char_cluster.push(cid);
        }

        let (clear_sec, logo_start_sec, logo_done_sec, lock_sec, total_sec) = if show_frame {
            (1.85, 2.10, 5.45, 6.25, 7.50)
        } else {
            (0.0, 0.0, 1.45, 2.15, 3.25)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        // Sort clusters bottom-to-top (with gentle random horizontal shuffle within each row)
        // so pieces stack cleanly from the bottom upward just like real Tetris!
        let mut order: Vec<usize> = (0..cluster_rows.len()).collect();
        let keys: Vec<(i64, f64)> = cluster_rows
            .iter()
            .map(|&(by, _)| (by, rng.random()))
            .collect();
        order.sort_by(|&a, &b| {
            keys[a]
                .0
                .cmp(&keys[b].0)
                .then_with(|| keys[a].1.total_cmp(&keys[b].1))
        });

        let mut clusters = vec![
            ClusterMeta {
                start_sec: logo_start_sec,
                land_sec: logo_done_sec,
                piece_rgb: TETROMINO_COLORS[0],
                rot_wiggle: 0,
            };
            cluster_rows.len()
        ];
        let total_c = order.len().max(1) as f64;
        for (rank, &cid) in order.iter().enumerate() {
            let frac = rank as f64 / total_c;
            let start_sec = logo_start_sec + frac * (logo_done_sec - logo_start_sec - 0.55);
            let land_sec = start_sec + 0.52;
            let rgb = TETROMINO_COLORS[(rank + (rng.random() * 7.0) as usize) % 7];
            let rot_wiggle = if rank % 3 == 0 {
                3
            } else if rank % 3 == 1 {
                -3
            } else {
                0
            };
            clusters[cid] = ClusterMeta {
                start_sec,
                land_sec,
                piece_rgb: rgb,
                rot_wiggle,
            };
        }

        let pool_len = if show_frame {
            ((well_right - well_left + well_top - well_bottom) as usize * 3 + 420).min(1600)
        } else {
            0
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        TetrisPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            char_cluster,
            clusters,
            intro_pieces,
            show_frame,
            well_left,
            well_right,
            well_bottom,
            well_top,
            fps,
            clear_sec,
            logo_done_sec,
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

    pub fn step(&mut self) -> Option<TetrisFrame> {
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
        // 1. Logo tetromino clusters dropping bottom-up into place!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            let sweep_u = if t > self.logo_done_sec {
                ((t - self.logo_done_sec) / (self.lock_sec - self.logo_done_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };
            let drop_h = if self.show_frame {
                (self.well_top - self.canvas.text_bottom + 4).max(8) as f64
            } else {
                (self.canvas.height - 1).clamp(0, 6) as f64
            };

            for (idx, &home) in self.coords.iter().enumerate() {
                let cl = self.clusters[self.char_cluster[idx]];
                if t < cl.start_sec {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let p = ((t - cl.start_sec) / (cl.land_sec - cl.start_sec).max(0.05)).clamp(0.0, 1.0);
                // Stepped retro Tetris gravity drop + mid-air horizontal nudge!
                let steps = 9.0;
                let stepped = ((p * steps).floor() / steps).min(1.0);
                let dy = if p >= 1.0 {
                    0
                } else {
                    ((1.0 - stepped) * drop_h).round() as i64
                };
                let dx = if p < 0.55 && self.show_frame {
                    cl.rot_wiggle
                } else {
                    0
                };
                let coord = Coord::new(
                    (home.column + dx).clamp(self.canvas.left, self.canvas.right),
                    home.row + dy,
                );
                if !self.canvas.coord_is_in_canvas(coord) {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let lock_flash = if (p - 1.0).abs() < 0.01 && (t - cl.land_sec) < 0.14 {
                    (1.0 - (t - cl.land_sec) / 0.14) * 0.65
                } else {
                    0.0
                };
                let base_c = lerp_rgb(cl.piece_rgb, self.final_rgb[idx], sweep_u);
                let sweep_flash = if sweep_u > 0.0 {
                    (sweep_u * PI).sin() * 0.45
                } else {
                    0.0
                };
                let lit = lerp_rgb(base_c, [255, 255, 255], (lock_flash + sweep_flash).min(0.85));
                let col_c = rgb_color(lit);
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
        // 2. Retro Tetris Well Borders + Intro Falling Tetrominoes + Line Clear!
        // ------------------------------------------------------------------
        if self.show_frame && t < self.lock_sec {
            let fade = if t > self.logo_done_sec {
                1.0 - ((t - self.logo_done_sec) / (self.lock_sec - self.logo_done_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Well walls & floor
            let wall_c = scale_rgb([108, 122, 156], fade);
            for row in self.well_bottom..=self.well_top {
                fx_map.insert(Coord::new(self.well_left, row), ("║", wall_c));
                fx_map.insert(Coord::new(self.well_right, row), ("║", wall_c));
            }
            for col in (self.well_left + 1)..self.well_right {
                fx_map.insert(Coord::new(col, self.well_bottom), ("═", wall_c));
            }
            fx_map.insert(Coord::new(self.well_left, self.well_bottom), ("╚", wall_c));
            fx_map.insert(Coord::new(self.well_right, self.well_bottom), ("╝", wall_c));

            // Top retro HUD: TETRIS  LINES 04  LVL 09
            if self.canvas.top > self.well_top {
                let lines = if t > self.clear_sec { "04" } else { "00" };
                let hud = format!("TETRIS   LINES {lines}   LEVEL 09");
                let sx = self.canvas.left + ((self.canvas.width - hud.len() as i64) / 2).max(0);
                let hc = scale_rgb([148, 226, 255], fade);
                for (i, ch) in hud.chars().enumerate() {
                    let sym: &'static str = match ch {
                        'T' => "T",
                        'E' => "E",
                        'R' => "R",
                        'I' => "I",
                        'S' => "S",
                        'L' => "L",
                        'N' => "N",
                        'V' => "V",
                        '0' => "0",
                        '4' => "4",
                        '9' => "9",
                        _ => " ",
                    };
                    if sym != " " {
                        let c = Coord::new(sx + i as i64, self.canvas.top);
                        if self.canvas.coord_is_in_canvas(c) {
                            fx_map.insert(c, (sym, hc));
                        }
                    }
                }
            }

            // Intro falling tetrominoes & blinding Line Clear flash right before logo drops!
            if t < self.clear_sec + 0.28 {
                let clear_flash = if t >= self.clear_sec {
                    let u = ((t - self.clear_sec) / 0.28).clamp(0.0, 1.0);
                    (1.0 - u).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                for p in &self.intro_pieces {
                    if t < p.start_sec {
                        continue;
                    }
                    let u = ((t - p.start_sec) / (p.land_sec - p.start_sec).max(0.05)).clamp(0.0, 1.0);
                    let cur_x = if u < 0.65 {
                        p.start_x + (((p.target_x - p.start_x) as f64) * (u / 0.65)).round() as i64
                    } else {
                        p.target_x
                    };
                    let cur_y = self.well_top
                        - ((u * (self.well_top - p.target_y).max(1) as f64).floor() as i64);
                    let rot = if u < 0.45 { p.rotations } else { 0 };
                    let base_rgb = if clear_flash > 0.01 {
                        lerp_rgb([255, 255, 255], [0, 240, 255], 1.0 - clear_flash)
                    } else {
                        TETROMINO_COLORS[p.shape]
                    };
                    let fg = scale_rgb(base_rgb, if clear_flash > 0.01 { clear_flash } else { 1.0 });
                    for &(ox, oy) in &SHAPES[p.shape] {
                        let (rx, ry) = match rot % 4 {
                            1 => (-oy, ox),
                            2 => (-ox, -oy),
                            3 => (oy, -ox),
                            _ => (ox, oy),
                        };
                        for sub in 0..2i64 {
                            let c = Coord::new(cur_x + rx * 2 + sub, cur_y + ry);
                            if c.column > self.well_left
                                && c.column < self.well_right
                                && c.row > self.well_bottom
                                && c.row <= self.well_top
                            {
                                fx_map.insert(c, (if clear_flash > 0.4 { "▓" } else { "█" }, fg));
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

        Some(TetrisFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Tetris {
    config: TetrisConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<TetrisPlan>,
}

impl Tetris {
    pub fn new(config: TetrisConfig) -> Self {
        Tetris {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Tetris {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Tetris {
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
        let plan = TetrisPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let tf = self.plan.as_mut()?.step()?;

        for act in tf.text_actions {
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

        for (i, cell) in tf.overlay_updates {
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
