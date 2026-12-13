//! neon on the fx engine (old engine: effects/neon.rs).

use crate::effects::neon::{NeonConfig, NeonPlan, NeonUpdate};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::graphics::{ColorPair, Gradient};

pub struct Neon {
    config: NeonConfig,
    chars: Vec<(u32, ColorPair)>,
    plan: Option<NeonPlan>,
}

impl Neon {
    pub fn new(config: NeonConfig) -> Self {
        Neon {
            config,
            chars: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Neon {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Neon {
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
        let off_pair = ColorPair::new(Some(self.config.off_color), None);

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
            e.set_appearance(slot, None, Some(off_pair));
            e.set_visible(slot, true);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let frame_rate = e.config.frame_rate;
        let plan = NeonPlan::build(
            &self.config,
            &coords,
            &final_colors,
            frame_rate,
            &mut e.rng,
        );
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, e: &mut Engine) -> bool {
        let Some(updates) = self.plan.as_mut().and_then(|plan| plan.step()) else {
            return false;
        };
        for upd in updates {
            match upd {
                NeonUpdate::SetColor(idx, color) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_appearance(slot, None, Some(ColorPair::new(Some(color), normal.bg_color)));
                }
                NeonUpdate::RestoreFinal(idx) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_appearance(slot, None, Some(normal));
                }
            }
        }
        true
    }
}
