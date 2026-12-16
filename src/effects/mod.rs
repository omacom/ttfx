//! Static effect registry (replaces upstream pkgutil discovery).
//! GENERATED structure — keep alphabetical by variant when adding effects.

pub mod common;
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
pub mod print_effect;
pub mod prophecy;
pub mod radar;
pub mod rain;
pub mod random_sequence;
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

use clap::Subcommand;

use crate::engine::effect::Effect;

#[derive(Subcommand, Debug, Clone)]
pub enum EffectCommand {
    /// A giant blacksmith anvil drops onto a glowing iron bar with forging sparks to stamp out the logo.
    Anvil(anvil::AnvilConfig),
    /// Colorful pixel fish, bubbles, and swaying seaweed drift in a tank while a school forms the logo.
    Aquarium(aquarium::AquariumConfig),
    /// Shimmering emerald, cyan, and violet Northern Lights curtains ripple above snowy Arctic peaks before forming the logo.
    Aurora(aurora::AuroraConfig),
    /// Create beams which travel over the canvas illuminating the characters behind them.
    Beams(beams::BeamsConfig),
    /// Binary representations of each character move towards the home coordinate of the character.
    Binarypath(binarypath::BinaryPathConfig),
    /// Characters are consumed by a black hole and explode outwards.
    Blackhole(blackhole::BlackholeConfig),
    /// The text catches fire with roaring flames, then stops burning and cools cleanly back down.
    Blaze(blaze::BlazeConfig),
    /// Fake retro BIOS and Linux kernel boot scrolling fast, stalling at 99% before bursting into the logo.
    Boot(boot::BootConfig),
    /// Characters are bouncy balls falling from the top of the canvas.
    Bouncyballs(bouncyballs::BouncyBallsConfig),
    /// Characters are formed into bubbles that float down and pop.
    Bubbles(bubbles::BubblesConfig),
    /// Starts very small, acceleratingly grows past normal size, bulges outward, and bounces elastically back to normal.
    Bulge(bulge::BulgeConfig),
    /// Burns vertically in the canvas.
    Burn(burn::BurnConfig),
    /// Each letter is an independent melting candle with a swaying flame, dripping wax, and a title fade-in at the end.
    Candle(candle::CandleConfig),
    /// Circular sections of the text light up one by one like warm-white Christmas lights.
    Circles(circles::CirclesConfig),
    /// Interlocking brass, copper, and steel steampunk gears rotate with tick-tock stepping to unveil the logo.
    Clockwork(clockwork::ClockworkConfig),
    /// Display a gradient that shifts colors across the terminal.
    Colorshift(colorshift::ColorShiftConfig),
    /// Twinkling stars and constellation lines trace the logo before a shooting star illuminates it.
    Constellation(constellation::ConstellationConfig),
    /// Characters lose color and crumble into dust, vacuumed up, and reformed.
    Crumble(crumble::CrumbleConfig),
    /// The Roaring Knight opens swirling Dark Fountains that condense into shadowy dark letters.
    Darkfountain(darkfountain::DarkFountainConfig),
    /// Display a movie style decryption effect.
    Decrypt(decrypt::DecryptConfig),
    /// A rotating 3D-shaded DNA double helix with colorful base-pair rungs unwinds and transcribes into the logo.
    Dna(dna::DnaConfig),
    /// Standing domino tiles cascade across the screen, flipping each letter upright like stadium cards.
    Domino(domino::DominoConfig),
    /// Two stickmen duel with swords for ~6 seconds before slamming hard and exploding into the logo.
    Duel(duel::DuelConfig),
    /// Bouncing retro DVD logo changes color on every wall bounce before hitting the exact corner and exploding into the logo.
    Dvd(dvd::DvdConfig),
    /// A glowing golden sun is eclipsed by a dark moon with a shimmering corona before a diamond-ring flash illuminates the logo.
    Eclipse(eclipse::EclipseConfig),
    /// Some characters start in the wrong position and are corrected in sequence.
    Errorcorrect(errorcorrect::ErrorCorrectConfig),
    /// Expands the text from a single point.
    Expand(expand::ExpandConfig),
    /// Characters launch and explode like fireworks and fall into place.
    Fireworks(fireworks::FireworksConfig),
    /// Heavily glitches the logo, then flashes through 6 seconds of random ~0.1s alternate versions and animations.
    Glitch(glitch::GlitchConfig),
    /// Forges the logo in animated 24K solid gold with sweeping specular sheen and twinkling star glints.
    Golden(golden::GoldenConfig),
    /// Plays a game of Hangman with 0-6 random mistakes and a 7-part figure to reveal the text.
    Hangman(hangman::HangmanConfig),
    /// Run a specular highlight across the text.
    Highlight(highlight::HighlightConfig),
    /// A laser etches characters onto the terminal.
    Laseretch(laseretch::LaserEtchConfig),
    /// Red-and-blue horseshoe magnets pull scattered metallic filings along magnetic field lines into the logo.
    Magnet(magnet::MagnetConfig),
    /// Mario runs through World 1-1 Overworld for ~9 seconds before encountering the logo.
    #[command(name = "mario1-1")]
    Mario1_1(mario::MarioConfig),
    /// Mario runs through World 1-2 Underground cavern and lifts for ~9 seconds before encountering the logo.
    #[command(name = "mario1-2")]
    Mario1_2(mario::MarioConfig),
    /// Mario leaps across World 1-3 Athletic treetop bridges for ~9 seconds before encountering the logo.
    #[command(name = "mario1-3")]
    Mario1_3(mario::MarioConfig),
    /// Mario braves World 1-4 Bowser's Castle, firebars, and lava for ~9 seconds before encountering the logo.
    #[command(name = "mario1-4")]
    Mario1_4(mario::MarioConfig),
    /// Matrix digital rain effect.
    Matrix(matrix::MatrixConfig),
    /// Fiery diagonal meteors with glowing trails rain across a starfield and burst into sparks forging the logo.
    Meteor(meteor::MeteorConfig),
    /// Text expands in a single row or column in the middle of the canvas then out.
    Middleout(middleout::MiddleoutConfig),
    /// A swinging diamond pickaxe mines through stone blocks to reveal sparkling diamond and gold ore forming the logo.
    Minecraft(minecraft::MinecraftConfig),
    /// Letters decay and flop down, then red-and-white mushroom versions of the letters sprout in their place.
    Mushroom(mushroom::MushroomConfig),
    /// Displays the text as a glowing neon sign whose tubes buzz and flicker randomly.
    Neon(neon::NeonConfig),
    /// Four launchers orbit the canvas firing volleys of characters inward to build the input text from the center out.
    Orbittingvolley(orbittingvolley::OrbittingVolleyConfig),
    /// A folded glowing sheet of paper unfolds along geometric creases into the crisp logo.
    Origami(origami::OrigamiConfig),
    /// Phosphor-green CRT oscilloscope sweeps audio waves and Lissajous curves before tracing out the logo.
    Oscilloscope(oscilloscope::OscilloscopeConfig),
    /// Input text overflows and scrolls the terminal in a random order until eventually appearing ordered.
    Overflow(overflow::OverflowConfig),
    /// Neon-blue arcade maze with chomping Pac-Man, four ghosts, and a Power Pellet reversal finale revealing the logo.
    Pacman(pacman::PacmanConfig),
    /// Sheet Music Boss style piano plays a falling-note song before dropping the cut-up logo and snapping it together.
    Piano(piano::PianoConfig),
    /// Neon arcade pinball table with flashing bumpers, animated flippers, and a jackpot blast illuminating the logo.
    Pinball(pinball::PinballConfig),
    /// Starts ultra-pixelated in retro blocks and acceleratingly sharpens into the normal logo.
    Pixelate(pixelate::PixelateConfig),
    /// Glowing blue and orange portals launch characters along parabolic arcs across the screen into the logo.
    Portal(portal::PortalConfig),
    /// Pours the characters into position from the given direction.
    Pour(pour::PourConfig),
    /// Lines are printed one at a time following a print head. Print head performs line feed, carriage return.
    Print(print_effect::PrintConfig),
    /// Animated Deltarune-style stained-glass prophecy panel that slows, stops, cracks into pale blue, and shatters.
    Prophecy(prophecy::ProphecyConfig),
    /// Phosphor-green sonar radar with concentric range rings and a rotating sweep beam pings and locks onto the logo.
    Radar(radar::RadarConfig),
    /// Rain characters from the top of the canvas.
    Rain(rain::RainConfig),
    /// Prints the input data in a random sequence.
    Randomsequence(random_sequence::RandomSequenceConfig),
    /// Characters are dispersed and form into spinning rings.
    Rings(rings::RingsConfig),
    /// An articulated robotic gantry arm welds and fabricates each letter with sparks, telemetry HUD, and laser scan.
    Robot(robot::RobotConfig),
    /// Text is scattered across the canvas and moves into position.
    Scattered(scattered::ScatteredConfig),
    /// Fracture lines crack across the text before it shatters into bouncing shards and rebuilds itself.
    Shatter(shatter::ShatterConfig),
    /// Slices the input in half and slides it into place from opposite directions.
    Slice(slice::SliceConfig),
    /// Slide characters into view from outside the terminal.
    Slide(slide::SlideConfig),
    /// Smoke floods the canvas colorizing any characters it crosses.
    Smoke(smoke::SmokeConfig),
    /// Retro emerald arcade snake hunts glowing apples before coiling in serpentine order into the exact logo.
    Snake(snake::SnakeConfig),
    /// Pours and splashes fizzy soda from a tilted can into letter-shaped glasses.
    Soda(soda::SodaConfig),
    /// Shuffles columns of the text and reconstructs it with a randomly selected sorting algorithm.
    Sort(sort::SortConfig),
    /// Spotlights search the text area, illuminating characters, before converging in the center and expanding.
    Spotlights(spotlights::SpotlightsConfig),
    /// Draws the characters spawning at varying rates from a single point.
    Spray(spray::SprayConfig),
    /// Characters are grouped into swarms and move around the terminal before settling into position.
    Swarm(swarm::SwarmConfig),
    /// Sweep across the canvas to reveal uncolored text, reverse sweep to color the text.
    Sweep(sweep::SweepConfig),
    /// Create a grid which fills with characters dissolving into the final text.
    Synthgrid(synthgrid::SynthGridConfig),
    /// A jiggling Temmie (from Undertale) scurries around the screen writing the text wherever it moves.
    Temmie(temmie::TemmieConfig),
    /// Colorful falling tetrominoes stack and clear lines before sculpting out the logo.
    Tetris(tetris::TetrisConfig),
    /// Create a thunderstorm in the terminal.
    Thunderstorm(thunderstorm::ThunderstormConfig),
    /// A spinning funnel cloud vacuums scattered characters into a vortex and flings them into the logo.
    Tornado(tornado::TornadoConfig),
    /// A chugging steam locomotive pulls letter freight cars across tracks, uncoupling each into place.
    Train(train::TrainConfig),
    /// Types out the text letter-by-letter with a blinking terminal cursor and phosphor keystroke flash.
    Typewriter(typewriter::TypewriterConfig),
    /// Undertale characters form the shape of the letters, fade out, then the wordmark snaps on in pure white with a red SOUL heart inside the 'A'.
    Undertale(undertale::UndertaleConfig),
    /// Spawn characters jumbled, explode them to the edge of the canvas, then reassemble them in the correct layout.
    Unstable(unstable::UnstableConfig),
    /// Lines of characters glitch left and right and lose detail like an old VHS tape.
    Vhstape(vhstape::VhsTapeConfig),
    /// A spinning retro vinyl record drives pulsing equalizer bars that morph into the logo.
    Vinyl(vinyl::VinylConfig),
    /// The logo wobbles and ripples like liquid water with shimmering caustics before calming smoothly.
    Water(water::WaterConfig),
    /// Waves travel across the terminal leaving behind the characters.
    Waves(waves::WavesConfig),
    /// Wipes the text across the terminal to reveal characters.
    Wipe(wipe::WipeConfig),
}

impl EffectCommand {
    pub fn build_effect(&self) -> Box<dyn Effect> {
        match self {
            EffectCommand::Anvil(config) => Box::new(anvil::Anvil::new(config.clone())),
            EffectCommand::Aquarium(config) => Box::new(aquarium::Aquarium::new(config.clone())),
            EffectCommand::Aurora(config) => Box::new(aurora::Aurora::new(config.clone())),
            EffectCommand::Beams(config) => Box::new(beams::Beams::new(config.clone())),
            EffectCommand::Binarypath(config) => Box::new(binarypath::BinaryPath::new(config.clone())),
            EffectCommand::Blackhole(config) => Box::new(blackhole::Blackhole::new(config.clone())),
            EffectCommand::Blaze(config) => Box::new(blaze::Blaze::new(config.clone())),
            EffectCommand::Boot(config) => Box::new(boot::Boot::new(config.clone())),
            EffectCommand::Bouncyballs(config) => Box::new(bouncyballs::BouncyBalls::new(config.clone())),
            EffectCommand::Bubbles(config) => Box::new(bubbles::Bubbles::new(config.clone())),
            EffectCommand::Bulge(config) => Box::new(bulge::Bulge::new(config.clone())),
            EffectCommand::Burn(config) => Box::new(burn::Burn::new(config.clone())),
            EffectCommand::Candle(config) => Box::new(candle::Candle::new(config.clone())),
            EffectCommand::Circles(config) => Box::new(circles::Circles::new(config.clone())),
            EffectCommand::Clockwork(config) => Box::new(clockwork::Clockwork::new(config.clone())),
            EffectCommand::Colorshift(config) => Box::new(colorshift::ColorShift::new(config.clone())),
            EffectCommand::Constellation(config) => Box::new(constellation::Constellation::new(config.clone())),
            EffectCommand::Crumble(config) => Box::new(crumble::Crumble::new(config.clone())),
            EffectCommand::Darkfountain(config) => Box::new(darkfountain::DarkFountain::new(config.clone())),
            EffectCommand::Decrypt(config) => Box::new(decrypt::Decrypt::new(config.clone())),
            EffectCommand::Dna(config) => Box::new(dna::Dna::new(config.clone())),
            EffectCommand::Domino(config) => Box::new(domino::Domino::new(config.clone())),
            EffectCommand::Duel(config) => Box::new(duel::Duel::new(config.clone())),
            EffectCommand::Dvd(config) => Box::new(dvd::Dvd::new(config.clone())),
            EffectCommand::Eclipse(config) => Box::new(eclipse::Eclipse::new(config.clone())),
            EffectCommand::Errorcorrect(config) => Box::new(errorcorrect::ErrorCorrect::new(config.clone())),
            EffectCommand::Expand(config) => Box::new(expand::Expand::new(config.clone())),
            EffectCommand::Fireworks(config) => Box::new(fireworks::Fireworks::new(config.clone())),
            EffectCommand::Glitch(config) => Box::new(glitch::Glitch::new(config.clone())),
            EffectCommand::Golden(config) => Box::new(golden::Golden::new(config.clone())),
            EffectCommand::Hangman(config) => Box::new(hangman::Hangman::new(config.clone())),
            EffectCommand::Highlight(config) => Box::new(highlight::Highlight::new(config.clone())),
            EffectCommand::Laseretch(config) => Box::new(laseretch::LaserEtch::new(config.clone())),
            EffectCommand::Magnet(config) => Box::new(magnet::Magnet::new(config.clone())),
            EffectCommand::Mario1_1(config) => Box::new(mario::Mario::new(config.clone(), mario::MarioLevel::W1_1)),
            EffectCommand::Mario1_2(config) => Box::new(mario::Mario::new(config.clone(), mario::MarioLevel::W1_2)),
            EffectCommand::Mario1_3(config) => Box::new(mario::Mario::new(config.clone(), mario::MarioLevel::W1_3)),
            EffectCommand::Mario1_4(config) => Box::new(mario::Mario::new(config.clone(), mario::MarioLevel::W1_4)),
            EffectCommand::Matrix(config) => Box::new(matrix::Matrix::new(config.clone())),
            EffectCommand::Meteor(config) => Box::new(meteor::Meteor::new(config.clone())),
            EffectCommand::Middleout(config) => Box::new(middleout::Middleout::new(config.clone())),
            EffectCommand::Minecraft(config) => Box::new(minecraft::Minecraft::new(config.clone())),
            EffectCommand::Mushroom(config) => Box::new(mushroom::Mushroom::new(config.clone())),
            EffectCommand::Neon(config) => Box::new(neon::Neon::new(config.clone())),
            EffectCommand::Orbittingvolley(config) => Box::new(orbittingvolley::OrbittingVolley::new(config.clone())),
            EffectCommand::Origami(config) => Box::new(origami::Origami::new(config.clone())),
            EffectCommand::Oscilloscope(config) => Box::new(oscilloscope::Oscilloscope::new(config.clone())),
            EffectCommand::Overflow(config) => Box::new(overflow::Overflow::new(config.clone())),
            EffectCommand::Pacman(config) => Box::new(pacman::Pacman::new(config.clone())),
            EffectCommand::Piano(config) => Box::new(piano::Piano::new(config.clone())),
            EffectCommand::Pinball(config) => Box::new(pinball::Pinball::new(config.clone())),
            EffectCommand::Pixelate(config) => Box::new(pixelate::Pixelate::new(config.clone())),
            EffectCommand::Portal(config) => Box::new(portal::Portal::new(config.clone())),
            EffectCommand::Pour(config) => Box::new(pour::Pour::new(config.clone())),
            EffectCommand::Print(config) => Box::new(print_effect::Print::new(config.clone())),
            EffectCommand::Prophecy(config) => Box::new(prophecy::Prophecy::new(config.clone())),
            EffectCommand::Radar(config) => Box::new(radar::Radar::new(config.clone())),
            EffectCommand::Rain(config) => Box::new(rain::Rain::new(config.clone())),
            EffectCommand::Randomsequence(config) => Box::new(random_sequence::RandomSequence::new(config.clone())),
            EffectCommand::Rings(config) => Box::new(rings::Rings::new(config.clone())),
            EffectCommand::Robot(config) => Box::new(robot::Robot::new(config.clone())),
            EffectCommand::Scattered(config) => Box::new(scattered::Scattered::new(config.clone())),
            EffectCommand::Shatter(config) => Box::new(shatter::Shatter::new(config.clone())),
            EffectCommand::Slice(config) => Box::new(slice::Slice::new(config.clone())),
            EffectCommand::Slide(config) => Box::new(slide::Slide::new(config.clone())),
            EffectCommand::Smoke(config) => Box::new(smoke::Smoke::new(config.clone())),
            EffectCommand::Snake(config) => Box::new(snake::Snake::new(config.clone())),
            EffectCommand::Soda(config) => Box::new(soda::Soda::new(config.clone())),
            EffectCommand::Sort(config) => Box::new(sort::Sort::new(config.clone())),
            EffectCommand::Spotlights(config) => Box::new(spotlights::Spotlights::new(config.clone())),
            EffectCommand::Spray(config) => Box::new(spray::Spray::new(config.clone())),
            EffectCommand::Swarm(config) => Box::new(swarm::Swarm::new(config.clone())),
            EffectCommand::Sweep(config) => Box::new(sweep::Sweep::new(config.clone())),
            EffectCommand::Synthgrid(config) => Box::new(synthgrid::SynthGrid::new(config.clone())),
            EffectCommand::Temmie(config) => Box::new(temmie::Temmie::new(config.clone())),
            EffectCommand::Tetris(config) => Box::new(tetris::Tetris::new(config.clone())),
            EffectCommand::Thunderstorm(config) => Box::new(thunderstorm::Thunderstorm::new(config.clone())),
            EffectCommand::Tornado(config) => Box::new(tornado::Tornado::new(config.clone())),
            EffectCommand::Train(config) => Box::new(train::Train::new(config.clone())),
            EffectCommand::Typewriter(config) => Box::new(typewriter::Typewriter::new(config.clone())),
            EffectCommand::Undertale(config) => Box::new(undertale::Undertale::new(config.clone())),
            EffectCommand::Unstable(config) => Box::new(unstable::Unstable::new(config.clone())),
            EffectCommand::Vhstape(config) => Box::new(vhstape::VhsTape::new(config.clone())),
            EffectCommand::Vinyl(config) => Box::new(vinyl::Vinyl::new(config.clone())),
            EffectCommand::Water(config) => Box::new(water::Water::new(config.clone())),
            EffectCommand::Waves(config) => Box::new(waves::Waves::new(config.clone())),
            EffectCommand::Wipe(config) => Box::new(wipe::Wipe::new(config.clone())),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            EffectCommand::Anvil(_) => "anvil",
            EffectCommand::Aquarium(_) => "aquarium",
            EffectCommand::Aurora(_) => "aurora",
            EffectCommand::Beams(_) => "beams",
            EffectCommand::Binarypath(_) => "binarypath",
            EffectCommand::Blackhole(_) => "blackhole",
            EffectCommand::Blaze(_) => "blaze",
            EffectCommand::Boot(_) => "boot",
            EffectCommand::Bouncyballs(_) => "bouncyballs",
            EffectCommand::Bubbles(_) => "bubbles",
            EffectCommand::Bulge(_) => "bulge",
            EffectCommand::Burn(_) => "burn",
            EffectCommand::Candle(_) => "candle",
            EffectCommand::Circles(_) => "circles",
            EffectCommand::Clockwork(_) => "clockwork",
            EffectCommand::Colorshift(_) => "colorshift",
            EffectCommand::Constellation(_) => "constellation",
            EffectCommand::Crumble(_) => "crumble",
            EffectCommand::Darkfountain(_) => "darkfountain",
            EffectCommand::Decrypt(_) => "decrypt",
            EffectCommand::Dna(_) => "dna",
            EffectCommand::Domino(_) => "domino",
            EffectCommand::Duel(_) => "duel",
            EffectCommand::Dvd(_) => "dvd",
            EffectCommand::Eclipse(_) => "eclipse",
            EffectCommand::Errorcorrect(_) => "errorcorrect",
            EffectCommand::Expand(_) => "expand",
            EffectCommand::Fireworks(_) => "fireworks",
            EffectCommand::Glitch(_) => "glitch",
            EffectCommand::Golden(_) => "golden",
            EffectCommand::Hangman(_) => "hangman",
            EffectCommand::Highlight(_) => "highlight",
            EffectCommand::Laseretch(_) => "laseretch",
            EffectCommand::Magnet(_) => "magnet",
            EffectCommand::Mario1_1(_) => "mario1-1",
            EffectCommand::Mario1_2(_) => "mario1-2",
            EffectCommand::Mario1_3(_) => "mario1-3",
            EffectCommand::Mario1_4(_) => "mario1-4",
            EffectCommand::Matrix(_) => "matrix",
            EffectCommand::Meteor(_) => "meteor",
            EffectCommand::Middleout(_) => "middleout",
            EffectCommand::Minecraft(_) => "minecraft",
            EffectCommand::Mushroom(_) => "mushroom",
            EffectCommand::Neon(_) => "neon",
            EffectCommand::Orbittingvolley(_) => "orbittingvolley",
            EffectCommand::Origami(_) => "origami",
            EffectCommand::Oscilloscope(_) => "oscilloscope",
            EffectCommand::Overflow(_) => "overflow",
            EffectCommand::Pacman(_) => "pacman",
            EffectCommand::Piano(_) => "piano",
            EffectCommand::Pinball(_) => "pinball",
            EffectCommand::Pixelate(_) => "pixelate",
            EffectCommand::Portal(_) => "portal",
            EffectCommand::Pour(_) => "pour",
            EffectCommand::Print(_) => "print",
            EffectCommand::Prophecy(_) => "prophecy",
            EffectCommand::Radar(_) => "radar",
            EffectCommand::Rain(_) => "rain",
            EffectCommand::Randomsequence(_) => "randomsequence",
            EffectCommand::Rings(_) => "rings",
            EffectCommand::Robot(_) => "robot",
            EffectCommand::Scattered(_) => "scattered",
            EffectCommand::Shatter(_) => "shatter",
            EffectCommand::Slice(_) => "slice",
            EffectCommand::Slide(_) => "slide",
            EffectCommand::Smoke(_) => "smoke",
            EffectCommand::Snake(_) => "snake",
            EffectCommand::Soda(_) => "soda",
            EffectCommand::Sort(_) => "sort",
            EffectCommand::Spotlights(_) => "spotlights",
            EffectCommand::Spray(_) => "spray",
            EffectCommand::Swarm(_) => "swarm",
            EffectCommand::Sweep(_) => "sweep",
            EffectCommand::Synthgrid(_) => "synthgrid",
            EffectCommand::Temmie(_) => "temmie",
            EffectCommand::Tetris(_) => "tetris",
            EffectCommand::Thunderstorm(_) => "thunderstorm",
            EffectCommand::Tornado(_) => "tornado",
            EffectCommand::Train(_) => "train",
            EffectCommand::Typewriter(_) => "typewriter",
            EffectCommand::Undertale(_) => "undertale",
            EffectCommand::Unstable(_) => "unstable",
            EffectCommand::Vhstape(_) => "vhstape",
            EffectCommand::Vinyl(_) => "vinyl",
            EffectCommand::Water(_) => "water",
            EffectCommand::Waves(_) => "waves",
            EffectCommand::Wipe(_) => "wipe",
        }
    }
}
