//! Compare every easing against CPython-generated goldens
//! (tools/goldens/gen_easing.py), with narrow, per-class ULP bounds for libm
//! differences. Polynomial easings remain bit-exact on Linux/glibc.

use ttfx::utils::easing::Easing;

const EASING_GOLDEN_ORDER: &[Easing] = &[
    Easing::Linear,
    Easing::InSine,
    Easing::OutSine,
    Easing::InOutSine,
    Easing::InQuad,
    Easing::OutQuad,
    Easing::InOutQuad,
    Easing::InCubic,
    Easing::OutCubic,
    Easing::InOutCubic,
    Easing::InQuart,
    Easing::OutQuart,
    Easing::InOutQuart,
    Easing::InQuint,
    Easing::OutQuint,
    Easing::InOutQuint,
    Easing::InExpo,
    Easing::OutExpo,
    Easing::InOutExpo,
    Easing::InCirc,
    Easing::OutCirc,
    Easing::InOutCirc,
    Easing::InBack,
    Easing::OutBack,
    Easing::InOutBack,
    Easing::InElastic,
    Easing::OutElastic,
    Easing::InOutElastic,
    Easing::InBounce,
    Easing::OutBounce,
    Easing::InOutBounce,
    Easing::CubicBezier(0.25, 0.1, 0.25, 1.0),
    Easing::CubicBezier(0.42, 0.0, 0.58, 1.0),
    Easing::CubicBezier(0.68, -0.55, 0.265, 1.55),
];

#[test]
fn easing_matches_python_goldens() {
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/easing_goldens.bin"))
        .expect("run tools/goldens/gen_easing.py first");
    assert_eq!(data.len(), EASING_GOLDEN_ORDER.len() * 1001 * 8);
    let mut offset = 0;
    let mut mismatches = 0;
    for easing in EASING_GOLDEN_ORDER {
        for i in 0..=1000 {
            let expected = f64::from_le_bytes(data[offset..offset + 8].try_into().unwrap());
            offset += 8;
            let p = i as f64 / 1000.0;
            let actual = easing.ease(p);
            // Even Linux/glibc (the pinned parity platform, plan.md §9) has
            // different libm results: its x86 SSE2/FMA variants differ by one
            // ULP in sin, and LLVM can replace pow(2, x) with exp2 on aarch64.
            // Keep bounds narrow enough to catch expression-order changes,
            // especially around zero where an absolute tolerance hides them.
            let within_tolerance = if cfg!(all(target_os = "linux", target_env = "gnu")) {
                let tolerance = match easing {
                    Easing::InSine | Easing::OutSine | Easing::InOutSine
                    | Easing::InCirc | Easing::OutCirc | Easing::InOutCirc
                    | Easing::InElastic | Easing::OutElastic | Easing::InOutElastic => 1,
                    // Subtraction in OutExpo amplifies pow/exp2's last bit to
                    // four ULPs of the result (measured on aarch64 glibc).
                    Easing::InExpo | Easing::OutExpo | Easing::InOutExpo => 4,
                    // Newton iterations amplify libm's integer-power rounding.
                    // Release builds may also const-fold some powf calls.
                    Easing::CubicBezier(..) => 17,
                    _ => 0,
                };
                actual.to_bits().abs_diff(expected.to_bits()) <= tolerance
            } else {
                (actual - expected).abs() <= 1e-15
            };
            if !within_tolerance {
                if mismatches < 5 {
                    eprintln!(
                        "{easing:?} at p={p}: expected {expected:?} ({:016x}), got {actual:?} ({:016x})",
                        expected.to_bits(),
                        actual.to_bits()
                    );
                }
                mismatches += 1;
            }
        }
    }
    assert_eq!(mismatches, 0, "{mismatches} easing samples diverge from Python");
}
