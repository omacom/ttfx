//! Column-sorting effect: slices the input text into vertical columns,
//! shuffles them, and reconstructs the text with a randomly selected sorting
//! algorithm while displaying the algorithm's name at the bottom of the canvas.

use std::collections::BTreeMap;

use clap::Args;

use crate::cli::parse_color;
use crate::effects::common::{parse_gradient_direction, parse_gradient_steps};
use crate::engine::animation::ExistingColorHandling;
use crate::engine::canvas::Canvas;
use crate::engine::character::CharId;
use crate::engine::ctx::{EffectHooks, EngineCtx};
use crate::engine::effect::Effect;
use crate::engine::error::EngineError;
use crate::engine::events::EffectCallback;
use crate::engine::terminal::{CharacterFilter, CharacterSort};
use crate::utils::geometry::Coord;
use crate::utils::graphics::{Color, ColorPair, Gradient, GradientDirection};
use crate::utils::rng::Rng;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortAlgorithm {
    Quicksort,
    MergeSort,
    HeapSort,
    ShellSort,
    InsertionSort,
    BubbleSort,
    CocktailShakerSort,
    SelectionSort,
    CombSort,
    GnomeSort,
    PancakeSort,
    CycleSort,
}

impl SortAlgorithm {
    pub const ALL: [SortAlgorithm; 12] = [
        SortAlgorithm::Quicksort,
        SortAlgorithm::MergeSort,
        SortAlgorithm::HeapSort,
        SortAlgorithm::ShellSort,
        SortAlgorithm::InsertionSort,
        SortAlgorithm::BubbleSort,
        SortAlgorithm::CocktailShakerSort,
        SortAlgorithm::SelectionSort,
        SortAlgorithm::CombSort,
        SortAlgorithm::GnomeSort,
        SortAlgorithm::PancakeSort,
        SortAlgorithm::CycleSort,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            SortAlgorithm::Quicksort => "quicksort",
            SortAlgorithm::MergeSort => "mergesort",
            SortAlgorithm::HeapSort => "heapsort",
            SortAlgorithm::ShellSort => "shellsort",
            SortAlgorithm::InsertionSort => "insertionsort",
            SortAlgorithm::BubbleSort => "bubblesort",
            SortAlgorithm::CocktailShakerSort => "cocktailshaker",
            SortAlgorithm::SelectionSort => "selectionsort",
            SortAlgorithm::CombSort => "combsort",
            SortAlgorithm::GnomeSort => "gnomesort",
            SortAlgorithm::PancakeSort => "pancakesort",
            SortAlgorithm::CycleSort => "cyclesort",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            SortAlgorithm::Quicksort => "Quicksort",
            SortAlgorithm::MergeSort => "Merge Sort",
            SortAlgorithm::HeapSort => "Heap Sort",
            SortAlgorithm::ShellSort => "Shell Sort",
            SortAlgorithm::InsertionSort => "Insertion Sort",
            SortAlgorithm::BubbleSort => "Bubble Sort",
            SortAlgorithm::CocktailShakerSort => "Cocktail Shaker Sort",
            SortAlgorithm::SelectionSort => "Selection Sort",
            SortAlgorithm::CombSort => "Comb Sort",
            SortAlgorithm::GnomeSort => "Gnome Sort",
            SortAlgorithm::PancakeSort => "Pancake Sort",
            SortAlgorithm::CycleSort => "Cycle Sort",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let lower = s.to_ascii_lowercase();
        Self::ALL.into_iter().find(|a| a.slug() == lower)
    }
}

fn parse_algorithm_arg(s: &str) -> Result<String, String> {
    let lower = s.to_ascii_lowercase();
    if lower == "random" || SortAlgorithm::parse(&lower).is_some() {
        Ok(lower)
    } else {
        let valid: Vec<&str> = std::iter::once("random")
            .chain(SortAlgorithm::ALL.iter().map(|a| a.slug()))
            .collect();
        Err(format!(
            "invalid algorithm: '{s}' (expected one of: {})",
            valid.join(", ")
        ))
    }
}

#[derive(Args, Debug, Clone)]
pub struct SortConfig {
    /// Sorting algorithm to run, or 'random' to pick one at random.
    #[arg(long = "algorithm", default_value = "random", value_parser = parse_algorithm_arg)]
    pub algorithm: String,

    /// Highlight color for columns being compared.
    #[arg(long = "compare-color", default_value = "F9E2AF", value_parser = parse_color)]
    pub compare_color: Color,

    /// Highlight color for columns being swapped or moved.
    #[arg(long = "swap-color", default_value = "F38BA8", value_parser = parse_color)]
    pub swap_color: Color,

    /// Highlight color for the active pivot, target, or completion verification wave.
    #[arg(long = "pivot-color", default_value = "A6E3A1", value_parser = parse_color)]
    pub pivot_color: Color,

    /// Color for the algorithm title displayed at the bottom of the screen.
    #[arg(long = "label-color", default_value = "CDD6F4", value_parser = parse_color)]
    pub label_color: Color,

    /// Space separated, unquoted, list of colors for the final color gradient.
    #[arg(
        long = "final-gradient-stops",
        num_args = 1..,
        value_parser = parse_color,
        default_values = ["8A008A", "00D1FF", "FFFFFF"]
    )]
    pub final_gradient_stops: Vec<Color>,

    /// Number of gradient steps to use.
    #[arg(
        long = "final-gradient-steps",
        num_args = 1..,
        value_parser = parse_gradient_steps,
        default_values = ["12"]
    )]
    pub final_gradient_steps: Vec<i64>,

    /// Direction of the final gradient.
    #[arg(
        long = "final-gradient-direction",
        default_value = "diagonal",
        value_parser = parse_gradient_direction
    )]
    pub final_gradient_direction: GradientDirection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortOp {
    Compare {
        a: usize,
        b: usize,
        pivot: Option<usize>,
    },
    Swap {
        a: usize,
        b: usize,
        pivot: Option<usize>,
    },
    RotateRight {
        start: usize,
        end: usize,
    },
    Reverse {
        end: usize,
    },
}

impl SortOp {
    fn apply(self, order: &mut [usize]) {
        match self {
            SortOp::Compare { .. } => {}
            SortOp::Swap { a, b, .. } => order.swap(a, b),
            SortOp::RotateRight { start, end } => {
                if start < end {
                    order[start..=end].rotate_right(1);
                }
            }
            SortOp::Reverse { end } => {
                if end > 0 {
                    order[..=end].reverse();
                }
            }
        }
    }

    fn is_mutation(self) -> bool {
        !matches!(self, SortOp::Compare { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColumnHighlight {
    Normal,
    Compare,
    Swap,
    Pivot,
    VerifyLead,
    VerifyTrail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Intro { frame: usize, total: usize },
    Sorting { frame: usize, total: usize, op_cursor: usize },
    Verify { frame: usize, total: usize },
    Hold { frame: usize, total: usize },
    Done,
}

/// Engine-agnostic simulation state shared by both `effects::sort` (`EngineCtx`)
/// and `fx::effects::sort` (`fx::Engine`) so both engines emit identical frames.
pub(crate) struct SortPlan {
    pub algorithm: SortAlgorithm,
    pub slot_x: Vec<i64>,
    pub order: Vec<usize>,
    pub ops: Vec<SortOp>,
    pub highlights: Vec<ColumnHighlight>,
    pub prev_order: Vec<usize>,
    pub prev_highlights: Vec<ColumnHighlight>,
    pub phase: Phase,
    pub sort_frames: usize,
    pub verify_frames: usize,
    pub hold_frames: usize,
    pub label_fade: Vec<Color>,
    pub title_row: i64,
    pub title_overlaps_text: bool,
    pub title_visible: bool,
    pub last_label_step: Option<usize>,
}

pub(crate) struct FrameDelta {
    pub columns_moved: Vec<usize>,
    pub highlight_changed: Vec<(usize, ColumnHighlight)>,
    pub label_color: Option<Color>,
    pub hide_title: bool,
}

impl SortPlan {
    pub fn build(
        config: &SortConfig,
        canvas: &Canvas,
        frame_rate: i64,
        slot_x: Vec<i64>,
        rng: &mut Rng,
    ) -> Result<Self, EngineError> {
        let n = slot_x.len();
        let algorithm = if config.algorithm == "random" {
            SortAlgorithm::ALL[rng.choice_index(SortAlgorithm::ALL.len())]
        } else {
            SortAlgorithm::parse(&config.algorithm).unwrap_or(SortAlgorithm::Quicksort)
        };

        let mut initial_order: Vec<usize> = (0..n).collect();
        if n >= 2 {
            rng.shuffle(&mut initial_order);
            if initial_order.iter().enumerate().all(|(i, &v)| i == v) {
                initial_order.swap(0, n - 1);
            }
        }

        let ops = record_sort_ops(algorithm, &initial_order);

        let fps = if frame_rate > 0 {
            frame_rate as f64
        } else {
            60.0
        };

        let intro_frames = ((0.45 * fps).round() as usize).max(1);
        let target_sort_secs = (1.2 + n as f64 * 0.048).clamp(1.5, 4.8);
        let sort_frames = if ops.is_empty() {
            0
        } else {
            ((target_sort_secs * fps).round() as usize).max(1)
        };
        let verify_frames = if n == 0 {
            0
        } else {
            ((0.85 * fps).round() as usize).max(n.min(24))
        };
        let hold_frames = ((1.5 * fps).round() as usize).max(1);

        let fade_steps = intro_frames.clamp(2, 24) as i64;
        let bg = Color::from_rgb(0, 0, 0);
        let label_fade = Gradient::with_steps(&[bg, config.label_color], fade_steps, false)
            .map_err(EngineError::Other)?
            .spectrum;

        let title_row = compute_title_row(canvas);
        let title_overlaps_text =
            title_row >= canvas.text_bottom && title_row <= canvas.text_top;

        Ok(SortPlan {
            algorithm,
            slot_x,
            prev_order: initial_order.clone(),
            order: initial_order,
            ops,
            highlights: vec![ColumnHighlight::Normal; n],
            prev_highlights: vec![ColumnHighlight::Normal; n],
            phase: Phase::Intro {
                frame: 0,
                total: intro_frames,
            },
            sort_frames,
            verify_frames,
            hold_frames,
            label_fade,
            title_row,
            title_overlaps_text,
            title_visible: true,
            last_label_step: None,
        })
    }

    /// Characters and their coordinates for the bottom-of-screen algorithm title.
    pub fn title_layout(&self, canvas: &Canvas) -> Vec<(String, Coord)> {
        let title = self.algorithm.title();
        let chars: Vec<char> = title.chars().collect();
        let len = chars.len() as i64;
        let start_col = canvas.center_column - len / 2;
        let mut out = Vec::with_capacity(chars.len());
        for (i, ch) in chars.into_iter().enumerate() {
            let col = start_col + i as i64;
            if col >= canvas.left && col <= canvas.right {
                out.push((ch.to_string(), Coord::new(col, self.title_row)));
            }
        }
        out
    }

    pub fn initial_label_color(&self) -> Color {
        self.label_fade[0]
    }

    /// Advance one frame and return the minimal set of visual/position changes.
    /// Returns `None` once the animation is complete.
    pub fn step(&mut self) -> Option<FrameDelta> {
        if self.phase == Phase::Done {
            return None;
        }

        let n = self.order.len();
        self.highlights.fill(ColumnHighlight::Normal);

        let mut label_color = None;
        let mut hide_title = false;

        match self.phase {
            Phase::Intro { frame, total } => {
                let fade_len = self.label_fade.len();
                let step_idx = if total <= 1 {
                    fade_len - 1
                } else {
                    ((frame + 1) * (fade_len - 1)) / total
                };
                if self.last_label_step != Some(step_idx) {
                    self.last_label_step = Some(step_idx);
                    label_color = Some(self.label_fade[step_idx]);
                }

                if frame + 1 >= total {
                    if self.sort_frames > 0 && !self.ops.is_empty() {
                        self.phase = Phase::Sorting {
                            frame: 0,
                            total: self.sort_frames,
                            op_cursor: 0,
                        };
                    } else if self.verify_frames > 0 {
                        self.phase = Phase::Verify {
                            frame: 0,
                            total: self.verify_frames,
                        };
                    } else {
                        self.phase = Phase::Hold {
                            frame: 0,
                            total: self.hold_frames,
                        };
                    }
                } else {
                    self.phase = Phase::Intro {
                        frame: frame + 1,
                        total,
                    };
                }
            }
            Phase::Sorting {
                frame,
                total,
                op_cursor,
            } => {
                let target_cursor = ((frame + 1) * self.ops.len()) / total;
                let mut chosen_op: Option<SortOp> = None;

                if target_cursor > op_cursor {
                    for &op in &self.ops[op_cursor..target_cursor] {
                        op.apply(&mut self.order);
                        if chosen_op.is_none() || op.is_mutation() {
                            chosen_op = Some(op);
                        }
                    }
                } else if op_cursor > 0 {
                    // Holding on the most recent operation when steps < frames.
                    chosen_op = Some(self.ops[op_cursor - 1]);
                } else if !self.ops.is_empty() {
                    chosen_op = Some(self.ops[0]);
                }

                if let Some(op) = chosen_op {
                    apply_op_highlights(op, &mut self.highlights);
                }

                let next_cursor = target_cursor.max(op_cursor);
                if frame + 1 >= total {
                    // Ensure all remaining ops are applied cleanly.
                    for &op in &self.ops[next_cursor..] {
                        op.apply(&mut self.order);
                    }
                    self.highlights.fill(ColumnHighlight::Normal);
                    if self.verify_frames > 0 {
                        self.phase = Phase::Verify {
                            frame: 0,
                            total: self.verify_frames,
                        };
                    } else {
                        self.phase = Phase::Hold {
                            frame: 0,
                            total: self.hold_frames,
                        };
                    }
                } else {
                    self.phase = Phase::Sorting {
                        frame: frame + 1,
                        total,
                        op_cursor: next_cursor,
                    };
                }
            }
            Phase::Verify { frame, total } => {
                let trail = 4usize;
                let span = n + trail + 1;
                let wave = ((frame + 1) * span) / total;
                for pos in 0..n {
                    if pos == wave || (wave > 0 && pos == wave - 1) {
                        self.highlights[pos] = ColumnHighlight::VerifyLead;
                    } else if wave > pos && wave - pos <= trail {
                        self.highlights[pos] = ColumnHighlight::VerifyTrail;
                    }
                }
                if frame + 1 >= total {
                    self.phase = Phase::Hold {
                        frame: 0,
                        total: self.hold_frames,
                    };
                } else {
                    self.phase = Phase::Verify {
                        frame: frame + 1,
                        total,
                    };
                }
            }
            Phase::Hold { frame, total } => {
                if self.title_overlaps_text && self.title_visible {
                    self.title_visible = false;
                    hide_title = true;
                }
                if frame + 1 >= total {
                    self.phase = Phase::Done;
                } else {
                    self.phase = Phase::Hold {
                        frame: frame + 1,
                        total,
                    };
                }
            }
            Phase::Done => return None,
        }

        let mut columns_moved = Vec::new();
        let mut highlight_changed = Vec::new();
        for pos in 0..n {
            let moved = self.order[pos] != self.prev_order[pos];
            let hl_changed = self.highlights[pos] != self.prev_highlights[pos];
            if moved {
                columns_moved.push(pos);
                self.prev_order[pos] = self.order[pos];
            }
            if moved || hl_changed {
                highlight_changed.push((pos, self.highlights[pos]));
                self.prev_highlights[pos] = self.highlights[pos];
            }
        }

        Some(FrameDelta {
            columns_moved,
            highlight_changed,
            label_color,
            hide_title,
        })
    }
}

fn compute_title_row(canvas: &Canvas) -> i64 {
    if canvas.text_bottom >= canvas.bottom + 4 {
        canvas.bottom + 2
    } else if canvas.text_bottom >= canvas.bottom + 2 {
        canvas.bottom + 1
    } else {
        canvas.bottom
    }
}

fn apply_op_highlights(op: SortOp, highlights: &mut [ColumnHighlight]) {
    let n = highlights.len();
    match op {
        SortOp::Compare { a, b, pivot } => {
            if let Some(p) = pivot {
                if p < n {
                    highlights[p] = ColumnHighlight::Pivot;
                }
            }
            if a < n {
                highlights[a] = ColumnHighlight::Compare;
            }
            if b < n {
                highlights[b] = ColumnHighlight::Compare;
            }
        }
        SortOp::Swap { a, b, pivot } => {
            if let Some(p) = pivot {
                if p < n {
                    highlights[p] = ColumnHighlight::Pivot;
                }
            }
            if a < n {
                highlights[a] = ColumnHighlight::Swap;
            }
            if b < n {
                highlights[b] = ColumnHighlight::Swap;
            }
        }
        SortOp::RotateRight { start, end } => {
            for h in highlights.iter_mut().take(end.min(n - 1) + 1).skip(start) {
                *h = ColumnHighlight::Compare;
            }
            if start < n {
                highlights[start] = ColumnHighlight::Swap;
            }
        }
        SortOp::Reverse { end } => {
            let last = end.min(n.saturating_sub(1));
            for h in highlights.iter_mut().take(last + 1) {
                *h = ColumnHighlight::Compare;
            }
            if n > 0 {
                highlights[0] = ColumnHighlight::Swap;
                highlights[last] = ColumnHighlight::Swap;
            }
        }
    }
}

pub(crate) fn highlight_color(
    hl: ColumnHighlight,
    config: &SortConfig,
    normal: ColorPair,
) -> ColorPair {
    match hl {
        ColumnHighlight::Normal => normal,
        ColumnHighlight::Compare => ColorPair::new(Some(config.compare_color), normal.bg_color),
        ColumnHighlight::Swap => ColorPair::new(Some(config.swap_color), normal.bg_color),
        ColumnHighlight::Pivot | ColumnHighlight::VerifyTrail => {
            ColorPair::new(Some(config.pivot_color), normal.bg_color)
        }
        ColumnHighlight::VerifyLead => {
            ColorPair::new(Some(Color::from_rgb(255, 255, 255)), normal.bg_color)
        }
    }
}

// ---------------------------------------------------------------------------
// Sorting algorithm trace recorders (all operate on permutations of 0..n)
// ---------------------------------------------------------------------------

struct OpRecorder {
    ops: Vec<SortOp>,
    compare_stride: usize,
    compare_seen: usize,
    compare_recorded: usize,
    max_compares: usize,
}

impl OpRecorder {
    fn new(n: usize) -> Self {
        if n <= 256 {
            OpRecorder {
                ops: Vec::new(),
                compare_stride: 1,
                compare_seen: 0,
                compare_recorded: 0,
                max_compares: usize::MAX,
            }
        } else {
            let approx_cmp = n.saturating_mul(n) / 2;
            let max_compares = 8_192usize;
            let compare_stride = (approx_cmp / max_compares).max(1);
            OpRecorder {
                ops: Vec::with_capacity(n.saturating_mul(4).min(32_768)),
                compare_stride,
                compare_seen: 0,
                compare_recorded: 0,
                max_compares,
            }
        }
    }

    #[inline]
    fn compare(&mut self, a: usize, b: usize, pivot: Option<usize>) {
        if self.compare_recorded >= self.max_compares {
            return;
        }
        let idx = self.compare_seen;
        self.compare_seen = self.compare_seen.wrapping_add(1);
        if self.compare_stride == 1 || idx % self.compare_stride == 0 {
            self.compare_recorded += 1;
            self.ops.push(SortOp::Compare { a, b, pivot });
        }
    }

    #[inline]
    fn push(&mut self, op: SortOp) {
        self.ops.push(op);
    }
}

/// For very wide inputs (`n > 256`), pre-reduce inversions with shrinking Shell
/// gaps (`>= 4`) so quadratic swap-heavy sorts stay bounded in memory and time
/// while still finishing with their characteristic final pass.
fn record_gap_prereduce(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    let mut gaps = vec![4usize, 10, 23, 57, 132, 301, 701];
    while *gaps.last().unwrap() < n {
        let next = ((*gaps.last().unwrap() as f64) * 2.25).round() as usize;
        gaps.push(next.max(gaps.last().unwrap() + 1));
    }
    for &gap in gaps.iter().rev() {
        if gap >= n {
            continue;
        }
        for i in gap..n {
            let mut j = i;
            while j >= gap {
                ops.compare(j - gap, j, Some(i));
                if arr[j - gap] > arr[j] {
                    arr.swap(j - gap, j);
                    ops.push(SortOp::Swap {
                        a: j - gap,
                        b: j,
                        pivot: Some(i),
                    });
                    j -= gap;
                } else {
                    break;
                }
            }
        }
    }
}

pub(crate) fn record_sort_ops(algorithm: SortAlgorithm, initial: &[usize]) -> Vec<SortOp> {
    let mut arr = initial.to_vec();
    let n = arr.len();
    if n < 2 {
        return Vec::new();
    }
    let mut ops = OpRecorder::new(n);
    let wide = n > 256;
    match algorithm {
        SortAlgorithm::Quicksort => record_quicksort(&mut arr, 0, n - 1, &mut ops),
        SortAlgorithm::MergeSort => record_mergesort(&mut arr, 0, n, &mut ops),
        SortAlgorithm::HeapSort => record_heapsort(&mut arr, &mut ops),
        SortAlgorithm::ShellSort => record_shellsort(&mut arr, &mut ops),
        SortAlgorithm::InsertionSort => {
            if wide {
                record_gap_prereduce(&mut arr, &mut ops);
            }
            record_insertionsort(&mut arr, &mut ops);
        }
        SortAlgorithm::BubbleSort => {
            if wide {
                record_gap_prereduce(&mut arr, &mut ops);
            }
            record_bubblesort(&mut arr, &mut ops);
        }
        SortAlgorithm::CocktailShakerSort => {
            if wide {
                record_gap_prereduce(&mut arr, &mut ops);
            }
            record_cocktail_shaker(&mut arr, &mut ops);
        }
        SortAlgorithm::SelectionSort => record_selectionsort(&mut arr, &mut ops),
        SortAlgorithm::CombSort => record_combsort(&mut arr, &mut ops),
        SortAlgorithm::GnomeSort => {
            if wide {
                record_gap_prereduce(&mut arr, &mut ops);
            }
            record_gnomesort(&mut arr, &mut ops);
        }
        SortAlgorithm::PancakeSort => record_pancakesort(&mut arr, &mut ops),
        SortAlgorithm::CycleSort => record_cyclesort(&mut arr, &mut ops),
    }
    ops.ops
}

fn record_quicksort(arr: &mut [usize], lo: usize, hi: usize, ops: &mut OpRecorder) {
    if lo >= hi {
        return;
    }
    let mid = lo + (hi - lo) / 2;
    if arr[mid] < arr[lo] {
        arr.swap(lo, mid);
        ops.push(SortOp::Swap {
            a: lo,
            b: mid,
            pivot: Some(hi),
        });
    }
    if arr[hi] < arr[lo] {
        arr.swap(lo, hi);
        ops.push(SortOp::Swap {
            a: lo,
            b: hi,
            pivot: Some(hi),
        });
    }
    if arr[mid] < arr[hi] {
        arr.swap(mid, hi);
        ops.push(SortOp::Swap {
            a: mid,
            b: hi,
            pivot: Some(hi),
        });
    }

    let pivot_val = arr[hi];
    let mut i = lo;
    for j in lo..hi {
        ops.compare(j, hi, Some(hi));
        if arr[j] < pivot_val {
            if i != j {
                arr.swap(i, j);
                ops.push(SortOp::Swap {
                    a: i,
                    b: j,
                    pivot: Some(hi),
                });
            }
            i += 1;
        }
    }
    if i != hi {
        arr.swap(i, hi);
        ops.push(SortOp::Swap {
            a: i,
            b: hi,
            pivot: Some(i),
        });
    }
    if i > lo + 1 {
        record_quicksort(arr, lo, i - 1, ops);
    }
    if i + 1 < hi {
        record_quicksort(arr, i + 1, hi, ops);
    }
}

fn record_mergesort(arr: &mut [usize], lo: usize, hi: usize, ops: &mut OpRecorder) {
    if hi - lo <= 1 {
        return;
    }
    let mid = lo + (hi - lo) / 2;
    record_mergesort(arr, lo, mid, ops);
    record_mergesort(arr, mid, hi, ops);

    let mut i = lo;
    let mut end_left = mid;
    let mut j = mid;
    while i < end_left && j < hi {
        ops.compare(i, j, Some(end_left.min(hi - 1)));
        if arr[i] <= arr[j] {
            i += 1;
        } else {
            arr[i..=j].rotate_right(1);
            ops.push(SortOp::RotateRight { start: i, end: j });
            i += 1;
            end_left += 1;
            j += 1;
        }
    }
}

fn record_heapsort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    for root in (0..n / 2).rev() {
        sift_down(arr, root, n, ops);
    }
    for end in (1..n).rev() {
        arr.swap(0, end);
        ops.push(SortOp::Swap {
            a: 0,
            b: end,
            pivot: Some(0),
        });
        sift_down(arr, 0, end, ops);
    }
}

fn sift_down(arr: &mut [usize], mut root: usize, end: usize, ops: &mut OpRecorder) {
    loop {
        let left = 2 * root + 1;
        if left >= end {
            break;
        }
        let mut largest = root;
        ops.compare(left, largest, Some(root));
        if arr[left] > arr[largest] {
            largest = left;
        }
        let right = left + 1;
        if right < end {
            ops.compare(right, largest, Some(root));
            if arr[right] > arr[largest] {
                largest = right;
            }
        }
        if largest == root {
            break;
        }
        arr.swap(root, largest);
        ops.push(SortOp::Swap {
            a: root,
            b: largest,
            pivot: Some(largest),
        });
        root = largest;
    }
}

fn record_shellsort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    let mut gaps = vec![1usize, 4, 10, 23, 57, 132, 301, 701];
    while *gaps.last().unwrap() < n {
        let next = ((*gaps.last().unwrap() as f64) * 2.25).round() as usize;
        gaps.push(next.max(gaps.last().unwrap() + 1));
    }
    for &gap in gaps.iter().rev() {
        if gap >= n {
            continue;
        }
        for i in gap..n {
            let mut j = i;
            while j >= gap {
                ops.compare(j - gap, j, Some(i));
                if arr[j - gap] > arr[j] {
                    arr.swap(j - gap, j);
                    ops.push(SortOp::Swap {
                        a: j - gap,
                        b: j,
                        pivot: Some(i),
                    });
                    j -= gap;
                } else {
                    break;
                }
            }
        }
    }
}

fn record_insertionsort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    for i in 1..n {
        let mut j = i;
        while j > 0 {
            ops.compare(j - 1, j, Some(i));
            if arr[j - 1] > arr[j] {
                arr.swap(j - 1, j);
                ops.push(SortOp::Swap {
                    a: j - 1,
                    b: j,
                    pivot: Some(i),
                });
                j -= 1;
            } else {
                break;
            }
        }
    }
}

fn record_bubblesort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    for pass in 0..n {
        let mut swapped = false;
        let limit = n - 1 - pass;
        for i in 0..limit {
            ops.compare(i, i + 1, None);
            if arr[i] > arr[i + 1] {
                arr.swap(i, i + 1);
                ops.push(SortOp::Swap {
                    a: i,
                    b: i + 1,
                    pivot: None,
                });
                swapped = true;
            }
        }
        if !swapped {
            break;
        }
    }
}

fn record_cocktail_shaker(arr: &mut [usize], ops: &mut OpRecorder) {
    let mut start = 0usize;
    let mut end = arr.len() - 1;
    while start < end {
        let mut swapped = false;
        for i in start..end {
            ops.compare(i, i + 1, None);
            if arr[i] > arr[i + 1] {
                arr.swap(i, i + 1);
                ops.push(SortOp::Swap {
                    a: i,
                    b: i + 1,
                    pivot: None,
                });
                swapped = true;
            }
        }
        if !swapped {
            break;
        }
        end -= 1;
        swapped = false;
        for i in (start..end).rev() {
            ops.compare(i, i + 1, None);
            if arr[i] > arr[i + 1] {
                arr.swap(i, i + 1);
                ops.push(SortOp::Swap {
                    a: i,
                    b: i + 1,
                    pivot: None,
                });
                swapped = true;
            }
        }
        if !swapped {
            break;
        }
        start += 1;
    }
}

fn record_selectionsort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    for i in 0..n - 1 {
        let mut min_idx = i;
        for j in (i + 1)..n {
            ops.compare(j, min_idx, Some(min_idx));
            if arr[j] < arr[min_idx] {
                min_idx = j;
            }
        }
        if min_idx != i {
            arr.swap(i, min_idx);
            ops.push(SortOp::Swap {
                a: i,
                b: min_idx,
                pivot: Some(i),
            });
        }
    }
}

fn record_combsort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    let mut gap = n;
    let mut swapped = true;
    while gap > 1 || swapped {
        gap = ((gap as f64) / 1.3).floor().max(1.0) as usize;
        swapped = false;
        for i in 0..(n - gap) {
            ops.compare(i, i + gap, None);
            if arr[i] > arr[i + gap] {
                arr.swap(i, i + gap);
                ops.push(SortOp::Swap {
                    a: i,
                    b: i + gap,
                    pivot: None,
                });
                swapped = true;
            }
        }
    }
}

fn record_gnomesort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    let mut idx = 0usize;
    while idx < n {
        if idx == 0 {
            idx += 1;
            continue;
        }
        ops.compare(idx - 1, idx, Some(idx));
        if arr[idx - 1] <= arr[idx] {
            idx += 1;
        } else {
            arr.swap(idx - 1, idx);
            ops.push(SortOp::Swap {
                a: idx - 1,
                b: idx,
                pivot: Some(idx - 1),
            });
            idx -= 1;
        }
    }
}

fn record_pancakesort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    for curr_size in (2..=n).rev() {
        let mut max_idx = 0usize;
        for i in 1..curr_size {
            ops.compare(i, max_idx, Some(max_idx));
            if arr[i] > arr[max_idx] {
                max_idx = i;
            }
        }
        if max_idx != curr_size - 1 {
            if max_idx > 0 {
                arr[..=max_idx].reverse();
                ops.push(SortOp::Reverse { end: max_idx });
            }
            arr[..curr_size].reverse();
            ops.push(SortOp::Reverse { end: curr_size - 1 });
        }
    }
}

fn record_cyclesort(arr: &mut [usize], ops: &mut OpRecorder) {
    let n = arr.len();
    for cycle_start in 0..(n - 1) {
        loop {
            let mut pos = cycle_start;
            for i in (cycle_start + 1)..n {
                ops.compare(cycle_start, i, Some(pos));
                if arr[i] < arr[cycle_start] {
                    pos += 1;
                }
            }
            if pos == cycle_start {
                break;
            }
            while pos < n && arr[pos] == arr[cycle_start] {
                pos += 1;
            }
            if pos != cycle_start && pos < n {
                arr.swap(cycle_start, pos);
                ops.push(SortOp::Swap {
                    a: cycle_start,
                    b: pos,
                    pivot: Some(pos),
                });
            } else {
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// EngineCtx implementation (used by omarchy-screensaver and TTFX_FX=0)
// ---------------------------------------------------------------------------

struct ColumnChars {
    chars: Vec<(CharId, i64, ColorPair)>,
}

pub struct Sort {
    config: SortConfig,
    columns: Vec<ColumnChars>,
    title_chars: Vec<CharId>,
    plan: Option<SortPlan>,
}

impl Sort {
    pub fn new(config: SortConfig) -> Self {
        Sort {
            config,
            columns: Vec::new(),
            title_chars: Vec::new(),
            plan: None,
        }
    }

    fn set_column_x(&self, ctx: &mut EngineCtx, col_idx: usize, x: i64) {
        for &(id, row, _) in &self.columns[col_idx].chars {
            ctx.terminal.arena[id.0 as usize]
                .motion
                .set_coordinate(Coord::new(x, row));
        }
    }

    fn set_column_highlight(&self, ctx: &mut EngineCtx, col_idx: usize, hl: ColumnHighlight) {
        for &(id, _, normal) in &self.columns[col_idx].chars {
            let colors = highlight_color(hl, &self.config, normal);
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            let symbol = ch.input_symbol.clone();
            let uses_pre = ch.uses_input_preexisting_colors;
            ch.animation
                .set_appearance(&symbol, uses_pre, Some(&symbol), Some(colors));
        }
    }

    fn set_title_color(&self, ctx: &mut EngineCtx, color: Color) {
        let pair = ColorPair::new(Some(color), None);
        for &id in &self.title_chars {
            let ch = &mut ctx.terminal.arena[id.0 as usize];
            let symbol = ch.input_symbol.clone();
            ch.animation
                .set_appearance(&symbol, false, Some(&symbol), Some(pair));
        }
    }
}

impl EffectHooks for Sort {
    fn dispatch_callback(
        &mut self,
        _ctx: &mut EngineCtx,
        _character: CharId,
        _callback: &EffectCallback,
    ) {
    }
}

impl Effect for Sort {
    fn build(&mut self, ctx: &mut EngineCtx) -> Result<(), EngineError> {
        let final_gradient = Gradient::new(
            &self.config.final_gradient_stops,
            &self.config.final_gradient_steps,
            false,
            false,
        )
        .map_err(EngineError::Other)?;
        let final_gradient_mapping = final_gradient
            .build_coordinate_color_mapping(
                ctx.terminal.canvas.text_bottom,
                ctx.terminal.canvas.text_top,
                ctx.terminal.canvas.text_left,
                ctx.terminal.canvas.text_right,
                self.config.final_gradient_direction,
            )
            .map_err(EngineError::Other)?;

        let dynamic = ctx.terminal.config.existing_color_handling == ExistingColorHandling::Dynamic;
        let characters = ctx.terminal.get_characters(
            &mut ctx.rng,
            CharacterFilter::default(),
            CharacterSort::TopToBottomLeftToRight,
        );

        let mut by_col: BTreeMap<i64, Vec<(CharId, i64, ColorPair)>> = BTreeMap::new();

        for id in characters {
            let (input_fg, input_bg, input_coord) = {
                let ch = &ctx.terminal.arena[id.0 as usize];
                (
                    ch.animation.input_fg_color,
                    ch.animation.input_bg_color,
                    ch.input_coord,
                )
            };
            let final_colors = if dynamic {
                ColorPair::new(input_fg, input_bg)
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
                .push((id, input_coord.row, final_colors));
        }

        let mut slot_x = Vec::with_capacity(by_col.len());
        self.columns.clear();
        for (x, chars) in by_col {
            slot_x.push(x);
            self.columns.push(ColumnChars { chars });
        }

        let canvas = ctx.terminal.canvas.clone();
        let frame_rate = ctx.terminal.config.frame_rate;
        let plan = SortPlan::build(&self.config, &canvas, frame_rate, slot_x, &mut ctx.rng)?;

        // Position every column at its shuffled starting slot and show it.
        for (pos, &col_idx) in plan.order.iter().enumerate() {
            let x = plan.slot_x[pos];
            self.set_column_x(ctx, col_idx, x);
            self.set_column_highlight(ctx, col_idx, ColumnHighlight::Normal);
            for &(id, _, _) in &self.columns[col_idx].chars {
                ctx.terminal.set_character_visibility(id, true);
            }
        }

        // Spawn bottom-of-screen algorithm title characters.
        self.title_chars.clear();
        let initial_color = plan.initial_label_color();
        for (sym, coord) in plan.title_layout(&canvas) {
            let id = ctx.terminal.add_character(&sym, coord);
            ctx.terminal.arena[id.0 as usize].layer = 2;
            ctx.terminal.set_character_visibility(id, true);
            self.title_chars.push(id);
        }
        self.set_title_color(ctx, initial_color);

        self.plan = Some(plan);
        Ok(())
    }

    fn next_frame(&mut self, ctx: &mut EngineCtx) -> Option<String> {
        let delta = self.plan.as_mut()?.step()?;
        let plan = self.plan.as_ref().unwrap();

        for pos in delta.columns_moved {
            let col_idx = plan.order[pos];
            let x = plan.slot_x[pos];
            self.set_column_x(ctx, col_idx, x);
        }
        for (pos, hl) in delta.highlight_changed {
            let col_idx = plan.order[pos];
            self.set_column_highlight(ctx, col_idx, hl);
        }
        if let Some(color) = delta.label_color {
            self.set_title_color(ctx, color);
        }
        if delta.hide_title {
            for &id in &self.title_chars {
                ctx.terminal.set_character_visibility(id, false);
            }
        }

        Some(ctx.frame())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_algorithms_sort_every_permutation_and_preserve_invariants() {
        let sizes = [0usize, 1, 2, 3, 5, 17, 72];
        for algo in SortAlgorithm::ALL {
            for &n in &sizes {
                for seed in 1u64..=4 {
                    let mut rng = Rng::seeded(seed * 1009 + n as u64);
                    let mut initial: Vec<usize> = (0..n).collect();
                    rng.shuffle(&mut initial);

                    let ops = record_sort_ops(algo, &initial);
                    let mut replay = initial.clone();
                    let mut seen = vec![false; n];
                    for &op in &ops {
                        op.apply(&mut replay);
                        seen.fill(false);
                        for &v in &replay {
                            assert!(
                                v < n && !seen[v],
                                "{:?} (n={n}, seed={seed}) broke permutation invariant: {replay:?}",
                                algo
                            );
                            seen[v] = true;
                        }
                    }
                    let expected: Vec<usize> = (0..n).collect();
                    assert_eq!(
                        replay, expected,
                        "{:?} (n={n}, seed={seed}) failed to sort {initial:?}",
                        algo
                    );
                }
            }
        }
    }
}
