//! temmie on the fx engine (old engine: effects/temmie.rs).

use crate::effects::temmie::{
    TemmieConfig, TemmiePlan, TextUpdate, CHEER_TEXT, SPRITE_CELL_COUNT,
};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair, Gradient};

pub struct Temmie {
    config: TemmieConfig,
    chars: Vec<(u32, ColorPair)>,
    sprite_slots: Vec<u32>,
    cheer_slots: Vec<u32>,
    plan: Option<TemmiePlan>,
}

impl Temmie {
    pub fn new(config: TemmieConfig) -> Self {
        Temmie {
            config,
            chars: Vec::new(),
            sprite_slots: Vec::new(),
            cheer_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Temmie {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Temmie {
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
            e.set_visible(slot, false);
            self.chars.push((slot, colors));
            coords.push(input_coord);
            final_colors.push(colors);
        }

        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);

        self.sprite_slots.clear();
        for _ in 0..SPRITE_CELL_COUNT {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, 3);
            e.set_visible(slot, false);
            self.sprite_slots.push(slot);
        }

        self.cheer_slots.clear();
        let cheer_color = ColorPair::new(Some(Color::from_rgb(255, 224, 102)), None);
        for &sym in &CHEER_TEXT {
            let slot = e.add_character(sym, offscreen);
            e.set_layer(slot, 3);
            e.set_appearance(slot, None, Some(cheer_color));
            e.set_visible(slot, false);
            self.cheer_slots.push(slot);
        }

        let frame_rate = e.config.frame_rate;
        let plan = TemmiePlan::build(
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
        let Some(tf) = self.plan.as_mut().and_then(|plan| plan.step()) else {
            return false;
        };

        for upd in tf.text_updates {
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

        if let Some(pos) = tf.sprite_pos {
            for (i, cell) in tf.sprite_cells.iter().enumerate() {
                let slot = self.sprite_slots[i];
                let coord = Coord::new(pos.column + cell.dx, pos.row + cell.dy);
                let in_canvas = e.canvas.coord_is_in_canvas(coord);
                let sym = e.sym(cell.sym);
                e.set_coordinate(slot, coord);
                e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), cell.bg)));
                e.set_visible(slot, in_canvas);
            }
        } else {
            for &slot in &self.sprite_slots {
                e.set_visible(slot, false);
            }
        }

        if tf.show_cheer {
            for (i, &slot) in self.cheer_slots.iter().enumerate() {
                let coord = Coord::new(tf.cheer_origin.column + i as i64, tf.cheer_origin.row);
                let in_canvas = e.canvas.coord_is_in_canvas(coord);
                e.set_coordinate(slot, coord);
                e.set_visible(slot, in_canvas);
            }
        } else {
            for &slot in &self.cheer_slots {
                e.set_visible(slot, false);
            }
        }

        true
    }
}
