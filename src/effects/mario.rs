//! Super Mario Bros World 1 effects (`mario1-1`, `mario1-2`, `mario1-3`, `mario1-4`).
//! Each level renders an authentic, distinct ~9-second side-scrolling run
//! (Overworld, Underground, Athletic Treetops, or Bowser's Castle) before Mario
//! encounters the logo in a celebratory finish.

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarioLevel {
    W1_1,
    W1_2,
    W1_3,
    W1_4,
}

#[derive(Args, Debug, Clone)]
pub struct MarioConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#ef4444", "#fbbf24", "#22c55e", "#38bdf8"],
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

pub(crate) struct MarioFrame {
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

fn char_to_static(ch: char) -> &'static str {
    match ch {
        '0' => "0",
        '1' => "1",
        '2' => "2",
        '3' => "3",
        '4' => "4",
        '5' => "5",
        '6' => "6",
        '7' => "7",
        '8' => "8",
        '9' => "9",
        'A' => "A",
        'B' => "B",
        'C' => "C",
        'D' => "D",
        'E' => "E",
        'I' => "I",
        'L' => "L",
        'M' => "M",
        'O' => "O",
        'R' => "R",
        'T' => "T",
        'W' => "W",
        'X' => "X",
        'x' => "x",
        '-' => "-",
        _ => " ",
    }
}

#[derive(Clone, Copy)]
struct JumpArc {
    x0: f64,
    x1: f64,
    peak: f64,
}

#[derive(Clone, Copy)]
struct BlockRow {
    x0: i64,
    x1: i64,
    y: i64, // height above base ground_y
    q_mask: u32,
}

#[derive(Clone, Copy)]
struct PipeSpec {
    x: i64,
    h: i64,
}

#[derive(Clone, Copy)]
struct BridgeSpec {
    x0: i64,
    x1: i64,
    y: i64, // height above canvas.bottom
}

#[derive(Clone, Copy)]
struct EnemySpec {
    base_x: f64,
    y: i64,
    patrol: f64,
    kind: u8, // 0=brown goomba, 1=blue goomba, 2=blue koopa, 3=red koopa, 4=red paratroopa
    stomp_x: f64,
}

pub(crate) struct MarioPlan {
    level: MarioLevel,
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    show_level: bool,
    ground_y: i64,
    fps: f64,
    encounter_sec: f64,
    fade_start_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl MarioPlan {
    pub fn build(
        level: MarioLevel,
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

        // Only draw full scrolling Mario level when canvas has room (protects tight 5x1 canvases!).
        let show_level = canvas.height >= 14 && canvas.width >= 32;
        let ground_y = canvas.bottom + 2;

        // Timeline:
        // When `show_level` fits (~12.4 seconds total):
        //   0.00s .. 9.00s : Full ~9-second Super Mario Bros World 1-X run!
        //   9.00s .. 10.35s: Mario encounters the OMARCHY logo & celebrates!
        //  10.35s .. 11.15s: Level scenery fades smoothly away leaving the crisp logo!
        //  11.15s .. 12.40s: Intact final logo hold
        // When the canvas is too small for the full scrolling stage, skip the 9s blank wait
        // and play a compact themed reveal directly on the text.
        let (encounter_sec, fade_start_sec, lock_sec, total_sec) = if show_level {
            (9.00, 10.35, 11.15, 12.40)
        } else {
            (0.0, 0.0, 1.20, 2.30)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_level {
            ((canvas.width * canvas.height) as usize / 2).clamp(900, 2400)
        } else {
            0
        };

        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(255, 255, 255),
            visible: false,
        };

        MarioPlan {
            level,
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            show_level,
            ground_y,
            fps,
            encounter_sec,
            fade_start_sec,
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

    /// World-space horizontal position of Mario at time `t`.
    fn mario_world_x(&self, t: f64) -> f64 {
        let run_end = self.encounter_sec;
        let max_x = 128.0;
        if t < run_end {
            let u = (t / run_end).clamp(0.0, 1.0);
            // Smooth brisk Mario run across ~128 world columns over 9 seconds!
            4.0 + (max_x - 4.0) * u
        } else {
            // Skids gently to a celebratory stop right beside the logo!
            let post = ((t - run_end) / 0.55).clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - post).powi(2);
            max_x + 4.0 * ease
        }
    }

    /// Compute Mario's surface elevation & jump height for each of the 4 distinct levels!
    fn mario_elevation(&self, mx: f64, t: f64) -> (f64, bool) {
        if t >= self.encounter_sec {
            // Celebratory victory hops when encountering the logo!
            let vt = t - self.encounter_sec;
            let hop = if vt < 1.1 {
                ((vt * 3.0 * PI).sin().max(0.0)) * 3.2
            } else {
                0.0
            };
            let base = match self.level {
                MarioLevel::W1_3 => 6.0,
                _ => 0.0,
            };
            return (base + hop, hop > 0.35);
        }

        let (base_h, jumps): (f64, &[JumpArc]) = match self.level {
            MarioLevel::W1_1 => {
                // World 1-1: brick staircase at 104..114 rises 0..5, otherwise flat ground
                let stair = if (104.0..=114.0).contains(&mx) {
                    ((mx - 104.0) * 0.5).floor().clamp(0.0, 5.0)
                } else {
                    0.0
                };
                const J: &[JumpArc] = &[
                    JumpArc { x0: 15.0, x1: 21.0, peak: 4.5 },  // bump ? block
                    JumpArc { x0: 23.0, x1: 31.0, peak: 4.8 },  // stomp goomba + bump ?
                    JumpArc { x0: 35.0, x1: 43.0, peak: 4.8 },  // leap pipe 1
                    JumpArc { x0: 46.0, x1: 55.0, peak: 5.5 },  // leap pipe 2 + goomba
                    JumpArc { x0: 57.0, x1: 66.0, peak: 4.5 },  // jump pit 1
                    JumpArc { x0: 68.0, x1: 75.0, peak: 4.6 },  // bump high ? + goomba
                    JumpArc { x0: 76.0, x1: 85.0, peak: 6.2 },  // leap tall pipe 3
                    JumpArc { x0: 94.0, x1: 103.0, peak: 4.5 }, // jump pit 2
                    JumpArc { x0: 114.0, x1: 123.0, peak: 6.5 },// leap from staircase to Flagpole!
                ];
                (stair, J)
            }
            MarioLevel::W1_2 => {
                // World 1-2 Underground: moving lifts over chasm + exit ledge
                let lift1_y = 2.5 + (t * 2.4).sin() * 2.0;
                let lift2_y = 3.0 + (t * 2.4 + 1.8).sin() * 2.0;
                let base = if (87.0..=92.5).contains(&mx) {
                    lift1_y.max(0.5)
                } else if (95.0..=100.5).contains(&mx) {
                    lift2_y.max(0.5)
                } else if mx >= 115.0 {
                    2.0
                } else {
                    0.0
                };
                const J: &[JumpArc] = &[
                    JumpArc { x0: 16.0, x1: 24.0, peak: 4.2 },  // bump underground ? blocks
                    JumpArc { x0: 32.0, x1: 43.0, peak: 4.6 },  // leap through coin arc
                    JumpArc { x0: 50.0, x1: 62.0, peak: 4.8 },  // leap cavern pit + blue koopa
                    JumpArc { x0: 66.0, x1: 76.0, peak: 4.4 },  // grab high underground coins
                    JumpArc { x0: 84.0, x1: 88.5, peak: 4.2 },  // hop onto lift 1
                    JumpArc { x0: 92.0, x1: 96.0, peak: 3.8 },  // hop lift 1 -> lift 2
                    JumpArc { x0: 100.0, x1: 105.0, peak: 4.5 },// leap off lift 2 to far ledge
                    JumpArc { x0: 112.0, x1: 120.0, peak: 5.0 },// hop over underground warp pipe
                ];
                (base, J)
            }
            MarioLevel::W1_3 => {
                // World 1-3 Athletic Treetop Bridges at dramatically varying heights!
                let base = if mx < 24.0 {
                    3.0
                } else if mx < 28.0 {
                    3.0 + ((mx - 24.0) / 4.0) * 3.0
                } else if mx < 44.0 {
                    6.0
                } else if mx < 48.0 {
                    6.0 - ((mx - 44.0) / 4.0) * 3.0
                } else if mx < 62.0 {
                    3.0
                } else if mx < 65.0 {
                    3.0 + ((mx - 62.0) / 3.0) * 4.0
                } else if mx < 78.0 {
                    7.0
                } else if mx < 97.0 {
                    5.0
                } else if mx < 114.0 {
                    4.0
                } else {
                    6.0
                };
                const J: &[JumpArc] = &[
                    JumpArc { x0: 21.0, x1: 29.0, peak: 4.6 },  // leap bridge 1 -> high bridge 2
                    JumpArc { x0: 34.0, x1: 40.0, peak: 3.5 },  // hop red koopa
                    JumpArc { x0: 43.0, x1: 50.0, peak: 4.2 },  // leap past winged paratroopa
                    JumpArc { x0: 60.0, x1: 67.0, peak: 5.2 },  // leap up to tall bridge 4
                    JumpArc { x0: 76.0, x1: 84.0, peak: 4.0 },  // leap onto moving sky platform
                    JumpArc { x0: 91.0, x1: 99.0, peak: 4.6 },  // leap past paratroopa to bridge 5
                    JumpArc { x0: 112.0, x1: 120.0, peak: 4.8 },// leap onto summit bridge 6!
                ];
                (base, J)
            }
            MarioLevel::W1_4 => {
                // World 1-4 Bowser's Castle: stone walkways & suspension bridge over lava!
                let base = if mx >= 100.0 && mx <= 125.0 {
                    2.0 // elevated suspension bridge over magma
                } else {
                    0.0
                };
                const J: &[JumpArc] = &[
                    JumpArc { x0: 16.0, x1: 25.0, peak: 5.5 },  // leap spinning firebar 1
                    JumpArc { x0: 26.0, x1: 34.0, peak: 4.8 },  // leap lava pit + podoboo
                    JumpArc { x0: 40.0, x1: 49.0, peak: 5.8 },  // leap spinning firebar 2
                    JumpArc { x0: 56.0, x1: 64.0, peak: 4.8 },  // leap lava pit 2 + podoboo
                    JumpArc { x0: 70.0, x1: 79.0, peak: 5.8 },  // leap spinning firebar 3
                    JumpArc { x0: 88.0, x1: 96.0, peak: 4.6 },  // leap lava pit 3
                    JumpArc { x0: 98.0, x1: 103.0, peak: 3.8 }, // hop onto Bowser's bridge
                    JumpArc { x0: 109.0, x1: 123.5, peak: 7.2 },// HEROIC LEAP OVER BOWSER TO GRAB THE AXE!
                ];
                (base, J)
            }
        };

        let mut jump_h = 0.0f64;
        for j in jumps {
            if mx >= j.x0 && mx <= j.x1 {
                let u = (mx - j.x0) / (j.x1 - j.x0).max(0.1);
                jump_h = jump_h.max(j.peak * 4.0 * u * (1.0 - u));
            }
        }
        (base_h + jump_h, jump_h > 0.35)
    }

    /// Draw a crisp 4x4 Super Mario sprite!
    fn draw_mario(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        sx: i64,
        sy: i64,
        jumping: bool,
        run_step: usize,
        alpha: f64,
    ) {
        let red = scale_rgb([236, 42, 36], alpha);
        let skin = scale_rgb([255, 204, 152], alpha);
        let blue = scale_rgb([36, 114, 242], alpha);
        let gold = scale_rgb([255, 214, 52], alpha);
        let brown = scale_rgb([150, 82, 34], alpha);

        let mut put = |dx: i64, dy: i64, sym: &'static str, rgb: [u8; 3]| {
            let c = Coord::new(sx + dx, sy + dy);
            if self.canvas.coord_is_in_canvas(c) {
                map.insert(c, (sym, rgb));
            }
        };

        // Iconic Red Cap (row +3)
        put(0, 3, "▄", red);
        put(1, 3, "█", red);
        put(2, 3, "█", red);
        put(3, 3, "▄", red);

        // Face + Mustache + Raised Fist when jumping (row +2)
        put(0, 2, "▓", brown);
        put(1, 2, "█", skin);
        put(2, 2, "█", skin);
        if jumping {
            put(3, 3, "█", red);
            put(3, 2, "▀", skin);
        } else {
            put(3, 2, "▄", brown);
        }

        // Red shirt & Blue overalls with gold button (row +1)
        put(0, 1, "█", red);
        put(1, 1, "█", blue);
        put(2, 1, "▓", gold);
        put(3, 1, "█", red);

        // Animated running / jumping boots (row +0)
        if jumping {
            put(0, 0, "▀", brown);
            put(2, 0, "█", blue);
            put(3, 0, "▄", brown);
        } else if run_step % 2 == 0 {
            put(0, 0, "▄", brown);
            put(1, 0, "▀", blue);
            put(3, 0, "▄", brown);
        } else {
            put(1, 0, "▄", brown);
            put(2, 0, "▄", brown);
        }
    }

    /// Render top authentic SMB1 HUD bar!
    fn draw_hud(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        t: f64,
        alpha: f64,
    ) {
        let world_str = match self.level {
            MarioLevel::W1_1 => "1-1",
            MarioLevel::W1_2 => "1-2",
            MarioLevel::W1_3 => "1-3",
            MarioLevel::W1_4 => "1-4",
        };
        let score = ((t * 580.0).floor() as u32) * 10;
        let coins = ((t * 1.8).floor() as u32).min(99);
        let time_left = (400i32 - (t * 3.0).floor() as i32).max(100);
        let hud = format!(
            "MARIO {:06}   O x{:02}   WORLD {}   TIME {:03}",
            score, coins, world_str, time_left
        );
        let start_x = self.canvas.left + ((self.canvas.width - hud.len() as i64) / 2).max(0);
        let hud_rgb = match self.level {
            MarioLevel::W1_1 => [255, 250, 232],
            MarioLevel::W1_2 => [164, 240, 255],
            MarioLevel::W1_3 => [255, 244, 180],
            MarioLevel::W1_4 => [255, 198, 132],
        };
        for (i, ch) in hud.chars().enumerate() {
            let sym = char_to_static(ch);
            if sym == " " {
                continue;
            }
            let c = if ch == 'O' && i > 10 && i < 20 {
                [255, 214, 48] // golden coin icon in HUD!
            } else {
                hud_rgb
            };
            let coord = Coord::new(start_x + i as i64, self.canvas.top);
            if self.canvas.coord_is_in_canvas(coord) {
                map.insert(coord, (sym, scale_rgb(c, alpha)));
            }
        }
    }

    pub fn step(&mut self) -> Option<MarioFrame> {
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
        let mut map: HashMap<Coord, (&'static str, [u8; 3])> = HashMap::new();

        // ------------------------------------------------------------------
        // 1. Logo encounter right at ~9.0 seconds!
        // ------------------------------------------------------------------
        if t < self.encounter_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            if self.show_level {
                // Logo scrolls smoothly in from the right as Mario encounters it, then gleams brightly!
                let slide_u = ((t - self.encounter_sec) / 0.85).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - slide_u).powf(3.0);
                let dx_slide = ((1.0 - ease) * (self.canvas.width as f64 * 0.45)).round() as i64;
                let flash = if slide_u > 0.85 {
                    ((1.0 - slide_u) / 0.15 * PI).sin() * 0.45
                } else {
                    0.0
                };

                for (idx, &home) in self.coords.iter().enumerate() {
                    let col = home.column + dx_slide;
                    let coord = Coord::new(col, home.row);
                    if self.canvas.coord_is_in_canvas(coord) {
                        let lit = lerp_rgb(self.final_rgb[idx], [255, 252, 220], flash);
                        let c = rgb_color(lit);
                        let target = Some((coord, Some(c)));
                        if self.text_state[idx] != target {
                            self.text_state[idx] = target;
                            text_actions.push(TextAction::PlaceColor(idx, coord, c));
                        }
                    } else if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                }
            } else {
                // Compact themed reveal on tight canvases (no blank waiting period).
                let u = (t / self.lock_sec.max(0.1)).clamp(0.0, 1.0);
                let accent = match self.level {
                    MarioLevel::W1_1 => [255, 218, 48],
                    MarioLevel::W1_2 => [72, 224, 240],
                    MarioLevel::W1_3 => [255, 224, 96],
                    MarioLevel::W1_4 => [255, 112, 32],
                };
                let text_w = (self.canvas.text_right - self.canvas.text_left).max(1) as f64;
                let wave_pos = -0.15 + u * 1.35;
                for (idx, &home) in self.coords.iter().enumerate() {
                    let xn = (home.column - self.canvas.text_left) as f64 / text_w;
                    let dist = (xn - wave_pos).abs();
                    let pulse = (1.0 - (dist / 0.24).min(1.0)).powi(2);
                    let lit = if xn <= wave_pos + 0.06 {
                        lerp_rgb(self.final_rgb[idx], accent, pulse * 0.85)
                    } else {
                        lerp_rgb(scale_rgb(self.final_rgb[idx], 0.35), accent, pulse * 0.55)
                    };
                    let c = rgb_color(lit);
                    let target = Some((home, Some(c)));
                    if self.text_state[idx] != target {
                        self.text_state[idx] = target;
                        text_actions.push(TextAction::PlaceColor(idx, home, c));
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
        // 2. Render the active Super Mario Bros World 1-X scrolling stage!
        // ------------------------------------------------------------------
        if self.show_level && t < self.lock_sec {
            let alpha = if t > self.fade_start_sec {
                1.0 - ((t - self.fade_start_sec) / (self.lock_sec - self.fade_start_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            let mx = self.mario_world_x(t);
            let cam_x = (mx - self.canvas.width as f64 * 0.28).max(0.0);
            let to_screen_x = |wx: f64| -> i64 { self.canvas.left + (wx - cam_x).round() as i64 };
            let g_y = self.ground_y;

            let canvas_ref = &self.canvas;
            let put_world = |map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
                             wx: i64,
                             sy: i64,
                             sym: &'static str,
                             rgb: [u8; 3]| {
                let sx = canvas_ref.left + (wx as f64 - cam_x).round() as i64;
                let c = Coord::new(sx, sy);
                if canvas_ref.coord_is_in_canvas(c) && sy < canvas_ref.top {
                    map.insert(c, (sym, scale_rgb(rgb, alpha)));
                }
            };

            let put_screen = |map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
                              sx: i64,
                              sy: i64,
                              sym: &'static str,
                              rgb: [u8; 3]| {
                let c = Coord::new(sx, sy);
                if canvas_ref.coord_is_in_canvas(c) && sy < canvas_ref.top {
                    map.insert(c, (sym, scale_rgb(rgb, alpha)));
                }
            };

            // Draw level-specific scenery, terrain, obstacles & enemies!
            match self.level {
                // ==========================================================
                // WORLD 1-1: OVERWORLD
                // ==========================================================
                MarioLevel::W1_1 => {
                    // Parallax fluffy white clouds + rolling green hills
                    let cloud_y = (self.canvas.top - 3).max(g_y + 9);
                    for ci in 0..8i64 {
                        let cx = self.canvas.left
                            + ((ci * 24 - (cam_x * 0.35).round() as i64).rem_euclid(self.canvas.width + 24))
                            - 6;
                        for dx in 0..5 {
                            put_screen(&mut map, cx + dx, cloud_y, "█", [232, 244, 255]);
                        }
                        for dx in 1..4 {
                            put_screen(&mut map, cx + dx, cloud_y + 1, "▄", [244, 250, 255]);
                        }
                    }
                    for hi in 0..6i64 {
                        let hx = hi * 28 + 6;
                        for dy in 0..3i64 {
                            let half = 3 - dy;
                            for dx in -half..=half {
                                put_world(&mut map, hx + dx, g_y + 1 + dy, "▓", [32, 138, 52]);
                            }
                        }
                    }

                    // Classic orange-brown brick ground with 2 authentic pits
                    for wx in (cam_x.floor() as i64 - 2)..=(cam_x.ceil() as i64 + self.canvas.width + 2) {
                        let in_pit = (58..=63).contains(&wx) || (96..=100).contains(&wx);
                        if in_pit {
                            continue;
                        }
                        for row in self.canvas.bottom..=g_y {
                            let sym = if row == g_y { "▓" } else { "█" };
                            let col = if (wx + row) % 2 == 0 {
                                [196, 82, 24]
                            } else {
                                [156, 58, 16]
                            };
                            put_world(&mut map, wx, row, sym, col);
                        }
                    }

                    // Bricks & ? Question Blocks!
                    let blocks = [
                        BlockRow { x0: 17, x1: 19, y: 5, q_mask: 0b010 },
                        BlockRow { x0: 25, x1: 33, y: 5, q_mask: 0b010101010 },
                        BlockRow { x0: 68, x1: 74, y: 5, q_mask: 0b0011000 },
                        BlockRow { x0: 83, x1: 85, y: 6, q_mask: 0b010 },
                    ];
                    for b in &blocks {
                        for wx in b.x0..=b.x1 {
                            let bit = (wx - b.x0) as u32;
                            let is_q = (b.q_mask & (1u32 << (bit.min(30)))) != 0;
                            let bumped = is_q && mx > wx as f64 + 1.0;
                            if is_q {
                                if bumped {
                                    put_world(&mut map, wx, g_y + b.y, "▓", [132, 86, 46]);
                                    // Popping spinning gold coin just after bump!
                                    let age = (mx - wx as f64) / 14.0;
                                    if age > 0.0 && age < 0.55 {
                                        let cy = g_y + b.y + 1 + ((age / 0.55 * PI).sin() * 3.5).round() as i64;
                                        put_world(&mut map, wx, cy, if f % 4 < 2 { "O" } else { "|" }, [255, 218, 48]);
                                    }
                                } else {
                                    let pulse = if (f / 8) % 2 == 0 { [255, 206, 42] } else { [232, 152, 24] };
                                    put_world(&mut map, wx, g_y + b.y, "?", pulse);
                                }
                            } else {
                                put_world(&mut map, wx, g_y + b.y, "▓", [198, 86, 30]);
                            }
                        }
                    }

                    // Iconic Green Warp Pipes!
                    let pipes = [
                        PipeSpec { x: 38, h: 3 },
                        PipeSpec { x: 49, h: 4 },
                        PipeSpec { x: 78, h: 5 },
                    ];
                    for p in &pipes {
                        for dy in 1..=p.h {
                            let is_rim = dy == p.h;
                            let x0 = if is_rim { p.x - 1 } else { p.x };
                            let x1 = if is_rim { p.x + 3 } else { p.x + 2 };
                            for wx in x0..=x1 {
                                let c = if wx == x0 + 1 {
                                    [104, 248, 96] // bright glossy highlight stripe
                                } else if wx == x1 {
                                    [0, 118, 24]   // dark green shadow rim
                                } else {
                                    [16, 184, 38]  // classic pipe green
                                };
                                put_world(&mut map, wx, g_y + dy, "█", c);
                            }
                        }
                    }

                    // Classic World 1-1 Brick Staircase + Tall Flagpole!
                    for step in 0..5i64 {
                        for wx in (104 + step * 2)..=114 {
                            put_world(&mut map, wx, g_y + 1 + step, "▓", [188, 92, 34]);
                        }
                    }
                    // Flagpole at x = 122
                    let pole_h = 9i64.min((self.canvas.top - g_y - 2).max(5));
                    put_world(&mut map, 122, g_y + 1, "▓", [188, 92, 34]);
                    for dy in 2..=pole_h {
                        put_world(&mut map, 122, g_y + dy, "│", [124, 244, 116]);
                    }
                    put_world(&mut map, 122, g_y + pole_h + 1, "◆", [255, 224, 68]);
                    // Pennant slides down once Mario reaches flagpole!
                    let flag_drop = ((mx - 120.0) / 8.0).clamp(0.0, 1.0);
                    let flag_y = g_y + pole_h - (flag_drop * (pole_h - 3) as f64).round() as i64;
                    put_world(&mut map, 121, flag_y, "◄", [48, 232, 86]);
                    put_world(&mut map, 120, flag_y, "▀", [255, 234, 92]);

                    // Patrolling Brown Goombas!
                    let enemies = [
                        EnemySpec { base_x: 24.0, y: 1, patrol: 2.5, kind: 0, stomp_x: 26.0 },
                        EnemySpec { base_x: 45.0, y: 1, patrol: 2.0, kind: 0, stomp_x: 47.0 },
                        EnemySpec { base_x: 71.0, y: 1, patrol: 3.0, kind: 0, stomp_x: 72.0 },
                        EnemySpec { base_x: 90.0, y: 1, patrol: 2.5, kind: 0, stomp_x: 91.0 },
                    ];
                    for e in &enemies {
                        if mx > e.stomp_x + 2.0 {
                            continue;
                        }
                        let ex = (e.base_x + (t * 2.4).sin() * e.patrol).round() as i64;
                        if mx > e.stomp_x {
                            // Squashed pancake Goomba!
                            put_world(&mut map, ex, g_y + 1, "▄", [172, 92, 40]);
                            put_world(&mut map, ex + 1, g_y + 1, "▄", [172, 92, 40]);
                        } else {
                            put_world(&mut map, ex, g_y + e.y + 1, "▄", [188, 96, 36]);
                            put_world(&mut map, ex + 1, g_y + e.y + 1, "▄", [188, 96, 36]);
                            put_world(&mut map, ex, g_y + e.y, if f % 8 < 4 { "▀" } else { "█" }, [244, 214, 172]);
                            put_world(&mut map, ex + 1, g_y + e.y, if f % 8 < 4 { "█" } else { "▀" }, [244, 214, 172]);
                        }
                    }
                }

                // ==========================================================
                // WORLD 1-2: UNDERGROUND CAVERN
                // ==========================================================
                MarioLevel::W1_2 => {
                    // Iconic Cyan-Teal Underground Ceiling & Floor!
                    let ceil_y = (self.canvas.top - 2).max(g_y + 9);
                    for wx in (cam_x.floor() as i64 - 2)..=(cam_x.ceil() as i64 + self.canvas.width + 2) {
                        // Cavern ceiling brick layer
                        if wx < 118 {
                            let c = if wx % 2 == 0 { [24, 138, 156] } else { [16, 98, 118] };
                            put_world(&mut map, wx, ceil_y, "▓", c);
                            put_world(&mut map, wx, ceil_y + 1, "█", [12, 76, 94]);
                        }
                        // Underground floor with two deep pits (including the big lift chasm!)
                        let in_pit = (52..=59).contains(&wx) || (85..=102).contains(&wx);
                        if !in_pit {
                            for row in self.canvas.bottom..=g_y {
                                let c = if (wx + row) % 2 == 0 {
                                    [32, 168, 184]
                                } else {
                                    [18, 114, 134]
                                };
                                put_world(&mut map, wx, row, if row == g_y { "▓" } else { "█" }, c);
                            }
                        }
                    }

                    // Teal brick alcoves & blue-tinted ? blocks
                    for wx in 16..=26 {
                        let is_q = wx % 2 == 0;
                        let bumped = is_q && mx > wx as f64 + 1.0;
                        let col = if is_q && !bumped {
                            [72, 224, 248]
                        } else {
                            [28, 134, 154]
                        };
                        put_world(&mut map, wx, g_y + 5, if is_q && !bumped { "?" } else { "▓" }, col);
                    }
                    // Hanging cavern stalactite brick pillars
                    for px in [46i64, 78, 108] {
                        for dy in 0..3 {
                            put_world(&mut map, px, ceil_y - 1 - dy, "▓", [24, 128, 148]);
                            put_world(&mut map, px + 1, ceil_y - 1 - dy, "▓", [18, 104, 124]);
                        }
                    }

                    // Glowing Floating Coin Rows!
                    for cx in [34i64, 36, 38, 40, 68, 70, 72, 74] {
                        if mx < cx as f64 + 1.5 {
                            let sym = if (f / 5 + cx as usize) % 2 == 0 { "O" } else { "|" };
                            put_world(&mut map, cx, g_y + 5, sym, [255, 218, 56]);
                        }
                    }

                    // Two Moving Yellow Vertical Lift Platforms over the deep chasm (x = 87..101)!
                    let lift1_y = g_y + (2.5 + (t * 2.4).sin() * 2.0).round() as i64;
                    let lift2_y = g_y + (3.0 + (t * 2.4 + 1.8).sin() * 2.0).round() as i64;
                    for dx in 0..5 {
                        put_world(&mut map, 87 + dx, lift1_y, "═", [255, 216, 48]);
                        put_world(&mut map, 95 + dx, lift2_y, "═", [255, 216, 48]);
                    }
                    // Pulley guide ropes for lifts
                    for row in (g_y + 1)..ceil_y {
                        put_world(&mut map, 89, row, "│", [56, 74, 96]);
                        put_world(&mut map, 97, row, "│", [56, 74, 96]);
                    }

                    // Iconic Teal Underground Exit Warp Pipe (x = 115)
                    for dy in 1..=4 {
                        let is_rim = dy == 4;
                        let x0 = if is_rim { 114 } else { 115 };
                        let x1 = if is_rim { 118 } else { 117 };
                        for wx in x0..=x1 {
                            let c = if wx == x0 + 1 { [108, 248, 255] } else { [24, 168, 184] };
                            put_world(&mut map, wx, g_y + dy, "█", c);
                        }
                    }

                    // Underground Blue Goombas & Blue Koopa Troopa!
                    let enemies = [
                        EnemySpec { base_x: 30.0, y: 1, patrol: 2.5, kind: 1, stomp_x: 32.0 },
                        EnemySpec { base_x: 64.0, y: 1, patrol: 3.0, kind: 2, stomp_x: 66.0 },
                        EnemySpec { base_x: 81.0, y: 1, patrol: 2.0, kind: 1, stomp_x: 83.0 },
                    ];
                    for e in &enemies {
                        if mx > e.stomp_x + 2.0 {
                            continue;
                        }
                        let ex = (e.base_x + (t * 2.5).sin() * e.patrol).round() as i64;
                        let body = if e.kind == 2 { [44, 178, 248] } else { [74, 132, 224] };
                        put_world(&mut map, ex, g_y + e.y + 1, "▄", body);
                        put_world(&mut map, ex + 1, g_y + e.y + 1, "▄", body);
                        put_world(&mut map, ex, g_y + e.y, "▀", [214, 236, 255]);
                        put_world(&mut map, ex + 1, g_y + e.y, "▀", [214, 236, 255]);
                    }
                }

                // ==========================================================
                // WORLD 1-3: ATHLETIC TREETOP BRIDGES
                // ==========================================================
                MarioLevel::W1_3 => {
                    // Drifting white clouds + distant pale horizon peaks (NO ground floor!)
                    let cloud_y = (self.canvas.top - 2).max(g_y + 10);
                    for ci in 0..8i64 {
                        let cx = self.canvas.left
                            + ((ci * 22 - (cam_x * 0.3).round() as i64).rem_euclid(self.canvas.width + 22))
                            - 5;
                        for dx in 0..5 {
                            put_screen(&mut map, cx + dx, cloud_y, "█", [236, 246, 255]);
                        }
                    }

                    // Iconic Crimson-Orange Elevated Treetop Bridges with Tall Wooden Trunks!
                    let bridges = [
                        BridgeSpec { x0: 0, x1: 24, y: 3 },
                        BridgeSpec { x0: 28, x1: 44, y: 6 },
                        BridgeSpec { x0: 48, x1: 62, y: 3 },
                        BridgeSpec { x0: 65, x1: 78, y: 7 },
                        BridgeSpec { x0: 97, x1: 114, y: 4 },
                        BridgeSpec { x0: 117, x1: 136, y: 6 },
                    ];
                    for b in &bridges {
                        let top_row = g_y + b.y;
                        // Tall wooden support trunks descending into open sky abyss
                        for wx in (b.x0 + 2)..=(b.x1 - 2) {
                            if (wx - b.x0) % 4 == 0 {
                                for row in self.canvas.bottom..top_row {
                                    put_world(&mut map, wx, row, "║", [136, 76, 36]);
                                }
                            }
                        }
                        // Bright crimson-orange treetop bridge deck!
                        for wx in b.x0..=b.x1 {
                            let cap = if (wx - b.x0) % 2 == 0 {
                                [238, 78, 38]
                            } else {
                                [255, 132, 54]
                            };
                            put_world(&mut map, wx, top_row, "▀", cap);
                            if top_row > self.canvas.bottom {
                                put_world(&mut map, wx, top_row - 1, "▓", [176, 54, 24]);
                            }
                        }
                    }

                    // Horizontal Moving Sky Pulley Platform across the huge mid chasm (x = 80..95)
                    let plat_x = 84 + ((t * 2.0).sin() * 4.0).round() as i64;
                    for dx in 0..7 {
                        put_world(&mut map, plat_x + dx, g_y + 5, "═", [255, 198, 66]);
                    }

                    // Floating Coin Arcs guiding jumps between treetops!
                    for &(cx, cy) in &[
                        (25i64, 8i64), (27, 9),
                        (45, 8), (47, 7),
                        (62, 7), (64, 9),
                        (86, 8), (88, 8), (90, 8),
                        (114, 8), (116, 9),
                    ] {
                        if mx < cx as f64 + 1.5 {
                            put_world(&mut map, cx, g_y + cy, if f % 6 < 3 { "O" } else { "|" }, [255, 220, 56]);
                        }
                    }

                    // Red Koopa Troopas on bridges + Winged Red Paratroopas bobbing in mid-air!
                    for &(px, py, is_winged) in &[
                        (36i64, 7i64, false),
                        (46, 6, true),
                        (55, 4, false),
                        (63, 7, true),
                        (95, 6, true),
                        (106, 5, false),
                    ] {
                        let bob = if is_winged {
                            ((t * 3.8 + px as f64).sin() * 2.5).round() as i64
                        } else {
                            0
                        };
                        let ey = g_y + py + bob;
                        let ex = if is_winged {
                            px
                        } else {
                            px + ((t * 2.2).sin() * 2.0).round() as i64
                        };
                        if is_winged {
                            let wing = if (f / 4) % 2 == 0 { "^" } else { "~" };
                            put_world(&mut map, ex - 1, ey + 1, wing, [255, 255, 255]);
                            put_world(&mut map, ex + 2, ey + 1, wing, [255, 255, 255]);
                        }
                        put_world(&mut map, ex, ey + 1, "▄", [238, 52, 48]);
                        put_world(&mut map, ex + 1, ey + 1, "▄", [238, 52, 48]);
                        put_world(&mut map, ex, ey, "▀", [255, 218, 120]);
                        put_world(&mut map, ex + 1, ey, "▀", [255, 218, 120]);
                    }
                }

                // ==========================================================
                // WORLD 1-4: BOWSER'S CASTLE
                // ==========================================================
                MarioLevel::W1_4 => {
                    // Heavy Gray Stone Fortress Ceiling & Dungeon Battlements!
                    let ceil_y = (self.canvas.top - 2).max(g_y + 9);
                    for wx in (cam_x.floor() as i64 - 2)..=(cam_x.ceil() as i64 + self.canvas.width + 2) {
                        let stone = if wx % 2 == 0 { [116, 126, 144] } else { [86, 94, 110] };
                        put_world(&mut map, wx, ceil_y + 1, "█", stone);
                        if wx % 4 < 3 {
                            put_world(&mut map, wx, ceil_y, "▓", [98, 106, 124]);
                        }

                        // Churning Molten Lava along the dungeon floor in all pits & under Bowser's bridge!
                        let is_lava = (27..=31).contains(&wx)
                            || (57..=61).contains(&wx)
                            || (89..=93).contains(&wx)
                            || (100..=125).contains(&wx);
                        if is_lava {
                            for row in self.canvas.bottom..=g_y {
                                let wave = ((wx as f64 * 0.65 - t * 5.5).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                                let lava_c = if row == g_y {
                                    lerp_rgb([240, 72, 12], [255, 214, 48], wave)
                                } else {
                                    lerp_rgb([186, 28, 4], [244, 96, 16], wave)
                                };
                                let sym = if row == g_y {
                                    if (wx + (f as i64 / 4)) % 2 == 0 { "~" } else { "▓" }
                                } else {
                                    "█"
                                };
                                put_world(&mut map, wx, row, sym, lava_c);
                            }
                        } else {
                            // Gray stone fortress floor!
                            for row in self.canvas.bottom..=g_y {
                                let c = if (wx + row) % 2 == 0 {
                                    [134, 142, 158]
                                } else {
                                    [94, 102, 118]
                                };
                                put_world(&mut map, wx, row, if row == g_y { "▓" } else { "█" }, c);
                            }
                        }
                    }

                    // Leaping Podoboo Lava Fireballs springing out of the lava pits!
                    for &(px, phase) in &[(29i64, 0.0f64), (59, 1.7), (91, 3.1)] {
                        let cyc = ((t * 2.2 + phase).sin()).max(0.0);
                        if cyc > 0.08 {
                            let py = g_y + 1 + (cyc * 6.0).round() as i64;
                            put_world(&mut map, px, py, "◆", [255, 224, 68]);
                            put_world(&mut map, px, py - 1, "▓", [255, 92, 18]);
                        }
                    }

                    // Three Iconic Rotating Firebars!
                    for &(fx, dir) in &[(20i64, 1.0f64), (44, -1.2), (74, 1.1)] {
                        let hub_y = g_y + 5;
                        put_world(&mut map, fx, hub_y, "█", [156, 164, 178]); // iron pivot block
                        let ang = t * 2.8 * dir + fx as f64;
                        for orb in 1..=4 {
                            let ox = fx + (ang.cos() * orb as f64 * 1.15).round() as i64;
                            let oy = hub_y + (ang.sin() * orb as f64 * 0.85).round() as i64;
                            if oy > g_y {
                                let fc = if (orb + f as i64) % 2 == 0 {
                                    [255, 224, 64]
                                } else {
                                    [255, 86, 18]
                                };
                                put_world(&mut map, ox, oy, "*", fc);
                            }
                        }
                    }

                    // Bowser's Suspension Bridge + Bowser + Golden Axe!
                    let axe_hit = mx >= 122.5;
                    let collapse = if axe_hit {
                        ((mx - 122.5) / 5.0).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let bridge_y = g_y + 2;
                    for wx in 101..=123 {
                        // Bridge tiles collapse from right to left once Mario hits the Axe!
                        let tile_frac = (123 - wx) as f64 / 22.0;
                        if collapse < tile_frac + 0.05 {
                            put_world(&mut map, wx, bridge_y, "═", [214, 168, 86]);
                        }
                    }

                    // Golden Axe at x = 123 (vanishes when grabbed!)
                    if !axe_hit {
                        let glow = if (f / 4) % 2 == 0 { [255, 236, 92] } else { [255, 184, 32] };
                        put_world(&mut map, 123, bridge_y + 2, "P", glow);
                        put_world(&mut map, 123, bridge_y + 1, "║", [232, 184, 62]);
                    }

                    // Armored Bowser standing on the bridge (plunges into lava when Axe is hit!)
                    let bowser_drop = (collapse * 5.0).round() as i64;
                    let bowser_hop = if !axe_hit {
                        ((t * 3.0).sin().max(0.0) * 1.8).round() as i64
                    } else {
                        0
                    };
                    let bx = 115i64;
                    let by = bridge_y + 1 + bowser_hop - bowser_drop;
                    if by >= self.canvas.bottom {
                        let shell = [38, 178, 72];
                        let belly = [255, 214, 78];
                        let tuft = [244, 64, 32];
                        // Horned head & red hair tuft
                        put_world(&mut map, bx, by + 3, "▀", [255, 250, 220]);
                        put_world(&mut map, bx + 1, by + 3, "█", shell);
                        put_world(&mut map, bx + 2, by + 3, "▓", tuft);
                        // Snout & spiked shell
                        put_world(&mut map, bx - 1, by + 2, "▄", belly);
                        put_world(&mut map, bx, by + 2, "█", shell);
                        put_world(&mut map, bx + 1, by + 2, "█", shell);
                        put_world(&mut map, bx + 2, by + 2, "▓", [255, 236, 172]);
                        // Armored torso & claws
                        put_world(&mut map, bx, by + 1, "█", belly);
                        put_world(&mut map, bx + 1, by + 1, "█", shell);
                        put_world(&mut map, bx + 2, by + 1, "█", shell);
                        // Heavy boots
                        put_world(&mut map, bx, by, "▄", shell);
                        put_world(&mut map, bx + 2, by, "▄", shell);

                        // Bowser's blazing fire breath streaking left across the bridge!
                        if !axe_hit {
                            let fb_cycle = (t * 1.4).fract();
                            let fx_fire = bx - 2 - (fb_cycle * 18.0).round() as i64;
                            let fy_fire = by + 2;
                            put_world(&mut map, fx_fire, fy_fire, "<", [255, 240, 120]);
                            put_world(&mut map, fx_fire + 1, fy_fire, "▓", [255, 112, 24]);
                            put_world(&mut map, fx_fire + 2, fy_fire, "░", [232, 48, 12]);
                        }
                    }
                }
            }

            // Draw Mario himself!
            let (elev, jumping) = self.mario_elevation(mx, t);
            let mario_sx = to_screen_x(mx);
            let mario_sy = g_y + 1 + elev.round() as i64;
            let run_step = (t * 14.0).floor() as usize;
            self.draw_mario(&mut map, mario_sx, mario_sy, jumping, run_step, alpha);

            // Draw authentic SMB1 top HUD
            self.draw_hud(&mut map, t, alpha);

            let mut sorted: Vec<(Coord, (&'static str, [u8; 3]))> = map.into_iter().collect();
            sorted.sort_by_key(|&(c, _)| (c.row, c.column));
            for (i, (coord, (sym, rgb))) in sorted.into_iter().take(self.pool_len).enumerate() {
                self.overlay[i] = OverlayCell {
                    coord,
                    sym,
                    fg: rgb_color(rgb),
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

        Some(MarioFrame {
            text_actions,
            overlay_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct Mario {
    config: MarioConfig,
    level: MarioLevel,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<MarioPlan>,
}

impl Mario {
    pub fn new(config: MarioConfig, level: MarioLevel) -> Self {
        Mario {
            config,
            level,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Mario {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Mario {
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
        let plan = MarioPlan::build(
            self.level,
            &canvas,
            &coords,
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
        let mf = self.plan.as_mut()?.step()?;

        for act in mf.text_actions {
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

        for (i, cell) in mf.overlay_updates {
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
