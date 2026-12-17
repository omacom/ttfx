//! Boot effect: retro BIOS & Linux kernel boot log scrolling fast with
//! `[  OK  ]` service lines, hitting a progress bar that stalls dramatically at
//! 99% before bursting into the crisp logo.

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
pub struct BootConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#22c55e", "#38bdf8", "#a855f7", "#f8fafc"],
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

pub(crate) struct BootFrame {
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

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb(c[0], c[1], c[2])
}

fn ascii_static(ch: char) -> &'static str {
    match ch {
        'A' => "A", 'B' => "B", 'C' => "C", 'D' => "D", 'E' => "E", 'F' => "F",
        'G' => "G", 'H' => "H", 'I' => "I", 'J' => "J", 'K' => "K", 'L' => "L",
        'M' => "M", 'N' => "N", 'O' => "O", 'P' => "P", 'Q' => "Q", 'R' => "R",
        'S' => "S", 'T' => "T", 'U' => "U", 'V' => "V", 'W' => "W", 'X' => "X",
        'Y' => "Y", 'Z' => "Z",
        'a' => "a", 'b' => "b", 'c' => "c", 'd' => "d", 'e' => "e", 'f' => "f",
        'g' => "g", 'h' => "h", 'i' => "i", 'j' => "j", 'k' => "k", 'l' => "l",
        'm' => "m", 'n' => "n", 'o' => "o", 'p' => "p", 'q' => "q", 'r' => "r",
        's' => "s", 't' => "t", 'u' => "u", 'v' => "v", 'w' => "w", 'x' => "x",
        'y' => "y", 'z' => "z",
        '0' => "0", '1' => "1", '2' => "2", '3' => "3", '4' => "4", '5' => "5",
        '6' => "6", '7' => "7", '8' => "8", '9' => "9",
        '[' => "[", ']' => "]", '(' => "(", ')' => ")", '.' => ".", ':' => ":",
        '/' => "/", '-' => "-", '_' => "_", '%' => "%", '!' => "!", '|' => "|",
        '\\' => "\\", '=' => "=", '>' => ">", '&' => "&",
        _ => " ",
    }
}

const BOOT_LOGS: &[&str] = &[
    "[  OK  ] Found PCIe GPU & Wayland DRM framebuffer",
    "[  OK  ] Mounted /dev/omarchy0 on /sys/screensaver",
    "[  OK  ] Initialized Hyprland layer-shell compositor",
    "[  OK  ] Loaded JetBrains Mono TrueType glyph cache",
    "[  OK  ] Synced Omarchy theme palette & gradients",
    "[  OK  ] Started ttfx dual-engine animation daemon",
    "[  OK  ] Verified 120Hz frame pacing & VSync lock",
    "[  OK  ] Calibrating neon & phosphor shader buffers",
    "[  OK  ] Unpacking OMARCHY wordmark assets...",
    "[  OK  ] Reached target Graphical Screensaver Mode",
];

pub(crate) struct BootPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    cx: f64,
    cy: f64,
    show_boot: bool,
    fps: f64,
    burst_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<(Coord, Option<Color>)>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl BootPlan {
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

        let show_boot = canvas.height >= 12 && canvas.width >= 36;
        let cx = (canvas.text_left + canvas.text_right) as f64 * 0.5;
        let cy = (canvas.text_bottom + canvas.text_top) as f64 * 0.5;

        // 0.00..2.25s: fast kernel logs + progress bar racing 0% -> 99%
        // 2.25..3.75s: DRAMATIC 99% STALL with blinking spinner!
        // 3.75..4.10s: 100% READY flash!
        // 4.10..5.10s: bursts outward into crisp OMARCHY logo!
        let (burst_sec, lock_sec, total_sec) = if show_boot {
            (4.10, 5.10, 6.50)
        } else {
            (0.0, 1.15, 2.35)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let pool_len = if show_boot { 1100 } else { 0 };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(240, 244, 248),
            visible: false,
        };

        BootPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            cx,
            cy,
            show_boot,
            fps,
            burst_sec,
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

    fn draw_str(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        x: i64,
        y: i64,
        s: &str,
        rgb: [u8; 3],
    ) {
        for (i, ch) in s.chars().enumerate() {
            let sym = ascii_static(ch);
            if sym == " " {
                continue;
            }
            let c = Coord::new(x + i as i64, y);
            if self.canvas.coord_is_in_canvas(c) {
                map.insert(c, (sym, rgb));
            }
        }
    }

    pub fn step(&mut self) -> Option<BootFrame> {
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
        // 1. BIOS / Linux Kernel Boot Terminal & 99% Progress Stall!
        // ------------------------------------------------------------------
        if self.show_boot && t < self.burst_sec {
            let left = self.canvas.left + 2;
            let top = self.canvas.top;

            // Retro BIOS Header
            self.draw_str(
                &mut fx_map,
                left,
                top,
                "OMARCHY BIOS v4.20  -  ARCH HYPERION KERNEL  65536K OK",
                [148, 226, 255],
            );
            for col in left..=(self.canvas.right - 2) {
                fx_map.insert(Coord::new(col, top - 1), ("─", [64, 86, 114]));
            }

            // Rapidly scrolling [  OK  ] service lines
            let lines_shown = ((t * 5.2).floor() as usize + 1).min(BOOT_LOGS.len());
            let max_rows = (self.canvas.height - 7).max(1) as usize;
            let start_idx = lines_shown.saturating_sub(max_rows);
            for (row_off, &line) in BOOT_LOGS[start_idx..lines_shown].iter().enumerate() {
                let y = top - 2 - row_off as i64;
                if y <= self.canvas.bottom + 3 {
                    break;
                }
                self.draw_str(&mut fx_map, left, y, "[  OK  ]", [52, 232, 118]);
                self.draw_str(&mut fx_map, left + 8, y, &line[8..], [214, 224, 238]);
            }

            // Progress bar: races to 99%, STALLS dramatically, then snaps to 100%!
            let pct: u32 = if t < 2.25 {
                let u = (t / 2.25).clamp(0.0, 1.0);
                let ease = 1.0 - (1.0 - u).powf(2.4);
                (ease * 99.0).round() as u32
            } else if t < 3.75 {
                99
            } else {
                100
            };

            let bar_y = self.canvas.bottom + 2;
            let bar_w = (self.canvas.width - 28).clamp(16, 46) as usize;
            let filled = ((pct as f64 / 100.0) * bar_w as f64).round() as usize;
            let bar_x = self.canvas.left + ((self.canvas.width - (bar_w as i64 + 14)) / 2).max(2);

            let status = if pct == 100 {
                "BOOT COMPLETE - LAUNCHING OMARCHY!"
            } else if t >= 2.25 {
                let spin = match (f / 5) % 4 {
                    0 => "|",
                    1 => "/",
                    2 => "-",
                    _ => "\\",
                };
                match spin {
                    "|" => "LOADING OMARCHY... PLEASE WAIT |",
                    "/" => "LOADING OMARCHY... PLEASE WAIT /",
                    "-" => "LOADING OMARCHY... PLEASE WAIT -",
                    _ => "LOADING OMARCHY... PLEASE WAIT \\",
                }
            } else {
                "INITIALIZING OMARCHY GRAPHICS..."
            };
            let st_rgb = if pct == 100 {
                [128, 255, 178]
            } else if t >= 2.25 && (f / 8) % 2 == 0 {
                [255, 214, 68]
            } else {
                [188, 212, 238]
            };
            self.draw_str(&mut fx_map, bar_x, bar_y + 1, status, st_rgb);

            fx_map.insert(Coord::new(bar_x, bar_y), ("[", [148, 168, 196]));
            for i in 0..bar_w {
                let c = Coord::new(bar_x + 1 + i as i64, bar_y);
                if i < filled {
                    let col = if pct == 100 {
                        [112, 255, 168]
                    } else if pct == 99 {
                        [255, 206, 56]
                    } else {
                        [56, 198, 255]
                    };
                    fx_map.insert(c, ("█", col));
                } else {
                    fx_map.insert(c, ("░", [58, 72, 96]));
                }
            }
            fx_map.insert(
                Coord::new(bar_x + 1 + bar_w as i64, bar_y),
                ("]", [148, 168, 196]),
            );
            let pct_str = format!(" {:3}%", pct);
            self.draw_str(
                &mut fx_map,
                bar_x + 2 + bar_w as i64,
                bar_y,
                &pct_str,
                if pct == 100 { [128, 255, 178] } else { [255, 255, 255] },
            );
        }

        // ------------------------------------------------------------------
        // 2. Burst outward from center into the crisp OMARCHY logo!
        // ------------------------------------------------------------------
        if t < self.burst_sec {
            for idx in 0..self.coords.len() {
                if self.text_state[idx].is_some() {
                    self.text_state[idx] = None;
                    text_actions.push(TextAction::Hide(idx));
                }
            }
        } else if t < self.lock_sec {
            let u = ((t - self.burst_sec) / (self.lock_sec - self.burst_sec).max(0.05))
                .clamp(0.0, 1.0);
            let ease = 1.0 - (1.0 - u).powf(3.2);
            let flash = (1.0 - u).powi(2) * 0.78;
            for (idx, &home) in self.coords.iter().enumerate() {
                let x = self.cx + (home.column as f64 - self.cx) * ease;
                let y = self.cy + (home.row as f64 - self.cy) * ease;
                let coord = Coord::new(
                    (x.round() as i64).clamp(self.canvas.left, self.canvas.right),
                    (y.round() as i64).clamp(self.canvas.bottom, self.canvas.top),
                );
                let c = rgb_color(lerp_rgb(self.final_rgb[idx], [220, 255, 232], flash));
                let target = Some((coord, Some(c)));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::PlaceColor(idx, coord, c));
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

        Some(BootFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Boot {
    config: BootConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<BootPlan>,
}

impl Boot {
    pub fn new(config: BootConfig) -> Self {
        Boot {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Boot {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Boot {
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
        let plan = BootPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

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
        let bf = self.plan.as_mut()?.step()?;

        for act in bf.text_actions {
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

        for (i, cell) in bf.overlay_updates {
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
