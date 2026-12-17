//! mario1-1 .. mario1-4 on the fx engine (old engine: effects/mario.rs).

use crate::effects::mario::{MarioConfig, MarioLevel, MarioPlan, TextAction};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{ColorPair, Gradient};

pub struct Mario {
    config: MarioConfig,
    level: MarioLevel,
    chars: Vec<(u32, ColorPair)>,
    overlay_slots: Vec<u32>,
    plan: Option<MarioPlan>,
}

impl Mario {
    pub fn new(config: MarioConfig, level: MarioLevel) -> Self {
        Mario {
            config,
            level,
            chars: Vec::new(),
            overlay_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Mario {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Mario {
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
        let plan = MarioPlan::build(
            self.level,
            &canvas,
            &coords,
            &final_colors,
            frame_rate,
            &mut e.rng,
        );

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
        let Some(mf) = self.plan.as_mut().and_then(|plan| plan.step()) else {
            return false;
        };

        for act in mf.text_actions {
            match act {
                TextAction::Hide(idx) => {
                    let (slot, _) = self.chars[idx];
                    e.set_visible(slot, false);
                }
                TextAction::PlaceColor(idx, coord, color) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_coordinate(slot, coord);
                    e.set_visible(slot, true);
                    e.set_appearance(slot, None, Some(ColorPair::new(Some(color), normal.bg_color)));
                }
                TextAction::RestoreFinal(idx, home) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_coordinate(slot, home);
                    e.set_visible(slot, true);
                    e.set_appearance(slot, None, Some(normal));
                }
            }
        }

        for (i, cell) in mf.overlay_updates {
            let slot = self.overlay_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), None)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
