//! Effects on the fx engine. `build` offers an effect command to it;
//! commands it declines (see `durations_fit`) run on the old engine.

pub mod anvil;
pub mod aquarium;
pub mod aurora;
pub mod beams;
pub mod binarypath;
pub mod blackhole;
pub mod blaze;
pub mod boot;
pub mod bouncyballs;
pub mod bubbles;
pub mod bulge;
pub mod burn;
pub mod candle;
pub mod circles;
pub mod clockwork;
pub mod colorshift;
pub mod constellation;
pub mod crumble;
pub mod darkfountain;
pub mod decrypt;
pub mod dna;
pub mod domino;
pub mod duel;
pub mod dvd;
pub mod eclipse;
pub mod errorcorrect;
pub mod expand;
pub mod fireworks;
pub mod glitch;
pub mod golden;
pub mod hangman;
pub mod highlight;
pub mod laseretch;
pub mod magnet;
pub mod mario;
pub mod matrix;
pub mod meteor;
pub mod middleout;
pub mod minecraft;
pub mod mushroom;
pub mod neon;
pub mod orbittingvolley;
pub mod origami;
pub mod oscilloscope;
pub mod overflow;
pub mod pacman;
pub mod piano;
pub mod pinball;
pub mod pixelate;
pub mod portal;
pub mod pour;
pub mod print;
pub mod prophecy;
pub mod radar;
pub mod rain;
pub mod randomsequence;
pub mod rings;
pub mod robot;
pub mod scattered;
pub mod shatter;
pub mod slice;
pub mod slide;
pub mod smoke;
pub mod snake;
pub mod soda;
pub mod sort;
pub mod spotlights;
pub mod spray;
pub mod swarm;
pub mod sweep;
pub mod synthgrid;
pub mod temmie;
pub mod tetris;
pub mod thunderstorm;
pub mod tornado;
pub mod train;
pub mod typewriter;
pub mod undertale;
pub mod unstable;
pub mod vhstape;
pub mod vinyl;
pub mod water;
pub mod waves;
pub mod wipe;

use crate::effects::EffectCommand;

use super::run::Effect;

/// The fx-engine effect for this command, if there is one. `TTFX_FX=0`
/// skips the fx engine (for comparisons): the original engine takes the run.
pub fn build(command: &EffectCommand) -> Option<Box<dyn Effect>> {
    if std::env::var_os("TTFX_FX").is_some_and(|v| v == "0") || !durations_fit(command) {
        return None;
    }
    match command {
        EffectCommand::Anvil(config) => Some(Box::new(anvil::Anvil::new(config.clone()))),
        EffectCommand::Aquarium(config) => Some(Box::new(aquarium::Aquarium::new(config.clone()))),
        EffectCommand::Aurora(config) => Some(Box::new(aurora::Aurora::new(config.clone()))),
        EffectCommand::Boot(config) => Some(Box::new(boot::Boot::new(config.clone()))),
        EffectCommand::Clockwork(config) => Some(Box::new(clockwork::Clockwork::new(config.clone()))),
        EffectCommand::Constellation(config) => Some(Box::new(constellation::Constellation::new(config.clone()))),
        EffectCommand::Decrypt(config) => Some(Box::new(decrypt::Decrypt::new(config.clone()))),
        EffectCommand::Dna(config) => Some(Box::new(dna::Dna::new(config.clone()))),
        EffectCommand::Domino(config) => Some(Box::new(domino::Domino::new(config.clone()))),
        EffectCommand::Duel(config) => Some(Box::new(duel::Duel::new(config.clone()))),
        EffectCommand::Dvd(config) => Some(Box::new(dvd::Dvd::new(config.clone()))),
        EffectCommand::Eclipse(config) => Some(Box::new(eclipse::Eclipse::new(config.clone()))),
        EffectCommand::Magnet(config) => Some(Box::new(magnet::Magnet::new(config.clone()))),
        EffectCommand::Meteor(config) => Some(Box::new(meteor::Meteor::new(config.clone()))),
        EffectCommand::Minecraft(config) => Some(Box::new(minecraft::Minecraft::new(config.clone()))),
        EffectCommand::Origami(config) => Some(Box::new(origami::Origami::new(config.clone()))),
        EffectCommand::Oscilloscope(config) => Some(Box::new(oscilloscope::Oscilloscope::new(config.clone()))),
        EffectCommand::Pacman(config) => Some(Box::new(pacman::Pacman::new(config.clone()))),
        EffectCommand::Pinball(config) => Some(Box::new(pinball::Pinball::new(config.clone()))),
        EffectCommand::Portal(config) => Some(Box::new(portal::Portal::new(config.clone()))),
        EffectCommand::Radar(config) => Some(Box::new(radar::Radar::new(config.clone()))),
        EffectCommand::Snake(config) => Some(Box::new(snake::Snake::new(config.clone()))),
        EffectCommand::Tetris(config) => Some(Box::new(tetris::Tetris::new(config.clone()))),
        EffectCommand::Tornado(config) => Some(Box::new(tornado::Tornado::new(config.clone()))),
        EffectCommand::Train(config) => Some(Box::new(train::Train::new(config.clone()))),
        EffectCommand::Vinyl(config) => Some(Box::new(vinyl::Vinyl::new(config.clone()))),
        EffectCommand::Colorshift(config) => {
            Some(Box::new(colorshift::ColorShift::new(config.clone())))
        }
        EffectCommand::Expand(config) => Some(Box::new(expand::Expand::new(config.clone()))),
        EffectCommand::Print(config) => Some(Box::new(print::Print::new(config.clone()))),
        EffectCommand::Prophecy(config) => {
            Some(Box::new(prophecy::Prophecy::new(config.clone())))
        }
        EffectCommand::Rings(config) => Some(Box::new(rings::Rings::new(config.clone()))),
        EffectCommand::Robot(config) => Some(Box::new(robot::Robot::new(config.clone()))),
        EffectCommand::Synthgrid(config) => {
            Some(Box::new(synthgrid::SynthGrid::new(config.clone())))
        }
        EffectCommand::Temmie(config) => Some(Box::new(temmie::Temmie::new(config.clone()))),
        EffectCommand::Vhstape(config) => Some(Box::new(vhstape::VhsTape::new(config.clone()))),
        EffectCommand::Water(config) => Some(Box::new(water::Water::new(config.clone()))),
        EffectCommand::Waves(config) => Some(Box::new(waves::Waves::new(config.clone()))),
        EffectCommand::Blackhole(config) => {
            Some(Box::new(blackhole::Blackhole::new(config.clone())))
        }
        EffectCommand::Blaze(config) => Some(Box::new(blaze::Blaze::new(config.clone()))),
        EffectCommand::Errorcorrect(config) => {
            Some(Box::new(errorcorrect::ErrorCorrect::new(config.clone())))
        }
        EffectCommand::Unstable(config) => Some(Box::new(unstable::Unstable::new(config.clone()))),
        EffectCommand::Crumble(config) => Some(Box::new(crumble::Crumble::new(config.clone()))),
        EffectCommand::Darkfountain(config) => {
            Some(Box::new(darkfountain::DarkFountain::new(config.clone())))
        }
        EffectCommand::Beams(config) => Some(Box::new(beams::Beams::new(config.clone()))),
        EffectCommand::Matrix(config) => Some(Box::new(matrix::Matrix::new(config.clone()))),
        EffectCommand::Fireworks(config) => {
            Some(Box::new(fireworks::Fireworks::new(config.clone())))
        }
        EffectCommand::Glitch(config) => Some(Box::new(glitch::Glitch::new(config.clone()))),
        EffectCommand::Golden(config) => Some(Box::new(golden::Golden::new(config.clone()))),
        EffectCommand::Hangman(config) => Some(Box::new(hangman::Hangman::new(config.clone()))),
        EffectCommand::Laseretch(config) => {
            Some(Box::new(laseretch::LaserEtch::new(config.clone())))
        }
        EffectCommand::Mario1_1(config) => Some(Box::new(mario::Mario::new(
            config.clone(),
            crate::effects::mario::MarioLevel::W1_1,
        ))),
        EffectCommand::Mario1_2(config) => Some(Box::new(mario::Mario::new(
            config.clone(),
            crate::effects::mario::MarioLevel::W1_2,
        ))),
        EffectCommand::Mario1_3(config) => Some(Box::new(mario::Mario::new(
            config.clone(),
            crate::effects::mario::MarioLevel::W1_3,
        ))),
        EffectCommand::Mario1_4(config) => Some(Box::new(mario::Mario::new(
            config.clone(),
            crate::effects::mario::MarioLevel::W1_4,
        ))),
        EffectCommand::Swarm(config) => Some(Box::new(swarm::Swarm::new(config.clone()))),
        EffectCommand::Overflow(config) => Some(Box::new(overflow::Overflow::new(config.clone()))),
        EffectCommand::Piano(config) => Some(Box::new(piano::Piano::new(config.clone()))),
        EffectCommand::Pixelate(config) => Some(Box::new(pixelate::Pixelate::new(config.clone()))),
        EffectCommand::Bulge(config) => Some(Box::new(bulge::Bulge::new(config.clone()))),
        EffectCommand::Burn(config) => Some(Box::new(burn::Burn::new(config.clone()))),
        EffectCommand::Candle(config) => Some(Box::new(candle::Candle::new(config.clone()))),
        EffectCommand::Circles(config) => Some(Box::new(circles::Circles::new(config.clone()))),
        EffectCommand::Rain(config) => Some(Box::new(rain::Rain::new(config.clone()))),
        EffectCommand::Middleout(config) => {
            Some(Box::new(middleout::Middleout::new(config.clone())))
        }
        EffectCommand::Mushroom(config) => Some(Box::new(mushroom::Mushroom::new(config.clone()))),
        EffectCommand::Neon(config) => Some(Box::new(neon::Neon::new(config.clone()))),
        EffectCommand::Spray(config) => Some(Box::new(spray::Spray::new(config.clone()))),
        EffectCommand::Thunderstorm(config) => {
            Some(Box::new(thunderstorm::Thunderstorm::new(config.clone())))
        }
        EffectCommand::Typewriter(config) => {
            Some(Box::new(typewriter::Typewriter::new(config.clone())))
        }
        EffectCommand::Undertale(config) => {
            Some(Box::new(undertale::Undertale::new(config.clone())))
        }
        EffectCommand::Wipe(config) => Some(Box::new(wipe::Wipe::new(config.clone()))),
        EffectCommand::Highlight(config) => {
            Some(Box::new(highlight::Highlight::new(config.clone())))
        }
        EffectCommand::Bubbles(config) => Some(Box::new(bubbles::Bubbles::new(config.clone()))),
        EffectCommand::Smoke(config) => Some(Box::new(smoke::Smoke::new(config.clone()))),
        EffectCommand::Soda(config) => Some(Box::new(soda::Soda::new(config.clone()))),
        EffectCommand::Sort(config) => Some(Box::new(sort::Sort::new(config.clone()))),
        EffectCommand::Orbittingvolley(config) => Some(Box::new(
            orbittingvolley::OrbittingVolley::new(config.clone()),
        )),
        EffectCommand::Spotlights(config) => {
            Some(Box::new(spotlights::Spotlights::new(config.clone())))
        }
        EffectCommand::Binarypath(config) => {
            Some(Box::new(binarypath::BinaryPath::new(config.clone())))
        }
        EffectCommand::Slide(config) => Some(Box::new(slide::Slide::new(config.clone()))),
        EffectCommand::Pour(config) => Some(Box::new(pour::Pour::new(config.clone()))),
        EffectCommand::Scattered(config) => {
            Some(Box::new(scattered::Scattered::new(config.clone())))
        }
        EffectCommand::Shatter(config) => Some(Box::new(shatter::Shatter::new(config.clone()))),
        EffectCommand::Bouncyballs(config) => {
            Some(Box::new(bouncyballs::BouncyBalls::new(config.clone())))
        }
        EffectCommand::Randomsequence(config) => Some(Box::new(
            randomsequence::RandomSequence::new(config.clone()),
        )),
        EffectCommand::Slice(config) => Some(Box::new(slice::Slice::new(config.clone()))),
        EffectCommand::Sweep(config) => Some(Box::new(sweep::Sweep::new(config.clone()))),
    }
}

/// Frame durations and eased step totals are u32 in the engine, and some
/// effects push frames without add_frame's "at least 1" check, so frame
/// durations from the command line must lie in 1..=limit or the command goes
/// to the old engine (this engine's limits: 32-bit durations, 2^24 where
/// they are summed into an eased scene).
fn durations_fit(command: &EffectCommand) -> bool {
    const PLAIN: i64 = i32::MAX as i64;
    const EASED: i64 = 1 << 24;
    let fit = |limit: i64, frames: &[i64]| frames.iter().all(|f| (1..=limit).contains(f));
    match command {
        EffectCommand::Beams(c) => fit(PLAIN, &[c.beam_gradient_frames, c.final_gradient_frames]),
        EffectCommand::Colorshift(c) => fit(PLAIN, &[c.gradient_frames]),
        EffectCommand::Laseretch(c) => fit(EASED, &[c.spark_cooling_frames]),
        EffectCommand::Matrix(c) => fit(PLAIN, &[c.final_gradient_frames]),
        EffectCommand::Pour(c) => fit(PLAIN, &[c.final_gradient_frames]),
        EffectCommand::Randomsequence(c) => fit(PLAIN, &[c.final_gradient_frames]),
        EffectCommand::Scattered(c) => fit(PLAIN, &[c.final_gradient_frames]),
        EffectCommand::Slide(c) => fit(PLAIN, &[c.final_gradient_frames]),
        EffectCommand::Thunderstorm(c) => fit(EASED, &[c.text_glow_time, c.spark_glow_time]),
        EffectCommand::Wipe(c) => fit(PLAIN, &[c.final_gradient_frames]),
        _ => true,
    }
}
