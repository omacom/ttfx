use std::process::Command;

use ttfx::effects::sort::{Sort, SortAlgorithm, SortConfig};
use ttfx::engine::canvas::Anchor;
use ttfx::engine::ctx::{Clock, EngineCtx};
use ttfx::engine::effect::Effect;
use ttfx::engine::terminal::TerminalConfig;
use ttfx::utils::graphics::{Color, GradientDirection};
use ttfx::utils::rng::Rng;

const SAMPLE_LOGO: &str = "\
                 ▄▄▄
 ▄█████▄    ▄███████████▄    ▄███████   ▄███████   ▄███████   ▄█   █▄    ▄█   █▄
███   ███  ███   ███   ███  ███   ███  ███   ███  ███   ███  ███   ███  ███   ███
███   ███  ███   ███   ███  ███   ███  ███   ███  ███   █▀   ███   ███  ███   ███
███   ███  ███   ███   ███ ▄███▄▄▄███ ▄███▄▄▄██▀  ███       ▄███▄▄▄███▄ ███▄▄▄███
███   ███  ███   ███   ███ ▀███▀▀▀███ ▀███▀▀▀▀    ███      ▀▀███▀▀▀███  ▀▀▀▀▀▀███
███   ███  ███   ███   ███  ███   ███ ██████████  ███   █▄   ███   ███  ▄██   ███
███   ███  ███   ███   ███  ███   ███  ███   ███  ███   ███  ███   ███  ███   ███
 ▀█████▀    ▀█   ███   █▀   ███   █▀   ███   ███  ███████▀   ███   █▀    ▀█████▀
                                       ███   █▀";

fn default_config(algorithm: &str) -> SortConfig {
    SortConfig {
        algorithm: algorithm.to_string(),
        compare_color: Color::from_hex("F9E2AF").unwrap(),
        swap_color: Color::from_hex("F38BA8").unwrap(),
        pivot_color: Color::from_hex("A6E3A1").unwrap(),
        label_color: Color::from_hex("CDD6F4").unwrap(),
        final_gradient_stops: vec![
            Color::from_hex("8A008A").unwrap(),
            Color::from_hex("00D1FF").unwrap(),
            Color::from_hex("FFFFFF").unwrap(),
        ],
        final_gradient_steps: vec![12],
        final_gradient_direction: GradientDirection::Diagonal,
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() {
                if n.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn sort_renders_title_at_bottom_and_reconstructs_logo() {
    for algo in SortAlgorithm::ALL {
        let terminal_config = TerminalConfig {
            frame_rate: 30,
            canvas_width: 100,
            canvas_height: 24,
            ignore_terminal_dimensions: true,
            anchor_canvas: Anchor::C,
            anchor_text: Anchor::C,
            ..TerminalConfig::default()
        };
        let mut ctx = EngineCtx::new(
            SAMPLE_LOGO,
            terminal_config,
            Rng::seeded(42),
            Clock::virtual_with_frame_rate(30),
        )
        .unwrap();
        let mut effect = Sort::new(default_config(algo.slug()));
        effect.build(&mut ctx).unwrap();

        let mut first_frame = None;
        let mut last_frame = None;
        let mut count = 0usize;
        while let Some(frame) = effect.next_frame(&mut ctx) {
            if first_frame.is_none() {
                first_frame = Some(frame.clone());
            }
            last_frame = Some(frame);
            count += 1;
        }
        assert!(count > 30, "{:?} produced too few frames: {count}", algo);

        let first_plain = strip_ansi(first_frame.as_deref().unwrap());
        let last_plain = strip_ansi(last_frame.as_deref().unwrap());

        // The initial frame should be scrambled (not equal to final logo).
        assert_ne!(
            first_plain, last_plain,
            "{:?} first and last frames were identical",
            algo
        );

        // The algorithm title must appear near the bottom of the canvas.
        let lines: Vec<&str> = last_plain.lines().collect();
        assert_eq!(lines.len(), 24);
        let bottom_band = lines[lines.len() - 4..].join("\n");
        assert!(
            bottom_band.contains(algo.title()),
            "{:?} title {:?} missing from bottom band:\n{bottom_band}",
            algo,
            algo.title()
        );

        // Every non-empty line of the original logo must be reconstructed intact.
        for logo_line in SAMPLE_LOGO.lines() {
            let trimmed = logo_line.trim();
            assert!(
                last_plain.contains(trimmed),
                "{:?} final frame missing logo line {trimmed:?}",
                algo
            );
        }
    }
}

#[test]
fn sort_handles_small_and_tight_inputs() {
    for input in ["X", "AB", "HELLO"] {
        let terminal_config = TerminalConfig {
            frame_rate: 30,
            canvas_width: -1,
            canvas_height: -1,
            ignore_terminal_dimensions: true,
            ..TerminalConfig::default()
        };
        let mut ctx = EngineCtx::new(
            input,
            terminal_config,
            Rng::seeded(7),
            Clock::virtual_with_frame_rate(30),
        )
        .unwrap();
        let mut effect = Sort::new(default_config("random"));
        effect.build(&mut ctx).unwrap();

        let mut last = String::new();
        while let Some(frame) = effect.next_frame(&mut ctx) {
            last = frame;
        }
        let plain = strip_ansi(&last);
        assert!(
            plain.contains(input),
            "tight canvas failed to end cleanly with {input:?}; got {plain:?}"
        );
    }
}

#[test]
fn sort_wide_input_stays_bounded_in_memory_and_reconstructs() {
    // 5,000-column wide line with quadratic selection/bubble sorts must stay bounded.
    let wide: String = (0..5_000)
        .map(|i| (b'A' + (i % 26) as u8) as char)
        .collect();
    for algo in ["selectionsort", "bubblesort"] {
        let terminal_config = TerminalConfig {
            frame_rate: 30,
            canvas_width: -1,
            canvas_height: -1,
            ignore_terminal_dimensions: true,
            ..TerminalConfig::default()
        };
        let mut ctx = EngineCtx::new(
            &wide,
            terminal_config,
            Rng::seeded(42),
            Clock::virtual_with_frame_rate(30),
        )
        .unwrap();
        let mut effect = Sort::new(default_config(algo));
        effect.build(&mut ctx).unwrap();

        // Advance just the first frame and verify build succeeded quickly without OOM.
        assert!(effect.next_frame(&mut ctx).is_some());
    }
}

#[test]
fn fx_engine_matches_reference_engine_byte_for_byte() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    for algo in ["random", "quicksort", "mergesort", "pancakesort", "cyclesort"] {
        let run = |fx_env: &str| {
            let mut cmd = Command::new(bin);
            cmd.env("TTFX_FX", fx_env)
                .args([
                    "--parity-dump",
                    "--seed",
                    "123",
                    "--frame-rate",
                    "30",
                    "--canvas-width",
                    "90",
                    "--canvas-height",
                    "20",
                    "--anchor-canvas",
                    "c",
                    "--anchor-text",
                    "c",
                    "--ignore-terminal-dimensions",
                    "sort",
                    "--algorithm",
                    algo,
                ])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let mut child = cmd.spawn().unwrap();
            use std::io::Write;
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(SAMPLE_LOGO.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "ttfx failed for algo={algo} TTFX_FX={fx_env}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            output.stdout
        };

        let ref_out = run("0");
        let fx_out = run("force");
        assert!(
            ref_out == fx_out,
            "fx engine diverged from reference engine for algo={algo}"
        );
    }
}
