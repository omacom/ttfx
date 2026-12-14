//! undertale on the fx engine (old engine: effects/undertale.rs).

use crate::effects::undertale::{
    OVERLAY_COUNT, UndertaleConfig, UndertalePlan, overlay_layer,
};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::ColorPair;

pub struct Undertale {
    config: UndertaleConfig,
    chars: Vec<(u32, ColorPair)>,
    overlay_slots: Vec<u32>,
    plan: Option<UndertalePlan>,
}

impl Undertale {
    pub fn new(config: UndertaleConfig) -> Self {
        Undertale {
            config,
            chars: Vec::new(),
            overlay_slots: Vec::new(),
            plan: None,
        }
    }
}

impl Hooks for Undertale {}

impl Effect for Undertale {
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
            let input_coord = e.input_coord(slot);
            let final_colors = if dynamic {
                ColorPair::new(e.input_fg(slot), e.input_bg(slot))
            } else {
                ColorPair::new(Some(self.config.title_color), None)
            };
            e.set_layer(slot, 2);
            e.set_visible(slot, false);
            self.chars.push((slot, final_colors));
            coords.push(input_coord);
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
        let plan = UndertalePlan::build(&self.config, &canvas, &coords, frame_rate, &mut e.rng);
        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, e: &mut Engine) -> bool {
        let canvas = e.canvas.clone();
        let Some(uf) = self.plan.as_mut().and_then(|plan| plan.step(&canvas)) else {
            return false;
        };

        for (idx, st) in uf.char_updates {
            let (slot, final_colors) = self.chars[idx];
            e.set_coordinate(slot, st.coord);
            let pair = match st.fg {
                Some(c) => ColorPair::new(Some(c), None),
                None => final_colors,
            };
            e.set_appearance(slot, None, Some(pair));
            e.set_visible(slot, st.visible);
        }

        for (i, cell) in uf.overlay_updates {
            let slot = self.overlay_slots[i];
            let sym = e.sym(cell.sym);
            e.set_coordinate(slot, cell.coord);
            e.set_appearance(slot, Some(sym), Some(ColorPair::new(Some(cell.fg), None)));
            e.set_visible(slot, cell.visible);
        }

        true
    }
}
