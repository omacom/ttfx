//! Undertale effect: iconic Undertale characters (Sans, Papyrus, Frisk, Toriel,
//! Undyne, Alphys, Flowey) march in and form the exact shape of each letter,
//! bob together briefly, and smoothly fade out to darkness — then the wordmark
//! snaps on instantaneously in stark all-white with NO fade-in and a red
//! Determination SOUL heart glowing inside the hole of the 'A'.

use std::collections::{HashMap, HashSet, VecDeque};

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
pub struct UndertaleConfig {
    /// Final stark white color for the instant title drop.
    #[arg(long = "title-color", default_value = "#ffffff", value_parser = parse_color)]
    pub title_color: Color,

    /// Crimson Determination SOUL heart color placed inside the hole of the 'A'.
    #[arg(long = "heart-color", default_value = "#ff0000", value_parser = parse_color)]
    pub heart_color: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CharState {
    pub coord: Coord,
    pub fg: Option<Color>, // None = restore final ColorPair (title_color or dynamic input fg/bg)
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct UndertaleFrame {
    pub char_updates: Vec<(usize, CharState)>,
    pub overlay_updates: Vec<(usize, OverlayCell)>,
}

const CAST_FEATURE_POOL: usize = 64; // crisp face/eye/mouth details inside character-shaped letters (layer 3)
const HEART_POOL: usize = 12; // pure red Determination SOUL heart inside the hole of 'A' (layer 3)
pub(crate) const OVERLAY_COUNT: usize = CAST_FEATURE_POOL + HEART_POOL;

pub(crate) fn overlay_layer(_i: usize) -> i64 {
    3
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

fn ease_out_cubic(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Group characters into connected letter components ordered left-to-right.
fn build_letters(coords: &[Coord]) -> Vec<Vec<usize>> {
    let n = coords.len();
    if n == 0 {
        return Vec::new();
    }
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

    comps.sort_by_key(|comp| {
        let min_c = comp.iter().map(|&i| coords[i].column).min().unwrap_or(0);
        let sum_c: i64 = comp.iter().map(|&i| coords[i].column).sum();
        (min_c, sum_c / comp.len().max(1) as i64)
    });

    comps
}

/// Find the enclosed interior hole inside a letter component (e.g. the 3x2 hole
/// inside the 'A' of OMARCHY) using exterior flood-fill on its padded bbox.
/// Excludes all input coordinates (from every component) and returns empty if
/// any separate input character sits inside the enclosed cavity so the heart
/// never covers input text (such as text framed inside a box outline).
fn find_enclosed_hole(
    coords: &[Coord],
    members: &[usize],
    all_input_coords: &HashSet<Coord>,
) -> Vec<Coord> {
    if members.is_empty() {
        return Vec::new();
    }
    let min_c = members.iter().map(|&i| coords[i].column).min().unwrap();
    let max_c = members.iter().map(|&i| coords[i].column).max().unwrap();
    let min_r = members.iter().map(|&i| coords[i].row).min().unwrap();
    let max_r = members.iter().map(|&i| coords[i].row).max().unwrap();

    let occupied: HashSet<Coord> = members.iter().map(|&i| coords[i]).collect();

    // Flood fill from the 1-cell border outside the bounding box to mark exterior spaces.
    let lo_c = min_c - 1;
    let hi_c = max_c + 1;
    let lo_r = min_r - 1;
    let hi_r = max_r + 1;

    let mut exterior: HashSet<Coord> = HashSet::new();
    let mut queue = VecDeque::new();
    let start = Coord::new(lo_c, lo_r);
    exterior.insert(start);
    queue.push_back(start);

    while let Some(c) = queue.pop_front() {
        for &(dx, dy) in &[(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let nb = Coord::new(c.column + dx, c.row + dy);
            if nb.column < lo_c || nb.column > hi_c || nb.row < lo_r || nb.row > hi_r {
                continue;
            }
            if occupied.contains(&nb) || exterior.contains(&nb) {
                continue;
            }
            exterior.insert(nb);
            queue.push_back(nb);
        }
    }

    let mut hole = Vec::new();
    for r in min_r..=max_r {
        for c in min_c..=max_c {
            let coord = Coord::new(c, r);
            if !occupied.contains(&coord) && !exterior.contains(&coord) {
                if all_input_coords.contains(&coord) {
                    // Another input character sits inside this enclosed region (e.g. text inside a box);
                    // do not treat this region as an empty letter cavity.
                    return Vec::new();
                }
                hole.push(coord);
            }
        }
    }
    hole
}

/// Build the crimson Determination SOUL heart cells nestled directly inside the
/// enclosed hole of the 'A' (3x2 pixel-art heart `█▄█` / `▀█▀` when the hole is
/// at least 3x2, or gracefully adapted for smaller cavities).
fn build_heart_cells(
    coords: &[Coord],
    letters: &[Vec<usize>],
    all_input_coords: &HashSet<Coord>,
) -> Vec<(Coord, &'static str)> {
    // Prefer letter index 2 (the 'A' in OMARCHY); if it has no enclosed hole, scan all letters.
    let mut best_hole: Vec<Coord> = Vec::new();
    if let Some(a_letter) = letters.get(2) {
        best_hole = find_enclosed_hole(coords, a_letter, all_input_coords);
    }
    if best_hole.is_empty() {
        for letter in letters {
            let h = find_enclosed_hole(coords, letter, all_input_coords);
            if !h.is_empty() {
                best_hole = h;
                break;
            }
        }
    }
    if best_hole.is_empty() {
        return Vec::new();
    }

    let min_c = best_hole.iter().map(|c| c.column).min().unwrap();
    let max_c = best_hole.iter().map(|c| c.column).max().unwrap();
    let min_r = best_hole.iter().map(|c| c.row).min().unwrap();
    let max_r = best_hole.iter().map(|c| c.row).max().unwrap();
    let w = max_c - min_c + 1;
    let h = max_r - min_r + 1;
    let mid_c = (min_c + max_c) / 2;
    let mid_r = (min_r + max_r) / 2;
    let hole_set: HashSet<Coord> = best_hole.iter().copied().collect();

    let mut out = Vec::new();
    if w >= 3 && h >= 2 {
        let top_r = (mid_r + 1).min(max_r);
        let bot_r = (top_r - 1).max(min_r);
        let pattern = [
            (Coord::new(mid_c - 1, top_r), "█"),
            (Coord::new(mid_c, top_r), "▄"),
            (Coord::new(mid_c + 1, top_r), "█"),
            (Coord::new(mid_c - 1, bot_r), "▀"),
            (Coord::new(mid_c, bot_r), "█"),
            (Coord::new(mid_c + 1, bot_r), "▀"),
        ];
        for (coord, sym) in pattern {
            if hole_set.contains(&coord) && !all_input_coords.contains(&coord) {
                out.push((coord, sym));
            }
        }
    } else {
        for coord in best_hole.into_iter().take(HEART_POOL) {
            if !all_input_coords.contains(&coord) {
                out.push((coord, "♥"));
            }
        }
    }
    out
}

/// 7 iconic Undertale cast members mapped onto the 7 letters of OMARCHY:
/// 0: Sans, 1: Papyrus, 2: Frisk, 3: Toriel, 4: Undyne, 5: Alphys, 6: Flowey
fn undertale_character_color(cast_id: usize, nx: f64, ny: f64) -> [u8; 3] {
    match cast_id % 7 {
        // 0: SANS — white skull + glowing cyan left eye, royal blue hoodie, white shirt, black shorts, pink slippers
        0 => {
            if ny >= 0.72 {
                if ny <= 0.86 && nx >= 0.62 && nx <= 0.85 {
                    [56, 218, 255] // glowing cyan magic eye!
                } else if ny <= 0.86 && nx >= 0.14 && nx <= 0.34 {
                    [34, 40, 56] // dark eye socket
                } else {
                    [246, 248, 252] // white skull
                }
            } else if ny >= 0.30 {
                if nx >= 0.40 && nx <= 0.60 {
                    [236, 242, 248] // white undershirt
                } else {
                    [37, 114, 235] // iconic blue hoodie
                }
            } else if ny >= 0.14 {
                [38, 44, 58] // black shorts
            } else {
                [244, 134, 182] // pink slippers!
            }
        }
        // 1: PAPYRUS — white skull, flowing crimson red scarf, white/gold battle body, blue shorts, red boots
        1 => {
            if ny >= 0.74 {
                [248, 246, 242] // tall white skull
            } else if ny >= 0.56 {
                [235, 42, 42] // iconic bright red scarf!
            } else if ny >= 0.30 {
                if ny >= 0.44 && nx >= 0.32 && nx <= 0.68 {
                    [248, 204, 48] // gold trim on battle body
                } else {
                    [242, 244, 248] // white battle body
                }
            } else if ny >= 0.16 {
                [42, 98, 224] // blue briefs
            } else {
                [228, 38, 38] // red boots!
            }
        }
        // 2: FRISK — brown bob hair, warm yellow skin, blue sweater with magenta-pink stripes
        2 => {
            if ny >= 0.78 {
                [132, 68, 32] // brown bob hair
            } else if ny >= 0.58 {
                [252, 212, 72] // warm yellow face
            } else if ny >= 0.16 {
                // Iconic blue sweater with horizontal magenta-pink stripes!
                if (ny >= 0.42 && ny <= 0.50) || (ny >= 0.24 && ny <= 0.32) {
                    [236, 72, 153] // magenta-pink stripe
                } else {
                    [37, 99, 235] // blue sweater
                }
            } else {
                [112, 62, 34] // brown shoes
            }
        }
        // 3: TORIEL — white goat ears/head, royal purple robe with white sleeves & Delta Rune
        3 => {
            if ny >= 0.68 {
                [248, 248, 252] // fluffy white goat face & ears
            } else if ny >= 0.44 && nx >= 0.35 && nx <= 0.65 {
                [238, 234, 252] // white Delta Rune crest on chest
            } else {
                [116, 48, 206] // royal purple robe!
            }
        }
        // 4: UNDYNE — fiery red ponytail/hair, cyan-blue scales, yellow eye + eyepatch, dark armor
        4 => {
            if ny >= 0.76 {
                [238, 44, 44] // fiery red hair
            } else if ny >= 0.54 {
                if nx >= 0.58 && nx <= 0.80 && ny <= 0.70 {
                    [250, 218, 42] // fierce yellow eye
                } else {
                    [56, 189, 248] // cyan-blue scales
                }
            } else if ny >= 0.38 {
                [42, 50, 68] // dark tank/armor
            } else {
                [56, 98, 178] // blue jeans/armor boots
            }
        }
        // 5: ALPHYS — yellow scales, glasses glint, crisp white lab coat
        5 => {
            if ny >= 0.66 {
                if ny >= 0.72 && ny <= 0.82 && (nx <= 0.36 || nx >= 0.64) {
                    [240, 248, 255] // round white glasses lenses
                } else {
                    [250, 204, 42] // bright yellow dino head
                }
            } else {
                [242, 246, 252] // crisp white lab coat!
            }
        }
        // 6: FLOWEY — golden-yellow petals, bright white face center, lush emerald green stem & leaves
        _ => {
            if ny >= 0.50 {
                if ny >= 0.58 && ny <= 0.82 && nx >= 0.25 && nx <= 0.75 {
                    [252, 252, 252] // white smiling face
                } else {
                    [250, 212, 34] // golden yellow petals!
                }
            } else {
                [38, 198, 86] // vibrant green stem & leaves!
            }
        }
    }
}

struct CastFeature {
    dx: i64,
    dy: i64,
    sym: &'static str,
    rgb: [u8; 3],
}

struct CastLetter {
    members: Vec<usize>,
    member_colors: Vec<[u8; 3]>,
    home_cx: f64,
    home_cy: f64,
    start_x: f64,
    start_y: f64,
    arrive_start: usize,
    arrive_end: usize,
    hop_phase: f64,
    features: Vec<CastFeature>,
}

pub(crate) struct UndertalePlan {
    coords: Vec<Coord>,
    letters: Vec<CastLetter>,
    heart_cells: Vec<(Coord, &'static str)>,
    heart_color: Color,
    fade_start: usize,
    fade_end: usize,
    snap_frame: usize,
    total_frames: usize,
    fps: f64,
    char_states: Vec<CharState>,
    prev_char_states: Vec<CharState>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl UndertalePlan {
    pub fn build(
        config: &UndertaleConfig,
        canvas: &Canvas,
        coords: &[Coord],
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

        let all_input_coords: HashSet<Coord> = coords.iter().copied().collect();
        let raw_letters = build_letters(coords);
        let heart_cells = build_heart_cells(coords, &raw_letters, &all_input_coords);
        let num_letters = raw_letters.len().max(1);

        // Timeline:
        // 1. Undertale characters march/hop into the shape of each letter (0.0 -> 2.15s)
        // 2. Cast holds & gently bobs in place in the shape of OMARCHY (2.15s -> 3.25s)
        // 3. Smooth fade out to complete darkness (3.25s -> 4.40s)
        // 4. Dramatic pure-black silence (4.40s -> 4.90s)
        // 5. INSTANT snap-on: ALL-WHITE OMARCHY (zero fade-in!) + RED HEART in A hole (4.90s -> 7.15s)
        let march_dur = unit(1.05);
        let stagger = if num_letters > 1 {
            unit(1.10) / (num_letters - 1)
        } else {
            0
        };

        let mut letters = Vec::with_capacity(raw_letters.len());
        let mut max_arrive = march_dur;

        for (i, members) in raw_letters.into_iter().enumerate() {
            let min_c = members.iter().map(|&idx| coords[idx].column).min().unwrap_or(canvas.text_left);
            let max_c = members.iter().map(|&idx| coords[idx].column).max().unwrap_or(canvas.text_right);
            let min_r = members.iter().map(|&idx| coords[idx].row).min().unwrap_or(canvas.text_bottom);
            let max_r = members.iter().map(|&idx| coords[idx].row).max().unwrap_or(canvas.text_top);
            let span_c = (max_c - min_c).max(1) as f64;
            let span_r = (max_r - min_r).max(1) as f64;
            let home_cx = (min_c + max_c) as f64 * 0.5;
            let home_cy = (min_r + max_r) as f64 * 0.5;

            let member_colors: Vec<[u8; 3]> = members
                .iter()
                .map(|&idx| {
                    let c = coords[idx];
                    let nx = ((c.column - min_c) as f64 / span_c).clamp(0.0, 1.0);
                    let ny = ((c.row - min_r) as f64 / span_r).clamp(0.0, 1.0);
                    undertale_character_color(i, nx, ny)
                })
                .collect();

            // Characters walk/hop in from alternating left/right/bottom offscreen edges!
            let (start_x, start_y) = match i % 3 {
                0 => ((canvas.left - 8) as f64, home_cy + (rng.random() - 0.5) * 3.0),
                1 => (home_cx + (rng.random() - 0.5) * 6.0, (canvas.bottom - 7) as f64),
                _ => ((canvas.right + 8) as f64, home_cy + (rng.random() - 0.5) * 3.0),
            };

            let arrive_start = unit(0.10) + i * stagger;
            let arrive_end = arrive_start + march_dur;
            max_arrive = max_arrive.max(arrive_end);

            // Subtle cute character feature accents inside the hollow upper interior of tall letters
            // (e.g. little eyes / smile accents positioned relative to home_cx, home_cy).
            let mut features = Vec::new();
            if (max_r - min_r) >= 5 && (max_c - min_c) >= 5 {
                let hole = find_enclosed_hole(coords, &members, &all_input_coords);
                if !hole.is_empty() {
                    let h_mid_c = (hole.iter().map(|c| c.column).min().unwrap()
                        + hole.iter().map(|c| c.column).max().unwrap())
                        / 2;
                    let h_top_r = hole.iter().map(|c| c.row).max().unwrap();
                    let dx = h_mid_c - home_cx.round() as i64;
                    let dy = h_top_r - home_cy.round() as i64;
                    match i % 7 {
                        0 => {
                            // Sans grin & cyan eye sparkle
                            features.push(CastFeature { dx: dx - 1, dy, sym: "o", rgb: [245, 248, 255] });
                            features.push(CastFeature { dx: dx + 1, dy, sym: "*", rgb: [56, 224, 255] });
                        }
                        2 => {
                            // Frisk `- _ -` determined eyes!
                            features.push(CastFeature { dx: dx - 1, dy, sym: "-", rgb: [252, 212, 72] });
                            features.push(CastFeature { dx, dy, sym: "_", rgb: [252, 212, 72] });
                            features.push(CastFeature { dx: dx + 1, dy, sym: "-", rgb: [252, 212, 72] });
                        }
                        3 => {
                            // Toriel gentle eyes
                            features.push(CastFeature { dx: dx - 1, dy, sym: "^", rgb: [248, 248, 252] });
                            features.push(CastFeature { dx: dx + 1, dy, sym: "^", rgb: [248, 248, 252] });
                        }
                        _ => {}
                    }
                }
            }

            letters.push(CastLetter {
                members,
                member_colors,
                home_cx,
                home_cy,
                start_x,
                start_y,
                arrive_start,
                arrive_end,
                hop_phase: i as f64 * 1.15,
                features,
            });
        }

        let hold_dur = unit(1.10);
        let fade_start = max_arrive + hold_dur;
        let fade_end = fade_start + unit(1.15);
        let dark_beat = unit(0.50);
        let snap_frame = fade_end + dark_beat;
        let final_hold = unit(2.25);
        let total_frames = snap_frame + final_hold;

        let init_state = CharState {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            fg: None,
            visible: false,
        };
        let char_states = vec![init_state; n];
        let prev_char_states = char_states.clone();

        let blank_overlay = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.heart_color,
            visible: false,
        };

        UndertalePlan {
            coords: coords.to_vec(),
            letters,
            heart_cells,
            heart_color: config.heart_color,
            fade_start,
            fade_end,
            snap_frame,
            total_frames,
            fps,
            char_states,
            prev_char_states,
            overlay: vec![blank_overlay; OVERLAY_COUNT],
            prev_overlay: vec![blank_overlay; OVERLAY_COUNT],
            frame: 0,
        }
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<UndertaleFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;
        let t_sec = f as f64 / self.fps;

        for cell in &mut self.overlay {
            cell.visible = false;
        }

        if f < self.fade_end {
            // Phase 1 & 2: Undertale cast marches/hops into the shape of the letters, bobs, then fades out!
            let fade = if f < self.fade_start {
                1.0
            } else {
                1.0 - smoothstep(
                    (f - self.fade_start) as f64 / (self.fade_end - self.fade_start).max(1) as f64,
                )
            };

            let mut feat_idx = 0usize;

            for letter in &self.letters {
                if f < letter.arrive_start {
                    for &idx in &letter.members {
                        self.char_states[idx].visible = false;
                    }
                    continue;
                }

                let (dx_f, dy_f) = if f < letter.arrive_end {
                    let raw_t = (f - letter.arrive_start) as f64
                        / (letter.arrive_end - letter.arrive_start).max(1) as f64;
                    let e = ease_out_cubic(raw_t);
                    let cx = letter.start_x + (letter.home_cx - letter.start_x) * e;
                    let cy = letter.start_y + (letter.home_cy - letter.start_y) * e;
                    // Playful Undertale walk-hop bounce (4 crisp little hops along the march)!
                    let hop = (raw_t * std::f64::consts::PI * 4.0).sin().abs() * 2.2 * (1.0 - raw_t * 0.45);
                    (cx - letter.home_cx, cy - letter.home_cy + hop)
                } else {
                    // Gentle cheerful 2-step Undertale idle bounce while assembled (stops as fade begins).
                    let idle_bob = if f < self.fade_start {
                        if ((t_sec * 5.0 + letter.hop_phase).sin()) > 0.65 {
                            1.0
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    (0.0, idle_bob)
                };

                let off_x = dx_f.round() as i64;
                let off_y = dy_f.round() as i64;

                for (&idx, &base_rgb) in letter.members.iter().zip(letter.member_colors.iter()) {
                    let base = self.coords[idx];
                    let coord = Coord::new(base.column + off_x, base.row + off_y);
                    if !canvas.coord_is_in_canvas(coord) || fade <= 0.02 {
                        self.char_states[idx].visible = false;
                        continue;
                    }
                    let faded = lerp_rgb_arr([0, 0, 0], base_rgb, fade);
                    self.char_states[idx] = CharState {
                        coord,
                        fg: Some(rgb_color(faded)),
                        visible: true,
                    };
                }

                // Draw cute character face/eye accents inside the letter cavities!
                if fade > 0.05 {
                    let base_cx = letter.home_cx.round() as i64 + off_x;
                    let base_cy = letter.home_cy.round() as i64 + off_y;
                    for feat in &letter.features {
                        if feat_idx >= CAST_FEATURE_POOL {
                            break;
                        }
                        let coord = Coord::new(base_cx + feat.dx, base_cy + feat.dy);
                        if canvas.coord_is_in_canvas(coord) {
                            let faded = lerp_rgb_arr([0, 0, 0], feat.rgb, fade);
                            self.overlay[feat_idx] = OverlayCell {
                                coord,
                                sym: feat.sym,
                                fg: rgb_color(faded),
                                visible: true,
                            };
                            feat_idx += 1;
                        }
                    }
                }
            }
        } else if f < self.snap_frame {
            // Phase 3: Dramatic pure-black silence before the instant title drop!
            for st in &mut self.char_states {
                st.visible = false;
            }
        } else {
            // Phase 4: INSTANT TITLE DROP (ZERO FADE-IN!) + RED HEART IN THE HOLE OF 'A'!
            // fg = None restores each character's final ColorPair (pure white in ignore mode,
            // or the character's original input fg & bg colors in dynamic mode).
            for idx in 0..self.coords.len() {
                self.char_states[idx] = CharState {
                    coord: self.coords[idx],
                    fg: None,
                    visible: true,
                };
            }
            for (hi, &(coord, sym)) in self.heart_cells.iter().enumerate() {
                if hi >= HEART_POOL {
                    break;
                }
                if canvas.coord_is_in_canvas(coord) {
                    self.overlay[CAST_FEATURE_POOL + hi] = OverlayCell {
                        coord,
                        sym,
                        fg: self.heart_color,
                        visible: true,
                    };
                }
            }
        }

        let mut char_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .char_states
            .iter()
            .zip(self.prev_char_states.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                char_updates.push((i, cur));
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

        Some(UndertaleFrame {
            char_updates,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Undertale {
    config: UndertaleConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<UndertalePlan>,
}

impl Undertale {
    pub fn new(config: UndertaleConfig) -> Self {
        Undertale {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Undertale {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Undertale {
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
            let (input_fg, input_bg, input_coord) = {
                let ch = &ctx.terminal.arena[id.0 as usize];
                (
                    ch.animation.input_fg_color,
                    ch.animation.input_bg_color,
                    ch.input_coord,
                )
            };
            let final_colors = if dynamic {
                ColorPair::new(input_fg, input_bg)
            } else {
                ColorPair::new(Some(self.config.title_color), None)
            };
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, final_colors));
            coords.push(input_coord);
        }

        let canvas = ctx.terminal.canvas.clone();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        self.overlay_ids.clear();
        for i in 0..OVERLAY_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = overlay_layer(i);
            ctx.terminal.set_character_visibility(id, false);
            self.overlay_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = UndertalePlan::build(&self.config, &canvas, &coords, frame_rate, &mut ctx.rng);
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let canvas = ctx.terminal.canvas.clone();
        let uf = self.plan.as_mut()?.step(&canvas)?;

        for (idx, st) in uf.char_updates {
            let (id, final_colors) = self.chars[idx];
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.motion.current_coord = st.coord;
                let sym = ch.input_symbol.clone();
                let uses_pre = ch.uses_input_preexisting_colors;
                let pair = match st.fg {
                    Some(c) => ColorPair::new(Some(c), None),
                    None => final_colors,
                };
                ch.animation
                    .set_appearance(&sym, uses_pre, Some(&sym), Some(pair));
            }
            ctx.terminal.set_character_visibility(id, st.visible);
        }

        for (i, cell) in uf.overlay_updates {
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
