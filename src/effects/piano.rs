//! Piano effect: inspired by Sheet Music Boss / Synthesia videos.
//! A realistic piano keyboard and falling note lanes appear at the bottom,
//! an energetic multi-voice song plays for ~7 seconds with glowing pressed keys
//! and hit sparks, then the logo falls down cut up into staggered musical note
//! slices before gliding smoothly into place and locking back together.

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
pub struct PianoConfig {
    /// Colors for the final reassembled logo gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#38bdf8", "#818cf8", "#34d399", "#fbbf24"],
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
    pub bg: Option<Color>,
    pub visible: bool,
}

pub(crate) struct PianoFrame {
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

fn scale_rgb(c: [u8; 3], factor: f64) -> [u8; 3] {
    let f = factor.clamp(0.0, 1.0);
    [
        (c[0] as f64 * f).round() as u8,
        (c[1] as f64 * f).round() as u8,
        (c[2] as f64 * f).round() as u8,
    ]
}

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

#[derive(Clone, Copy)]
struct NoteEvent {
    hit_sec: f64,
    dur_sec: f64,
    semi: usize, // semitone index across keyboard
    rgb: [u8; 3],
}

#[derive(Clone, Copy)]
struct KeySpec {
    col_start: i64,
    width: i64,
    is_black: bool,
}

#[derive(Clone, Copy)]
struct SliceInfo {
    arrive_sec: f64,
    cut_dx: i64,
    stagger_dy: i64,
    note_rgb: [u8; 3],
    impact_semi: usize,
}

/// Build an energetic ~6.4-second Sheet Music Boss / Synthesia multi-voice piece!
fn compose_song(num_semis: usize, start_sec: f64, end_sec: f64) -> Vec<NoteEvent> {
    if num_semis < 12 {
        return Vec::new();
    }
    let mut notes = Vec::new();
    let lh_cyan: [u8; 3] = [44, 198, 255];
    let lh_deep: [u8; 3] = [24, 148, 240];
    let rh_green: [u8; 3] = [66, 232, 138];
    let rh_gold: [u8; 3] = [255, 206, 72];
    let rh_pink: [u8; 3] = [248, 114, 184];

    // Anchor middle C nicely near the center of whatever keyboard width fits the terminal.
    let base_c = ((num_semis / 2) / 12).saturating_sub(1) * 12;
    let clamp_s = |s: i64| -> usize { s.clamp(0, (num_semis - 1) as i64) as usize };

    // Progression in A minor: Am -> F -> C -> G -> Dm -> Am -> E7 -> Am (repeats & intensifies)
    let chords: [(i64, [i64; 4]); 8] = [
        (9, [0, 3, 7, 12]),   // Am
        (5, [0, 4, 7, 12]),   // F
        (0, [0, 4, 7, 12]),   // C
        (7, [0, 4, 7, 12]),   // G
        (2, [0, 3, 7, 12]),   // Dm
        (9, [0, 3, 7, 12]),   // Am
        (4, [0, 4, 7, 10]),   // E7
        (9, [0, 3, 7, 12]),   // Am
    ];

    let beat = 0.21; // ~142 BPM eighth-note drive
    let mut step = 0usize;
    let mut t = start_sec;

    while t < end_sec - 0.15 {
        let bar = (step / 4) % chords.len();
        let sub = step % 4;
        let (root, arp) = chords[bar];
        let intensity = ((t - start_sec) / (end_sec - start_sec).max(0.5)).clamp(0.0, 1.0);

        // Left hand: strong octave bass + fifth pulse
        let bass_root = base_c as i64 + root;
        if sub == 0 {
            notes.push(NoteEvent {
                hit_sec: t,
                dur_sec: beat * 1.75,
                semi: clamp_s(bass_root),
                rgb: lh_deep,
            });
            notes.push(NoteEvent {
                hit_sec: t,
                dur_sec: beat * 1.65,
                semi: clamp_s(bass_root + 12),
                rgb: lh_cyan,
            });
        } else if sub == 2 {
            notes.push(NoteEvent {
                hit_sec: t,
                dur_sec: beat * 1.15,
                semi: clamp_s(bass_root + 7),
                rgb: lh_cyan,
            });
        } else if intensity > 0.45 && sub == 3 {
            notes.push(NoteEvent {
                hit_sec: t,
                dur_sec: beat * 0.70,
                semi: clamp_s(bass_root + 12),
                rgb: lh_deep,
            });
        }

        // Right hand: sparkling Synthesia arpeggios + rising virtuoso sixteenth runs!
        let rh_base = base_c as i64 + 12 + root;
        let main_color = if intensity > 0.72 {
            rh_gold
        } else if bar % 2 == 1 {
            rh_pink
        } else {
            rh_green
        };

        let p1 = clamp_s(rh_base + arp[sub]);
        let p2 = clamp_s(rh_base + arp[(sub + 1) % 4] + if sub == 3 { 12 } else { 0 });

        notes.push(NoteEvent {
            hit_sec: t,
            dur_sec: beat * 0.82,
            semi: p1,
            rgb: main_color,
        });

        // Fast 16th-note subdivisions for authentic Sheet Music Boss energy!
        if t + beat * 0.5 < end_sec {
            notes.push(NoteEvent {
                hit_sec: t + beat * 0.5,
                dur_sec: beat * 0.46,
                semi: p2,
                rgb: if intensity > 0.55 { rh_gold } else { rh_green },
            });
        }

        // High-register melody accent & double-stops on climactic bars
        if (sub == 0 || (intensity > 0.4 && sub == 2)) && t + beat * 0.25 < end_sec {
            let hi = clamp_s(rh_base + 12 + arp[(sub + 2) % 4]);
            notes.push(NoteEvent {
                hit_sec: t,
                dur_sec: beat * 1.35,
                semi: hi,
                rgb: rh_gold,
            });
        }

        // Dramatic rapid chromatic flourish right before the cut-up logo hits (~6.5s - 7.1s)!
        if t > end_sec - 0.85 {
            for k in 0..2 {
                let ft = t + k as f64 * (beat * 0.25);
                if ft < end_sec {
                    let run_semi = clamp_s(base_c as i64 + 16 + ((step * 2 + k) as i64 % 18));
                    notes.push(NoteEvent {
                        hit_sec: ft,
                        dur_sec: beat * 0.32,
                        semi: run_semi,
                        rgb: rh_pink,
                    });
                }
            }
        }

        t += beat;
        step += 1;
    }

    notes
}

pub(crate) struct PianoPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    char_slice: Vec<usize>,
    slices: Vec<SliceInfo>,
    show_piano: bool,
    kb_left: i64,
    kb_right: i64,
    kb_bottom: i64,
    kb_top: i64,
    keys: Vec<KeySpec>,
    notes: Vec<NoteEvent>,
    fall_speed: f64,
    fps: f64,
    intro_end_sec: f64,
    logo_drop_sec: f64,
    reassemble_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl PianoPlan {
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

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([240, 244, 248])
            })
            .collect();

        // Only draw the full piano stage when the canvas has enough vertical & horizontal room
        // (guarantees tight 5x1 canvases never get overwritten).
        let show_piano = canvas.height >= 12 && canvas.width >= 24;
        let kb_height = 5i64; // 4 key rows + 1 crimson felt rail
        let kb_bottom = canvas.bottom;
        let kb_top = kb_bottom + kb_height - 1;

        let white_w = 3i64;
        let num_white = if show_piano {
            ((canvas.width - 2) / white_w).max(7)
        } else {
            0
        };
        let kb_w = num_white * white_w;
        let kb_left = canvas.left + ((canvas.width - kb_w) / 2).max(0);
        let kb_right = kb_left + kb_w - 1;

        // Build realistic chromatic key specs across `num_white` white keys.
        let mut keys = Vec::new();
        if show_piano {
            for w in 0..num_white {
                let oct_w = w % 7;
                let x = kb_left + w * white_w;
                // White key
                keys.push(KeySpec {
                    col_start: x,
                    width: white_w,
                    is_black: false,
                });
                // Black key after C(0), D(1), F(3), G(4), A(5) if not last white key
                let has_sharp = matches!(oct_w, 0 | 1 | 3 | 4 | 5) && (w + 1 < num_white);
                if has_sharp {
                    keys.push(KeySpec {
                        col_start: x + white_w - 1,
                        width: 2,
                        is_black: true,
                    });
                }
            }
        }

        // Timeline:
        // When `show_piano` fits (~12.4 seconds total):
        //   0.00s .. 0.75s : piano keyboard & lanes appear
        //   0.75s .. 7.15s : lively Sheet Music Boss song (~6.4s -> ~7s mark!)
        //   7.15s .. 9.65s : cut-up logo slices fall like musical notes & play chords
        //   9.65s .. 11.05s: cut-up logo pieces glide together & snap into exact alignment
        //  11.05s .. 12.40s: crisp final logo hold (piano faded cleanly out)
        // When the canvas is too small for the piano stage, skip the song wait and jump
        // straight into the falling/staggered slice reassembly.
        let (intro_end_sec, logo_drop_sec, reassemble_sec, lock_sec, total_sec) = if show_piano {
            (0.75, 7.15, 9.65, 11.05, 12.40)
        } else {
            (0.0, 0.0, 1.35, 2.35, 3.45)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let play_h = (canvas.top - kb_top).max(6) as f64;
        let fall_speed = (play_h * 0.95).clamp(11.0, 24.0);

        let notes = if show_piano {
            compose_song(keys.len(), intro_end_sec + 0.15, logo_drop_sec)
        } else {
            Vec::new()
        };

        // Partition logo into vertical cut-up slices (each ~5 columns wide, giving ~16 slices on OMARCHY).
        let text_w = (canvas.text_right - canvas.text_left + 1).max(1);
        let slice_w = if text_w >= 40 {
            5i64
        } else if text_w >= 14 {
            3i64
        } else {
            1i64
        };
        let num_slices = ((text_w + slice_w - 1) / slice_w).max(1) as usize;
        let slice_palette: [[u8; 3]; 4] = [
            [255, 212, 82],  // Synthesia gold
            [56, 198, 255],  // electric cyan
            [68, 232, 146],  // emerald
            [248, 120, 188], // bright rose
        ];

        let mut slices = Vec::with_capacity(num_slices);
        let center_s = (num_slices.saturating_sub(1)) as f64 * 0.5;
        for s in 0..num_slices {
            // Musical arpeggio stagger: wave across the slices so they look unmistakably cut up!
            let frac = if num_slices > 1 {
                s as f64 / (num_slices - 1) as f64
            } else {
                0.5
            };
            let wave = ((s as f64 * 1.45).sin() * 0.5 + 0.5) * 0.55;
            let arrive_sec = if show_piano {
                logo_drop_sec + 0.45 + frac * 0.85 + wave * 0.45
            } else {
                0.45 + frac * 0.55 + wave * 0.25
            };
            // Distinct vertical cut stagger (-3..+4 rows) and slight horizontal cut separation
            let raw_stagger = match s % 5 {
                0 => 4,
                1 => -2,
                2 => 2,
                3 => -3,
                _ => 1,
            };
            let stagger_dy = if show_piano {
                raw_stagger
            } else {
                let max_s = ((canvas.height - 1) / 4).clamp(0, 2);
                raw_stagger.clamp(-max_s, max_s)
            };
            let cut_dx = if show_piano {
                ((s as f64 - center_s) * 0.55).round() as i64
            } else {
                0
            };
            let mid_col = canvas.text_left + s as i64 * slice_w + slice_w / 2;
            let impact_semi = if !keys.is_empty() {
                keys.iter()
                    .enumerate()
                    .min_by_key(|&(_, k)| (k.col_start + k.width / 2 - mid_col).abs())
                    .map(|(i, _)| i)
                    .unwrap_or(0)
            } else {
                0
            };
            slices.push(SliceInfo {
                arrive_sec,
                cut_dx,
                stagger_dy,
                note_rgb: slice_palette[s % slice_palette.len()],
                impact_semi,
            });
        }

        let char_slice: Vec<usize> = coords
            .iter()
            .map(|c| (((c.column - canvas.text_left) / slice_w).max(0) as usize).min(num_slices - 1))
            .collect();

        // Pool capacity for keyboard + falling notes + octave rails + sparks + header bar.
        let pool_len = if show_piano {
            let kb_cells = (kb_w * kb_height) as usize;
            let roll_budget = ((canvas.width * canvas.height) as usize / 2).clamp(600, 2200);
            (kb_cells + roll_budget).min(3400)
        } else {
            0
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            bg: None,
            visible: false,
        };

        PianoPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            char_slice,
            slices,
            show_piano,
            kb_left,
            kb_right,
            kb_bottom,
            kb_top,
            keys,
            notes,
            fall_speed,
            fps,
            intro_end_sec,
            logo_drop_sec,
            reassemble_sec,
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

    pub fn step(&mut self) -> Option<PianoFrame> {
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
        let mut active_key_color: Vec<Option<[u8; 3]>> = vec![None; self.keys.len()];

        // ------------------------------------------------------------------
        // 1. Logo characters: hidden during song, cut-up falling notes at ~7s,
        //    then gliding cleanly into place and locking together!
        // ------------------------------------------------------------------
        if t < self.logo_drop_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.reassemble_sec {
            // Cut-up logo slices fall downward like musical note strips!
            let fall_dur = if self.show_piano { 1.05 } else { 0.65 };
            let drop_span = if self.show_piano {
                (self.canvas.top - self.canvas.text_bottom + 6).max(10) as f64
            } else {
                (self.canvas.height - 1).clamp(0, 8) as f64
            };
            for (idx, &home) in self.coords.iter().enumerate() {
                let s_idx = self.char_slice[idx];
                let slice = self.slices[s_idx];
                let fall_start = slice.arrive_sec - fall_dur;
                if t < fall_start {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }

                let p = ((t - fall_start) / fall_dur).clamp(0.0, 1.0);
                // Smooth Synthesia glide into staggered cut-up formation!
                let ease = 1.0 - (1.0 - p).powf(2.4);
                let dy_fall = ((1.0 - ease) * drop_span).round() as i64;
                let bob = if p >= 1.0 && (self.show_piano || self.canvas.height > 2) {
                    (((t - slice.arrive_sec) * 6.0 + s_idx as f64 * 0.7).sin() * 0.5).round() as i64
                } else {
                    0
                };
                let cur_col = home.column + slice.cut_dx;
                let cur_row = home.row + slice.stagger_dy + dy_fall + bob;
                let coord = Coord::new(cur_col, cur_row);

                // Light up the piano key beneath each cut-up slice as it strikes!
                if self.show_piano && p > 0.58 && (t - slice.arrive_sec).abs() < 0.42 {
                    if slice.impact_semi < active_key_color.len() {
                        active_key_color[slice.impact_semi] = Some(slice.note_rgb);
                    }
                }

                let min_visible_row = if self.show_piano {
                    self.kb_top + 1
                } else {
                    self.canvas.bottom
                };
                if cur_col >= self.canvas.left
                    && cur_col <= self.canvas.right
                    && cur_row >= min_visible_row
                    && cur_row <= self.canvas.top
                {
                    let flash = if (p - 1.0).abs() < 0.12 { 0.45 } else { 0.0 };
                    let rgb = lerp_rgb(slice.note_rgb, [255, 255, 255], flash);
                    let col_c = rgb_color(rgb);
                    let target = Some((coord, Some(col_c)));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::PlaceColor(idx, coord, col_c));
                    }
                } else if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            // Reassembly! Cut-up logo slices glide smoothly into alignment and lock together!
            let u = ((t - self.reassemble_sec) / (self.lock_sec - self.reassemble_sec).max(0.05))
                .clamp(0.0, 1.0);
            // Smooth cubic-in-out with magnetic lock at u -> 1
            let ease = if u < 0.5 {
                4.0 * u * u * u
            } else {
                1.0 - (-2.0 * u + 2.0).powi(3) / 2.0
            };
            let lock_flash = ((u - 0.72) / 0.28).clamp(0.0, 1.0);
            let flash_amt = (lock_flash * PI).sin() * 0.55;

            for (idx, &home) in self.coords.iter().enumerate() {
                let slice = self.slices[self.char_slice[idx]];
                let dx = ((1.0 - ease) * slice.cut_dx as f64).round() as i64;
                let dy = ((1.0 - ease) * slice.stagger_dy as f64).round() as i64;
                let coord = Coord::new(
                    (home.column + dx).clamp(self.canvas.left, self.canvas.right),
                    (home.row + dy).clamp(self.canvas.bottom, self.canvas.top),
                );
                let base = lerp_rgb(slice.note_rgb, self.final_rgb[idx], ease);
                let lit = lerp_rgb(base, [255, 255, 255], flash_amt);
                let col_c = rgb_color(lit);
                let target = Some((coord, Some(col_c)));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::PlaceColor(idx, coord, col_c));
                }
            }

            // celebratory final grand chord glow across the keys as the logo snaps together!
            if self.show_piano && u < 0.65 && !active_key_color.is_empty() {
                for s in &self.slices {
                    if s.impact_semi < active_key_color.len() {
                        active_key_color[s.impact_semi] = Some([255, 224, 120]);
                    }
                }
            }
        } else {
            // Crisp final intact logo!
            for (idx, &home) in self.coords.iter().enumerate() {
                let target = Some((home, None));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx, home));
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Piano keyboard, Synthesia lanes, falling note bars & hit sparks
        // ------------------------------------------------------------------
        if self.show_piano && t < self.lock_sec {
            let intro_p = (t / self.intro_end_sec.max(0.05)).clamp(0.0, 1.0);
            let fade_out = if t > self.reassemble_sec {
                1.0 - ((t - self.reassemble_sec) / (self.lock_sec - self.reassemble_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            let mut frame_map: HashMap<Coord, (&'static str, [u8; 3], Option<[u8; 3]>)> =
                HashMap::new();
            let mut push_cell = |coord: Coord, sym: &'static str, fg: [u8; 3], bg: Option<[u8; 3]>| {
                if self.canvas.coord_is_in_canvas(coord) {
                    frame_map.insert(coord, (sym, fg, bg));
                }
            };

            // 2a. Top Sheet Music Boss style banner (once lanes appear)
            if intro_p > 0.45 && self.canvas.top > self.kb_top + 4 {
                let banner = if t < self.logo_drop_sec {
                    "== PIANO SYNTH  [BPM 142] =="
                } else if t < self.reassemble_sec {
                    "== NOW PLAYING: OMARCHY (CUT) =="
                } else {
                    "== HARMONY LOCKED =="
                };
                let chars: Vec<char> = banner.chars().collect();
                let start_x = self.canvas.left + ((self.canvas.width - chars.len() as i64) / 2).max(0);
                let hud_rgb = scale_rgb([250, 212, 112], fade_out * ((intro_p - 0.45) / 0.55).clamp(0.0, 1.0));
                for (i, ch) in chars.iter().enumerate() {
                    let sym: &'static str = match ch {
                        '=' => "=",
                        'P' => "P",
                        'I' => "I",
                        'A' => "A",
                        'N' => "N",
                        'O' => "O",
                        'S' => "S",
                        'Y' => "Y",
                        'T' => "T",
                        'H' => "H",
                        '[' => "[",
                        ']' => "]",
                        'B' => "B",
                        'M' => "M",
                        '1' => "1",
                        '4' => "4",
                        '2' => "2",
                        'W' => "W",
                        'L' => "L",
                        'G' => "G",
                        ':' => ":",
                        'R' => "R",
                        'C' => "C",
                        '(' => "(",
                        ')' => ")",
                        'U' => "U",
                        'K' => "K",
                        'E' => "E",
                        'D' => "D",
                        _ => " ",
                    };
                    if sym != " " {
                        push_cell(Coord::new(start_x + i as i64, self.canvas.top), sym, hud_rgb, None);
                    }
                }
            }

            // 2b. Subtle vertical octave guide rails in the note roll
            let roll_bottom = self.kb_top + 1;
            let roll_top = self.canvas.top - 1;
            if intro_p > 0.35 && roll_top >= roll_bottom {
                let lane_alpha = ((intro_p - 0.35) / 0.65).clamp(0.0, 1.0) * fade_out;
                let rail_rgb = scale_rgb([36, 44, 68], lane_alpha);
                for (semi, key) in self.keys.iter().enumerate() {
                    if semi % 12 == 0 {
                        for row in roll_bottom..=roll_top {
                            push_cell(Coord::new(key.col_start, row), "│", rail_rgb, None);
                        }
                    }
                }
            }

            // 2c. Falling Synthesia note bars + detect active pressed keys!
            for note in &self.notes {
                let y_bot_f = roll_bottom as f64 + (note.hit_sec - t) * self.fall_speed;
                let y_top_f = y_bot_f + (note.dur_sec * self.fall_speed).max(1.2);
                if t >= note.hit_sec && t <= note.hit_sec + note.dur_sec {
                    if note.semi < active_key_color.len() {
                        active_key_color[note.semi] = Some(note.rgb);
                    }
                }
                if y_top_f < roll_bottom as f64 || y_bot_f > roll_top as f64 {
                    continue;
                }
                let Some(key) = self.keys.get(note.semi) else {
                    continue;
                };
                let r0 = (y_bot_f.floor() as i64).max(roll_bottom);
                let r1 = (y_top_f.ceil() as i64).min(roll_top);
                let bar_w = if key.is_black { 2 } else { 2 };
                let bar_x = key.col_start;
                for row in r0..=r1 {
                    let is_tip = row == r0;
                    let is_cap = row == r1;
                    let base = if is_tip {
                        lerp_rgb(note.rgb, [255, 255, 255], 0.45)
                    } else if is_cap {
                        lerp_rgb(note.rgb, [18, 22, 34], 0.25)
                    } else {
                        note.rgb
                    };
                    let fg = scale_rgb(base, fade_out);
                    let sym = if is_cap && r1 > r0 { "▄" } else { "█" };
                    for dx in 0..bar_w {
                        push_cell(Coord::new(bar_x + dx, row), sym, fg, None);
                    }
                }
            }

            // 2d. Hit sparks right above the felt rail for every actively pressed key!
            if intro_p > 0.85 && roll_top >= roll_bottom + 1 {
                for (semi, opt_rgb) in active_key_color.iter().enumerate() {
                    let Some(k_rgb) = opt_rgb else { continue };
                    let key = self.keys[semi];
                    let spark_x = key.col_start + (key.width / 2).min(1);
                    let glow = scale_rgb(lerp_rgb(*k_rgb, [255, 255, 255], 0.65), fade_out);
                    push_cell(Coord::new(spark_x, roll_bottom), "▀", glow, None);
                    if (f + semi) % 2 == 0 {
                        let sym = if (f + semi) % 4 == 0 { "*" } else { "+" };
                        push_cell(Coord::new(spark_x, roll_bottom + 1), sym, scale_rgb(*k_rgb, fade_out), None);
                    }
                }
            }

            // 2e. Piano Keyboard at the bottom (wipes out cleanly from center during intro!)
            let kb_center = (self.kb_left + self.kb_right) as f64 * 0.5;
            let kb_half = ((self.kb_right - self.kb_left + 1) as f64 * 0.5).max(1.0);
            let reveal_half = kb_half * (1.0 - (1.0 - intro_p).powi(3));

            // Felt rail along row `kb_top`
            for col in self.kb_left..=self.kb_right {
                if (col as f64 - kb_center).abs() > reveal_half + 0.5 {
                    continue;
                }
                let mut rail = [138, 26, 44]; // rich piano crimson felt
                // Brighten felt rail directly under any pressed key
                for (semi, opt_rgb) in active_key_color.iter().enumerate() {
                    if let Some(c) = opt_rgb {
                        let k = self.keys[semi];
                        if col >= k.col_start && col < k.col_start + k.width {
                            rail = lerp_rgb(*c, [255, 255, 255], 0.5);
                            break;
                        }
                    }
                }
                push_cell(Coord::new(col, self.kb_top), "▄", scale_rgb(rail, fade_out), None);
            }

            // White keys (all 4 key rows) + Black keys (upper 2 key rows)
            // First draw white keys across rows kb_bottom..=kb_top-1
            for (semi, key) in self.keys.iter().enumerate() {
                if key.is_black {
                    continue;
                }
                if (key.col_start as f64 - kb_center).abs() > reveal_half + 1.5 {
                    continue;
                }
                let pressed = active_key_color[semi];
                for dy in 0..4i64 {
                    let row = self.kb_bottom + dy;
                    for dx in 0..key.width {
                        let col = key.col_start + dx;
                        // Leave upper-row black-key slots to be drawn right after
                        let is_divider = dx == key.width - 1;
                        let base = if let Some(hit) = pressed {
                            if is_divider {
                                lerp_rgb(hit, [30, 34, 48], 0.35)
                            } else if dy == 3 {
                                lerp_rgb(hit, [255, 255, 255], 0.45)
                            } else {
                                hit
                            }
                        } else if is_divider {
                            [162, 168, 182] // crisp shadow seam between white keys
                        } else if dy == 0 {
                            [212, 216, 226] // subtle front lip bevel
                        } else {
                            [244, 246, 252] // bright ivory white key
                        };
                        let sym = if is_divider { "▐" } else { "█" };
                        let bg = if is_divider {
                            Some(scale_rgb(
                                if let Some(hit) = pressed { hit } else { [234, 236, 244] },
                                fade_out,
                            ))
                        } else {
                            None
                        };
                        push_cell(Coord::new(col, row), sym, scale_rgb(base, fade_out), bg);
                    }
                }
            }

            // Now draw raised black keys on the upper 2 key rows (kb_bottom + 2, kb_bottom + 3)
            for (semi, key) in self.keys.iter().enumerate() {
                if !key.is_black {
                    continue;
                }
                if (key.col_start as f64 - kb_center).abs() > reveal_half + 1.5 {
                    continue;
                }
                let pressed = active_key_color[semi];
                for dy in 2..4i64 {
                    let row = self.kb_bottom + dy;
                    for dx in 0..key.width {
                        let col = key.col_start + dx;
                        let base = if let Some(hit) = pressed {
                            lerp_rgb(hit, [255, 255, 255], if dy == 3 { 0.38 } else { 0.12 })
                        } else if dy == 2 {
                            [34, 38, 52] // subtle glossy front edge of ebony key
                        } else {
                            [18, 20, 30] // deep ebony black key
                        };
                        push_cell(Coord::new(col, row), "█", scale_rgb(base, fade_out), None);
                    }
                }
            }

            let mut sorted_cells: Vec<(Coord, (&'static str, [u8; 3], Option<[u8; 3]>))> =
                frame_map.into_iter().collect();
            sorted_cells.sort_by_key(|&(c, _)| (c.row, c.column));
            for (out, (coord, (sym, fg, bg))) in sorted_cells.into_iter().take(self.pool_len).enumerate() {
                self.overlay[out] = OverlayCell {
                    coord,
                    sym,
                    fg: rgb_color(fg),
                    bg: bg.map(rgb_color),
                    visible: true,
                };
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

        Some(PianoFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Piano {
    config: PianoConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<PianoPlan>,
}

impl Piano {
    pub fn new(config: PianoConfig) -> Self {
        Piano {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Piano {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Piano {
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
        let plan = PianoPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let pf = self.plan.as_mut()?.step()?;

        for act in pf.text_actions {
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

        for (i, cell) in pf.overlay_updates {
            let id = self.overlay_ids[i];
            {
                let ch = &mut ctx.terminal.arena[id.0 as usize];
                ch.motion.current_coord = cell.coord;
                ch.animation.set_appearance(
                    cell.sym,
                    false,
                    Some(cell.sym),
                    Some(ColorPair::new(Some(cell.fg), cell.bg)),
                );
            }
            ctx.terminal.set_character_visibility(id, cell.visible);
        }

        Some(ctx.terminal.get_formatted_output_string())
    }
}
