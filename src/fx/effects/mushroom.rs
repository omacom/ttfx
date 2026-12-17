//! mushroom on the fx engine (old engine: effects/mushroom.rs).

use crate::effects::mushroom::{MushroomConfig, MushroomPlan};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::ColorPair;

pub struct Mushroom {
    config: MushroomConfig,
    chars: Vec<(u32, ColorPair)>,
    decor_slots: Vec<u32>,
    plan: Option<MushroomPlan>,
}

impl Mushroom {
    pub fn new(config: MushroomConfig) -> Self {
        Mushroom {
            config,
            chars: Vec::new(),
            decor_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Mushroom {}

impl Effect for Mushroom {
    fn build(&mut self, e: &mut Engine) -> Result<(), EngineError> {
        let canvas = e.canvas.clone();
        let dynamic = e.existing_color_handling() == ExistingColorHandling::Dynamic;
        let characters = e.get_characters(
            CharacterFilter::default(),
            CharacterSort::TopToBottomLeftToRight,
        );

        self.chars.clear();
        let mut coords = Vec::with_capacity(characters.len());
        for slot in characters {
            let coord = e.input_coord(slot);
            let saved = ColorPair::new(e.input_fg(slot), e.input_bg(slot));
            e.set_layer(slot, 2);
            e.set_visible(slot, true);
            self.chars.push((slot, saved));
            coords.push(coord);
        }

        let frame_rate = e.config.frame_rate;
        let plan = MushroomPlan::build(
            &self.config,
            &canvas,
            &coords,
            dynamic,
            frame_rate,
            &mut e.rng,
        );

        self.decor_slots.clear();
        let offscreen = Coord::new(canvas.left - 10, canvas.bottom - 10);
        for _ in 0..plan.decor_count() {
            let slot = e.add_character(" ", offscreen);
            e.set_layer(slot, 1);
            e.set_visible(slot, false);
            self.decor_slots.push(slot);
        }

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, e: &mut Engine) -> bool {
        let canvas = e.canvas.clone();
        let Some(mf) = self.plan.as_mut().and_then(|plan| plan.step(&canvas)) else {
            return false;
        };

        for upd in mf.letter_updates {
            let (slot, saved_colors) = self.chars[upd.idx];
            e.set_coordinate(slot, upd.coord);
            let sym = upd.sym_override.map(|s| e.sym(s));
            let pair = match upd.fg {
                Some(fg) => ColorPair::new(Some(fg), upd.bg),
                None => saved_colors,
            };
            e.set_appearance(slot, sym, Some(pair));
            e.set_visible(slot, upd.visible);
        }

        for (i, cell) in mf.decor_updates {
            let slot = self.decor_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), cell.bg)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
