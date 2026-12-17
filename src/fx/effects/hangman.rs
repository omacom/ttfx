//! hangman on the fx engine (old engine: effects/hangman.rs).

use crate::effects::hangman::{HangmanConfig, HangmanPlan, LetterUpdate};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{ColorPair, Gradient};

pub struct Hangman {
    config: HangmanConfig,
    chars: Vec<(u32, ColorPair)>,
    overlay_slots: Vec<u32>,
    plan: Option<HangmanPlan>,
}

impl Hangman {
    pub fn new(config: HangmanConfig) -> Self {
        Hangman {
            config,
            chars: Vec::new(),
            overlay_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Hangman {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Hangman {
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
        let mut symbols = Vec::with_capacity(characters.len());
        let mut final_colors = Vec::with_capacity(characters.len());

        for slot in characters {
            let input_coord = e.input_coord(slot);
            let sym_char = e
                .symbol(e.input_sym(slot))
                .chars()
                .next()
                .unwrap_or(' ');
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
            e.set_visible(slot, false);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            symbols.push(sym_char);
            final_colors.push(colors);
        }

        let frame_rate = e.config.frame_rate;
        let plan = HangmanPlan::build(
            &self.config,
            &canvas,
            &coords,
            &symbols,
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
        let canvas = e.canvas.clone();
        let Some(hf) = self.plan.as_mut().and_then(|plan| plan.step(&canvas)) else {
            return false;
        };

        for upd in hf.letter_updates {
            match upd {
                LetterUpdate::ShowColor(idx, color) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_appearance(slot, None, Some(ColorPair::new(Some(color), normal.bg_color)));
                    e.set_visible(slot, true);
                }
                LetterUpdate::RestoreFinal(idx) => {
                    let (slot, normal) = self.chars[idx];
                    e.set_appearance(slot, None, Some(normal));
                    e.set_visible(slot, true);
                }
            }
        }

        for (i, cell) in hf.overlay_updates {
            let slot = self.overlay_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.color), None)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
