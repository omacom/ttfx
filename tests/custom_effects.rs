use std::io::Write;
use std::process::{Command, Stdio};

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

fn run_parity_dump(effect: &str, fx_env: &str, input: &str, seed: &str) -> Vec<u8> {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    let mut child = Command::new(bin)
        .env("TTFX_FX", fx_env)
        .args([
            "--parity-dump",
            "--seed",
            seed,
            "--frame-rate",
            "30",
            "--canvas-width",
            "96",
            "--canvas-height",
            "22",
            "--anchor-canvas",
            "c",
            "--anchor-text",
            "c",
            "--ignore-terminal-dimensions",
            effect,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "ttfx {effect} (TTFX_FX={fx_env}) failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

fn parse_frames(dump: &[u8]) -> Vec<String> {
    let mut frames = Vec::new();
    let mut i = 0usize;
    while i < dump.len() {
        let nl = dump[i..].iter().position(|&b| b == b'\n').unwrap() + i;
        let len: usize = std::str::from_utf8(&dump[i..nl]).unwrap().parse().unwrap();
        let start = nl + 1;
        let end = start + len;
        frames.push(String::from_utf8(dump[start..end].to_vec()).unwrap());
        i = end + 1; // trailing newline
    }
    frames
}

#[test]
fn new_effects_match_between_reference_and_fx_engines() {
    for effect in [
        "anvil",
        "aquarium",
        "aurora",
        "blaze",
        "boot",
        "bulge",
        "candle",
        "circles",
        "clockwork",
        "constellation",
        "darkfountain",
        "dna",
        "domino",
        "duel",
        "dvd",
        "eclipse",
        "glitch",
        "golden",
        "hangman",
        "magnet",
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "meteor",
        "minecraft",
        "mushroom",
        "neon",
        "origami",
        "oscilloscope",
        "pacman",
        "piano",
        "pinball",
        "pixelate",
        "portal",
        "prophecy",
        "radar",
        "robot",
        "shatter",
        "snake",
        "soda",
        "temmie",
        "tetris",
        "tornado",
        "train",
        "typewriter",
        "undertale",
        "vinyl",
        "water",
    ] {
        let ref_out = run_parity_dump(effect, "0", SAMPLE_LOGO, "77");
        let fx_out = run_parity_dump(effect, "force", SAMPLE_LOGO, "77");
        assert!(
            ref_out == fx_out,
            "fx engine diverged from reference engine for effect '{effect}'"
        );

        let frames = parse_frames(&ref_out);
        assert!(
            frames.len() > 40,
            "effect '{effect}' produced too few frames: {}",
            frames.len()
        );

        let first = frames.first().unwrap();
        let mid = &frames[frames.len() / 2];
        let last = frames.last().unwrap();
        assert_ne!(mid, first, "effect '{effect}' did not animate from initial state");
        assert_ne!(mid, last, "effect '{effect}' froze too early");

        let last_plain = strip_ansi(last);
        if effect == "undertale" {
            // Undertale intentionally places the red SOUL heart inside the 3x2 hole of 'A'
            // while keeping all other lines intact and snapping on in pure white (#ffffff).
            assert!(last.contains("38;2;255;255;255m"), "undertale final frame missing pure white");
            assert!(last.contains("38;2;255;0;0m"), "undertale final frame missing red heart");
            assert!(last_plain.contains("████▄████"), "undertale final frame missing heart top in A hole");
            assert!(last_plain.contains("███▀█▀███"), "undertale final frame missing heart bottom in A hole");
        } else {
            for logo_line in SAMPLE_LOGO.lines() {
                let trimmed = logo_line.trim();
                assert!(
                    last_plain.contains(trimmed),
                    "effect '{effect}' final frame missing logo line {trimmed:?}"
                );
            }
        }
    }
}

#[test]
fn temmie_sprite_appears_while_writing_and_leaves_clean_logo() {
    let dump = run_parity_dump("temmie", "0", SAMPLE_LOGO, "99");
    let frames = parse_frames(&dump);
    let saw_temmie_face = frames.iter().any(|f| {
        let plain = strip_ansi(f);
        plain.contains("o w o") || plain.contains("^ w ^")
    });
    assert!(saw_temmie_face, "expected Temmie face in mid-animation frames");

    let last_plain = strip_ansi(frames.last().unwrap());
    assert!(
        !last_plain.contains("o w o") && !last_plain.contains("^ w ^"),
        "expected Temmie to exit before final hold"
    );
}

#[test]
fn hangman_draws_gallows_and_body_parts_for_mistakes() {
    for mistakes in 0..=7 {
        let bin = env!("CARGO_BIN_EXE_ttfx");
        let mut child = Command::new(bin)
            .env("TTFX_FX", "0")
            .args([
                "--parity-dump",
                "--seed",
                "12",
                "--frame-rate",
                "30",
                "--canvas-width",
                "100",
                "--canvas-height",
                "28",
                "--anchor-canvas",
                "c",
                "--anchor-text",
                "c",
                "--ignore-terminal-dimensions",
                "hangman",
                "--mistakes",
                &mistakes.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(SAMPLE_LOGO.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        let frames = parse_frames(&output.stdout);
        let last_plain = strip_ansi(frames.last().unwrap());
        assert!(
            last_plain.contains(&format!("({mistakes}/7)")),
            "expected ({mistakes}/7) counter in hangman final frame"
        );
        assert!(last_plain.contains("┌────┐"));
    }
}

#[test]
fn new_effects_handle_small_inputs() {
    for effect in [
        "anvil",
        "aquarium",
        "aurora",
        "blaze",
        "boot",
        "bulge",
        "candle",
        "circles",
        "clockwork",
        "constellation",
        "darkfountain",
        "dna",
        "domino",
        "duel",
        "dvd",
        "eclipse",
        "glitch",
        "golden",
        "hangman",
        "magnet",
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "meteor",
        "minecraft",
        "mushroom",
        "neon",
        "origami",
        "oscilloscope",
        "pacman",
        "piano",
        "pinball",
        "pixelate",
        "portal",
        "prophecy",
        "radar",
        "robot",
        "shatter",
        "snake",
        "soda",
        "temmie",
        "tetris",
        "tornado",
        "train",
        "typewriter",
        "undertale",
        "vinyl",
        "water",
    ] {
        for input in ["X", "OMARCHY"] {
            let ref_out = run_parity_dump(effect, "0", input, "5");
            let fx_out = run_parity_dump(effect, "force", input, "5");
            assert!(
                ref_out == fx_out,
                "parity failed for '{effect}' on {input:?}"
            );
            let frames = parse_frames(&ref_out);
            let last_plain = strip_ansi(frames.last().unwrap());
            assert!(
                last_plain.contains(input),
                "'{effect}' did not finish with {input:?}"
            );
        }
    }
}

#[test]
fn tight_5x1_canvas_preserves_text_for_hangman_and_typewriter() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    for effect in ["hangman", "typewriter"] {
        for fx_env in ["0", "force"] {
            let mut child = Command::new(bin)
                .env("TTFX_FX", fx_env)
                .args([
                    "--parity-dump",
                    "--seed",
                    "7",
                    "--frame-rate",
                    "30",
                    "--canvas-width",
                    "-1",
                    "--canvas-height",
                    "-1",
                    "--ignore-terminal-dimensions",
                    effect,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.as_mut().unwrap().write_all(b"HELLO").unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{effect} (TTFX_FX={fx_env}) failed on tight 5x1 canvas: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let frames = parse_frames(&output.stdout);
            let last_plain = strip_ansi(frames.last().unwrap());
            assert!(
                last_plain.contains("HELLO"),
                "{effect} (TTFX_FX={fx_env}) overwrote HELLO on tight 5x1 canvas: {last_plain:?}"
            );
            if effect == "typewriter" {
                // Verify the cursor never covers the last typed letter 'O' once typed.
                let saw_hello = frames.iter().position(|f| strip_ansi(f).contains("HELLO"));
                let first_hello = saw_hello.expect("typewriter never displayed HELLO");
                for (i, frame) in frames[first_hello..].iter().enumerate() {
                    let plain = strip_ansi(frame);
                    assert!(
                        plain.contains("HELLO"),
                        "typewriter cursor covered 'O' on tight 5x1 frame {}: {plain:?}",
                        first_hello + i
                    );
                }
            }
        }
    }
}

#[test]
fn neon_rejects_non_finite_duration() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    for bad in ["inf", "infinity", "nan", "-1"] {
        let mut child = Command::new(bin)
            .args([
                "--parity-dump",
                "--seed",
                "1",
                "--ignore-terminal-dimensions",
                "neon",
                "--duration",
                bad,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(b"HI").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            !output.status.success(),
            "neon unexpectedly accepted invalid duration {bad:?}"
        );
    }
}

#[test]
fn mushroom_and_undertale_preserve_dynamic_input_colors() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    let colored_input = "\x1b[38;2;12;34;56m\x1b[48;2;78;90;12mHI\x1b[0m";
    for effect in [
        "anvil",
        "aquarium",
        "aurora",
        "boot",
        "bulge",
        "clockwork",
        "constellation",
        "dna",
        "domino",
        "duel",
        "dvd",
        "eclipse",
        "glitch",
        "golden",
        "magnet",
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "meteor",
        "minecraft",
        "mushroom",
        "origami",
        "oscilloscope",
        "pacman",
        "piano",
        "pinball",
        "pixelate",
        "portal",
        "radar",
        "snake",
        "tetris",
        "tornado",
        "train",
        "undertale",
        "vinyl",
        "water",
    ] {
        let mut outs = Vec::new();
        for fx_env in ["0", "force"] {
            let mut child = Command::new(bin)
                .env("TTFX_FX", fx_env)
                .args([
                    "--parity-dump",
                    "--seed",
                    "11",
                    "--frame-rate",
                    "30",
                    "--canvas-width",
                    "40",
                    "--canvas-height",
                    "16",
                    "--anchor-canvas",
                    "c",
                    "--anchor-text",
                    "c",
                    "--ignore-terminal-dimensions",
                    "--existing-color-handling",
                    "dynamic",
                    effect,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(colored_input.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let frames = parse_frames(&output.stdout);
            let last = frames.last().unwrap();
            assert!(
                last.contains("38;2;12;34;56m"),
                "{effect} (TTFX_FX={fx_env}) lost dynamic fg color in final frame"
            );
            assert!(
                last.contains("48;2;78;90;12m"),
                "{effect} (TTFX_FX={fx_env}) lost dynamic bg color in final frame"
            );
            outs.push(output.stdout);
        }
        assert!(
            outs[0] == outs[1],
            "{effect} dynamic mode diverged between reference and fx engines"
        );
    }
}

#[test]
fn undertale_heart_does_not_cover_inner_input_text() {
    let boxed = "\
#######
#     #
#  A  #
#     #
#######";
    let ref_out = run_parity_dump("undertale", "0", boxed, "3");
    let fx_out = run_parity_dump("undertale", "force", boxed, "3");
    assert!(ref_out == fx_out, "undertale parity failed on boxed input");
    let frames = parse_frames(&ref_out);
    let last_plain = strip_ansi(frames.last().unwrap());
    for line in boxed.lines() {
        assert!(
            last_plain.contains(line),
            "undertale heart covered inner text line {line:?}:\n{last_plain}"
        );
    }
}

#[test]
fn default_canvas_does_not_show_blank_scenes_for_mario_duel_piano() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    for effect in [
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "duel",
        "piano",
    ] {
        for input in [SAMPLE_LOGO, "HELLO"] {
            let mut outs = Vec::new();
            for fx_env in ["0", "force"] {
                let mut child = Command::new(bin)
                    .env("TTFX_FX", fx_env)
                    .args([
                        "--parity-dump",
                        "--seed",
                        "19",
                        "--frame-rate",
                        "20",
                        "--canvas-width",
                        "-1",
                        "--canvas-height",
                        "-1",
                        "--ignore-terminal-dimensions",
                        effect,
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                child
                    .stdin
                    .as_mut()
                    .unwrap()
                    .write_all(input.as_bytes())
                    .unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(
                    output.status.success(),
                    "{effect} (TTFX_FX={fx_env}) failed on default canvas: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let frames = parse_frames(&output.stdout);
                assert!(
                    !frames.is_empty(),
                    "{effect} produced zero frames on default canvas"
                );
                let blank_frames = frames
                    .iter()
                    .filter(|f| strip_ansi(f).trim().is_empty())
                    .count();
                assert_eq!(
                    blank_frames, 0,
                    "{effect} (TTFX_FX={fx_env}) produced {blank_frames}/{} blank frames on default canvas",
                    frames.len()
                );
                let last_plain = strip_ansi(frames.last().unwrap());
                for line in input.lines() {
                    let trimmed = line.trim();
                    assert!(
                        last_plain.contains(trimmed),
                        "{effect} (TTFX_FX={fx_env}) final frame missing {trimmed:?}"
                    );
                }
                outs.push(output.stdout);
            }
            assert!(
                outs[0] == outs[1],
                "{effect} diverged between reference and fx engines on default canvas"
            );
        }
    }
}

#[test]
fn water_and_bulge_preserve_top_rows_on_large_80x50_input() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    let row = "#".repeat(80);
    let large_input = std::iter::repeat_n(row.as_str(), 50)
        .collect::<Vec<_>>()
        .join("\n");

    for effect in ["water", "bulge"] {
        let mut outs = Vec::new();
        for fx_env in ["0", "force"] {
            let mut child = Command::new(bin)
                .env("TTFX_FX", fx_env)
                .args([
                    "--parity-dump",
                    "--seed",
                    "7",
                    "--frame-rate",
                    "12",
                    "--canvas-width",
                    "80",
                    "--canvas-height",
                    "50",
                    "--ignore-terminal-dimensions",
                    effect,
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(large_input.as_bytes())
                .unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{effect} (TTFX_FX={fx_env}) failed on 80x50 input: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let frames = parse_frames(&output.stdout);
            // Sample animated frames where the full 80x50 overlay image is active:
            // for water, calming phase (~5.0s -> frame 60 at 12fps);
            // for bulge, peak bulge phase (~2.7s -> frame 32 at 12fps).
            let check_idx = if effect == "water" {
                (frames.len() * 75) / 100
            } else {
                (frames.len() * 44) / 100
            };
            let plain = strip_ansi(&frames[check_idx]);
            let top_line = plain.lines().next().unwrap_or("");
            let non_space = top_line.chars().filter(|c| !c.is_whitespace()).count();
            assert!(
                non_space >= 60,
                "{effect} (TTFX_FX={fx_env}) truncated upper rows on 80x50 frame {check_idx}: top row had only {non_space} visible cells"
            );
            outs.push(output.stdout);
        }
        assert!(
            outs[0] == outs[1],
            "{effect} diverged between reference and fx engines on 80x50 input"
        );
    }
}

#[test]
fn glitch_montage_clips_preserve_upper_rows_on_80x24_input() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    let row = "#".repeat(80);
    let solid_80x24 = std::iter::repeat_n(row.as_str(), 24)
        .collect::<Vec<_>>()
        .join("\n");

    let mut outs = Vec::new();
    for fx_env in ["0", "force"] {
        let mut child = Command::new(bin)
            .env("TTFX_FX", fx_env)
            .args([
                "--parity-dump",
                "--seed",
                "42",
                "--frame-rate",
                "15",
                "--canvas-width",
                "80",
                "--canvas-height",
                "24",
                "--ignore-terminal-dimensions",
                "glitch",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(solid_80x24.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "glitch (TTFX_FX={fx_env}) failed on 80x24 input: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let frames = parse_frames(&output.stdout);
        // Check every frame across the 6-second montage window (2.20s..8.20s at 15fps -> frames 33..123).
        let start = 33.min(frames.len());
        let end = 123.min(frames.len());
        let mut saw_chunky = 0usize;
        let mut saw_bulge = 0usize;
        for (i, frame) in frames[start..end].iter().enumerate() {
            let plain = strip_ansi(frame);
            let lines: Vec<&str> = plain.lines().collect();
            let upper_four_non_space: usize = lines
                .iter()
                .take(4)
                .map(|l| l.chars().filter(|c| !c.is_whitespace()).count())
                .sum();
            assert!(
                upper_four_non_space >= 80,
                "glitch (TTFX_FX={fx_env}) lost upper rows on montage frame {} (only {upper_four_non_space} cells in top 4 rows)",
                start + i
            );
            let top_non_space = lines
                .first()
                .map(|l| l.chars().filter(|c| !c.is_whitespace()).count())
                .unwrap_or(0);
            if frame.contains("38;2;255;84;148m█") {
                saw_chunky += 1;
                assert_eq!(
                    top_non_space, 80,
                    "glitch ChunkyPixel (TTFX_FX={fx_env}) truncated top row on frame {}",
                    start + i
                );
            }
            if frame.contains(";251m█") {
                saw_bulge += 1;
                assert!(
                    top_non_space >= 60,
                    "glitch OversizedBulge (TTFX_FX={fx_env}) truncated top row on frame {}",
                    start + i
                );
            }
        }
        assert!(
            saw_chunky > 0 && saw_bulge > 0,
            "expected seed 42 montage to exercise both ChunkyPixel ({saw_chunky}) and OversizedBulge ({saw_bulge})"
        );
        outs.push(output.stdout);
    }
    assert!(
        outs[0] == outs[1],
        "glitch diverged between reference and fx engines on 80x24 input"
    );
}

#[test]
fn default_canvas_no_crash_or_blank_scenes_for_new_24_effects() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    for effect in [
        "anvil",
        "aquarium",
        "aurora",
        "boot",
        "clockwork",
        "constellation",
        "dna",
        "domino",
        "dvd",
        "eclipse",
        "magnet",
        "meteor",
        "minecraft",
        "origami",
        "oscilloscope",
        "pacman",
        "pinball",
        "portal",
        "radar",
        "snake",
        "tetris",
        "tornado",
        "train",
        "vinyl",
    ] {
        for input in ["HELLO", SAMPLE_LOGO] {
            let mut outs = Vec::new();
            for fx_env in ["0", "force"] {
                let mut child = Command::new(bin)
                    .env("TTFX_FX", fx_env)
                    .args([
                        "--parity-dump",
                        "--seed",
                        "7",
                        "--frame-rate",
                        "12",
                        "--canvas-width",
                        "-1",
                        "--canvas-height",
                        "-1",
                        "--ignore-terminal-dimensions",
                        effect,
                    ])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                child
                    .stdin
                    .as_mut()
                    .unwrap()
                    .write_all(input.as_bytes())
                    .unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(
                    output.status.success(),
                    "{effect} (TTFX_FX={fx_env}) failed on default canvas: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                let frames = parse_frames(&output.stdout);
                assert!(!frames.is_empty(), "{effect} produced zero frames");
                let blank_frames = frames
                    .iter()
                    .filter(|f| strip_ansi(f).trim().is_empty())
                    .count();
                assert_eq!(
                    blank_frames, 0,
                    "{effect} (TTFX_FX={fx_env}) produced {blank_frames}/{} blank frames on default canvas",
                    frames.len()
                );
                let last_plain = strip_ansi(frames.last().unwrap());
                for line in input.lines() {
                    let trimmed = line.trim();
                    assert!(
                        last_plain.contains(trimmed),
                        "{effect} (TTFX_FX={fx_env}) final frame missing {trimmed:?}"
                    );
                }
                outs.push(output.stdout);
            }
            assert!(
                outs[0] == outs[1],
                "{effect} diverged between reference and fx engines on default canvas"
            );
        }
    }
}

#[test]
fn minecraft_preserves_upper_wall_rows_on_large_80x50_input() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    let row = "#".repeat(80);
    let large_input = std::iter::repeat_n(row.as_str(), 50)
        .collect::<Vec<_>>()
        .join("\n");

    let mut outs = Vec::new();
    for fx_env in ["0", "force"] {
        let mut child = Command::new(bin)
            .env("TTFX_FX", fx_env)
            .args([
                "--parity-dump",
                "--seed",
                "9",
                "--frame-rate",
                "10",
                "--canvas-width",
                "80",
                "--canvas-height",
                "50",
                "--ignore-terminal-dimensions",
                "minecraft",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(large_input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "minecraft (TTFX_FX={fx_env}) failed on 80x50 input: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let frames = parse_frames(&output.stdout);
        // Frame 0 is the intact opening stone wall before mining begins.
        let plain = strip_ansi(&frames[0]);
        let top_non_space = plain
            .lines()
            .next()
            .map(|l| l.chars().filter(|c| !c.is_whitespace()).count())
            .unwrap_or(0);
        assert!(
            top_non_space >= 75,
            "minecraft (TTFX_FX={fx_env}) dropped upper wall rows on 80x50 frame 0 (top row had {top_non_space} cells)"
        );
        outs.push(output.stdout);
    }
    assert!(
        outs[0] == outs[1],
        "minecraft diverged between reference and fx engines on 80x50 input"
    );
}

#[test]
fn pinball_head_stays_visible_over_trail_during_opening_launch() {
    let bin = env!("CARGO_BIN_EXE_ttfx");
    let mut outs = Vec::new();
    for fx_env in ["0", "force"] {
        let mut child = Command::new(bin)
            .env("TTFX_FX", fx_env)
            .args([
                "--parity-dump",
                "--seed",
                "5",
                "--frame-rate",
                "20",
                "--canvas-width",
                "30",
                "--canvas-height",
                "12",
                "--ignore-terminal-dimensions",
                "pinball",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(b"HI").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "pinball (TTFX_FX={fx_env}) failed on 30x12 canvas: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let frames = parse_frames(&output.stdout);
        // Opening plunger launch is 0.00..0.55s -> frames 0..11 at 20fps.
        for (i, frame) in frames.iter().take(11).enumerate() {
            assert!(
                frame.contains("38;2;255;255;255mO"),
                "pinball (TTFX_FX={fx_env}) trail overwrote white ball head 'O' on launch frame {i}"
            );
        }
        outs.push(output.stdout);
    }
    assert!(
        outs[0] == outs[1],
        "pinball diverged between reference and fx engines on 30x12 canvas"
    );
}
