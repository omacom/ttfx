//! prophecy on the fx engine (old engine: effects/prophecy.rs).

use crate::effects::prophecy::{
    OVERLAY_COUNT, ProphecyConfig, ProphecyPlan, overlay_layer,
};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair, Gradient};

pub struct Prophecy {
    config: ProphecyConfig,
    chars: Vec<(u32, ColorPair)>,
    overlay_slots: Vec<u32>,
    plan: Option<ProphecyPlan>,
}

impl Prophecy {
    pub fn new(config: ProphecyConfig) -> Self {
        Prophecy {
            config,
            chars: Vec::new(),
            overlay_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Prophecy {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

fn panel_init_color(panel_blue: &Color) -> Color {
    let hex = panel_blue.rgb_color.as_bytes();
    let byte = |hi: u8, lo: u8| -> u8 {
        let nibble = |b: u8| match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            b'A'..=b'F' => b - b'A' + 10,
            _ => 0,
        };
        (nibble(hi) << 4) | nibble(lo)
    };
    let a = if hex.len() == 6 {
        [byte(hex[0], hex[1]), byte(hex[2], hex[3]), byte(hex[4], hex[5])]
    } else {
        [29, 78, 216]
    };
    let b = [125u8, 224, 255];
    let mix = |x: u8, y: u8| -> u8 {
        (x as f64 + (y as f64 - x as f64) * 0.58).round().clamp(0.0, 255.0) as u8
    };
    Color::from_rgb(mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]))
}

impl Effect for Prophecy {
    fn build(&mut self, e: &mut Engine) -> Result<(), EngineError> {
        let canvas = e.canvas.clone();

        let final_gradient = Gradient::new(
            &self.config.final_gradient_stops,
            &self.config.final_gradient_steps,
            false,
            false,
        )
        .map_err(other)?;
        let final_gradient_mapping = final_gradient
            .build_coordinate_color_mapping(
                canvas.text_bottom,
                canvas.text_top,
                canvas.text_left,
                canvas.text_right,
                self.config.final_gradient_direction,
            )
            .map_err(other)?;

        let dynamic = e.existing_color_handling() == ExistingColorHandling::Dynamic;
        let characters = e.get_characters(
            CharacterFilter::default(),
            CharacterSort::TopToBottomLeftToRight,
        );

        self.chars.clear();
        let mut coords = Vec::with_capacity(characters.len());
        let mut final_colors = Vec::with_capacity(characters.len());
        let init_color = panel_init_color(&self.config.panel_blue);

        for slot in characters {
            let input_coord = e.input_coord(slot);
            let colors = if dynamic {
                ColorPair::new(e.input_fg(slot), e.input_bg(slot))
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
            e.set_layer(slot, 2);
            e.set_appearance(slot, None, Some(ColorPair::new(Some(init_color), colors.bg_color)));
            e.set_visible(slot, true);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        self.overlay_slots.clear();
        for i in 0..OVERLAY_COUNT {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, overlay_layer(i) as i32);
            e.set_visible(slot, false);
            self.overlay_slots.push(slot);
        }

        let frame_rate = e.config.frame_rate;
        let plan = ProphecyPlan::build(
            &self.config,
            &canvas,
            &coords,
            &final_colors,
            frame_rate,
            &mut e.rng,
        );
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, e: &mut Engine) -> bool {
        let canvas = e.canvas.clone();
        let Some(pf) = self.plan.as_mut().and_then(|plan| plan.step(&canvas)) else {
            return false;
        };

        for (idx, st) in pf.text_updates {
            let (slot, normal) = self.chars[idx];
            e.set_coordinate(slot, st.coord);
            let pair = match st.fg {
                Some(c) => ColorPair::new(Some(c), normal.bg_color),
                None => normal,
            };
            e.set_appearance(slot, None, Some(pair));
            e.set_visible(slot, st.visible);
        }

        for (i, cell) in pf.overlay_updates {
            let slot = self.overlay_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), None)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
