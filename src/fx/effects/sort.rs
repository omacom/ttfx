//! sort on the fx engine (old engine: effects/sort.rs).

use std::collections::BTreeMap;

use crate::effects::sort::{highlight_color, ColumnHighlight, SortConfig, SortPlan};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::error::EngineError;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::fx::run::Effect;
use crate::fx::{Engine, Hooks};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair, Gradient};

struct ColumnSlots {
    slots: Vec<(u32, i64, ColorPair)>,
}

pub struct Sort {
    config: SortConfig,
    columns: Vec<ColumnSlots>,
    title_slots: Vec<u32>,
    plan: Option<SortPlan>,
}

impl Sort {
    pub fn new(config: SortConfig) -> Self {
        Sort {
            config,
            columns: Vec::new(),
            title_slots: Vec::new(),
            plan: None,
        }
    }

    fn set_column_x(&self, e: &mut Engine, col_idx: usize, x: i64) {
        for &(slot, row, _) in &self.columns[col_idx].slots {
            e.set_coordinate(slot, Coord::new(x, row));
        }
    }

    fn set_column_highlight(&self, e: &mut Engine, col_idx: usize, hl: ColumnHighlight) {
        for &(slot, _, normal) in &self.columns[col_idx].slots {
            let colors = highlight_color(hl, &self.config, normal);
            e.set_appearance(slot, None, Some(colors));
        }
    }

    fn set_title_color(&self, e: &mut Engine, color: Color) {
        let pair = ColorPair::new(Some(color), None);
        for &slot in &self.title_slots {
            e.set_appearance(slot, None, Some(pair));
        }
    }
}

impl Hooks for Sort {}

fn other(message: String) -> EngineError {
    EngineError::Other(message)
}

impl Effect for Sort {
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

        let mut by_col: BTreeMap<i64, Vec<(u32, i64, ColorPair)>> = BTreeMap::new();
        for slot in characters {
            let input_coord = e.input_coord(slot);
            let final_colors = if dynamic {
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
            by_col
                .entry(input_coord.column)
                .or_default()
                .push((slot, input_coord.row, final_colors));
        }

        let mut slot_x = Vec::with_capacity(by_col.len());
        self.columns.clear();
        for (x, slots) in by_col {
            slot_x.push(x);
            self.columns.push(ColumnSlots { slots });
        }

        let frame_rate = e.config.frame_rate;
        let plan = SortPlan::build(&self.config, &canvas, frame_rate, slot_x, &mut e.rng)?;

        for (pos, &col_idx) in plan.order.iter().enumerate() {
            let x = plan.slot_x[pos];
            self.set_column_x(e, col_idx, x);
            self.set_column_highlight(e, col_idx, ColumnHighlight::Normal);
            for &(slot, _, _) in &self.columns[col_idx].slots {
                e.set_visible(slot, true);
            }
        }

        self.title_slots.clear();
        let initial_color = plan.initial_label_color();
        for (sym, coord) in plan.title_layout(&canvas) {
            let slot = e.add_character(&sym, coord);
            e.set_layer(slot, 2);
            e.set_visible(slot, true);
            self.title_slots.push(slot);
        }
        self.set_title_color(e, initial_color);

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, e: &mut Engine) -> bool {
        let Some(delta) = self.plan.as_mut().and_then(|plan| plan.step()) else {
            return false;
        };
        let plan = self.plan.as_ref().unwrap();

        for pos in delta.columns_moved {
            let col_idx = plan.order[pos];
            let x = plan.slot_x[pos];
            self.set_column_x(e, col_idx, x);
        }
        for (pos, hl) in delta.highlight_changed {
            let col_idx = plan.order[pos];
            self.set_column_highlight(e, col_idx, hl);
        }
        if let Some(color) = delta.label_color {
            self.set_title_color(e, color);
        }
        if delta.hide_title {
            for &slot in &self.title_slots {
                e.set_visible(slot, false);
            }
        }

        true
    }
}
