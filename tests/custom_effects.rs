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
        "blaze",
        "bulge",
        "candle",
        "circles",
        "darkfountain",
        "duel",
        "glitch",
        "golden",
        "hangman",
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "mushroom",
        "neon",
        "piano",
        "pixelate",
        "prophecy",
        "robot",
        "shatter",
        "soda",
        "temmie",
        "typewriter",
        "undertale",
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
        "blaze",
        "bulge",
        "candle",
        "circles",
        "darkfountain",
        "duel",
        "glitch",
        "golden",
        "hangman",
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "mushroom",
        "neon",
        "piano",
        "pixelate",
        "prophecy",
        "robot",
        "shatter",
        "soda",
        "temmie",
        "typewriter",
        "undertale",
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
        "bulge",
        "duel",
        "glitch",
        "golden",
        "mario1-1",
        "mario1-2",
        "mario1-3",
        "mario1-4",
        "mushroom",
        "piano",
        "pixelate",
        "undertale",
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
