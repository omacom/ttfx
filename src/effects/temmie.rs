//! Temmie effect: a jiggling Temmie (from Undertale) scurries around the screen,
//! vibrating energetically and writing the letters wherever it moves.

use std::collections::{BTreeMap, HashMap, VecDeque};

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
pub struct TemmieConfig {
    /// Sparkle flash color when Temmie writes a character.
    #[arg(long = "sparkle-color", default_value = "FFF3B0", value_parser = parse_color)]
    pub sparkle_color: Color,

    /// Space separated, unquoted, list of colors for the final color gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        value_parser = parse_color,
        default_values = ["8A008A", "00D1FF", "FFFFFF"]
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

    /// Direction of the final gradient.
    #[arg(
        long = "final-gradient-direction",
        default_value = "diagonal",
        value_parser = parse_gradient_direction
    )]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SpriteCell {
    pub dx: i64,
    pub dy: i64,
    pub sym: &'static str,
    pub fg: Color,
    pub bg: Option<Color>,
}

/// 40 cells forming Temmie's 5-row x 11-column sprite.
pub(crate) const SPRITE_CELL_COUNT: usize = 40;
pub(crate) const CHEER_TEXT: [&str; 4] = ["h", "O", "I", "!"];

fn sprite_frame(anim: usize) -> [SpriteCell; SPRITE_CELL_COUNT] {
    let white = Color::from_rgb(255, 255, 255);
    let hair = Color::from_rgb(132, 142, 160);
    let ink = Color::from_rgb(24, 24, 37);
    let blush = Color::from_rgb(255, 143, 171);
    let blue = Color::from_rgb(59, 130, 246);
    let yellow = Color::from_rgb(255, 224, 102);

    let ear_mid = if anim % 2 == 0 { "_" } else { " " };
    let face_syms: [&str; 7] = match anim % 4 {
        0 => ["o", " ", "w", " ", "o", " ", " "],
        1 => [" ", "o", " ", "w", " ", "o", " "],
        2 => [" ", " ", "o", " ", "w", " ", "o"],
        _ => [" ", "^", " ", "w", " ", "^", " "],
    };
    let cheek_syms: [&str; 7] = match anim % 4 {
        0 => ["~", " ", " ", " ", "~", " ", " "],
        2 => [" ", " ", "~", " ", " ", " ", "~"],
        _ => [" ", "~", " ", " ", " ", "~", " "],
    };
    let (leg_l, leg_r) = match anim % 4 {
        1 => ("/", "\\"),
        3 => ("\\", "/"),
        _ => ("|", "|"),
    };

    let cell = |dx, dy, sym, fg, bg| SpriteCell {
        dx,
        dy,
        sym,
        fg,
        bg,
    };

    [
        // dy = +2: pointy white cat ears (7 cells)
        cell(-3, 2, "/", white, None),
        cell(-2, 2, "\\", white, None),
        cell(-1, 2, "_", white, None),
        cell(0, 2, ear_mid, white, None),
        cell(1, 2, "_", white, None),
        cell(2, 2, "/", white, None),
        cell(3, 2, "\\", white, None),
        // dy = +1: side dog ears + gray bob hair + vibrating white face (11 cells)
        cell(-5, 1, "(", white, None),
        cell(-4, 1, "█", hair, None),
        cell(-3, 1, face_syms[0], ink, Some(white)),
        cell(-2, 1, face_syms[1], ink, Some(white)),
        cell(-1, 1, face_syms[2], ink, Some(white)),
        cell(0, 1, face_syms[3], ink, Some(white)),
        cell(1, 1, face_syms[4], ink, Some(white)),
        cell(2, 1, face_syms[5], ink, Some(white)),
        cell(3, 1, face_syms[6], ink, Some(white)),
        cell(4, 1, "█", hair, None),
        cell(5, 1, ")", white, None),
        // dy = 0: bob hair + rosy blush cheeks on white lower face (9 cells)
        cell(-4, 0, "█", hair, None),
        cell(-3, 0, cheek_syms[0], blush, Some(white)),
        cell(-2, 0, cheek_syms[1], blush, Some(white)),
        cell(-1, 0, cheek_syms[2], blush, Some(white)),
        cell(0, 0, cheek_syms[3], blush, Some(white)),
        cell(1, 0, cheek_syms[4], blush, Some(white)),
        cell(2, 0, cheek_syms[5], blush, Some(white)),
        cell(3, 0, cheek_syms[6], blush, Some(white)),
        cell(4, 0, "█", hair, None),
        // dy = -1: iconic blue & yellow striped Temmie sweater (9 cells)
        cell(-4, -1, "▄", yellow, Some(blue)),
        cell(-3, -1, "▄", yellow, Some(blue)),
        cell(-2, -1, "▄", yellow, Some(blue)),
        cell(-1, -1, "▄", yellow, Some(blue)),
        cell(0, -1, "▄", yellow, Some(blue)),
        cell(1, -1, "▄", yellow, Some(blue)),
        cell(2, -1, "▄", yellow, Some(blue)),
        cell(3, -1, "▄", yellow, Some(blue)),
        cell(4, -1, "▄", yellow, Some(blue)),
        // dy = -2: four tiny scurrying white legs (4 cells)
        cell(-3, -2, leg_l, white, None),
        cell(-2, -2, leg_l, white, None),
        cell(2, -2, leg_r, white, None),
        cell(3, -2, leg_r, white, None),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextUpdate {
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct TemmieFrame {
    pub text_updates: Vec<TextUpdate>,
    pub sprite_pos: Option<Coord>,
    pub sprite_cells: [SpriteCell; SPRITE_CELL_COUNT],
    pub show_cheer: bool,
    pub cheer_origin: Coord,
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
        [255, 255, 255]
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

/// Group input characters into connected letter components (8-connected) ordered
/// left-to-right, and build a natural stroke-like waypoint path through all of them.
fn build_writing_waypoints(coords: &[Coord]) -> (Vec<(f64, f64)>, Vec<Vec<usize>>) {
    let n = coords.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }

    let mut coord_to_idx: HashMap<Coord, usize> = HashMap::with_capacity(n);
    for (i, &c) in coords.iter().enumerate() {
        coord_to_idx.insert(c, i);
    }

    let mut visited = vec![false; n];
    let mut components: Vec<Vec<usize>> = Vec::new();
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
        components.push(comp);
    }

    // Order letters left-to-right (and top-to-bottom for multiline text).
    components.sort_by_key(|comp| {
        let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
        let max_r = comp.iter().map(|&i| coords[i].row).max().unwrap_or(0);
        (min_c, -max_r)
    });

    // Within each letter, sweep columns in serpentine order so Temmie traces
    // every letter smoothly without frantic teleporting.
    let mut waypoints: Vec<(f64, f64)> = Vec::new();
    let mut owners: Vec<Vec<usize>> = Vec::new();

    for comp in components {
        let mut by_col: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
        for idx in comp {
            by_col.entry(coords[idx].column).or_default().push(idx);
        }
        for (col_ord, (_col, mut col_indices)) in by_col.into_iter().enumerate() {
            col_indices.sort_by_key(|&i| coords[i].row);
            if col_ord % 2 == 0 {
                col_indices.reverse();
            }
            // Group every 3 vertical characters per column into one waypoint so
            // Temmie moves briskly while still visibly tracing up and down each stroke.
            for chunk in col_indices.chunks(3) {
                let mut sum_x = 0.0;
                let mut sum_y = 0.0;
                for &i in chunk {
                    sum_x += coords[i].column as f64;
                    sum_y += coords[i].row as f64;
                }
                let k = chunk.len() as f64;
                waypoints.push((sum_x / k, sum_y / k));
                owners.push(chunk.to_vec());
            }
        }
    }

    (waypoints, owners)
}

pub(crate) struct TemmiePlan {
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    sparkle_rgb: [u8; 3],
    revealed_at: Vec<Option<usize>>,
    rendered_color: Vec<Option<Color>>,
    /// Polyline waypoints: [entry, write_0..write_{m-1}, victory_spot, exit]
    points: Vec<(f64, f64)>,
    cum_dist: Vec<f64>,
    waypoint_owners: Vec<Vec<usize>>,
    entry_dist: f64,
    write_end_dist: f64,
    victory_dist: f64,
    total_dist: f64,
    write_end_frame: usize,
    victory_end_frame: usize,
    exit_end_frame: usize,
    total_frames: usize,
    settle_frames: usize,
    jiggle_period: usize,
    anim_period: usize,
    jiggle_offsets: Vec<(i64, i64)>,
    canvas_top: i64,
    frame: usize,
}

impl TemmiePlan {
    pub fn build(
        config: &TemmieConfig,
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

        let (write_pts, waypoint_owners) = build_writing_waypoints(coords);
        let first_pt = write_pts
            .first()
            .copied()
            .unwrap_or((canvas.text_center_column as f64, canvas.text_center_row as f64));

        let entry_pt = ((canvas.left - 6) as f64, first_pt.1);
        let victory_x = (canvas.text_right + 8).min(canvas.right - 6).max(canvas.left + 6) as f64;
        let victory_pt = (victory_x, canvas.text_center_row as f64);
        let exit_pt = ((canvas.right + 7) as f64, canvas.text_center_row as f64);

        let mut points = Vec::with_capacity(write_pts.len() + 3);
        points.push(entry_pt);
        points.extend(write_pts);
        let write_last_idx = points.len() - 1;
        points.push(victory_pt);
        let victory_idx = points.len() - 1;
        points.push(exit_pt);

        let mut cum_dist = Vec::with_capacity(points.len());
        cum_dist.push(0.0);
        for i in 1..points.len() {
            let dx = points[i].0 - points[i - 1].0;
            let dy = (points[i].1 - points[i - 1].1) * 1.8;
            let d = dx.hypot(dy).max(0.25);
            cum_dist.push(cum_dist[i - 1] + d);
        }

        let entry_dist = if points.len() > 1 { cum_dist[1] } else { 0.0 };
        let write_end_dist = cum_dist[write_last_idx];
        let victory_dist = cum_dist[victory_idx];
        let total_dist = *cum_dist.last().unwrap_or(&0.0);

        let write_secs = (2.4 + n as f64 * 0.0085).clamp(2.8, 5.2);
        let write_end_frame = ((write_secs * fps).round() as usize).max(20);
        let victory_frames = ((0.85 * fps).round() as usize).max(8);
        let exit_frames = ((0.65 * fps).round() as usize).max(8);
        let hold_frames = ((1.25 * fps).round() as usize).max(1);

        let victory_end_frame = write_end_frame + victory_frames;
        let exit_end_frame = victory_end_frame + exit_frames;
        let total_frames = exit_end_frame + hold_frames;

        let settle_frames = ((0.35 * fps).round() as usize).max(3);
        let jiggle_period = ((0.038 * fps).round() as usize).max(1);
        let anim_period = ((0.085 * fps).round() as usize).max(1);

        let jiggle_count = (total_frames / jiggle_period) + 4;
        let mut jiggle_offsets = Vec::with_capacity(jiggle_count);
        for _ in 0..jiggle_count {
            let jx = rng.randint(-1, 1);
            // Keep vertical jiggle lighter so Temmie stays readable at 1:2 cell aspect.
            let jy = if rng.random() < 0.35 {
                rng.randint(-1, 1)
            } else {
                0
            };
            jiggle_offsets.push((jx, jy));
        }

        let sparkle_rgb = color_rgb(&config.sparkle_color);
        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([255, 255, 255])
            })
            .collect();

        TemmiePlan {
            coords: coords.to_vec(),
            final_rgb,
            sparkle_rgb,
            revealed_at: vec![None; n],
            rendered_color: vec![None; n],
            points,
            cum_dist,
            waypoint_owners,
            entry_dist,
            write_end_dist,
            victory_dist,
            total_dist,
            write_end_frame,
            victory_end_frame,
            exit_end_frame,
            total_frames,
            settle_frames,
            jiggle_period,
            anim_period,
            jiggle_offsets,
            canvas_top: canvas.top,
            frame: 0,
        }
    }

    fn sample_polyline(&self, dist: f64) -> (Coord, usize) {
        if self.points.is_empty() {
            return (Coord::new(1, 1), 0);
        }
        let d = dist.clamp(0.0, self.total_dist);
        let idx = self
            .cum_dist
            .partition_point(|&cd| cd < d)
            .saturating_sub(1)
            .min(self.points.len().saturating_sub(2));
        let d0 = self.cum_dist[idx];
        let d1 = self.cum_dist[idx + 1];
        let t = if (d1 - d0).abs() < 1e-9 {
            1.0
        } else {
            ((d - d0) / (d1 - d0)).clamp(0.0, 1.0)
        };
        let p0 = self.points[idx];
        let p1 = self.points[idx + 1];
        let x = (p0.0 + (p1.0 - p0.0) * t).round() as i64;
        let y = (p0.1 + (p1.1 - p0.1) * t).round() as i64;
        (Coord::new(x, y), idx)
    }

    pub fn step(&mut self) -> Option<TemmieFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let (jx, jy) = self.jiggle_offsets[(f / self.jiggle_period).min(self.jiggle_offsets.len() - 1)];
        let anim = f / self.anim_period;
        let sprite_cells = sprite_frame(anim);

        let (sprite_pos, show_cheer) = if f < self.write_end_frame {
            let frac = (f + 1) as f64 / self.write_end_frame as f64;
            let dist = frac * self.write_end_dist;
            let (base_pos, seg_idx) = self.sample_polyline(dist);
            let pos = Coord::new(base_pos.column + jx, base_pos.row + jy);

            // Reveal any characters belonging to waypoints Temmie has passed.
            // seg_idx 0 is entry->wp[0]; seg_idx >= 1 means wp[0..seg_idx] are reached.
            let passed_wps = seg_idx.min(self.waypoint_owners.len());
            for wp_i in 0..passed_wps {
                for &char_idx in &self.waypoint_owners[wp_i] {
                    if self.revealed_at[char_idx].is_none() {
                        self.revealed_at[char_idx] = Some(f);
                    }
                }
            }
            // Also reveal any logo characters under Temmie's jiggling paws/body.
            for (char_idx, &c) in self.coords.iter().enumerate() {
                if self.revealed_at[char_idx].is_none()
                    && (c.column - pos.column).abs() <= 3
                    && (c.row - pos.row).abs() <= 2
                {
                    self.revealed_at[char_idx] = Some(f);
                }
            }

            // On the very last write frame, guarantee every single character is written.
            if f + 1 == self.write_end_frame {
                for slot in &mut self.revealed_at {
                    if slot.is_none() {
                        *slot = Some(f);
                    }
                }
            }

            // Brief cheerful "hOI!" right as Temmie enters the canvas.
            let cheer = dist >= self.entry_dist * 0.45 && dist <= self.entry_dist * 1.15;
            (Some(pos), cheer)
        } else if f < self.victory_end_frame {
            // Hop to victory spot and do an enthusiastic happy jiggle!
            let elapsed = f - self.write_end_frame;
            let total_v = (self.victory_end_frame - self.write_end_frame).max(1);
            let hop_frac = ((elapsed + 1) as f64 / (total_v as f64 * 0.35)).min(1.0);
            let dist = self.write_end_dist + hop_frac * (self.victory_dist - self.write_end_dist);
            let (base_pos, _) = self.sample_polyline(dist);
            let hop_y = if hop_frac >= 1.0 && (elapsed / self.anim_period) % 2 == 0 {
                1
            } else {
                0
            };
            let pos = Coord::new(base_pos.column + jx, base_pos.row + jy + hop_y);
            (Some(pos), hop_frac >= 0.85)
        } else if f < self.exit_end_frame {
            // Scamper happily off the right edge of the screen!
            let elapsed = f - self.victory_end_frame;
            let total_e = (self.exit_end_frame - self.victory_end_frame).max(1);
            let frac = (elapsed + 1) as f64 / total_e as f64;
            let dist = self.victory_dist + frac * (self.total_dist - self.victory_dist);
            let (base_pos, _) = self.sample_polyline(dist);
            let pos = Coord::new(base_pos.column + jx, base_pos.row + jy);
            (Some(pos), false)
        } else {
            (None, false)
        };

        let mut text_updates = Vec::new();
        for idx in 0..self.coords.len() {
            let Some(rev_frame) = self.revealed_at[idx] else {
                continue;
            };
            let age = f.saturating_sub(rev_frame);
            if age < self.settle_frames {
                let t = age as f64 / self.settle_frames as f64;
                let color = lerp_rgb(self.sparkle_rgb, self.final_rgb[idx], t * t);
                if self.rendered_color[idx] != Some(color) {
                    self.rendered_color[idx] = Some(color);
                    text_updates.push(TextUpdate::ShowColor(idx, color));
                }
            } else if self.rendered_color[idx].is_some() {
                self.rendered_color[idx] = None;
                text_updates.push(TextUpdate::RestoreFinal(idx));
            }
        }

        let cheer_origin = sprite_pos
            .map(|p| Coord::new(p.column - 2, (p.row + 3).min(self.canvas_top)))
            .unwrap_or(Coord::new(1, 1));
        let show_cheer = show_cheer
            && sprite_pos.is_some_and(|p| p.row + 3 <= self.canvas_top);

        Some(TemmieFrame {
            text_updates,
            sprite_pos,
            sprite_cells,
            show_cheer,
            cheer_origin,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Temmie {
    config: TemmieConfig,
    chars: Vec<(CharId, ColorPair)>,
    sprite_ids: Vec<CharId>,
    cheer_ids: Vec<CharId>,
    plan: Option<TemmiePlan>,
}

impl Temmie {
    pub fn new(config: TemmieConfig) -> Self {
        Temmie {
            config,
            chars: Vec::new(),
            sprite_ids: Vec::new(),
            cheer_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Temmie {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Temmie {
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
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);

        // Allocate Temmie sprite characters at layer 3 (always on top of logo).
        self.sprite_ids.clear();
        for _ in 0..SPRITE_CELL_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.set_character_visibility(id, false);
            self.sprite_ids.push(id);
        }

        // Allocate "hOI!" cheer characters at layer 3.
        self.cheer_ids.clear();
        let cheer_color = ColorPair::new(Some(Color::from_rgb(255, 224, 102)), None);
        for &sym in &CHEER_TEXT {
            let id = ctx.terminal.add_character(sym, offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.arena[id.0 as usize]
                .animation
                .set_appearance(sym, false, Some(sym), Some(cheer_color));
            ctx.terminal.set_character_visibility(id, false);
            self.cheer_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = TemmiePlan::build(
            &self.config,
            &canvas,
            &coords,
            &final_colors,
            frame_rate,
            &mut ctx.rng,
        );
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let tf = self.plan.as_mut()?.step()?;

        for upd in tf.text_updates {
            match upd {
                TextUpdate::ShowColor(idx, color) => {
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
                    ctx.terminal.set_character_visibility(id, true);
                }
                TextUpdate::RestoreFinal(idx) => {
                    let (id, normal) = self.chars[idx];
                    let ch = &mut ctx.terminal.arena[id.0 as usize];
                    let sym = ch.input_symbol.clone();
                    let uses_pre = ch.uses_input_preexisting_colors;
                    ch.animation
                        .set_appearance(&sym, uses_pre, Some(&sym), Some(normal));
                    ctx.terminal.set_character_visibility(id, true);
                }
            }
        }

        if let Some(pos) = tf.sprite_pos {
            for (i, cell) in tf.sprite_cells.iter().enumerate() {
                let id = self.sprite_ids[i];
                let coord = Coord::new(pos.column + cell.dx, pos.row + cell.dy);
                let in_canvas = ctx.terminal.canvas.coord_is_in_canvas(coord);
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.motion.set_coordinate(coord);
                ch.animation.set_appearance(
                    cell.sym,
                    false,
                    Some(cell.sym),
                    Some(ColorPair::new(Some(cell.fg), cell.bg)),
                );
                ctx.terminal.set_character_visibility(id, in_canvas);
            }
        } else {
            for &id in &self.sprite_ids {
                ctx.terminal.set_character_visibility(id, false);
            }
        }

        if tf.show_cheer {
            for (i, &id) in self.cheer_ids.iter().enumerate() {
                let coord = Coord::new(tf.cheer_origin.column + i as i64, tf.cheer_origin.row);
                let in_canvas = ctx.terminal.canvas.coord_is_in_canvas(coord);
                ctx.terminal.arena[id.0 as usize]
                    .motion
                    .set_coordinate(coord);
                ctx.terminal.set_character_visibility(id, in_canvas);
            }
        } else {
            for &id in &self.cheer_ids {
                ctx.terminal.set_character_visibility(id, false);
            }
        }

        Some(ctx.frame())
    }
}
