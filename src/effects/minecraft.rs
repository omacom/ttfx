//! Minecraft effect: an 8-bit cyan Diamond Pickaxe swings across a mossy stone
//! cavern wall chipping away rock blocks to uncover glowing Diamond and Gold
//! ore veins shaped like the logo, lit by warm flickering torches.

use std::collections::{HashMap, HashSet};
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
pub struct MinecraftConfig {
    /// Colors for the final logo gradient (ignored in dynamic mode).
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        default_values = ["#22d3ee", "#38bdf8", "#facc15", "#4ade80"],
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
    ShowColor(usize, Color),
    RestoreFinal(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayCell {
    pub coord: Coord,
    pub sym: &'static str,
    pub fg: Color,
    pub visible: bool,
}

pub(crate) struct MinecraftFrame {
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
        [56, 224, 248]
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

#[derive(Clone, Copy)]
struct StoneBlock {
    coord: Coord,
    clear_sec: f64,
    rgb: [u8; 3],
    sym: &'static str,
}

pub(crate) struct MinecraftPlan {
    canvas: Canvas,
    coords: Vec<Coord>,
    final_rgb: Vec<[u8; 3]>,
    ore_rgb: Vec<[u8; 3]>,
    char_reveal: Vec<f64>,
    stones: Vec<StoneBlock>,
    show_mine: bool,
    fps: f64,
    mine_end_sec: f64,
    lock_sec: f64,
    total_frames: usize,
    pool_len: usize,
    text_state: Vec<Option<Option<Color>>>,
    overlay: Vec<OverlayCell>,
    prev_overlay: Vec<OverlayCell>,
    frame: usize,
}

impl MinecraftPlan {
    pub fn build(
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

        let final_rgb: Vec<[u8; 3]> = final_colors
            .iter()
            .map(|cp| {
                cp.fg_color
                    .as_ref()
                    .map(color_rgb)
                    .unwrap_or([56, 224, 248])
            })
            .collect();

        const MAX_MINE_POOL: usize = 16_384;
        let canvas_area =
            (canvas.width.max(1) as usize).saturating_mul(canvas.height.max(1) as usize);
        let x0 = (canvas.text_left - 2).max(canvas.left);
        let x1 = (canvas.text_right + 2).min(canvas.right);
        let y0 = (canvas.text_bottom - 1).max(canvas.bottom);
        let y1 = (canvas.text_top + 1).min(canvas.top);
        let wall_cells = ((x1 - x0 + 1).max(0) as usize).saturating_mul((y1 - y0 + 1).max(0) as usize);
        let needed_pool = wall_cells.saturating_add(180).min(canvas_area);

        let show_mine = canvas.height >= 10 && canvas.width >= 24 && needed_pool <= MAX_MINE_POOL;
        let (mine_start_sec, mine_end_sec, lock_sec, total_sec) = if show_mine {
            (0.45, 4.35, 5.45, 6.75)
        } else {
            (0.0, 1.35, 2.05, 3.15)
        };
        let total_frames = ((total_sec * fps).round() as usize).max(48);

        let text_w = (canvas.text_right - canvas.text_left + 1).max(1) as f64;
        let mut char_reveal = Vec::with_capacity(n);
        let mut ore_rgb = Vec::with_capacity(n);
        for (i, &c) in coords.iter().enumerate() {
            let xn = (c.column - canvas.text_left) as f64 / text_w;
            let rev = mine_start_sec + xn * (mine_end_sec - mine_start_sec - 0.35);
            char_reveal.push(rev);
            // Sparkling Diamond (cyan) & Gold ore veins!
            let ore = if (i + (c.column as usize)) % 4 == 0 {
                [255, 214, 52] // bright gold ore!
            } else {
                [48, 240, 255] // gleaming diamond ore!
            };
            ore_rgb.push(ore);
        }

        // Cobblestone & dirt wall covering the logo region that gets chipped away by the pickaxe!
        let mut stones = Vec::new();
        if show_mine {
            let coord_set: HashSet<Coord> = coords.iter().copied().collect();
            for row in y0..=y1 {
                for col in x0..=x1 {
                    let c = Coord::new(col, row);
                    let xn = ((col - x0) as f64 / (x1 - x0).max(1) as f64).clamp(0.0, 1.0);
                    let jitter = (rng.random() - 0.5) * 0.28;
                    let clear_sec = (mine_start_sec + xn * (mine_end_sec - mine_start_sec - 0.35) + jitter)
                        .clamp(mine_start_sec, mine_end_sec);
                    let r = rng.random();
                    let (sym, rgb) = if coord_set.contains(&c) && r > 0.65 {
                        // Glinting ore speckles embedded right inside the rock before mining!
                        ("▓", [94, 152, 168])
                    } else if row == y1 {
                        // Grass/mossy dirt cap on top row!
                        ("▀", if col % 2 == 0 { [72, 168, 56] } else { [54, 134, 44] })
                    } else if r < 0.32 {
                        ("█", [92, 98, 112]) // stone
                    } else if r < 0.68 {
                        ("▓", [72, 78, 92])  // cobblestone
                    } else {
                        ("▒", [122, 86, 54]) // earthy dirt pocket
                    };
                    stones.push(StoneBlock {
                        coord: c,
                        clear_sec,
                        rgb,
                        sym,
                    });
                }
            }
        }

        let pool_len = if show_mine {
            stones.len().saturating_add(180).min(canvas_area)
        } else {
            0
        };
        let blank = OverlayCell {
            coord: Coord::new(canvas.left - 10, canvas.bottom - 10),
            sym: " ",
            fg: Color::from_rgb(120, 130, 148),
            visible: false,
        };

        MinecraftPlan {
            canvas: canvas.clone(),
            coords: coords.to_vec(),
            final_rgb,
            ore_rgb,
            char_reveal,
            stones,
            show_mine,
            fps,
            mine_end_sec,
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

    fn draw_pickaxe(
        &self,
        map: &mut HashMap<Coord, (&'static str, [u8; 3])>,
        px: i64,
        py: i64,
        swing_down: bool,
    ) {
        let dia = [52, 242, 255];
        let dia_hi = [196, 255, 255];
        let wood = [156, 102, 48];
        let parts: &[(i64, i64, &'static str, [u8; 3])] = if swing_down {
            &[
                // Cyan diamond curved head striking downward-left
                (-2, 2, "█", dia_hi),
                (-1, 2, "█", dia),
                (0, 2, "█", dia),
                (-3, 1, "█", dia),
                (1, 1, "█", dia),
                // Wooden handle diagonal down-right
                (0, 1, "▓", wood),
                (1, 0, "▓", wood),
                (2, -1, "▓", wood),
                (3, -2, "▓", wood),
            ]
        } else {
            &[
                // Raised backswing pose
                (0, 3, "█", dia_hi),
                (1, 3, "█", dia),
                (2, 3, "█", dia),
                (-1, 2, "█", dia),
                (3, 2, "█", dia),
                (1, 2, "▓", wood),
                (2, 1, "▓", wood),
                (3, 0, "▓", wood),
                (4, -1, "▓", wood),
            ]
        };
        for &(dx, dy, sym, rgb) in parts {
            let c = Coord::new(px + dx, py + dy);
            if self.canvas.coord_is_in_canvas(c) {
                map.insert(c, (sym, rgb));
            }
        }
    }

    pub fn step(&mut self) -> Option<MinecraftFrame> {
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
        // 1. Uncovered Glowing Diamond & Gold Ore Logo Letters!
        // ------------------------------------------------------------------
        if t < self.lock_sec {
            let polish_u = if t > self.mine_end_sec {
                ((t - self.mine_end_sec) / (self.lock_sec - self.mine_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                0.0
            };

            for (idx, _) in self.coords.iter().enumerate() {
                let rev = self.char_reveal[idx];
                if t < rev {
                    if self.text_state[idx].is_some() {
                        self.text_state[idx] = None;
                        text_actions.push(TextAction::Hide(idx));
                    }
                    continue;
                }
                let shimmer = ((t * 5.0 + idx as f64 * 0.4).sin() * 0.5 + 0.5) * 0.35 * (1.0 - polish_u);
                let ore = lerp_rgb(self.ore_rgb[idx], [255, 255, 255], shimmer);
                let rgb = lerp_rgb(ore, self.final_rgb[idx], polish_u);
                let c = rgb_color(rgb);
                let target = Some(Some(c));
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::ShowColor(idx, c));
                }
            }
        } else {
            for idx in 0..self.coords.len() {
                let target = Some(None);
                if self.text_state[idx] != target {
                    self.text_state[idx] = target;
                    text_actions.push(TextAction::RestoreFinal(idx));
                }
            }
        }

        // ------------------------------------------------------------------
        // 2. Stone Wall, Swinging Diamond Pickaxe, Rock Chips & Warm Torches!
        // ------------------------------------------------------------------
        if self.show_mine && t < self.lock_sec {
            let fade = if t > self.mine_end_sec {
                1.0 - ((t - self.mine_end_sec) / (self.lock_sec - self.mine_end_sec).max(0.05))
                    .clamp(0.0, 1.0)
            } else {
                1.0
            };

            // Remaining un-mined stone/cobblestone wall + cracking animation right before breaking!
            for st in &self.stones {
                if t < st.clear_sec {
                    let near = (st.clear_sec - t) < 0.14;
                    let sym = if near { "░" } else { st.sym };
                    let col = if near {
                        lerp_rgb(st.rgb, [220, 232, 248], 0.55)
                    } else {
                        st.rgb
                    };
                    fx_map.insert(st.coord, (sym, scale_rgb(col, fade)));
                } else if (t - st.clear_sec) < 0.18 {
                    // Flying chipped rock & turquoise ore sparkle!
                    let chip_y = st.coord.row - ((t - st.clear_sec) * 14.0).round() as i64;
                    let cc = Coord::new(st.coord.column, chip_y);
                    if self.canvas.coord_is_in_canvas(cc) {
                        fx_map.insert(cc, ("'", scale_rgb([168, 224, 240], fade)));
                    }
                }
            }

            // Swinging 8-bit Diamond Pickaxe moving left-to-right across the rock wall!
            if t >= 0.25 && t < self.mine_end_sec {
                let u = ((t - 0.25) / (self.mine_end_sec - 0.25).max(0.1)).clamp(0.0, 1.0);
                let px = self.canvas.text_left
                    + (u * (self.canvas.text_right - self.canvas.text_left + 1) as f64).round() as i64;
                let cy = (self.canvas.text_bottom + self.canvas.text_top) / 2;
                let py = cy + ((t * 5.0).sin() * 2.5).round() as i64;
                let swing_down = ((t * 7.5 * PI).sin()) > 0.0;
                self.draw_pickaxe(&mut fx_map, px, py, swing_down);
                if swing_down {
                    let sp = Coord::new(px - 3, py + 1);
                    if self.canvas.coord_is_in_canvas(sp) {
                        fx_map.insert(sp, ("*", [255, 250, 196]));
                    }
                }
            }

            // Warm flickering Minecraft Torches placed on left & right of the mined cavern!
            if t > self.mine_end_sec - 0.75 {
                let torch_alpha = ((t - (self.mine_end_sec - 0.75)) / 0.35).clamp(0.0, 1.0) * fade;
                let ty = self.canvas.text_bottom;
                let left_tx = (self.canvas.text_left - 4).max(self.canvas.left + 1);
                let right_tx = (self.canvas.text_right + 4).min(self.canvas.right - 1);
                let flick = if (f / 4) % 2 == 0 { [255, 232, 84] } else { [255, 148, 28] };
                for tx in [left_tx, right_tx] {
                    fx_map.insert(Coord::new(tx, ty), ("║", scale_rgb([152, 98, 44], torch_alpha)));
                    fx_map.insert(Coord::new(tx, ty + 1), ("║", scale_rgb([152, 98, 44], torch_alpha)));
                    fx_map.insert(Coord::new(tx, ty + 2), ("█", scale_rgb(flick, torch_alpha)));
                    let smoke = Coord::new(tx, ty + 3);
                    if self.canvas.coord_is_in_canvas(smoke) && (f / 6) % 2 == 0 {
                        fx_map.insert(smoke, ("░", scale_rgb([180, 174, 168], torch_alpha * 0.6)));
                    }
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

        Some(MinecraftFrame {
            text_actions,
            overlay_updates,
        })
    }
}

pub struct Minecraft {
    config: MinecraftConfig,
    chars: Vec<(CharId, ColorPair)>,
    overlay_ids: Vec<CharId>,
    plan: Option<MinecraftPlan>,
}

impl Minecraft {
    pub fn new(config: MinecraftConfig) -> Self {
        Minecraft {
            config,
            chars: Vec::new(),
            overlay_ids: Vec::new(),
            plan: None,
        }
    }
}

impl EffectHooks for Minecraft {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Minecraft {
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
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, false);
            self.chars.push((id, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = MinecraftPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut ctx.rng);

        self.overlay_ids.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.overlay_count() {
            let id = ctx.terminal.add_character(" ", offscreen);
            ctx.terminal.arena[id.0 as usize].layer = 3;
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
                TextAction::ShowColor(idx, color) => {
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
                TextAction::RestoreFinal(idx) => {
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
