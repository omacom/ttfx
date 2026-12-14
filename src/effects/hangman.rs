//! Hangman effect: plays a game of Hangman with a random 0-6 mistakes and a
//! 7-part hangman figure on a gallows to reveal the letters of the text.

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

fn parse_mistakes_arg(s: &str) -> Result<String, String> {
    let lower = s.to_ascii_lowercase();
    if lower == "random" {
        return Ok(lower);
    }
    match lower.parse::<usize>() {
        Ok(n) if n <= 7 => Ok(lower),
        _ => Err(format!(
            "invalid mistakes value: '{s}' (expected 'random' or 0..=7)"
        )),
    }
}

#[derive(Args, Debug, Clone)]
pub struct HangmanConfig {
    /// Number of wrong guesses ('random' picks 0..=6; 0..=7 pins an exact count).
    #[arg(long = "mistakes", default_value = "random", value_parser = parse_mistakes_arg)]
    pub mistakes: String,

    /// Color of the gallows frame.
    #[arg(long = "gallows-color", default_value = "9399B2", value_parser = parse_color)]
    pub gallows_color: Color,

    /// Color of the hangman body parts.
    #[arg(long = "body-color", default_value = "CDD6F4", value_parser = parse_color)]
    pub body_color: Color,

    /// Highlight color for correct letter guesses.
    #[arg(long = "correct-color", default_value = "A6E3A1", value_parser = parse_color)]
    pub correct_color: Color,

    /// Highlight color for wrong guesses and newly drawn body parts.
    #[arg(long = "wrong-color", default_value = "F38BA8", value_parser = parse_color)]
    pub wrong_color: Color,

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
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub color: Color,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LetterUpdate {
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct HangmanFrame {
    pub letter_updates: Vec<LetterUpdate>,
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

/// Segment input characters into letter components (8-connected, left-to-right).
/// Wide single components are split so any input text plays cleanly.
fn build_letter_components(coords: &[Coord]) -> Vec<Vec<usize>> {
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

    let mut groups: Vec<Vec<usize>> = Vec::new();
    let single = raw.len() == 1;
    for comp in raw {
        let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
        let max_c = comp.iter().map(|&i| coords[i].column).max().unwrap_or(0);
        let width = max_c - min_c + 1;
        let is_single_row = comp
            .iter()
            .all(|&i| coords[i].row == coords[comp[0]].row);
        if single && is_single_row && width <= 16 {
            // Plain word on one line: each character is its own letter!
            for idx in comp {
                groups.push(vec![idx]);
            }
        } else if single && width > 14 {
            let parts = (width / 7).clamp(2, 7) as usize;
            let chunk_w = ((width as usize) + parts - 1) / parts;
            let mut buckets: Vec<Vec<usize>> = vec![Vec::new(); parts];
            for idx in comp {
                let b = ((coords[idx].column - min_c) as usize / chunk_w).min(parts - 1);
                buckets[b].push(idx);
            }
            for b in buckets {
                if !b.is_empty() {
                    groups.push(b);
                }
            }
        } else {
            groups.push(comp);
        }
    }

    groups.sort_by_key(|g| g.iter().map(|&i| coords[i].column).min().unwrap_or(0));
    groups
}

const UPPER_STRS: [&str; 26] = [
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S",
    "T", "U", "V", "W", "X", "Y", "Z",
];

fn letter_str(ch: char) -> &'static str {
    let u = ch.to_ascii_uppercase();
    if u.is_ascii_uppercase() {
        UPPER_STRS[(u as u8 - b'A') as usize]
    } else {
        "?"
    }
}

const DIGIT_STRS: [&str; 8] = ["0", "1", "2", "3", "4", "5", "6", "7"];

/// The 7-part Hangman body (offsets relative to gallows origin `(gx, gy)`):
/// 1: Head (`O`)
/// 2: Torso (`│`)
/// 3: Left Arm (`/`)
/// 4: Right Arm (`\`)
/// 5: Left Leg (`/`)
/// 6: Right Leg (`\`)
/// 7: Feet/Fatal cap (`┴` / `^` — completing part 7 of 7!)
/// Wait: part 7 sits cleanly as a pair of shoes or hat, or `×` over the head so
/// every one of the 7 parts has its own unmistakable visual!
/// Using 7 distinct cells:
///   1: Head `O` at (8, 4)
///   2: Torso `│` at (8, 3)
///   3: Left Arm `/` at (7, 3)
///   4: Right Arm `\` at (9, 3)
///   5: Left Leg `/` at (7, 2)
///   6: Right Leg `\` at (9, 2)
///   7: Fatal Face `×` replacing Head at (8, 4) — OR Crown/Hat `▲` at (8, 5) —
///      Wait: putting Part 7 as the left/right shoes or a distinct neck/waist
///      keeps all 7 parts additive! Let's make the 7 parts clearly additive:
///   1: Head `O`         (8, 4)
///   2: Upper Torso `│`  (8, 3)
///   3: Left Arm `/`     (7, 3)
///   4: Right Arm `\`    (9, 3)
///   5: Lower Torso `│`  (8, 2)  — wait, taller! Let's check 7-row gallows:
///      Row 6: ┌─────┐
///      Row 5: │     │
///      Row 4: │     O    (1: Head)
///      Row 3: │    /│\   (2: Torso, 3: Left Arm, 4: Right Arm)
///      Row 2: │    / \   (5: Left Leg, 6: Right Leg)
///      Row 1: │   _   _  (7: Shoes / Left+Right Feet — or 7th part: Face `×`!)
/// Actually: on 0..=6 mistakes (random 0-6), parts 1..=6 are:
///   1: Head (`O`)
///   2: Torso (`│`)
///   3: Left Arm (`/`)
///   4: Right Arm (`\`)
///   5: Left Leg (`/`)
///   6: Right Leg (`\`)
/// And part 7 (only shown if mistakes == 7): Dead eyes/mark (`X` over head + `_` shoes)!
/// That means:
/// - 0 mistakes -> 0/7 parts (empty gallows)
/// - 1 mistake  -> 1/7 parts (head)
/// - 2 mistakes -> 2/7 parts (head + torso)
/// - 3 mistakes -> 3/7 parts (+ left arm)
/// - 4 mistakes -> 4/7 parts (+ right arm)
/// - 5 mistakes -> 5/7 parts (+ left leg)
/// - 6 mistakes -> 6/7 parts (+ right leg — full body hanging, 1 mistake left out of 7!)
/// - 7 mistakes -> 7/7 parts (head turns into `X`!)
const GALLOWS_CELLS: [(i64, i64, &str); 16] = [
    // Base (row 0)
    (0, 0, "═"),
    (1, 0, "╧"),
    (2, 0, "═"),
    (3, 0, "═"),
    // Upright post (rows 1..=5)
    (1, 1, "│"),
    (1, 2, "│"),
    (1, 3, "│"),
    (1, 4, "│"),
    (1, 5, "│"),
    // Top beam (row 6)
    (1, 6, "┌"),
    (2, 6, "─"),
    (3, 6, "─"),
    (4, 6, "─"),
    (5, 6, "─"),
    (6, 6, "┐"),
    // Rope (row 5)
    (6, 5, "│"),
];

const BODY_PART_CELLS: [(i64, i64, &str); 6] = [
    (6, 4, "O"),  // Part 1: Head
    (6, 3, "│"),  // Part 2: Torso
    (5, 3, "/"),  // Part 3: Left Arm
    (7, 3, "\\"), // Part 4: Right Arm
    (5, 2, "/"),  // Part 5: Left Leg
    (7, 2, "\\"), // Part 6: Right Leg
];

#[derive(Debug, Clone, Copy)]
enum GuessKind {
    Correct { letter: char, comp_idx: usize },
    Wrong { letter: char, part_num: usize }, // part_num in 1..=7
}

struct TurnEvent {
    start_frame: usize,
    resolve_frame: usize,
    kind: GuessKind,
}

pub(crate) struct HangmanPlan {
    /// Input character indices belonging to each letter component.
    components: Vec<Vec<usize>>,
    revealed_at: Vec<Option<usize>>,
    rendered_color: Vec<Option<Color>>,
    final_rgb: Vec<[u8; 3]>,
    correct_rgb: [u8; 3],
    wrong_rgb: [u8; 3],
    body_rgb: [u8; 3],
    gallows_color: Color,
    blank_color: Color,
    /// All overlay cells (gallows + 6 body parts + underlines + status HUD).
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    body_overlay_start: Option<usize>,
    underline_ranges: Vec<(usize, usize)>,
    /// HUD overlay indices for:
    /// - "GUESS: X ✓" (10 cells)
    /// - "MISSES: _ _ _ _ _ _ (N/7)" (25 cells)
    guess_hud_start: Option<usize>,
    misses_hud_start: Option<usize>,
    turns: Vec<TurnEvent>,
    wrong_letters: Vec<char>,
    body_part_drawn_at: [Option<usize>; 7],
    settle_frames: usize,
    total_frames: usize,
    frame: usize,
}

impl HangmanPlan {
    pub fn build(
        config: &HangmanConfig,
        canvas: &Canvas,
        coords: &[Coord],
        symbols: &[char],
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

        let components = build_letter_components(coords);
        let num_letters = components.len();

        // Assign display letters for each component (recognizing the 7-letter OMARCHY logo!).
        let target_letters: Vec<char> = if num_letters == 7
            && components.iter().any(|c| c.len() > 2)
        {
            vec!['O', 'M', 'A', 'R', 'C', 'H', 'Y']
        } else if components.iter().all(|c| c.len() == 1) {
            components
                .iter()
                .map(|c| {
                    let ch = symbols[c[0]].to_ascii_uppercase();
                    if ch.is_ascii_alphabetic() { ch } else { 'X' }
                })
                .collect()
        } else {
            let defaults = ['O', 'M', 'A', 'R', 'C', 'H', 'Y', 'K', 'T', 'V', 'N', 'S'];
            (0..num_letters)
                .map(|i| defaults[i % defaults.len()])
                .collect()
        };

        // Pick random 0..=6 mistakes (or pinned count from --mistakes).
        let num_mistakes = if config.mistakes == "random" {
            rng.randint(0, 6) as usize
        } else {
            config.mistakes.parse::<usize>().unwrap_or(3).min(7)
        };

        // Choose distinct wrong letters not present in target_letters.
        let mut wrong_pool: Vec<char> = "ESTNILUDPBGKWVZXQJFAOMRCHY"
            .chars()
            .filter(|c| !target_letters.contains(c))
            .collect();
        rng.shuffle(&mut wrong_pool);
        let wrong_letters: Vec<char> = wrong_pool.into_iter().take(num_mistakes).collect();

        // Group components that share the same letter? Keep each component as a
        // reveal step so every letter slot pops individually, shuffled randomly!
        let mut correct_order: Vec<usize> = (0..num_letters).collect();
        if num_letters > 1 {
            rng.shuffle(&mut correct_order);
        }

        // Interleave wrong guesses among correct guesses, ensuring the final
        // guess is always a correct letter (unless 0 letters exist).
        let mut guess_seq: Vec<GuessKind> = Vec::with_capacity(num_letters + num_mistakes);
        let mut slots: Vec<bool> = Vec::new(); // true = correct, false = wrong
        if num_letters > 0 {
            for _ in 0..(num_letters - 1) {
                slots.push(true);
            }
            for _ in 0..num_mistakes {
                slots.push(false);
            }
            if slots.len() > 1 {
                rng.shuffle(&mut slots);
            }
            slots.push(true); // final winning letter!
        } else {
            for _ in 0..num_mistakes {
                slots.push(false);
            }
        }

        let mut c_cursor = 0usize;
        let mut w_cursor = 0usize;
        for is_correct in slots {
            if is_correct && c_cursor < correct_order.len() {
                let comp_idx = correct_order[c_cursor];
                c_cursor += 1;
                guess_seq.push(GuessKind::Correct {
                    letter: target_letters[comp_idx],
                    comp_idx,
                });
            } else if w_cursor < wrong_letters.len() {
                let letter = wrong_letters[w_cursor];
                w_cursor += 1;
                guess_seq.push(GuessKind::Wrong {
                    letter,
                    part_num: w_cursor,
                });
            }
        }

        // Schedule turn timings (~0.45-0.55s per guess, total ~4.5-6.5s).
        let intro_frames = ((0.45 * fps).round() as usize).max(2);
        let turn_count = guess_seq.len().max(1);
        let target_play_secs = (1.5 + turn_count as f64 * 0.44).clamp(2.5, 5.6);
        let play_frames = ((target_play_secs * fps).round() as usize).max(turn_count * 4);
        let per_turn = (play_frames / turn_count).max(4);
        let think_frames = (per_turn / 3).max(1);
        let settle_frames = ((0.32 * fps).round() as usize).max(3);
        let hold_frames = ((1.6 * fps).round() as usize).max(2);

        let mut turns = Vec::with_capacity(guess_seq.len());
        for (i, kind) in guess_seq.into_iter().enumerate() {
            let start_frame = intro_frames + i * per_turn;
            let resolve_frame = start_frame + think_frames;
            turns.push(TurnEvent {
                start_frame,
                resolve_frame,
                kind,
            });
        }
        let end_of_turns = turns
            .last()
            .map(|t| t.resolve_frame + per_turn)
            .unwrap_or(intro_frames);
        let total_frames = end_of_turns + hold_frames;

        // Lay out gallows + HUD cleanly above the logo (or strictly to the left if
        // the canvas is short). Skip the gallows completely on tight canvases where
        // no clear non-overlapping area exists so finished text is never covered.
        let above_space = canvas.top - canvas.text_top;
        let left_space = canvas.text_left - canvas.left;
        let (gallows_pos, hud_x, hud_y) = if above_space >= 8 {
            let gy = canvas.text_top + 2;
            let block_w = 34i64;
            let gx = (canvas.center_column - block_w / 2).max(canvas.left + 1);
            (Some((gx, gy)), Some(gx + 11), Some(gy + 4))
        } else if left_space >= 11 && canvas.height >= 7 {
            let gx = (canvas.text_left - 11).max(canvas.left);
            let gy = (canvas.text_center_row - 3)
                .max(canvas.bottom)
                .min(canvas.top - 6);
            (Some((gx, gy)), None, None)
        } else {
            (None, None, None)
        };

        let mut overlay: Vec<OverlayCell> = Vec::new();

        // 1 & 2. Gallows frame + 6 additive body parts (only when clear space exists).
        let body_overlay_start = if let Some((gx, gy)) = gallows_pos {
            for &(dx, dy, sym) in &GALLOWS_CELLS {
                let coord = Coord::new(gx + dx, gy + dy);
                overlay.push(OverlayCell {
                    coord,
                    sym,
                    color: config.gallows_color,
                    visible: canvas.coord_is_in_canvas(coord),
                });
            }

            let b_start = overlay.len();
            for &(dx, dy, sym) in &BODY_PART_CELLS {
                let coord = Coord::new(gx + dx, gy + dy);
                overlay.push(OverlayCell {
                    coord,
                    sym,
                    color: config.body_color,
                    visible: false,
                });
            }
            Some(b_start)
        } else {
            None
        };

        // 3. Underlines beneath each letter component (if room below text).
        let blank_color = Color::from_rgb(88, 91, 112);
        let mut underline_ranges = Vec::with_capacity(components.len());
        let underline_row = if canvas.text_bottom >= canvas.bottom + 2 {
            Some(canvas.text_bottom - 2)
        } else if canvas.text_bottom >= canvas.bottom + 1 {
            Some(canvas.text_bottom - 1)
        } else {
            None
        };
        for comp in &components {
            let start_idx = overlay.len();
            if let Some(u_row) = underline_row {
                let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
                let max_c = comp.iter().map(|&i| coords[i].column).max().unwrap_or(0);
                for c in min_c..=max_c {
                    let coord = Coord::new(c, u_row);
                    if canvas.coord_is_in_canvas(coord) {
                        overlay.push(OverlayCell {
                            coord,
                            sym: "━",
                            color: blank_color,
                            visible: true,
                        });
                    }
                }
            }
            underline_ranges.push((start_idx, overlay.len()));
        }

        // 4. Optional HUD next to gallows: "GUESS: _  " and "MISSES: _ _ _ _ _ _  (0/7)".
        let label_dim = Color::from_rgb(147, 153, 178);
        let (guess_hud_start, misses_hud_start) = if let (Some(hx), Some(hy)) = (hud_x, hud_y) {
            let g_start = overlay.len();
            let g_template = ["G", "U", "E", "S", "S", ":", " ", " ", " ", " "];
            for (i, &sym) in g_template.iter().enumerate() {
                let coord = Coord::new(hx + i as i64, hy);
                overlay.push(OverlayCell {
                    coord,
                    sym,
                    color: label_dim,
                    visible: canvas.coord_is_in_canvas(coord) && i < 6,
                });
            }

            let m_start = overlay.len();
            // "MISSES: " (8) + 6 wrong slots with spaces (12) + "(0/7)" (5) = 25
            let m_prefix = ["M", "I", "S", "S", "E", "S", ":", " "];
            for (i, &sym) in m_prefix.iter().enumerate() {
                let coord = Coord::new(hx + i as i64, hy - 2);
                overlay.push(OverlayCell {
                    coord,
                    sym,
                    color: label_dim,
                    visible: canvas.coord_is_in_canvas(coord),
                });
            }
            for slot in 0..6 {
                let coord = Coord::new(hx + 8 + (slot as i64) * 2, hy - 2);
                overlay.push(OverlayCell {
                    coord,
                    sym: "_",
                    color: blank_color,
                    visible: canvas.coord_is_in_canvas(coord),
                });
                let sp = Coord::new(hx + 9 + (slot as i64) * 2, hy - 2);
                overlay.push(OverlayCell {
                    coord: sp,
                    sym: " ",
                    color: label_dim,
                    visible: false,
                });
            }
            let counter_base = hx + 20;
            let counter_syms = ["(", "0", "/", "7", ")"];
            for (i, &sym) in counter_syms.iter().enumerate() {
                let coord = Coord::new(counter_base + i as i64, hy - 2);
                overlay.push(OverlayCell {
                    coord,
                    sym,
                    color: label_dim,
                    visible: canvas.coord_is_in_canvas(coord),
                });
            }
            (Some(g_start), Some(m_start))
        } else {
            (None, None)
        };

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([255, 255, 255])
            })
            .collect();

        // Initialize prev_overlay as hidden dummy so frame 0 emits all visible initial cells.
        let prev_overlay = overlay
            .iter()
            .map(|c| OverlayCell {
                visible: false,
                ..*c
            })
            .collect();

        HangmanPlan {
            components,
            revealed_at: vec![None; n],
            rendered_color: vec![None; n],
            final_rgb,
            correct_rgb: color_rgb(&config.correct_color),
            wrong_rgb: color_rgb(&config.wrong_color),
            body_rgb: color_rgb(&config.body_color),
            gallows_color: config.gallows_color,
            blank_color,
            overlay,
            prev_overlay,
            body_overlay_start,
            underline_ranges,
            guess_hud_start,
            misses_hud_start,
            turns,
            wrong_letters,
            body_part_drawn_at: [None; 7],
            settle_frames,
            total_frames,
            frame: 0,
        }
    }

    pub fn overlay_count(&self) -> usize {
        self.overlay.len()
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<HangmanFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let think_color = Color::from_rgb(249, 226, 175); // warm yellow
        let correct_color = Color::from_rgb(self.correct_rgb[0], self.correct_rgb[1], self.correct_rgb[2]);
        let wrong_color = Color::from_rgb(self.wrong_rgb[0], self.wrong_rgb[1], self.wrong_rgb[2]);

        // Process turn starts & resolutions.
        let mut active_hud: Option<(char, Option<bool>)> = None;
        let mut misses_so_far = 0usize;

        for turn in &self.turns {
            if f >= turn.start_frame {
                let resolved = f >= turn.resolve_frame;
                match turn.kind {
                    GuessKind::Correct { letter, comp_idx } => {
                        active_hud = Some((letter, resolved.then_some(true)));
                        if f == turn.resolve_frame {
                            for &char_idx in &self.components[comp_idx] {
                                if self.revealed_at[char_idx].is_none() {
                                    self.revealed_at[char_idx] = Some(f);
                                }
                            }
                            let (u0, u1) = self.underline_ranges[comp_idx];
                            for cell in &mut self.overlay[u0..u1] {
                                cell.color = correct_color;
                            }
                        }
                    }
                    GuessKind::Wrong { letter, part_num } => {
                        active_hud = Some((letter, resolved.then_some(false)));
                        if resolved {
                            misses_so_far = misses_so_far.max(part_num);
                        }
                        if f == turn.resolve_frame {
                            if part_num >= 1 && part_num <= 7 {
                                self.body_part_drawn_at[part_num - 1] = Some(f);
                            }
                        }
                    }
                }
            }
        }

        // Update 7-part hangman body visuals on the gallows (when gallows fits).
        if let Some(body_start) = self.body_overlay_start {
            for part_idx in 0..6 {
                if let Some(drawn_at) = self.body_part_drawn_at[part_idx] {
                    let cell = &mut self.overlay[body_start + part_idx];
                    cell.visible = canvas.coord_is_in_canvas(cell.coord);
                    let age = f.saturating_sub(drawn_at);
                    if age < self.settle_frames {
                        let t = age as f64 / self.settle_frames as f64;
                        cell.color = lerp_rgb(self.wrong_rgb, self.body_rgb, t);
                    } else {
                        cell.color =
                            Color::from_rgb(self.body_rgb[0], self.body_rgb[1], self.body_rgb[2]);
                    }
                }
            }
            // Part 7 (if mistakes == 7): marks the head with fatal 'X' in coral red!
            if let Some(drawn_at) = self.body_part_drawn_at[6] {
                let head = &mut self.overlay[body_start];
                head.sym = "X";
                head.visible = canvas.coord_is_in_canvas(head.coord);
                let age = f.saturating_sub(drawn_at);
                let t = (age as f64 / self.settle_frames as f64).min(1.0);
                head.color = lerp_rgb([255, 255, 255], self.wrong_rgb, t);
            }
        }

        // Update GUESS HUD.
        if let Some(g_start) = self.guess_hud_start {
            if let Some((letter, outcome)) = active_hud {
                let letter_cell = &mut self.overlay[g_start + 7];
                letter_cell.sym = letter_str(letter);
                letter_cell.visible = canvas.coord_is_in_canvas(letter_cell.coord);
                letter_cell.color = match outcome {
                    None => think_color,
                    Some(true) => correct_color,
                    Some(false) => wrong_color,
                };
                let mark_cell = &mut self.overlay[g_start + 9];
                match outcome {
                    None => {
                        mark_cell.visible = false;
                    }
                    Some(true) => {
                        mark_cell.sym = "✓";
                        mark_cell.color = correct_color;
                        mark_cell.visible = canvas.coord_is_in_canvas(mark_cell.coord);
                    }
                    Some(false) => {
                        mark_cell.sym = "✗";
                        mark_cell.color = wrong_color;
                        mark_cell.visible = canvas.coord_is_in_canvas(mark_cell.coord);
                    }
                }
            }
        }

        // Update MISSES HUD & (N/7) counter.
        if let Some(m_start) = self.misses_hud_start {
            for slot in 0..6 {
                let cell = &mut self.overlay[m_start + 8 + slot * 2];
                if slot < misses_so_far && slot < self.wrong_letters.len() {
                    cell.sym = letter_str(self.wrong_letters[slot]);
                    cell.color = wrong_color;
                    cell.visible = canvas.coord_is_in_canvas(cell.coord);
                } else {
                    cell.sym = "_";
                    cell.color = self.blank_color;
                    cell.visible = canvas.coord_is_in_canvas(cell.coord);
                }
            }
            let count_cell = &mut self.overlay[m_start + 21];
            count_cell.sym = DIGIT_STRS[misses_so_far.min(7)];
            count_cell.color = if misses_so_far == 0 {
                self.gallows_color
            } else {
                wrong_color
            };
        }

        // Update revealed logo characters (mint green flash -> final gradient).
        let mut letter_updates = Vec::new();
        for idx in 0..self.revealed_at.len() {
            let Some(rev_at) = self.revealed_at[idx] else {
                continue;
            };
            let age = f.saturating_sub(rev_at);
            if age < self.settle_frames {
                let t = age as f64 / self.settle_frames as f64;
                let color = lerp_rgb(self.correct_rgb, self.final_rgb[idx], t * t);
                if self.rendered_color[idx] != Some(color) {
                    self.rendered_color[idx] = Some(color);
                    letter_updates.push(LetterUpdate::ShowColor(idx, color));
                }
            } else if self.rendered_color[idx].is_some() {
                self.rendered_color[idx] = None;
                letter_updates.push(LetterUpdate::RestoreFinal(idx));
            }
        }

        // Diff overlay cells so only changed cells are updated.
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

        Some(HangmanFrame {
            letter_updates,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Hangman {
    config: HangmanConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<HangmanPlan>,
}

impl Hangman {
    pub fn new(config: HangmanConfig) -> Self {
        Hangman {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Hangman {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Hangman {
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
        let mut symbols = Vec::with_capacity(characters.len());
        let mut final_colors = Vec::with_capacity(characters.len());

        for id in characters {
            let (input_fg, input_bg, input_coord, sym_char) = {
                let ch = &ctx.terminal.arena[id.0 as usize];
                (
                    ch.animation.input_fg_color,
                    ch.animation.input_bg_color,
                    ch.input_coord,
                    ch.input_symbol.chars().next().unwrap_or(' '),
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
            symbols.push(sym_char);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = HangmanPlan::build(
            &self.config,
            &canvas,
            &coords,
            &symbols,
            &final_colors,
            frame_rate,
            &mut ctx.rng,
        );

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
        let canvas = ctx.terminal.canvas.clone();
        let hf = self.plan.as_mut()?.step(&canvas)?;

        for upd in hf.letter_updates {
            match upd {
                LetterUpdate::ShowColor(idx, color) => {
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
                LetterUpdate::RestoreFinal(idx) => {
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

        for (i, cell) in hf.overlay_updates {
            let id = self.overlay_ids[i];
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            ch.motion.set_coordinate(cell.coord);
            ch.animation.set_appearance(
                cell.sym,
                false,
                Some(cell.sym),
                Some(ColorPair::new(Some(cell.color), None)),
            );
            ctx.terminal.set_character_visibility(id, cell.visible);
        }

        Some(ctx.frame())
    }
}
