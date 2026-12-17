//! aquarium on the fx engine (old engine: effects/aquarium.rs).

use crate::effects::aquarium::{AquariumConfig, AquariumPlan, TextAction};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{ColorPair, Gradient};

pub struct Aquarium {
    config: AquariumConfig,
    chars: Vec<(u32, ColorPair)>,
    overlay_slots: Vec<u32>,
    plan: Option<AquariumPlan>,
}

impl Aquarium {
    pub fn new(config: AquariumConfig) -> Self {
        Aquarium {
            config,
            chars: Vec::new(),
            overlay_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Aquarium {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Aquarium {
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
            e.set_layer(slot, 3);
            e.set_visible(slot, false);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let frame_rate = e.config.frame_rate;
        let plan = AquariumPlan::build(&canvas, &coords, &final_colors, frame_rate, &mut e.rng);

        self.overlay_slots.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.overlay_count() {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, 2);
            e.set_visible(slot, false);
            self.overlay_slots.push(slot);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, e: &mut Engine) -> bool {
        let Some(af) = self.plan.as_mut().and_then(|plan| plan.step()) else {
            return false;
        };

        for act in af.text_actions {
            match act {
                TextAction::Hide(idx) => {
                    let (slot, _) = self.chars[idx];
                    e.set_visible(slot, false);
                }
                TextAction::PlaceAppearance(idx, coord, sym_override, color) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_coordinate(slot, coord);
                    e.set_visible(slot, true);
                    let sym = sym_override.map(|s| e.sym(s));
                    e.set_appearance(slot, sym, Some(ColorPair::new(Some(color), normal.bg_color)));
                }
                TextAction::RestoreFinal(idx, home) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_coordinate(slot, home);
                    e.set_visible(slot, true);
                    e.set_appearance(slot, None, Some(normal));
                }
            }
        }

        for (i, cell) in af.overlay_updates {
            let slot = self.overlay_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), None)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
