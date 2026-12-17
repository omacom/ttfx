//! shatter on the fx engine (old engine: effects/shatter.rs).

use crate::effects::shatter::{GLINT_POOL, ShatterConfig, ShatterPlan};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{ColorPair, Gradient};

pub struct Shatter {
    config: ShatterConfig,
    chars: Vec<(u32, ColorPair)>,
    glint_slots: Vec<u32>,
    plan: Option<ShatterPlan>,
}

impl Shatter {
    pub fn new(config: ShatterConfig) -> Self {
        Shatter {
            config,
            chars: Vec::new(),
            glint_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Shatter {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Shatter {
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
            e.set_layer(slot, 1);
            e.set_appearance(slot, None, Some(colors));
            e.set_visible(slot, true);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        self.glint_slots.clear();
        for _ in 0..GLINT_POOL {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, 2);
            e.set_visible(slot, false);
            self.glint_slots.push(slot);
        }

        let frame_rate = e.config.frame_rate;
        let plan = ShatterPlan::build(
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
        let Some(sf) = self.plan.as_mut().and_then(|plan| plan.step(&canvas)) else {
            return false;
        };

        for (idx, st) in sf.char_updates {
            let (slot, normal) = self.chars[idx];
            e.set_coordinate(slot, st.coord);
            let pair = match st.fg {
                Some(c) => ColorPair::new(Some(c), normal.bg_color),
                None => normal,
            };
            e.set_appearance(slot, None, Some(pair));
            e.set_visible(slot, st.visible);
        }

        for (i, cell) in sf.glint_updates {
            let slot = self.glint_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), None)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
