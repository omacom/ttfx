//! Mushroom decay effect: the letters decay into mossy compost and flop down
//! onto the forest floor, then vibrant toadstool mushroom versions of the
//! letters sprout back up where the original letters stood.

use std::collections::{HashMap, VecDeque};

use clap::Args;

use crate::cli::parse_color;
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

    /// Polka-dot spot color on the mushroom caps.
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
    pub fg: Color,
    pub bg: Option<Color>,
    pub visible: bool,
}

pub(crate) struct MushroomFrame {
    pub letter_updates: Vec<LetterCellUpdate>,
    pub decor_updates: Vec<(usize, CellVisual)>,
}

const SPORE_POOL: usize = 26;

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

struct CapDecor {
    coord: Coord,
    sym: &'static str,
    fg: Color,
    bg: Option<Color>,
    appear_frame: usize,
}

struct Spore {
    active: bool,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    age: usize,
    max_age: usize,
    sym: &'static str,
}

pub(crate) struct MushroomPlan {
    coords: Vec<Coord>,
    letters: Vec<LetterInfo>,
    /// Per-character role in the sprouted mushroom version of the letter.
    part_role: Vec<MushroomPart>,
    /// Per-character random decay offset (makes decay spread organically).
    decay_jitter: Vec<f64>,
    /// Initial healthy color per character.
    fresh_rgb: Vec<[u8; 3]>,
    decay_rgb: Vec<[u8; 3]>,
    cap_rgb: [u8; 3],
    cap_hi_rgb: [u8; 3],
    spot_rgb: [u8; 3],
    stem_rgb: [u8; 3],
    stem_shade_rgb: [u8; 3],
    gill_rgb: [u8; 3],
    floor_row: i64,
    /// Persistent mushroom cap crowns, compost mulch, and mini floor mushrooms.
    static_decor: Vec<CapDecor>,
    decor_cells: Vec<CellVisual>,
    prev_decor_cells: Vec<CellVisual>,
    /// Last emitted state for each input character.
    prev_letter_state: Vec<Option<(Coord, Option<&'static str>, Color, Option<Color>, bool)>>,
    spores: Vec<Spore>,
    sprout_begin_frame: usize,
    total_frames: usize,
    fps: f64,
    rng_stream: Vec<f64>,
    rng_cursor: usize,
    frame: usize,
}

impl MushroomPlan {
    pub fn build(
        config: &MushroomConfig,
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

        let groups = build_letter_groups(coords);
        let num_letters = groups.len().max(1);
        let floor_row = (canvas.text_bottom - 1).max(canvas.bottom);

        let initial_hold = unit(0.45);
        let decay_dur = unit(1.05);
        let flop_dur = unit(0.85);
        let mulch_pause = unit(0.45);
        let sprout_dur = unit(1.15);
        let final_hold = unit(1.95);

        let stagger = if num_letters > 1 {
            unit(0.70) / (num_letters - 1)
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

        // Classify every character into mushroom cap / polka-dot spot / gill / stem!
        let mut part_role = vec![MushroomPart::Stem; n];
        for letter in &letters {
            let h = (letter.max_row - letter.min_row).max(1);
            let cap_bottom = letter.min_row + (h * 56) / 100;
            let gill_row = (cap_bottom - 1).max(letter.min_row);
            for &idx in &letter.members {
                let c = coords[idx];
                if letter.max_row == letter.min_row {
                    // Single-row input: alternate cap & stem with spots!
                    part_role[idx] = if (c.column - letter.min_col) % 3 == 1 {
                        MushroomPart::Spot
                    } else {
                        MushroomPart::Cap
                    };
                } else if c.row >= cap_bottom {
                    // Classic white polka-dot pattern across the crimson mushroom cap!
                    let rx = (c.column - letter.min_col).rem_euclid(4);
                    let ry = (c.row - cap_bottom).rem_euclid(2);
                    let is_spot = (rx == 1 && ry == 1) || (rx == 3 && ry == 0);
                    part_role[idx] = if is_spot && c.row < letter.max_row {
                        MushroomPart::Spot
                    } else if rx == 2 && c.row == letter.max_row && rng.random() < 0.45 {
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
        let cap_hi_rgb = color_rgb(&lerp_rgb(cap_rgb, [255, 130, 120], 0.28));
        let spot_rgb = color_rgb(&config.spot_color);
        let stem_rgb = color_rgb(&config.stem_color);
        let stem_shade_rgb = color_rgb(&lerp_rgb(stem_rgb, [120, 95, 70], 0.25));
        let gill_rgb = color_rgb(&config.gill_color);

        // Fresh healthy forest-mint -> parchment-white initial letter colors, and earthy decay colors.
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
                [88, 72, 46] // rotting wood brown
            } else if r < 0.70 {
                [69, 82, 48] // mossy decay olive
            } else {
                [64, 50, 34] // dark mulch umber
            };
            decay_rgb.push(d_col);
            decay_jitter.push(rng.random());
        }

        // Build decorative elements:
        // 1. Mossy forest compost floor left behind after letters flop down
        // 2. Curved overhanging toadstool cap brims crowning each sprouted letter
        // 3. Cute little baby toadstools sprouting on the mossy floor!
        let mut static_decor: Vec<CapDecor> = Vec::new();
        let moss_dark = Color::from_rgb(56, 72, 42);
        let mulch_brown = Color::from_rgb(76, 56, 38);
        let cap_c = Color::from_rgb(cap_rgb[0], cap_rgb[1], cap_rgb[2]);
        let stem_c = Color::from_rgb(stem_rgb[0], stem_rgb[1], stem_rgb[2]);

        for letter in &letters {
            // Compost/mulch bed on the floor where the decayed letter flopped!
            let mulch_appear = letter.flop_end.saturating_sub(unit(0.12));
            for col in letter.min_col..=letter.max_col {
                let coord = Coord::new(col, floor_row);
                if canvas.coord_is_in_canvas(coord) {
                    let sym = match (col - letter.min_col).rem_euclid(3) {
                        0 => "▄",
                        1 => "▅",
                        _ => "▃",
                    };
                    let fg = if (col + letter.min_col) % 2 == 0 {
                        mulch_brown
                    } else {
                        moss_dark
                    };
                    static_decor.push(CapDecor {
                        coord,
                        sym,
                        fg,
                        bg: None,
                        appear_frame: mulch_appear,
                    });
                }
            }

            // Tiny baby toadstool beside the base of the letter (when room exists).
            if floor_row + 1 <= canvas.top && letter.max_col + 1 <= canvas.right {
                let mini_x = letter.max_col + 1;
                let mini_appear = letter.sprout_start + (letter.sprout_end - letter.sprout_start) / 2;
                let stem_coord = Coord::new(mini_x, floor_row);
                let cap_coord = Coord::new(mini_x, floor_row + 1);
                if canvas.coord_is_in_canvas(stem_coord) && canvas.coord_is_in_canvas(cap_coord) {
                    static_decor.push(CapDecor {
                        coord: stem_coord,
                        sym: "│",
                        fg: stem_c,
                        bg: None,
                        appear_frame: mini_appear,
                    });
                    static_decor.push(CapDecor {
                        coord: cap_coord,
                        sym: "▄",
                        fg: cap_c,
                        bg: None,
                        appear_frame: mini_appear + unit(0.08),
                    });
                }
            }
        }

        let decor_total = static_decor.len() + SPORE_POOL;
        let blank = CellVisual {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: stem_c,
            bg: None,
            visible: false,
        };

        let mut rng_stream = Vec::with_capacity(512);
        for _ in 0..512 {
            rng_stream.push(rng.random());
        }

        let spores = (0..SPORE_POOL)
            .map(|_| Spore {
                active: false,
                x: 0.0,
                y: 0.0,
                vx: 0.0,
                vy: 0.0,
                age: 0,
                max_age: 1,
                sym: "·",
            })
            .collect();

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
            floor_row,
            static_decor,
            decor_cells: vec![blank; decor_total],
            prev_decor_cells: vec![blank; decor_total],
            prev_letter_state: vec![None; n],
            spores,
            sprout_begin_frame,
            total_frames,
            fps,
            rng_stream,
            rng_cursor: 0,
            frame: 0,
        }
    }

    pub fn decor_count(&self) -> usize {
        self.decor_cells.len()
    }

    fn next_rand(&mut self) -> f64 {
        let v = self.rng_stream[self.rng_cursor % self.rng_stream.len()];
        self.rng_cursor = self.rng_cursor.wrapping_add(1);
        v
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<MushroomFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let fps = self.fps;
        let t_secs = f as f64 / fps;
        let dt = 1.0 / fps;
        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        let mut letter_updates = Vec::new();

        for letter in &self.letters {
            let letter_h = (letter.max_row - letter.min_row + 1).max(1) as f64;
            let pivot_x = (letter.min_col + letter.max_col) as f64 * 0.5;

            for &idx in &letter.members {
                let home = self.coords[idx];
                let jitter = self.decay_jitter[idx];

                let desired: (Coord, Option<&'static str>, Color, Option<Color>, bool) =
                    if f < letter.decay_start {
                        // Phase 0: fresh living letters.
                        let rgb = self.fresh_rgb[idx];
                        (home, None, Color::from_rgb(rgb[0], rgb[1], rgb[2]), None, true)
                    } else if f < letter.flop_start {
                        // Phase 1: organic decay spreads across each letter, browning and cracking!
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
                        (home, sym, fg, None, true)
                    } else if f < letter.flop_end {
                        // Phase 2: decayed letter flops/tips down onto the forest floor!
                        let span = (letter.flop_end - letter.flop_start).max(1) as f64;
                        let t = ((f - letter.flop_start) as f64 / span).clamp(0.0, 1.0);
                        let eased = t * t; // accelerating fall!
                        let theta = eased * std::f64::consts::FRAC_PI_2;
                        let h = (home.row - letter.min_row) as f64;
                        let fx = pivot_x
                            + (home.column as f64 - pivot_x) * theta.cos()
                            + h * 1.25 * letter.flop_dir * theta.sin();
                        let fy = self.floor_row as f64 + h * theta.cos();
                        let pos = Coord::new(
                            fx.round().clamp(canvas.left as f64, canvas.right as f64) as i64,
                            fy.round().clamp(canvas.bottom as f64, canvas.top as f64) as i64,
                        );
                        let sym = if t > 0.65 {
                            Some("░")
                        } else {
                            Some("▒")
                        };
                        let fg = lerp_rgb(self.decay_rgb[idx], [52, 40, 28], t);
                        (pos, sym, fg, None, true)
                    } else if f < letter.sprout_start {
                        // Fallen into compost mulch while mycelium prepares to sprout!
                        (
                            Coord::new(home.column, self.floor_row),
                            Some("░"),
                            Color::from_rgb(52, 40, 28),
                            None,
                            false,
                        )
                    } else {
                        // Phase 3: Mushroom version of the letter sprouts straight up in its original spot!
                        let span = (letter.sprout_end - letter.sprout_start).max(1) as f64;
                        let sprout_frac = ((f - letter.sprout_start) as f64 / span).clamp(0.0, 1.0);
                        // Smooth ease-out-back-like springy growth upward from the floor!
                        let eased = 1.0 - (1.0 - sprout_frac) * (1.0 - sprout_frac);
                        let y_norm = (home.row - letter.min_row) as f64 / letter_h;
                        let visible = eased >= y_norm * 0.92 || f >= letter.sprout_end;

                        // Slight upward rise during initial pop-in
                        let rise_offset = if visible && sprout_frac < 1.0 {
                            let local = ((eased - y_norm * 0.92) / 0.20).clamp(0.0, 1.0);
                            -((1.0 - local) * 1.5).round() as i64
                        } else {
                            0
                        };
                        let pos = Coord::new(
                            home.column,
                            (home.row + rise_offset).max(self.floor_row),
                        );

                        let (fg, bg) = match self.part_role[idx] {
                            MushroomPart::Cap => {
                                let shade = if home.row == letter.max_row {
                                    self.cap_hi_rgb
                                } else {
                                    self.cap_rgb
                                };
                                (Color::from_rgb(shade[0], shade[1], shade[2]), None)
                            }
                            MushroomPart::Spot => (
                                Color::from_rgb(
                                    self.spot_rgb[0],
                                    self.spot_rgb[1],
                                    self.spot_rgb[2],
                                ),
                                Some(Color::from_rgb(
                                    self.cap_rgb[0],
                                    self.cap_rgb[1],
                                    self.cap_rgb[2],
                                )),
                            ),
                            MushroomPart::Gill => (
                                Color::from_rgb(
                                    self.gill_rgb[0],
                                    self.gill_rgb[1],
                                    self.gill_rgb[2],
                                ),
                                None,
                            ),
                            MushroomPart::Stem => {
                                let shade = if (home.column - letter.min_col) % 2 == 0 {
                                    self.stem_rgb
                                } else {
                                    self.stem_shade_rgb
                                };
                                (Color::from_rgb(shade[0], shade[1], shade[2]), None)
                            }
                        };

                        // White polka-dot spots render as crisp round dot `●` on crimson cap bg!
                        let sym = if matches!(self.part_role[idx], MushroomPart::Spot) {
                            Some("●")
                        } else {
                            None
                        };

                        (pos, sym, fg, bg, visible)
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

        // Update static decor (compost bed, rounded cap crowns, baby floor mushrooms).
        let static_len = self.static_decor.len();
        for (i, d) in self.static_decor.iter().enumerate() {
            self.decor_cells[i] = CellVisual {
                coord: d.coord,
                sym: d.sym,
                fg: d.fg,
                bg: d.bg,
                visible: f >= d.appear_frame && canvas.coord_is_in_canvas(d.coord),
            };
        }

        // Update gentle floating golden-ivory mushroom spores once sprouting begins!
        for i in 0..SPORE_POOL {
            self.decor_cells[static_len + i].visible = false;
        }
        if f >= self.sprout_begin_frame {
            let spawn_cadence = unit(0.06);
            if f % spawn_cadence == 0 {
                for sp_idx in 0..self.spores.len() {
                    if !self.spores[sp_idx].active {
                        let r1 = self.next_rand();
                        let r2 = self.next_rand();
                        let r3 = self.next_rand();
                        let sx = canvas.text_left as f64 + r1 * canvas.text_width as f64;
                        let sy = canvas.text_bottom as f64 + r2 * (canvas.text_height as f64 * 0.8);
                        self.spores[sp_idx] = Spore {
                            active: true,
                            x: sx,
                            y: sy,
                            vx: (r2 - 0.5) * 3.0,
                            vy: 2.5 + r3 * 3.5,
                            age: 0,
                            max_age: unit(0.8 + r3 * 0.9),
                            sym: if r1 > 0.5 { "·" } else { "°" },
                        };
                        break;
                    }
                }
            }
        }
        for (i, sp) in self.spores.iter_mut().enumerate() {
            if !sp.active {
                continue;
            }
            sp.age += 1;
            if sp.age >= sp.max_age {
                sp.active = false;
                continue;
            }
            sp.x += sp.vx * dt + (t_secs * 3.5 + i as f64).sin() * 0.05;
            sp.y += sp.vy * dt;
            let coord = Coord::new(sp.x.round() as i64, sp.y.round() as i64);
            if canvas.coord_is_in_canvas(coord) {
                let fade = 1.0 - (sp.age as f64 / sp.max_age as f64);
                let fg = lerp_rgb([90, 75, 55], [255, 245, 200], fade);
                self.decor_cells[static_len + i] = CellVisual {
                    coord,
                    sym: sp.sym,
                    fg,
                    bg: None,
                    visible: true,
                };
            }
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
    chars: Vec<CharId>,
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
        let characters = ctx.terminal.get_characters(
            &mut ctx.rng,
            CharacterFilter::default(),
            CharacterSort::TopToBottomLeftToRight,
        );

        self.chars.clear();
        let mut coords = Vec::with_capacity(characters.len());
        for id in characters {
            let coord = ctx.terminal.arena[id.0 as usize].input_coord;
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, true);
            self.chars.push(id);
            coords.push(coord);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = MushroomPlan::build(&self.config, &canvas, &coords, frame_rate, &mut ctx.rng);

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
            let id = self.chars[upd.idx];
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            ch.motion.set_coordinate(upd.coord);
            let input_sym = ch.input_symbol.clone();
            let sym = upd.sym_override.unwrap_or(&input_sym);
            let uses_pre = ch.uses_input_preexisting_colors;
            ch.animation.set_appearance(
                &input_sym,
                uses_pre,
                Some(sym),
                Some(ColorPair::new(Some(upd.fg), upd.bg)),
            );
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
