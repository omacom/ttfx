//! Dark Fountain effect: the Roaring Knight plunges its blade into the ground
//! to open flowing, swirling Dark Fountains that billow upward and condense
//! into shadowy dark letters.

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
pub struct DarkFountainConfig {
    /// Electric edge glow color of the flowing Dark Fountains.
    #[arg(long = "fountain-glow", default_value = "38BDF8", value_parser = parse_color)]
    pub fountain_glow: Color,

    /// Deep void core color inside the Dark Fountains.
    #[arg(long = "fountain-core", default_value = "120D24", value_parser = parse_color)]
    pub fountain_core: Color,

    /// Space separated, unquoted, list of dark colors for the final dark letters.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        value_parser = parse_color,
        default_values = ["22173E", "3D286B", "5B3E96"]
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

    /// Direction of the final dark letter gradient.
    #[arg(
        long = "final-gradient-direction",
        default_value = "vertical",
        value_parser = parse_gradient_direction
    )]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FxCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub bg: Option<Color>,
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextUpdate {
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

pub(crate) struct DarkFountainFrame {
    pub text_updates: Vec<TextUpdate>,
    pub fountain_updates: Vec<(usize, FxCell)>,
    pub knight_updates: Vec<(usize, FxCell)>,
}

/// Knight sprite cells (layer 3, on top of fountains and letters).
pub(crate) const KNIGHT_CELL_COUNT: usize = 68;
/// Flowing Dark Fountain pillar cells + sparks (layer 1, behind/merging into letters).
const FOUNTAIN_PILLAR_POOL: usize = 720;
const SPARK_POOL: usize = 40;
pub(crate) const FOUNTAIN_CELL_COUNT: usize = FOUNTAIN_PILLAR_POOL + SPARK_POOL;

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
        [56, 189, 248]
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum KnightPose {
    /// Swooping/gliding with cape streaming back and sword swept diagonally.
    Dash { dir: i64 },
    /// Arms lifted high, blazing Dark Blade raised overhead charging energy.
    WindUp,
    /// Dynamic mid-air downward diagonal slash arc!
    SlashArc,
    /// Crouched powerful two-handed plunge burying the blade into the ground.
    Strike,
    /// Pulling the blade out to a diagonal guard while hovering back up.
    Recoil,
    /// Commanding spread-arms Roaring stance above the erupting fountains.
    Roar,
}

/// Animated Roaring Knight sprite (up to 68 cells):
/// Dynamic horned helm & shimmering visor, articulated shoulders/arms,
/// 4-frame billowing cloak, and a multi-angle moving Dark Blade with slash trails!
fn knight_cells(
    kx: i64,
    ky: i64,
    pose: KnightPose,
    anim_tick: usize,
    canvas: &Canvas,
) -> [FxCell; KNIGHT_CELL_COUNT] {
    let horn = Color::from_rgb(220, 216, 255);
    let horn_bright = Color::from_rgb(255, 255, 255);
    let helm = Color::from_rgb(26, 20, 48);
    let armor = Color::from_rgb(44, 33, 82);
    let cape = Color::from_rgb(18, 14, 34);
    let cape_edge = Color::from_rgb(124, 92, 255);
    let white = Color::from_rgb(255, 255, 255);
    let blade_glow = Color::from_rgb(186, 230, 253);
    let cyan = Color::from_rgb(56, 189, 248);

    let blank = FxCell {
        coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
        sym: " ",
        fg: white,
        bg: None,
        visible: false,
    };
    let mut out = [blank; KNIGHT_CELL_COUNT];
    let mut n = 0usize;
    let mut put = |dx: i64, dy: i64, sym: &'static str, fg: Color, bg: Option<Color>| {
        if n >= KNIGHT_CELL_COUNT {
            return;
        }
        let coord = Coord::new(kx + dx, ky + dy);
        if canvas.coord_is_in_canvas(coord) {
            out[n] = FxCell {
                coord,
                sym,
                fg,
                bg,
                visible: true,
            };
            n += 1;
        }
    };

    // Organic full-body sway & weight shift so the Knight never looks stiff!
    let sway_x: i64 = match anim_tick % 6 {
        1 | 2 => 1,
        4 | 5 => -1,
        _ => 0,
    };
    let head_sway: i64 = match anim_tick % 4 {
        1 => 1,
        3 => -1,
        _ => 0,
    };
    let breathe_y: i64 = if anim_tick % 4 == 1 { 1 } else { 0 };

    // Body stance offsets (torso shift, head lean, crouch, cape billow wave)
    let (torso_dx, head_dx, body_dy, crouch) = match pose {
        KnightPose::Dash { dir } => (dir, dir * 2, 0, false),
        KnightPose::WindUp => (-1 + (sway_x / 2), -1 + head_sway, 1 + breathe_y, false),
        KnightPose::SlashArc => (1, 2, 0, false),
        KnightPose::Strike => (0, head_sway, -1, true),
        KnightPose::Recoil => (-1 + sway_x, -1 + sway_x, breathe_y, false),
        KnightPose::Roar => (sway_x, sway_x + head_sway, 1 + breathe_y, false),
    };

    let horn_col = if matches!(pose, KnightPose::WindUp | KnightPose::Roar) && anim_tick % 2 == 0 {
        horn_bright
    } else {
        horn
    };
    let visor_col = if anim_tick % 4 == 0 { blade_glow } else { white };

    // 1. Billowing animated 4-frame dark cape behind torso
    let wave = anim_tick % 4;
    let (cl1, cr1, cl2, cr2) = match wave {
        0 => ("/", "\\", "╱", "╲"),
        1 => ("╱", "╲", "/", "\\"),
        2 => ("/", "╲", "│", "\\"),
        _ => ("╱", "\\", "/", "│"),
    };
    let cape_flare = match pose {
        KnightPose::Strike | KnightPose::Roar => 1,
        KnightPose::Dash { .. } => 1,
        _ => 0,
    };
    let dash_tail = match pose {
        KnightPose::Dash { dir } => -dir,
        _ => 0,
    };

    for row_off in -1i64..=0i64 {
        let y = body_dy + row_off;
        let spread = 3 + cape_flare + if row_off == -1 { 1 } else { 0 };
        let l_x = torso_dx - spread + dash_tail - if row_off == -1 { sway_x } else { 0 };
        let r_x = torso_dx + spread + dash_tail - if row_off == -1 { sway_x } else { 0 };
        let edge_l = if row_off == 0 { cl1 } else { cl2 };
        let edge_r = if row_off == 0 { cr1 } else { cr2 };
        put(l_x, y, edge_l, cape_edge, None);
        put(r_x, y, edge_r, cape_edge, None);
        for fill_x in (l_x + 1)..r_x {
            if (fill_x - torso_dx).abs() >= 2 {
                put(fill_x, y, "█", cape, None);
            }
        }
    }
    if let KnightPose::Dash { dir } = pose {
        let trail_x = -dir * 5;
        let trail_sym = if anim_tick % 2 == 0 { "─" } else { "~" };
        put(trail_x, body_dy + 1, trail_sym, cape_edge, None);
        put(trail_x - dir, body_dy, trail_sym, cyan, None);
        put(trail_x, body_dy - 1, trail_sym, cape_edge, None);
    }

    // 2. Horned Obsidian Helm + Glowing Visor Slit
    let hy = body_dy + 2;
    let hx = head_dx;
    let antler_w = if matches!(pose, KnightPose::WindUp | KnightPose::Roar) {
        1
    } else {
        0
    };
    put(hx - 4 - antler_w, hy + 1, "\\", horn_col, None);
    put(hx - 3 - antler_w, hy + 1, "╲", horn_col, None);
    put(hx - 1, hy + 1, "▄", helm, None);
    put(hx, hy + 1, "█", helm, None);
    put(hx + 1, hy + 1, "▄", helm, None);
    put(hx + 3 + antler_w, hy + 1, "╱", horn_col, None);
    put(hx + 4 + antler_w, hy + 1, "/", horn_col, None);

    put(hx - 3, hy, "\\", horn_col, None);
    put(hx - 2, hy, "█", helm, None);
    put(hx - 1, hy, "▀", visor_col, Some(helm));
    put(hx, hy, "▀", visor_col, Some(helm));
    put(hx + 1, hy, "▀", visor_col, Some(helm));
    put(hx + 2, hy, "█", helm, None);
    put(hx + 3, hy, "/", horn_col, None);

    // 3. Armored Torso + Articulated Shoulders & Legs (swaying fluidly with `torso_dx`!)
    let ty = body_dy + 1;
    let tx = torso_dx;
    put(tx - 2, ty, "█", armor, None);
    put(tx - 1, ty, "█", armor, None);
    put(tx, ty, "█", helm, None);
    put(tx + 1, ty, "█", armor, None);
    put(tx + 2, ty, "█", armor, None);
    put(tx - 1, body_dy, "█", armor, None);
    put(tx, body_dy, "█", helm, None);
    put(tx + 1, body_dy, "█", armor, None);

    let leg_y = body_dy - 1;
    match pose {
        KnightPose::Strike => {
            put(tx - 3, leg_y, "╱", armor, None);
            put(tx - 2, leg_y, "▀", armor, None);
            put(tx + 2, leg_y, "▀", armor, None);
            put(tx + 3, leg_y, "╲", armor, None);
        }
        KnightPose::Dash { dir } => {
            put(tx - dir - 1, leg_y, "╱", armor, None);
            put(tx - dir + 1, leg_y, "╱", armor, None);
        }
        _ => {
            let step = if anim_tick % 2 == 0 { 0 } else { 1 };
            put(tx - 2, leg_y, "█", armor, None);
            put(tx + 2, leg_y, "█", armor, None);
            put(tx - 2, leg_y - 1 + step, "▀", helm, None);
            put(tx + 2, leg_y - step, "▀", helm, None);
        }
    }

    // 4. Articulated Arms + Moving Blazing Dark Blade (anchored to swaying torso `tx`!)
    match pose {
        KnightPose::Dash { dir } => {
            put(tx - 3, ty, "▄", cape_edge, None);
            put(tx + 3, ty, "▄", cape_edge, None);
            let s = -dir;
            put(tx + s * 2, body_dy, "┼", blade_glow, None);
            put(tx + s * 3, body_dy + 1, if s > 0 { "╱" } else { "╲" }, white, None);
            put(tx + s * 4, body_dy + 2, if s > 0 { "╱" } else { "╲" }, white, None);
            put(tx + s * 5, body_dy + 3, if s > 0 { "╱" } else { "╲" }, blade_glow, None);
            put(tx + s * 6, body_dy + 4, "*", cyan, None);
        }
        KnightPose::WindUp => {
            put(tx - 3, ty + 1, "\\", cape_edge, None);
            put(tx + 3, ty + 1, "/", cape_edge, None);
            put(hx - 2, hy + 1, "╱", armor, None);
            put(hx + 2, hy + 1, "╲", armor, None);
            put(hx, hy + 2, "┼", blade_glow, None);
            put(hx, hy + 3, "┃", white, None);
            put(hx, hy + 4, "┃", white, None);
            put(hx, hy + 5, "▲", blade_glow, None);
            if anim_tick % 2 == 0 {
                put(hx - 1, hy + 4, "*", cyan, None);
                put(hx + 1, hy + 5, "+", blade_glow, None);
            } else {
                put(hx + 1, hy + 4, "*", cyan, None);
                put(hx - 1, hy + 5, "+", blade_glow, None);
            }
        }
        KnightPose::SlashArc => {
            put(tx - 3, ty, "╱", cape_edge, None);
            put(tx + 3, ty + 1, "╱", armor, None);
            put(tx + 1, hy + 2, "╲", cyan, None);
            put(tx + 3, hy + 1, "╲", blade_glow, None);
            put(tx + 4, ty, "│", cyan, None);
            put(tx + 2, body_dy, "┼", blade_glow, None);
            put(tx + 3, body_dy - 1, "╲", white, None);
            put(tx + 4, body_dy - 2, "╲", white, None);
            put(tx + 5, body_dy - 3, "▼", white, None);
        }
        KnightPose::Strike => {
            put(tx - 3, ty, "╱", armor, None);
            put(tx + 3, ty, "╲", armor, None);
            put(tx - 1, body_dy, "╲", blade_glow, Some(helm));
            put(tx + 1, body_dy, "╱", blade_glow, Some(helm));
            put(tx, body_dy, "┼", white, Some(helm));
            put(tx, body_dy - 1, "┃", white, None);
            put(tx, body_dy - 2, "▼", white, None);
            let sy = body_dy - 2;
            let pulse = if anim_tick % 2 == 0 { 1 } else { 0 };
            put(tx - 4 - pulse, sy, "─", cyan, None);
            put(tx - 3, sy, "═", blade_glow, None);
            put(tx - 2, sy, "═", white, None);
            put(tx - 1, sy, "╬", white, None);
            put(tx + 1, sy, "╬", white, None);
            put(tx + 2, sy, "═", white, None);
            put(tx + 3, sy, "═", blade_glow, None);
            put(tx + 4 + pulse, sy, "─", cyan, None);
            if crouch {
                put(tx - 2, sy + 1, "*", blade_glow, None);
                put(tx + 2, sy + 1, "*", blade_glow, None);
            }
        }
        KnightPose::Recoil => {
            put(tx - 3, ty, "▄", cape_edge, None);
            put(tx + 3, ty, "─", armor, None);
            put(tx + 4, ty, "┼", blade_glow, None);
            put(tx + 5, ty + 1, "╱", white, None);
            put(tx + 6, ty + 2, "╱", white, None);
            put(tx + 7, ty + 3, "*", blade_glow, None);
        }
        KnightPose::Roar => {
            put(tx - 4, ty + 1, "╲", cape_edge, None);
            put(tx - 3, ty, "─", armor, None);
            put(tx + 3, ty, "─", armor, None);
            put(tx + 4, ty + 1, "╱", cape_edge, None);
            let float_y = if anim_tick % 2 == 0 { 1 } else { 0 };
            put(tx + 5, body_dy + float_y + 2, "▲", blade_glow, None);
            put(tx + 5, body_dy + float_y + 1, "┃", white, None);
            put(tx + 5, body_dy + float_y, "┼", cyan, None);
            put(tx - 5, ty + 2 - float_y, "*", cyan, None);
            put(tx + 5, ty + 3 - float_y, "*", blade_glow, None);
        }
    }

    out
}

struct FountainSource {
    x: i64,
    base_y: i64,
    visit_start: usize,
    strike_frame: usize,
    phase: f64,
}

struct Spark {
    active: bool,
    x: f64,
    y: f64,
    vx: f64,
    vy: f64,
    age: usize,
    max_age: usize,
    sym: &'static str,
    bright: bool,
}

pub(crate) struct DarkFountainPlan {
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    fountain_glow_rgb: [u8; 3],
    fountain_core_rgb: [u8; 3],
    fountain_violet_rgb: [u8; 3],
    fountains: Vec<FountainSource>,
    knight_exit_frame: usize,
    flow_end_frame: usize,
    condense_end_frame: usize,
    total_frames: usize,
    fps: f64,
    text_revealed_at: Vec<Option<usize>>,
    text_rendered: Vec<Option<Color>>,
    fountain_cells: Vec<FxCell>,
    prev_fountain_cells: Vec<FxCell>,
    knight_cells: Vec<FxCell>,
    prev_knight_cells: Vec<FxCell>,
    sparks: Vec<Spark>,
    rng_stream: Vec<f64>,
    rng_cursor: usize,
    frame: usize,
}

impl DarkFountainPlan {
    pub fn build(
        config: &DarkFountainConfig,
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

        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        // Place 3 Dark Fountain strike points across the text width (or 1 on narrow text).
        let text_w = canvas.text_width;
        let base_y = (canvas.text_bottom - 1).max(canvas.bottom);
        let xs: Vec<i64> = if text_w >= 24 {
            let left_x = canvas.text_left + text_w / 5;
            let mid_x = canvas.text_center_column;
            let right_x = canvas.text_right - text_w / 5;
            vec![mid_x, left_x, right_x]
        } else {
            vec![canvas.text_center_column]
        };

        let mut fountains = Vec::with_capacity(xs.len());
        let mut cursor = unit(0.12);
        for (i, x) in xs.into_iter().enumerate() {
            let visit_start = cursor;
            let strike_frame = visit_start + unit(0.56);
            fountains.push(FountainSource {
                x,
                base_y,
                visit_start,
                strike_frame,
                phase: i as f64 * 2.1 + rng.random() * 1.5,
            });
            cursor = strike_frame + unit(0.46);
        }

        let last_strike = fountains.last().map(|f| f.strike_frame).unwrap_or(unit(0.6));
        let knight_exit_frame = last_strike + unit(1.05);
        let flow_end_frame = last_strike + unit(2.25);
        let condense_end_frame = flow_end_frame + unit(1.35);
        let total_frames = condense_end_frame + unit(1.55);

        let final_rgb = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([69, 43, 122])
            })
            .collect();

        let blank = FxCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: config.fountain_glow,
            bg: None,
            visible: false,
        };

        let mut rng_stream = Vec::with_capacity(1024);
        for _ in 0..1024 {
            rng_stream.push(rng.random());
        }

        let sparks = (0..SPARK_POOL)
            .map(|_| Spark {
                active: false,
                x: 0.0,
                y: 0.0,
                vx: 0.0,
                vy: 0.0,
                age: 0,
                max_age: 1,
                sym: "'",
                bright: false,
            })
            .collect();

        DarkFountainPlan {
            coords: coords.to_vec(),
            final_rgb,
            fountain_glow_rgb: color_rgb(&config.fountain_glow),
            fountain_core_rgb: color_rgb(&config.fountain_core),
            fountain_violet_rgb: [139, 92, 246],
            fountains,
            knight_exit_frame,
            flow_end_frame,
            condense_end_frame,
            total_frames,
            fps,
            text_revealed_at: vec![None; n],
            text_rendered: vec![None; n],
            fountain_cells: vec![blank; FOUNTAIN_CELL_COUNT],
            prev_fountain_cells: vec![blank; FOUNTAIN_CELL_COUNT],
            knight_cells: vec![blank; KNIGHT_CELL_COUNT],
            prev_knight_cells: vec![blank; KNIGHT_CELL_COUNT],
            sparks,
            rng_stream,
            rng_cursor: 0,
            frame: 0,
        }
    }

    fn next_rand(&mut self) -> f64 {
        let v = self.rng_stream[self.rng_cursor % self.rng_stream.len()];
        self.rng_cursor = self.rng_cursor.wrapping_add(1);
        v
    }

    pub fn step(&mut self, canvas: &Canvas) -> Option<DarkFountainFrame> {
        if self.frame >= self.total_frames {
            return None;
        }
        let f = self.frame;
        self.frame += 1;

        let fps = self.fps;
        let t_secs = f as f64 / fps;
        let dt = 1.0 / fps;
        let unit = |secs: f64| -> usize { ((secs * fps).round() as usize).max(1) };

        for cell in &mut self.fountain_cells {
            cell.visible = false;
        }
        for cell in &mut self.knight_cells {
            cell.visible = false;
        }

        // 1. Animated Roaring Knight choreography:
        //    Swoop dash -> Overhead blade WindUp -> Diagonal SlashArc -> Ground Strike -> Recoil -> Roar!
        if f < self.knight_exit_frame && !self.fountains.is_empty() && f >= self.fountains[0].visit_start {
            let mut active_idx = 0usize;
            for (i, src) in self.fountains.iter().enumerate() {
                if f >= src.visit_start {
                    active_idx = i;
                }
            }
            let src = &self.fountains[active_idx];
            let hover_y = (src.base_y + 4).min(canvas.top - 5).max(canvas.bottom + 2);
            let dash_end = src.visit_start + unit(0.24);
            let windup_end = src.strike_frame.saturating_sub(unit(0.11));
            let strike_end = src.strike_frame + unit(0.24);
            let recoil_end = src.strike_frame + unit(0.44);
            let is_last = active_idx + 1 == self.fountains.len();

            let float_bob = ((t_secs * 7.5).sin() * 1.0).round() as i64;

            let (kx, ky, pose) = if f < dash_end {
                let span = (dash_end - src.visit_start).max(1) as f64;
                let frac = ((f - src.visit_start) as f64 / span).clamp(0.0, 1.0);
                let eased = frac * frac * (3.0 - 2.0 * frac);
                let start_x = if active_idx > 0 {
                    self.fountains[active_idx - 1].x as f64
                } else {
                    (canvas.left.max(src.x - 22)) as f64
                };
                let dx_dir = if src.x as f64 >= start_x { 1 } else { -1 };
                let x = (start_x + (src.x as f64 - start_x) * eased).round() as i64;
                let arc_y = ((eased * std::f64::consts::PI).sin() * 3.0).round() as i64;
                (
                    x,
                    (hover_y + arc_y).min(canvas.top - 4),
                    KnightPose::Dash { dir: dx_dir },
                )
            } else if f < windup_end {
                let span = (windup_end - dash_end).max(1) as f64;
                let frac = ((f - dash_end) as f64 / span).clamp(0.0, 1.0);
                let lift = (frac * 2.0).round() as i64;
                (src.x, (hover_y + lift).min(canvas.top - 6), KnightPose::WindUp)
            } else if f < src.strike_frame {
                let span = (src.strike_frame - windup_end).max(1) as f64;
                let frac = ((f - windup_end) as f64 / span).clamp(0.0, 1.0);
                let drop = ((1.0 - frac) * 2.0).round() as i64;
                (src.x, (src.base_y + 3 + drop).min(canvas.top - 4), KnightPose::SlashArc)
            } else if f < strike_end {
                (src.x, (src.base_y + 3).min(canvas.top - 4), KnightPose::Strike)
            } else if f < recoil_end || !is_last {
                let span = (recoil_end - strike_end).max(1) as f64;
                let frac = ((f - strike_end) as f64 / span).clamp(0.0, 1.0);
                let rise = (frac * 2.0).round() as i64;
                (
                    src.x,
                    (src.base_y + 3 + rise + float_bob).min(canvas.top - 4),
                    KnightPose::Recoil,
                )
            } else {
                let span = (self.knight_exit_frame - recoil_end).max(1) as f64;
                let frac = ((f - recoil_end) as f64 / span).clamp(0.0, 1.0);
                let cx = (src.x as f64 + (canvas.text_center_column as f64 - src.x as f64) * frac)
                    .round() as i64;
                let rise = (frac * 4.0).round() as i64;
                (
                    cx,
                    (hover_y + 2 + rise + float_bob).min(canvas.top - 5),
                    KnightPose::Roar,
                )
            };

            let anim_tick = f / unit(0.065);
            let kcells = knight_cells(kx, ky, pose, anim_tick, canvas);
            self.knight_cells.copy_from_slice(&kcells);
        }

        // 2. Flowing Dark Fountains billowing upward from each struck point!
        let erupt_frames = unit(0.55).max(1) as f64;
        let condense_frac = if f <= self.flow_end_frame {
            0.0
        } else if f >= self.condense_end_frame {
            1.0
        } else {
            (f - self.flow_end_frame) as f64
                / (self.condense_end_frame - self.flow_end_frame).max(1) as f64
        };

        let mut p_cursor = 0usize;
        let flow_syms = ["█", "▓", "▒", "░", "┃", "│"];
        let white_rgb = [255u8, 255, 255];

        if condense_frac < 0.98 {
            let max_span_y = (canvas.top - canvas.bottom + 1).max(1) as f64;
            let num_f = self.fountains.len().max(1);
            let per_fountain_budget = FOUNTAIN_PILLAR_POOL / num_f;

            for src in &self.fountains {
                if f < src.strike_frame {
                    continue;
                }
                let age = (f - src.strike_frame) as f64;
                let rise = (age / erupt_frames).clamp(0.0, 1.0);
                // Smooth fast upward surge!
                let eased_rise = 1.0 - (1.0 - rise) * (1.0 - rise) * (1.0 - rise);
                let top_row = (src.base_y as f64 + eased_rise * (canvas.top - src.base_y) as f64)
                    .round() as i64;
                let strike_flash = (1.0 - age / unit(0.24) as f64).clamp(0.0, 1.0);

                // Pillar width widens nicely as it billows, then narrows & dissipates as letters condense!
                let base_half_w = (4.8 * (1.0 - condense_frac * 0.85)).max(0.0);
                if base_half_w < 0.35 {
                    continue;
                }

                let mut used = 0usize;
                for row in src.base_y..=top_row.min(canvas.top) {
                    if used >= per_fountain_budget || p_cursor >= FOUNTAIN_PILLAR_POOL {
                        break;
                    }
                    let y_norm = ((row - src.base_y) as f64 / max_span_y).clamp(0.0, 1.0);
                    let sway = (y_norm * 7.5 - t_secs * 9.5 + src.phase).sin() * 1.8;
                    let pulse = (y_norm * 5.0 - t_secs * 13.0 + src.phase * 1.7).cos() * 0.7;
                    let flare = 1.0 + y_norm * 0.65;
                    let half_w = ((base_half_w * flare + pulse).max(1.0)).round() as i64;
                    let center_x = (src.x as f64 + sway).round() as i64;

                    for dx in -half_w..=half_w {
                        if used >= per_fountain_budget || p_cursor >= FOUNTAIN_PILLAR_POOL {
                            break;
                        }
                        let col = center_x + dx;
                        let coord = Coord::new(col, row);
                        if !canvas.coord_is_in_canvas(coord) {
                            continue;
                        }
                        let edge_dist = (half_w - dx.abs()) as f64;
                        let edge_norm = (dx.abs() as f64 / (half_w.max(1) as f64)).clamp(0.0, 1.0);

                        // Flowing vertical animation index moving UPWARD!
                        let flow_idx = ((row as f64 - t_secs * 22.0 + dx as f64 * 0.5).floor()
                            as i64)
                            .rem_euclid(flow_syms.len() as i64) as usize;

                        let (sym, fg, bg) = if strike_flash > 0.25 && edge_norm < 0.7 {
                            // Blazing white-cyan opening beam on strike!
                            (
                                "█",
                                lerp_rgb(self.fountain_glow_rgb, white_rgb, strike_flash),
                                None,
                            )
                        } else if edge_dist <= 0.5 {
                            // Rippling electric cyan-violet outer rim of the Dark Fountain!
                            let rim_wave = ((row as f64 * 0.6 - t_secs * 14.0 + src.phase).sin()
                                * 0.5
                                + 0.5)
                                .clamp(0.0, 1.0);
                            let rim_col = lerp_rgb(
                                self.fountain_violet_rgb,
                                self.fountain_glow_rgb,
                                rim_wave,
                            );
                            let s = if rim_wave > 0.55 { "▒" } else { "░" };
                            (s, rim_col, None)
                        } else if edge_dist <= 1.5 {
                            // Flowing indigo-violet inner current!
                            let s = flow_syms[flow_idx % 4];
                            let col_c = lerp_rgb(
                                self.fountain_core_rgb,
                                self.fountain_violet_rgb,
                                0.55 + 0.35 * (1.0 - condense_frac),
                            );
                            (s, col_c, Some(Color::from_rgb(
                                self.fountain_core_rgb[0],
                                self.fountain_core_rgb[1],
                                self.fountain_core_rgb[2],
                            )))
                        } else {
                            // Deep obsidian-void core with subtle dark-cyan wisps flowing upward!
                            let streak = ((row as f64 * 0.8 - t_secs * 18.0 + dx as f64 * 1.9
                                + src.phase)
                                .sin()
                                * 0.5
                                + 0.5)
                                .powf(4.0);
                            let fg_c = lerp_rgb(
                                self.fountain_core_rgb,
                                self.fountain_glow_rgb,
                                streak * 0.65 * (1.0 - condense_frac * 0.5),
                            );
                            let s = if streak > 0.45 { "┃" } else { "▓" };
                            (
                                s,
                                fg_c,
                                Some(Color::from_rgb(
                                    self.fountain_core_rgb[0],
                                    self.fountain_core_rgb[1],
                                    self.fountain_core_rgb[2],
                                )),
                            )
                        };

                        self.fountain_cells[p_cursor] = FxCell {
                            coord,
                            sym,
                            fg,
                            bg,
                            visible: true,
                        };
                        p_cursor += 1;
                        used += 1;
                    }
                }
            }
        }

        // 3. Upward drifting Dark Fountain sparks & embers!
        let spawn_cadence = unit(0.035);
        let spark_stop = self.condense_end_frame;
        if f < spark_stop && f % spawn_cadence == 0 {
            let active_fountains: Vec<(i64, i64)> = self
                .fountains
                .iter()
                .filter(|s| f >= s.strike_frame)
                .map(|s| (s.x, s.base_y))
                .collect();
            if !active_fountains.is_empty() {
                let spawn_count = if f < self.condense_end_frame { 2 } else { 1 };
                let mut spawned = 0;
                for i in 0..self.sparks.len() {
                    if !self.sparks[i].active {
                        let r1 = self.next_rand();
                        let r2 = self.next_rand();
                        let r3 = self.next_rand();
                        let r4 = self.next_rand();
                        let (sx, sy) = if f < self.flow_end_frame {
                            let pick = (r1 * active_fountains.len() as f64) as usize
                                % active_fountains.len();
                            let (fx, fy) = active_fountains[pick];
                            (fx as f64 + (r2 - 0.5) * 14.0, fy as f64 + r3 * 6.0)
                        } else {
                            // Subtle dark embers rising gently off the newly formed dark letters!
                            (
                                canvas.text_left as f64 + r1 * canvas.text_width as f64,
                                canvas.text_bottom as f64 + r2 * canvas.text_height as f64,
                            )
                        };
                        let sym = if r4 < 0.35 {
                            "'"
                        } else if r4 < 0.7 {
                            "+"
                        } else {
                            "*"
                        };
                        self.sparks[i] = Spark {
                            active: true,
                            x: sx,
                            y: sy,
                            vx: (r2 - 0.5) * 5.0,
                            vy: 6.5 + r3 * 10.0,
                            age: 0,
                            max_age: unit(0.45 + r4 * 0.55),
                            sym,
                            bright: r4 > 0.65 && f < self.condense_end_frame,
                        };
                        spawned += 1;
                        if spawned >= spawn_count {
                            break;
                        }
                    }
                }
            }
        }

        for (i, sp) in self.sparks.iter_mut().enumerate() {
            if !sp.active {
                continue;
            }
            sp.age += 1;
            if sp.age >= sp.max_age {
                sp.active = false;
                continue;
            }
            sp.x += sp.vx * dt + (t_secs * 6.0 + i as f64).sin() * 0.08;
            sp.y += sp.vy * dt;
            let coord = Coord::new(sp.x.round() as i64, sp.y.round() as i64);
            if canvas.coord_is_in_canvas(coord) {
                let fade = 1.0 - (sp.age as f64 / sp.max_age as f64);
                let fg = if sp.bright {
                    lerp_rgb(self.fountain_violet_rgb, self.fountain_glow_rgb, fade)
                } else {
                    lerp_rgb(self.fountain_core_rgb, self.fountain_violet_rgb, fade * 0.85)
                };
                self.fountain_cells[FOUNTAIN_PILLAR_POOL + i] = FxCell {
                    coord,
                    sym: sp.sym,
                    fg,
                    bg: None,
                    visible: true,
                };
            }
        }

        // 4. Dark letters materialize out of the swirling Dark Fountains!
        let mut text_updates = Vec::new();
        let settle_frames = unit(0.55);
        let materialize_start = self.flow_end_frame.saturating_sub(unit(0.25));

        if f >= materialize_start {
            let span = (self.condense_end_frame - materialize_start).max(1) as f64;
            let mat_frac = ((f - materialize_start) as f64 / span).clamp(0.0, 1.0);
            let text_h = (canvas.text_top - canvas.text_bottom + 1).max(1) as f64;

            for (idx, &coord) in self.coords.iter().enumerate() {
                // Condense upward along the flowing fountain direction (bottom-to-top with subtle wave).
                let y_norm = (coord.row - canvas.text_bottom) as f64 / text_h;
                let x_wave = ((coord.column as f64 * 0.25).sin() * 0.08).clamp(-0.08, 0.08);
                let threshold = (y_norm * 0.78 + 0.1 + x_wave).clamp(0.0, 0.96);
                if self.text_revealed_at[idx].is_none()
                    && (mat_frac >= threshold || f + 1 >= self.condense_end_frame)
                {
                    self.text_revealed_at[idx] = Some(f);
                }

                if let Some(rev) = self.text_revealed_at[idx] {
                    let age = f.saturating_sub(rev);
                    if age < settle_frames {
                        // Brief electric cyan-violet fountain edge glow cooling into dark shadowy letters!
                        let t = age as f64 / settle_frames as f64;
                        let flash = lerp_rgb(self.fountain_glow_rgb, self.fountain_violet_rgb, t);
                        let color = lerp_rgb(color_rgb(&flash), self.final_rgb[idx], t * t);
                        if self.text_rendered[idx] != Some(color) {
                            self.text_rendered[idx] = Some(color);
                            text_updates.push(TextUpdate::ShowColor(idx, color));
                        }
                    } else if self.text_rendered[idx].is_some() {
                        self.text_rendered[idx] = None;
                        text_updates.push(TextUpdate::RestoreFinal(idx));
                    }
                }
            }
        }

        let mut fountain_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .fountain_cells
            .iter()
            .zip(self.prev_fountain_cells.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                fountain_updates.push((i, cur));
            }
        }

        let mut knight_updates = Vec::new();
        for (i, (&cur, prev)) in self
            .knight_cells
            .iter()
            .zip(self.prev_knight_cells.iter_mut())
            .enumerate()
        {
            if cur != *prev {
                *prev = cur;
                knight_updates.push((i, cur));
            }
        }

        Some(DarkFountainFrame {
            text_updates,
            fountain_updates,
            knight_updates,
        })
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation
// ---------------------------------------------------------------------------

pub struct DarkFountain {
    config: DarkFountainConfig,
    chars: Vec<(CharId, ColorPair)>,
    fountain_ids: Vec<CharId>,
    knight_ids: Vec<CharId>,
    plan: Option<DarkFountainPlan>,
}

impl DarkFountain {
    pub fn new(config: DarkFountainConfig) -> Self {
        DarkFountain {
            config,
            chars: Vec::new(),
            fountain_ids: Vec::new(),
            knight_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for DarkFountain {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for DarkFountain {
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
            // Letters condense on top of fading fountain pillars (layer 2).
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);

        self.fountain_ids.clear();
        for _ in 0..FOUNTAIN_CELL_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 1;
            ctx.terminal.set_character_visibility(id, false);
            self.fountain_ids.push(id);
        }

        self.knight_ids.clear();
        for _ in 0..KNIGHT_CELL_COUNT {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 3;
            ctx.terminal.set_character_visibility(id, false);
            self.knight_ids.push(id);
        }

        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = DarkFountainPlan::build(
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
        let df = self.plan.as_mut()?.step(&canvas)?;

        for upd in df.text_updates {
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

        for (i, cell) in df.fountain_updates {
            let id = self.fountain_ids[i];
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

        for (i, cell) in df.knight_updates {
            let id = self.knight_ids[i];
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
