//! Mushroom decay effect: letters decay and smoothly flop down onto the ground,
//! then toadstool mushroom versions of the letters sprout in pure text/block
//! style standing directly on top of the fallen previous letters.

use std::collections::{HashMap, VecDeque};

use clap::Args;

use crate::cli::parse_color;
use crate::engine::animation::ExistingColorHandling;
use crate::engine::canvas::Canvas;
use crate::engine::character::CharId;
use crate::engine::ctx::{EffectHooks, EngineCtx};
use crate::engine::effect::Effect;
use crate::engine::error::EngineError;
use crate::engine::events::EffectCallback;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair};
use crate::utils::rng::Rng;

#[derive(Args, Debug, Clone)]
pub struct MushroomConfig {
    /// Crimson cap color for the toadstool mushroom letters.
    #[arg(long = "cap-color", default_value = "DC2626", value_parser = parse_color)]
    pub cap_color: Color,

    /// Spot highlight color on the mushroom caps.
    #[arg(long = "spot-color", default_value = "FFF9F0", value_parser = parse_color)]
    pub spot_color: Color,

    /// Creamy stalk/stem color for the lower halves of the mushroom letters.
    #[arg(long = "stem-color", default_value = "EFE3CE", value_parser = parse_color)]
    pub stem_color: Color,

    /// Warm beige gill color beneath the mushroom caps.
    #[arg(long = "gill-color", default_value = "D6B892", value_parser = parse_color)]
    pub gill_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CellVisual {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub bg: Option<Color>,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LetterCellUpdate {
    pub idx: usize,
    pub coord: Coord,
    pub sym_override: Option<&'static str>,
    pub fg: Option<Color>, // None = restore original input ColorPair (dynamic mode)
    pub bg: Option<Color>,
    pub visible: bool,
}

pub(crate) struct MushroomFrame {
    pub letter_updates: Vec<LetterCellUpdate>,
    pub decor_updates: Vec<(usize, CellVisual)>,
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
        [220, 38, 38]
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

/// Segment input characters into connected letter components (8-connected, left-to-right).
fn build_letter_groups(coords: &[Coord]) -> Vec<Vec<usize>> {
    let n = coords.len();
    if n == 0 {
        return Vec::new();
    }
    let mut coord_to_idx: HashMap<Coord, usize> = HashMap::with_capacity(n);
    for (i, &c) in coords.iter().enumerate() {
        coord_to_idx.insert(c, i);
    }

    let mut visited = vec![false; n];
    let mut raw: Vec<Vec<usize>> = Vec::new();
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
        raw.push(comp);
    }

    raw.sort_by_key(|g| g.iter().map(|&i| coords[i].column).min().unwrap_or(0));
    raw
}

struct LetterInfo {
    members: Vec<usize>,
    min_col: i64,
    max_col: i64,
    min_row: i64,
    max_row: i64,
    /// Ground row directly beneath this letter where its flopped corpse rests.
    rest_row: i64,
    flop_dir: f64,
    decay_start: usize,
    flop_start: usize,
    flop_end: usize,
    sprout_start: usize,
    sprout_end: usize,
}

#[derive(Clone, Copy)]
enum MushroomPart {
    Cap,
    Spot,
    Gill,
    Stem,
}

struct FallenCell {
    coord: Coord,
    sym: &'static str,
    fg: Color,
    appear_frame: usize,
}

pub(crate) struct MushroomPlan {
    coords: Vec<Coord>,
    letters: Vec<LetterInfo>,
    part_role: Vec<MushroomPart>,
    decay_jitter: Vec<f64>,
    fresh_rgb: Vec<[u8; 3]>,
    decay_rgb: Vec<[u8; 3]>,
    cap_rgb: [u8; 3],
    cap_hi_rgb: [u8; 3],
    spot_rgb: [u8; 3],
    stem_rgb: [u8; 3],
    stem_shade_rgb: [u8; 3],
    gill_rgb: [u8; 3],
    /// Actual fallen decayed letter fragments resting flat beneath the sprouted mushrooms.
    fallen_cells: Vec<FallenCell>,
    decor_cells: Vec<CellVisual>,
    prev_decor_cells: Vec<CellVisual>,
    prev_letter_state: Vec<Option<(Coord, Option<&'static str>, Option<Color>, Option<Color>, bool)>>,
    dynamic: bool,
    total_frames: usize,
    frame: usize,
}

/// Compute smooth, jump-free flop position of `home` as `t` goes 0.0 -> 1.0.
/// At `t = 0.0`, this returns `home` verbatim (zero downward snap!).
/// At `t = 1.0`, the letter lies collapsed horizontally along `rest_row` directly beneath its base.
fn flop_coord(home: Coord, letter: &LetterInfo, t: f64, canvas: &Canvas) -> Coord {
    let eased = t * t;
    let theta = eased * std::f64::consts::FRAC_PI_2;
    let pivot_x = (letter.min_col + letter.max_col) as f64 * 0.5;
    let h = (home.row - letter.min_row) as f64;
    let base_y = letter.min_row as f64 - (letter.min_row - letter.rest_row) as f64 * eased;
    let fx = pivot_x
        + (home.column as f64 - pivot_x) * theta.cos()
        + h * 1.15 * letter.flop_dir * theta.sin();
    let fy = base_y + h * theta.cos();
    Coord::new(
        fx.round().clamp(canvas.left as f64, canvas.right as f64) as i64,
        fy.round().clamp(canvas.bottom as f64, canvas.top as f64) as i64,
    )
}

impl MushroomPlan {
    pub fn build(
        config: &MushroomConfig,
        canvas: &Canvas,
        coords: &[Coord],
        dynamic: bool,
        frame_rate: i64,
        rng: &mut Rng,
    ) -> Self {
        let n = coords.len();
        let fps = if frame_rate > 0 {
            frame_rate as f64
        } else {
            60.0
        };
        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let groups = build_letter_groups(coords);
        let num_letters = groups.len().max(1);

        let initial_hold = unit(0.45);
        let decay_dur = unit(1.00);
        let flop_dur = unit(0.95);
        let mulch_pause = unit(0.45);
        let sprout_dur = unit(1.15);
        let final_hold = unit(1.90);

        let stagger = if num_letters > 1 {
            unit(0.65) / (num_letters - 1)
        } else {
            0
        };

        let mut letters = Vec::with_capacity(groups.len());
        let mut max_flop_end = initial_hold + decay_dur + flop_dur;
        for (i, members) in groups.into_iter().enumerate() {
            let min_col = members.iter().map(|&idx| coords[idx].column).min().unwrap_or(1);
            let max_col = members.iter().map(|&idx| coords[idx].column).max().unwrap_or(1);
            let min_row = members.iter().map(|&idx| coords[idx].row).min().unwrap_or(1);
            let max_row = members.iter().map(|&idx| coords[idx].row).max().unwrap_or(1);
            let rest_row = (min_row - 1).max(canvas.bottom);
            let decay_start = initial_hold + (i * stagger) / 2;
            let flop_start = decay_start + decay_dur;
            let flop_end = flop_start + flop_dur;
            max_flop_end = max_flop_end.max(flop_end);
            let flop_dir = if i % 2 == 0 { 1.0 } else { -1.0 };
            letters.push(LetterInfo {
                members,
                min_col,
                max_col,
                min_row,
                max_row,
                rest_row,
                flop_dir,
                decay_start,
                flop_start,
                flop_end,
                sprout_start: 0,
                sprout_end: 0,
            });
        }

        let sprout_begin_frame = max_flop_end + mulch_pause;
        let mut max_sprout_end = sprout_begin_frame + sprout_dur;
        for (i, letter) in letters.iter_mut().enumerate() {
            letter.sprout_start = sprout_begin_frame + i * stagger;
            letter.sprout_end = letter.sprout_start + sprout_dur;
            max_sprout_end = max_sprout_end.max(letter.sprout_end);
        }
        let total_frames = max_sprout_end + final_hold;

        // Classify every character into mushroom cap / white block spot / gill / stem!
        let mut part_role = vec![MushroomPart::Stem; n];
        for letter in &letters {
            let h = (letter.max_row - letter.min_row).max(1);
            let cap_bottom = letter.min_row + (h * 56) / 100;
            let gill_row = (cap_bottom - 1).max(letter.min_row);
            for &idx in &letter.members {
                let c = coords[idx];
                if letter.max_row == letter.min_row {
                    part_role[idx] = if (c.column - letter.min_col) % 3 == 1 {
                        MushroomPart::Spot
                    } else {
                        MushroomPart::Cap
                    };
                } else if c.row >= cap_bottom {
                    // Clean block-style white spots across the crimson mushroom cap (no circle glyphs!).
                    let rx = (c.column - letter.min_col).rem_euclid(4);
                    let ry = (c.row - cap_bottom).rem_euclid(2);
                    let is_spot = (rx == 1 && ry == 1) || (rx == 3 && ry == 0);
                    part_role[idx] = if is_spot && c.row < letter.max_row {
                        MushroomPart::Spot
                    } else if rx == 2 && c.row == letter.max_row && rng.random() < 0.4 {
                        MushroomPart::Spot
                    } else {
                        MushroomPart::Cap
                    };
                } else if c.row == gill_row && h >= 3 {
                    part_role[idx] = MushroomPart::Gill;
                } else {
                    part_role[idx] = MushroomPart::Stem;
                }
            }
        }

        let cap_rgb = color_rgb(&config.cap_color);
        let cap_hi_rgb = color_rgb(&lerp_rgb(cap_rgb, [255, 130, 120], 0.25));
        let spot_rgb = color_rgb(&config.spot_color);
        let stem_rgb = color_rgb(&config.stem_color);
        let stem_shade_rgb = color_rgb(&lerp_rgb(stem_rgb, [120, 95, 70], 0.25));
        let gill_rgb = color_rgb(&config.gill_color);

        let mut fresh_rgb = Vec::with_capacity(n);
        let mut decay_rgb = Vec::with_capacity(n);
        let mut decay_jitter = Vec::with_capacity(n);
        let span_y = (canvas.text_top - canvas.text_bottom + 1).max(1) as f64;
        for &c in coords {
            let yn = ((c.row - canvas.text_bottom) as f64 / span_y).clamp(0.0, 1.0);
            let f_col = lerp_rgb([92, 184, 132], [218, 245, 224], yn);
            fresh_rgb.push(color_rgb(&f_col));
            let r = rng.random();
            let d_col = if r < 0.35 {
                [92, 74, 48] // withered wood brown
            } else if r < 0.70 {
                [72, 86, 50] // mossy decay olive
            } else {
                [68, 52, 36] // dark mulch umber
            };
            decay_rgb.push(d_col);
            decay_jitter.push(rng.random());
        }

        // Preserve the ACTUAL fallen decayed letters lying flat along `rest_row`
        // (and 1 row below when canvas permits) so the sprouted mushroom letters
        // visibly stand directly on top of the fallen previous letters!
        let mut fallen_by_coord: HashMap<Coord, (usize, Color, &'static str)> = HashMap::new();
        for letter in &letters {
            if letter.rest_row >= letter.min_row {
                // Ultra-tight canvas with no row below text: skip separate floor layer.
                continue;
            }
            for &idx in &letter.members {
                let end_pos = flop_coord(coords[idx], letter, 1.0, canvas);
                let h = coords[idx].row - letter.min_row;
                // Slightly spread the fallen silhouette across rest_row and rest_row-1 so
                // it unmistakably looks like the collapsed fallen letter beneath the mushroom!
                let settled_y = if h >= 5 && letter.rest_row - 1 >= canvas.bottom {
                    letter.rest_row - 1
                } else {
                    letter.rest_row
                };
                let coord = Coord::new(end_pos.column, settled_y);
                if !canvas.coord_is_in_canvas(coord) {
                    continue;
                }
                let sym = if h >= 5 {
                    "▒"
                } else if h >= 2 {
                    "▓"
                } else {
                    "█"
                };
                let fg = lerp_rgb(decay_rgb[idx], [118, 100, 68], 0.35);
                fallen_by_coord
                    .entry(coord)
                    .and_modify(|e| {
                        if letter.flop_end < e.0 {
                            e.0 = letter.flop_end;
                        }
                    })
                    .or_insert((letter.flop_end, fg, sym));
            }
        }

        let mut fallen_cells: Vec<FallenCell> = fallen_by_coord
            .into_iter()
            .map(|(coord, (appear_frame, fg, sym))| FallenCell {
                coord,
                sym,
                fg,
                appear_frame,
            })
            .collect();
        fallen_cells.sort_by_key(|c| (c.coord.row, c.coord.column));

        let blank = CellVisual {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.stem_color,
            bg: None,
            visible: false,
        };
        let decor_len = fallen_cells.len();

        MushroomPlan {
            coords: coords.to_vec(),
            letters,
            part_role,
            decay_jitter,
            fresh_rgb,
            decay_rgb,
            cap_rgb,
            cap_hi_rgb,
            spot_rgb,
            stem_rgb,
            stem_shade_rgb,
            gill_rgb,
            fallen_cells,
            decor_cells: vec![blank; decor_len],
            prev_decor_cells: vec![blank; decor_len],
            prev_letter_state: vec![None; n],
            dynamic,
            total_frames,
            frame: 0,
        }
    }

    pub fn decor_count(&self) -> usize {
        self.decor_cells.len()
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<MushroomFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let mut letter_updates = Vec::new();

        for letter in &self.letters {
            let letter_h = (letter.max_row - letter.min_row + 1).max(1) as f64;

            for &idx in &letter.members {
                let home = self.coords[idx];
                let jitter = self.decay_jitter[idx];

                let desired: (Coord, Option<&'static str>, Option<Color>, Option<Color>, bool) =
                    if f < letter.decay_start {
                        let rgb = self.fresh_rgb[idx];
                        (home, None, Some(Color::from_rgb(rgb[0], rgb[1], rgb[2])), None, true)
                    } else if f < letter.flop_start {
                        // Smooth decay in place — zero jumping!
                        let span = (letter.flop_start - letter.decay_start).max(1) as f64;
                        let raw = ((f - letter.decay_start) as f64 / span).clamp(0.0, 1.0);
                        let local = ((raw - jitter * 0.35) / 0.65).clamp(0.0, 1.0);
                        let fg = lerp_rgb(self.fresh_rgb[idx], self.decay_rgb[idx], local);
                        let sym = if local > 0.78 {
                            Some("▒")
                        } else if local > 0.48 {
                            Some("▓")
                        } else {
                            None
                        };
                        (home, sym, Some(fg), None, true)
                    } else if f < letter.flop_end {
                        // Continuous jump-free flopping down onto `rest_row`!
                        let span = (letter.flop_end - letter.flop_start).max(1) as f64;
                        let t = ((f - letter.flop_start) as f64 / span).clamp(0.0, 1.0);
                        let pos = flop_coord(home, letter, t, canvas);
                        let sym = if t > 0.65 {
                            Some("░")
                        } else {
                            Some("▒")
                        };
                        let fg = lerp_rgb(self.decay_rgb[idx], [56, 43, 30], t * 0.55);
                        (pos, sym, Some(fg), None, true)
                    } else if f < letter.sprout_start {
                        // Fallen letter is now rendered persistently on layer 1 beneath.
                        (
                            flop_coord(home, letter, 1.0, canvas),
                            Some("░"),
                            Some(Color::from_rgb(56, 43, 30)),
                            None,
                            false,
                        )
                    } else {
                        // Pure text/block mushroom letter sprouts directly out of the fallen letter!
                        let span = (letter.sprout_end - letter.sprout_start).max(1) as f64;
                        let sprout_frac = ((f - letter.sprout_start) as f64 / span).clamp(0.0, 1.0);
                        let eased = 1.0 - (1.0 - sprout_frac) * (1.0 - sprout_frac);
                        let y_norm = (home.row - letter.min_row) as f64 / letter_h;
                        let visible = eased >= y_norm * 0.92 || f >= letter.sprout_end;

                        // Smooth upward growth rooted cleanly at `letter.min_row` (standing right on `rest_row`!)
                        let rise_offset = if visible && sprout_frac < 1.0 {
                            let local = ((eased - y_norm * 0.92) / 0.22).clamp(0.0, 1.0);
                            -((1.0 - local) * 1.2).round() as i64
                        } else {
                            0
                        };
                        let pos = Coord::new(
                            home.column,
                            (home.row + rise_offset).max(letter.min_row),
                        );

                        if self.dynamic && f >= letter.sprout_end {
                            (pos, None, None, None, visible)
                        } else {
                            let fg = match self.part_role[idx] {
                                MushroomPart::Cap => {
                                    let shade = if home.row == letter.max_row {
                                        self.cap_hi_rgb
                                    } else {
                                        self.cap_rgb
                                    };
                                    Color::from_rgb(shade[0], shade[1], shade[2])
                                }
                                MushroomPart::Spot => Color::from_rgb(
                                    self.spot_rgb[0],
                                    self.spot_rgb[1],
                                    self.spot_rgb[2],
                                ),
                                MushroomPart::Gill => Color::from_rgb(
                                    self.gill_rgb[0],
                                    self.gill_rgb[1],
                                    self.gill_rgb[2],
                                ),
                                MushroomPart::Stem => {
                                    let shade = if (home.column - letter.min_col) % 2 == 0 {
                                        self.stem_rgb
                                    } else {
                                        self.stem_shade_rgb
                                    };
                                    Color::from_rgb(shade[0], shade[1], shade[2])
                                }
                            };

                            // Always uses the original input text/block symbol — zero circle glyphs!
                            (pos, None, Some(fg), None, visible)
                        }
                    };

                if self.prev_letter_state[idx] != Some(desired) {
                    self.prev_letter_state[idx] = Some(desired);
                    letter_updates.push(LetterCellUpdate {
                        idx,
                        coord: desired.0,
                        sym_override: desired.1,
                        fg: desired.2,
                        bg: desired.3,
                        visible: desired.4,
                    });
                }
            }
        }

        // Keep fallen decayed previous letters visible on layer 1 directly beneath the mushrooms.
        for (i, fc) in self.fallen_cells.iter().enumerate() {
            self.decor_cells[i] = CellVisual {
                coord: fc.coord,
                sym: fc.sym,
                fg: fc.fg,
                bg: None,
                visible: f >= fc.appear_frame && canvas.coord_is_in_canvas(fc.coord),
            };
        }

        let mut decor_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .decor_cells
            .iter()
            .zip(self.prev_decor_cells.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                decor_updates.push((i, cur));
            }
        }

        Some(MushroomFrame {
            letter_updates,
            decor_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Mushroom {
    config: MushroomConfig,
    chars: Vec<(CharId, ColorPair)>,
    decor_ids: Vec<CharId>,
    plan: Option<MushroomPlan>,
}

impl Mushroom {
    pub fn new(config: MushroomConfig) -> Self {
        Mushroom {
            config,
            chars: Vec::new(),
            decor_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Mushroom {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Mushroom {
    fn build(&mut self, ctx: &mut EngineCtx) -> Result<(), EngineError> {
        let dynamic = ctx.terminal.config.existing_color_handling == ExistingColorHandling::Dynamic;
        let characters = ctx.terminal.get_characters(
            &mut ctx.rng,
            CharacterFilter::default(),
            CharacterSort::TopToBottomLeftToRight,
        );

        self.chars.clear();
        let mut coords = Vec::with_capacity(characters.len());
        for id in characters {
            let (input_fg, input_bg, coord) = {
                let ch = &ctx.terminal.arena[id.0 as usize];
                (
                    ch.animation.input_fg_color,
                    ch.animation.input_bg_color,
                    ch.input_coord,
                )
            };
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, true);
            self.chars.push((id, ColorPair::new(input_fg, input_bg)));
            coords.push(coord);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = MushroomPlan::build(
            &self.config,
            &canvas,
            &coords,
            dynamic,
            frame_rate,
            &mut ctx.rng,
        );

        self.decor_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.decor_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 1;
            ctx.terminal.set_character_visibility(id, false);
            self.decor_ids.push(id);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let canvas = ctx.terminal.canvas.clone();
        let mf = self.plan.as_mut()?.step(&canvas)?;

        for upd in mf.letter_updates {
            let (id, saved_colors) = self.chars[upd.idx];
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            ch.motion.set_coordinate(upd.coord);
            let input_sym = ch.input_symbol.clone();
            let sym = upd.sym_override.unwrap_or(&input_sym);
            let uses_pre = ch.uses_input_preexisting_colors;
            let pair = match upd.fg {
                Some(fg) => ColorPair::new(Some(fg), upd.bg),
                None => saved_colors,
            };
            ch.animation
                .set_appearance(&input_sym, uses_pre, Some(sym), Some(pair));
            ctx.terminal.set_character_visibility(id, upd.visible);
        }

        for (i, cell) in mf.decor_updates {
            let id = self.decor_ids[i];
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            ch.motion.set_coordinate(cell.coord);
            ch.animation.set_appearance(
                cell.sym,
                false,
                Some(cell.sym),
                Some(ColorPair::new(Some(cell.fg), cell.bg)),
            );
            ctx.terminal.set_character_visibility(id, cell.visible);
        }

        Some(ctx.frame())
    }
}
