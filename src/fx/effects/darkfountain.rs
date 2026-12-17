//! darkfountain on the fx engine (old engine: effects/darkfountain.rs).

use crate::effects::darkfountain::{
    DarkFountainConfig, DarkFountainPlan, TextUpdate, FOUNTAIN_CELL_COUNT, KNIGHT_CELL_COUNT,
};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{ColorPair, Gradient};

pub struct DarkFountain {
    config: DarkFountainConfig,
    chars: Vec<(u32, ColorPair)>,
    fountain_slots: Vec<u32>,
    knight_slots: Vec<u32>,
    plan: Option<DarkFountainPlan>,
}

impl DarkFountain {
    pub fn new(config: DarkFountainConfig) -> Self {
        DarkFountain {
            config,
            chars: Vec::new(),
            fountain_slots: Vec::new(),
            knight_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for DarkFountain {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for DarkFountain {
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
            e.set_visible(slot, false);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);

        self.fountain_slots.clear();
        for _ in 0..FOUNTAIN_CELL_COUNT {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, 1);
            e.set_visible(slot, false);
            self.fountain_slots.push(slot);
        }

        self.knight_slots.clear();
        for _ in 0..KNIGHT_CELL_COUNT {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, 3);
            e.set_visible(slot, false);
            self.knight_slots.push(slot);
        }

        let frame_rate = e.config.frame_rate;
        let plan = DarkFountainPlan::build(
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
        let Some(df) = self.plan.as_mut().and_then(|plan| plan.step(&canvas)) else {
            return false;
        };

        for upd in df.text_updates {
            match upd {
                TextUpdate::ShowColor(idx, color) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_appearance(slot, None, Some(ColorPair::new(Some(color), normal.bg_color)));
                    e.set_visible(slot, true);
                }
                TextUpdate::RestoreFinal(idx) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_appearance(slot, None, Some(normal));
                    e.set_visible(slot, true);
                }
            }
        }

        for (i, cell) in df.fountain_updates {
            let slot = self.fountain_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), cell.bg)));
            e.set_visible(slot, cell.visible);
        }

        for (i, cell) in df.knight_updates {
            let slot = self.knight_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), cell.bg)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
