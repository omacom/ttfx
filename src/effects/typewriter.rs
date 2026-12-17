//! Typewriter effect: types the text out letter-by-letter (or char-by-char on
//! plain prose) with a blinking terminal block cursor, realistic human cadence,
//! an occasional quick typo + backspace correction, and a crisp phosphor flash
//! settling into the final gradient colors.

use std::collections::{HashMap, VecDeque};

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
pub struct TypewriterConfig {
    /// Colors for the final text gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#a8e6cf", "#7bdff2", "#b28dff"],
        value_parser = parse_color
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps per stop pair.
    #[arg(long = "final-gradient-steps", num_args = 1.., default_values_t = [12], value_parser = parse_gradient_steps)]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final text gradient.
    #[arg(long = "final-gradient-direction", default_value = "horizontal", value_parser = parse_gradient_direction)]
    pub final_gradient_direction: GradientDirection,

    /// Color of the blinking terminal block cursor.
    #[arg(long = "cursor-color", default_value = "#f8fafc", value_parser = parse_color)]
    pub cursor_color: Color,

    /// Bright phosphor flash color as each letter is typed.
    #[arg(long = "flash-color", default_value = "#ffffff", value_parser = parse_color)]
    pub flash_color: Color,

    /// Tint shown briefly when a typo is typed before being backspaced.
    #[arg(long = "typo-color", default_value = "#f87171", value_parser = parse_color)]
    pub typo_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CharAction {
    Hide(usize),
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct TypewriterFrame {
    pub char_actions: Vec<CharAction>,
    pub overlay_updates: Vec<(usize, OverlayCell)>,
}

const CURSOR_POOL: usize = 64;
const TYPO_POOL: usize = 160;
pub(crate) const OVERLAY_COUNT: usize = CURSOR_POOL + TYPO_POOL;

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

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 {
        (x as f64 + (y as f64 - x as f64) * t).round().clamp(0.0, 255.0) as u8
    };
    Color::from_rgb(mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]))
}

/// Group characters into connected ASCII-art letters (left-to-right) when the
/// input is tall block lettering, or individual characters in reading order for
/// short / plain text.
fn build_typing_units(coords: &[Coord], canvas: &Canvas) -> (Vec<Vec<usize>>, bool) {
    let n = coords.len();
    if n == 0 {
        return (Vec::new(), false);
    }

    let text_h = canvas.text_top - canvas.text_bottom + 1;
    if text_h >= 3 && n >= 12 {
        let mut by_coord: HashMap<Coord, usize> = HashMap::with_capacity(n);
        for (i, &c) in coords.iter().enumerate() {
            by_coord.insert(c, i);
        }
        let mut visited = vec![false; n];
        let mut comps: Vec<Vec<usize>> = Vec::new();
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
                let cu = coords[u];
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nb = Coord::new(cu.column + dx, cu.row + dy);
                        if let Some(&v) = by_coord.get(&nb) {
                            if !visited[v] {
                                visited[v] = true;
                                queue.push_back(v);
                            }
                        }
                    }
                }
            }
            comps.push(comp);
        }
        // Sort components left-to-right by their left edge (then average col).
        comps.sort_by_key(|comp| {
            let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
            let sum_c: i64 = comp.iter().map(|&i| coords[i].column).sum();
            (min_c, sum_c / comp.len().max(1) as i64)
        });
        if comps.len() >= 2 && comps.len() <= 24 {
            return (comps, true);
        }
    }

    // Fallback: individual characters in reading order (top-to-bottom, left-to-right).
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| (-coords[i].row, coords[i].column));
    let units = order.into_iter().map(|i| vec![i]).collect();
    (units, false)
}

struct TypingUnit {
    members: Vec<usize>,
    max_col: i64,
    min_row: i64,
    max_row: i64,
    type_frame: usize,
    typo_start: Option<usize>,
    typo_end: Option<usize>,
    typo_cells: Vec<(Coord, &'static str)>,
}

pub(crate) struct TypewriterPlan {
    units: Vec<TypingUnit>,
    final_rgb: Vec<[u8; 3]>,
    cursor_color: Color,
    flash_rgb: [u8; 3],
    typo_color: Color,
    is_block_art: bool,
    cursor_width: i64,
    text_bottom: i64,
    text_top: i64,
    text_left: i64,
    flash_frames: usize,
    blink_period: usize,
    cursor_hide_frame: usize,
    total_frames: usize,
    char_state: Vec<Option<Option<Color>>>, // None = hidden, Some(Some(c)) = flash color, Some(None) = final
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl TypewriterPlan {
    pub fn build(
        config: &TypewriterConfig,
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
        let unit_frames = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let (raw_units, is_block_art) = build_typing_units(coords, canvas);
        let num_units = raw_units.len();

        let blink_period = unit_frames(0.46).max(4);
        let intro_blinks = if is_block_art {
            unit_frames(0.85)
        } else {
            unit_frames(0.45)
        };
        let flash_frames = unit_frames(0.32);

        // Pick one interior letter for a brief human typo + backspace on block-art words.
        let typo_unit_idx: Option<usize> = if is_block_art && num_units >= 4 {
            Some(rng.randint(1, (num_units - 2) as i64) as usize)
        } else {
            None
        };

        let mut units = Vec::with_capacity(num_units);
        let mut cursor_t = intro_blinks;

        let base_step_secs = if is_block_art {
            (2.4 / num_units.max(1) as f64).clamp(0.20, 0.36)
        } else {
            (2.2 / num_units.max(1) as f64).clamp(0.03, 0.14)
        };

        for (i, members) in raw_units.into_iter().enumerate() {
            let min_col = members.iter().map(|&idx| coords[idx].column).min().unwrap_or(canvas.text_left);
            let max_col = members.iter().map(|&idx| coords[idx].column).max().unwrap_or(canvas.text_left);
            let min_row = members.iter().map(|&idx| coords[idx].row).min().unwrap_or(canvas.text_bottom);
            let max_row = members.iter().map(|&idx| coords[idx].row).max().unwrap_or(canvas.text_top);

            let mut typo_start = None;
            let mut typo_end = None;
            let mut typo_cells = Vec::new();

            if typo_unit_idx == Some(i) {
                let ts = cursor_t;
                let te = ts + unit_frames(0.34);
                typo_start = Some(ts);
                typo_end = Some(te);
                // Build a plausible wrong-letter silhouette inside the same bounding box
                // (horizontally mirrored + slight bar shift) using pure block glyphs!
                let mid_row = (min_row + max_row) / 2;
                let mut seen = HashMap::new();
                for &idx in &members {
                    let c = coords[idx];
                    let mx = min_col + (max_col - c.column);
                    let my = if (c.row - mid_row).abs() <= 1 {
                        (c.row + 1).min(max_row)
                    } else {
                        c.row
                    };
                    let mc = Coord::new(mx, my);
                    if canvas.coord_is_in_canvas(mc) && !seen.contains_key(&mc) && typo_cells.len() < TYPO_POOL {
                        seen.insert(mc, true);
                        let sym = if (mx + my) % 3 == 0 { "▓" } else { "█" };
                        typo_cells.push((mc, sym));
                    }
                }
                cursor_t = te + unit_frames(0.20);
            }

            let type_frame = cursor_t;
            let jitter = 0.72 + rng.random() * 0.62;
            let pause_extra = if is_block_art && rng.random() < 0.22 {
                0.14
            } else {
                0.0
            };
            cursor_t += unit_frames(base_step_secs * jitter + pause_extra);

            units.push(TypingUnit {
                members,
                max_col,
                min_row,
                max_row,
                type_frame,
                typo_start,
                typo_end,
                typo_cells,
            });
        }

        let last_type_frame = units.last().map(|u| u.type_frame).unwrap_or(intro_blinks);
        let cursor_hide_frame = last_type_frame + unit_frames(1.35);
        let total_frames = cursor_hide_frame + unit_frames(0.55);

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([220, 235, 245])
            })
            .collect();

        let cursor_width = if is_block_art && (canvas.text_top - canvas.text_bottom) >= 5 {
            2
        } else {
            1
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.cursor_color,
            visible: false,
        };

        TypewriterPlan {
            units,
            final_rgb,
            cursor_color: config.cursor_color,
            flash_rgb: color_rgb(&config.flash_color),
            typo_color: config.typo_color,
            is_block_art,
            cursor_width,
            text_bottom: canvas.text_bottom,
            text_top: canvas.text_top,
            text_left: canvas.text_left,
            flash_frames,
            blink_period,
            cursor_hide_frame,
            total_frames,
            char_state: vec![None; n],
            overlay: vec![blank; OVERLAY_COUNT],
            prev_overlay: vec![blank; OVERLAY_COUNT],
            frame: 0,
        }
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<TypewriterFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        let mut char_actions = Vec::new();

        // Determine cursor position & active typo.
        let mut cursor_col = self.text_left;
        let mut cursor_min_row = self.text_bottom;
        let mut cursor_max_row = self.text_top;
        let mut recently_typed = false;

        let mut typo_count = 0usize;

        for unit in &self.units {
            if let (Some(ts), Some(te)) = (unit.typo_start, unit.typo_end) {
                if f >= ts && f < te {
                    recently_typed = f.saturating_sub(ts) < self.blink_period / 2;
                    for &(coord, sym) in &unit.typo_cells {
                        if typo_count < TYPO_POOL {
                            self.overlay[CURSOR_POOL + typo_count] = OverlayCell {
                                coord,
                                sym,
                                fg: self.typo_color,
                                visible: true,
                            };
                            typo_count += 1;
                        }
                    }
                    cursor_col = unit.max_col + if self.is_block_art { 2 } else { 1 };
                    cursor_min_row = unit.min_row;
                    cursor_max_row = unit.max_row;
                    continue;
                }
            }

            if f >= unit.type_frame {
                let age = f - unit.type_frame;
                if age < self.blink_period / 2 {
                    recently_typed = true;
                }
                if self.is_block_art {
                    cursor_col = unit.max_col + 2;
                    cursor_min_row = self.text_bottom;
                    cursor_max_row = self.text_top;
                } else {
                    cursor_col = unit.max_col + 1;
                    cursor_min_row = unit.min_row;
                    cursor_max_row = unit.max_row;
                }

                if age < self.flash_frames {
                    let t = age as f64 / self.flash_frames as f64;
                    let ease = 1.0 - (1.0 - t) * (1.0 - t);
                    for &idx in &unit.members {
                        let c = lerp_rgb(self.flash_rgb, self.final_rgb[idx], ease);
                        let target = Some(Some(c));
                        if self.char_state[idx] != target {
                            self.char_state[idx] = target;
                            char_actions.push(CharAction::ShowColor(idx, c));
                        }
                    }
                } else {
                    for &idx in &unit.members {
                        let target = Some(None);
                        if self.char_state[idx] != target {
                            self.char_state[idx] = target;
                            char_actions.push(CharAction::RestoreFinal(idx));
                        }
                    }
                }
            } else {
                for &idx in &unit.members {
                    if self.char_state[idx].is_some() {
                        self.char_state[idx] = None;
                        char_actions.push(CharAction::Hide(idx));
                    }
                }
            }
        }

        // Render blinking vertical block cursor until `cursor_hide_frame`.
        // Skip when the cursor advances past `canvas.right` so tight canvases never cover the last letter.
        if f < self.cursor_hide_frame && !self.units.is_empty() && cursor_col <= canvas.right {
            let blink_on = recently_typed || ((f / self.blink_period) % 2 == 0);
            if blink_on {
                let mut cur_idx = 0usize;
                for row in cursor_min_row..=cursor_max_row {
                    for dx in 0..self.cursor_width {
                        let coord = Coord::new(cursor_col + dx, row);
                        if cur_idx < CURSOR_POOL && canvas.coord_is_in_canvas(coord) {
                            self.overlay[cur_idx] = OverlayCell {
                                coord,
                                sym: "█",
                                fg: self.cursor_color,
                                visible: true,
                            };
                            cur_idx += 1;
                        }
                    }
                }
            }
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

        Some(TypewriterFrame {
            char_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Typewriter {
    config: TypewriterConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<TypewriterPlan>,
}

impl Typewriter {
    pub fn new(config: TypewriterConfig) -> Self {
        Typewriter {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Typewriter {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Typewriter {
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
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        self.overlay_ids.clear();
        for i in 0..OVERLAY_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = if i < CURSOR_POOL { 3 } else { 2 };
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = TypewriterPlan::build(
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
        let canvas = ctx.terminal.canvas.clone();
        let tf = self.plan.as_mut()?.step(&canvas)?;

        for act in tf.char_actions {
            match act {
                CharAction::Hide(idx) => {
                    let (id, _) = self.chars[idx];
                    ctx.terminal.set_character_visibility(id, false);
                }
                CharAction::ShowColor(idx, color) => {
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
                CharAction::RestoreFinal(idx) => {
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
