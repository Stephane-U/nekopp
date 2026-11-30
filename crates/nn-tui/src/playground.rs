// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
// FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
// more details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! The playground, in characters.
//!
//! The simulation is `nn_core::playground`'s and is not touched: it was written
//! in cells, with an orthographic camera and one unit to a line of text, so what
//! this file owns is the flattening -- a card becomes the character it was carrying
//! at the cell its centre names, a glow becomes one punctuation mark, and the
//! kitten is drawn rather than flattened: a box turned in the page has no shape
//! on a screen of cells, so the cat is a picture of a cat standing where the
//! boxes put her feet.
//!
//! Two tiers, decided when the mode opens. The plain one draws the page in the
//! theme's own tones, so it costs what any other screen costs and reads the same
//! on a terminal with sixteen colours as on one with sixteen million. The colour
//! one gives every cell a colour of its own -- the kitten her ginger, a card the
//! colour its syntax would have, a glow the hue the simulation gave it -- and
//! asks the loop for a faster clock, because a page in colour that steps five
//! times a second is a slideshow. Which tier runs is the terminal's answer, not a
//! setting: `crate::term::per_cell_colour` reads it off the environment.
//!
//! Nothing here holds a pointer: a terminal has no mouse of its own to follow, so
//! the kitten follows no pointer and every key that is not `Esc` counts as the
//! user being there.

use nn_core::playground::kitten::{Kitten, Mood};
use nn_core::playground::{Block, Card, Frame, Glow, Input, Playground as World, Shade};
use nn_shared::color::{mix, rainbow, Rgb};
use nn_shared::theme::{shade_colour, Theme};

use crate::keys::Key;
use crate::palette::{self, Tone};
use crate::screen::Grid;

/// How long the loop waits for a key while the plain page is up.
///
/// The editor's own tick is two hundred milliseconds: a shell that redraws five
/// times a second with nothing happening has decided nobody is reading. A page of
/// walking text is the exception, so the mode asks for this one instead, and the
/// editor's rate is untouched by it being there.
const PLAIN_TICK_MS: i32 = 40;

/// The same, in colour: the same page, drawn in a way that earns more frames.
const COLOUR_TICK_MS: i32 = 25;

/// The clock the glows' hues drift with, per second.
///
/// The window's spark shader adds the mode's clock to a spark's hue and then a
/// little more for how far it is from the middle of the screen. The numbers are
/// the shader's, because the two tiers are the same mode.
const HUE_DRIFT: f32 = 0.12;
const HUE_ACROSS: f32 = 0.10;

/// How dim the page has to be before the plain tier gives it up.
///
/// `nn_core` fades a page to a little under half brightness over the minute that
/// follows four without input, and a screen of characters has no shades to fade
/// with: it keeps its own colours while the page is mostly itself, and gives them
/// up at the end of the fade rather than stepping through three greys on the way
/// down. The colour tier needs none of this, because a colour can be mixed.
const QUIET: f32 = 0.4;

/// How solid a card has to be before one of its cells is worth a character.
///
/// A card fades as it is knocked about, and a third of a glyph is not a glyph:
/// below this the cell is left as the page had it.
const VISIBLE: f32 = 0.34;

/// The kitten, front on: the picture, with the marks a mood changes.
///
/// `nn_core` sends her as a few dozen boxes turned in the page, and a screen of
/// characters has no way to show a turn: filled in, the boxes came out as a
/// block with two dots in it, which reads as a cat only to somebody who already
/// knows one is there. So the cat is drawn rather than projected, in the four
/// strokes a terminal has always used for a cat: two ears, a muzzle and a pair
/// of whiskers over four thin legs.
///
/// Small on purpose, because a small animal is what she is, and drawn in ASCII
/// rather than in blocks because the lines are what make the face: a cat made
/// of cells is a silhouette with nothing to read, while `/\\_/\\` is a cat to
/// anybody who has ever seen one.
///
/// `E`, `N` and `T` are the cells a mood repaints: an eye, her nose and her
/// tail. Everything else is the same cat whatever she is doing, which is the
/// whole reason a cell can afford a face at all.
const KITTEN_ART: [&str; 6] = [
    r"  /\_/\  ",
    r" ( E.E ) ",
    r"  > N <  ",
    r" /|   |\ ",
    r"(_|___|_)",
    r"   TTT   ",
];

/// What her face is doing: the two eyes, the nose between the whiskers, and the
/// three cells of her tail.
///
/// The moods are `nn_core`'s own, so this is the window's cat rather than a
/// second animal with a similar name: the state machine that decides she is
/// chasing dust is the one that decides her eyes are shut to a line for it.
fn marks(mood: Mood, shut: bool, tail: f32) -> (char, char, &'static str) {
    let eye = if shut {
        // Sleep, a wash, and the frames of a blink: the same cell, closed.
        '-'
    } else {
        match mood {
            // At speed the eyes close to a line and the mouth opens. Climb and
            // swoop are in the list because a cat going up a wall at a run is
            // not doing anything at a walk.
            Mood::Chase | Mood::Dash | Mood::Zoomies | Mood::Climb | Mood::Swoop => '^',
            // A pounce is the one moment her eyes are round.
            Mood::Pounce => 'O',
            // Batting, swatting and sitting: eyes open, looking at it.
            _ => 'o',
        }
    };
    // The nose is the mouth as well -- a cat drawn this small has one mark for
    // both -- so it opens when she is running and rests when she is not.
    let nose = match mood {
        Mood::Chase | Mood::Dash | Mood::Zoomies | Mood::Climb | Mood::Swoop | Mood::Pounce => 'o',
        // Asleep the muzzle is still, and a `^` there would read as a cat
        // muttering in her sleep.
        Mood::Sleep => '.',
        _ => '^',
    };
    // The tail waves on the simulation's own clock, one cell at a time: a cell
    // cannot show a curve, but four positions read as a tail that is moving.
    const TAILS: [&str; 4] = ["~~~", "~~-", "~~\\", "~~/"];
    let turn = std::f32::consts::TAU / 4.0;
    let step = (tail.rem_euclid(std::f32::consts::TAU) / turn) as usize;
    (eye, nose, TAILS[step % TAILS.len()])
}

/// What a character of [`KITTEN_ART`] is drawn in, once the mood has been put
/// where it belongs.
///
/// `None` for a blank and for the three placeholders, which are not characters
/// at all: an eye is drawn in the eye's shade whatever glyph it is, so the marks
/// a mood changes carry their shade with them rather than being read back off
/// the screen.
fn art_shade(ch: char) -> Option<Shade> {
    match ch {
        // Whiskers, a shade lighter than the animal they belong to.
        '>' | '<' => Some(Shade::FurLight),
        // The line the cat is drawn with: ears, muzzle, legs, body, and the
        // little bridge between her eyes.
        '/' | '\\' | '|' | '(' | ')' | '_' | '.' => Some(Shade::Fur),
        _ => None,
    }
}

/// The tone a shade is drawn in, when a cell may not carry a colour of its own.
///
/// Chosen for the colour rather than for the name it goes by: the theme's string
/// is the warm one, which is the nearest thing a page of syntax has to ginger,
/// and its preprocessor is the one pink in the palette, which is a nose. Every
/// tone here is drawn on the page's own background, which is the point: two of
/// them carry a background of their own, and a cat made of those would be a
/// highlighted block with a cat-shaped hole in the page rather than a cat
/// sitting on it.
fn shade_tone(shade: Shade) -> Tone {
    match shade {
        Shade::Fur => Tone::String,
        Shade::FurDark | Shade::FurLight | Shade::Eye => Tone::Comment,
        Shade::Nose => Tone::Preprocessor,
    }
}

/// The playground, and the frame it is on.
pub struct Playground {
    world: World,
    /// What the simulation is told about the world: the grid, and how long since
    /// anyone touched anything.
    input: Input,
    /// Seconds since the mode opened, which is the clock the page's shimmer reads.
    elapsed: f32,
    /// The colours the tier with an ink per cell draws from. A terminal has no
    /// shader to ask, so the page's colours have to be here rather than on the
    /// GPU.
    theme: Theme,
    /// Whether a cell may carry a colour of its own.
    colour: bool,
}

impl Playground {
    /// Opens the mode on `grid`, from `seed`, in colour or in the theme's tones.
    pub fn new(
        seed: u64,
        grid: [u32; 2],
        theme: &Theme,
        colour: bool,
    ) -> Playground {
        let input = Input {
            pointer: None,
            pointer_age: f32::MAX,
            input_age: 0.0,
            grid,
        };
        Playground {
            world: World::new(seed),
            input,
            elapsed: 0.0,
            theme: *theme,
            colour,
        }
    }

    /// How long the loop should wait for a key while the page is up.
    ///
    /// A page in colour is the same page with more to say, so it is given more
    /// frames; a page in characters has nothing to show between two positions of a
    /// card, and forty milliseconds is already smooth for that.
    pub fn tick_ms(&self) -> i32 {
        if self.colour {
            COLOUR_TICK_MS
        } else {
            PLAIN_TICK_MS
        }
    }

    /// `colour` faded into the page by `dim`.
    ///
    /// The window dims by multiplying a colour, which on a paper-white theme
    /// makes the page darker than the paper it is printed on. Mixing towards the
    /// page is the same idea with the right answer on both themes, and it is the
    /// one thing a cell can be told to do that a character cannot: a colour is a
    /// number, so it can be half way between two of them.
    fn fade(&self, colour: Rgb, dim: f32) -> Rgb {
        mix(colour, self.theme.background, dim)
    }

    /// Advances the simulation by `dt` seconds.
    pub fn step(&mut self, dt: f32, grid: [u32; 2]) {
        self.input.grid = grid;
        self.input.input_age += dt;
        self.elapsed += dt;
        self.world.step(dt, &self.input);
    }

    /// Counts a keystroke as the user being at the keyboard.
    ///
    /// The window resets the same clock on a mouse move, which is a thing a
    /// terminal has no way to report and no need for: a key is the whole of the
    /// evidence that somebody is there.
    pub fn touch(&mut self) {
        self.input.input_age = 0.0;
    }

    /// The page as characters. `true` when the key was the mode's.
    ///
    /// `Esc` leaves, which is what the window's own hint line says; every other
    /// key is somebody being present and is swallowed, because the document is
    /// behind this screen and not on it.
    pub fn handle(&mut self, key: Key) -> bool {
        if key == Key::Escape {
            return true;
        }
        self.touch();
        false
    }

    /// Draws one frame over the whole grid.
    pub fn draw(&self, grid: &mut Grid) {
        let width = grid.width();
        let height = grid.height();
        if width == 0 || height == 0 {
            return;
        }
        let frame = self.world.frame(&self.input);
        for cell in 0..width * height {
            grid.put(cell / width, cell % width, ' ', Tone::Text);
        }
        // The page first, then the kitten over it, then what the page threw in the
        // air: the same order the window draws them in, and the reason a token the
        // kitten is sitting on is behind her rather than on her.
        for card in &frame.cards {
            self.card(grid, card, frame.dim);
        }
        self.kitten(grid, &frame);
        for glow in &frame.glows {
            self.glow(grid, &frame, glow);
        }
        self.label(grid, &frame);
    }

    /// One card, at the cell its centre names.
    ///
    /// A card is [`nn_core::playground::GLYPH_WIDTH`] of a cell wide, so several
    /// of them can share a column; the last one to land there is the one a screen
    /// of characters can show, and the simulation has already decided which of
    /// them is in front.
    fn card(&self, grid: &mut Grid, card: &Card, dim: f32) {
        if card.alpha < VISIBLE {
            return;
        }
        let Some((row, column)) = cell(grid, card.pos[0], card.pos[1]) else {
            return;
        };
        if self.colour {
            // The colour its syntax would have had in the window, which is what the
            // same card is tinted with there.
            let colour = self.theme.style_color(card.style);
            grid.paint(row, column, card.ch, self.fade(colour, dim));
            return;
        }
        let tone = if dim > QUIET {
            Tone::Comment
        } else {
            palette::tone(card.style)
        };
        grid.put(row, column, card.ch, tone);
    }
    /// The kitten, where the simulation says she is and looking like what she is
    /// doing.
    ///
    /// Only her place comes from the boxes: a screen of characters cannot show a
    /// box turned in the page, so what is drawn is [`KITTEN_ART`] with the marks
    /// her mood chooses -- see [`marks`]. The mood, the blink and the wave of her
    /// tail are `nn_core`'s own fields, so this is the window's cat in cells
    /// rather than a second animal that happens to move at the same time.
    ///
    /// The middle of her boxes is a little above the line she stands on, which is
    /// why the picture grows up from below it: anchored on her centre she would
    /// walk on air.
    fn kitten(&self, grid: &mut Grid, frame: &Frame) {
        let Some((middle_x, middle_y)) = middle_of(frame.blocks.as_slice()) else {
            return;
        };
        let wide = KITTEN_ART.first().map_or(0, |row| row.chars().count()) as f32;
        self.picture(
            grid,
            middle_x - wide / 2.0,
            middle_y - 1.0,
            self.world.kitten(),
            frame.dim,
        );
    }

    /// The picture at a corner, in the shade each mark is drawn in.
    ///
    /// `left` and `bottom` are the cells the picture is put down at, which is a
    /// separate thing from the paragraph above because a test that wants to read
    /// the cat should not have to catch her in the mood it is testing.
    fn picture(&self, grid: &mut Grid, left: f32, bottom: f32, cat: &Kitten, dim: f32) {
        // A blink is the simulation's: it opens and shuts her eyes on its own
        // clock. Sleep holds them shut, and so does washing, which is the one
        // thing a cat does with a paw over her face.
        let shut = cat.blink > 0.5
            || matches!(cat.mood, Mood::Sleep | Mood::Groom | Mood::Clean);
        let (eye, nose, wave) = marks(cat.mood, shut, cat.tail);
        let tall = KITTEN_ART.len() as f32;
        let wide = KITTEN_ART.first().map_or(0, |row| row.chars().count());
        // She is a drawing of a cat rather than a cat-shaped block, so the cells
        // she is drawn on are hers and the page keeps out of them: a card seen
        // between her ears would turn the face into somebody else's sentence.
        // The window makes the same promise by drawing her as a solid animal,
        // and it costs a box of spaces against a screen of them.
        for down in 0..KITTEN_ART.len() {
            let y = bottom + (tall - 1.0) - down as f32;
            for across in 0..wide {
                if let Some((row, column)) = cell(grid, left + across as f32, y) {
                    grid.put(row, column, ' ', Tone::Text);
                }
            }
        }
        let mut tail_at = 0;
        for (down, row) in KITTEN_ART.iter().enumerate() {
            // The first row of the picture is the top of her head, and the grid
            // counts upwards: the ears are the last cells drawn, not the first.
            let y = bottom + (tall - 1.0) - down as f32;
            for (across, art) in row.chars().enumerate() {
                let marked = match art {
                    'E' => Some((eye, Shade::Eye)),
                    'N' => Some((nose, Shade::Nose)),
                    'T' => {
                        let ch = wave.chars().nth(tail_at).unwrap_or('~');
                        tail_at += 1;
                        Some((ch, Shade::FurDark))
                    }
                    other => art_shade(other).map(|shade| (other, shade)),
                };
                let Some((ch, shade)) = marked else {
                    continue;
                };
                self.mark(grid, left + across as f32, y, ch, shade, dim);
            }
        }
        // Asleep, and only then: two z's over her head, which is the one thing
        // that says a still cat is sleeping rather than sitting.
        if cat.mood == Mood::Sleep {
            let top = bottom + tall;
            self.mark(grid, left + 7.0, top, 'z', Shade::FurLight, dim);
            self.mark(grid, left + 8.0, top + 1.0, 'z', Shade::FurLight, dim);
        }
    }

    /// One cell of the kitten, in the tier's own ink.
    fn mark(&self, grid: &mut Grid, x: f32, y: f32, ch: char, shade: Shade, dim: f32) {
        let Some((row, column)) = cell(grid, x, y) else {
            return;
        };
        if self.colour {
            // The same five colours the window lights her with, from the
            // definition both front-ends share.
            let colour = shade_colour(shade, &self.theme);
            grid.paint(row, column, ch, self.fade(colour, dim));
        } else {
            let tone = if dim > QUIET {
                Tone::Comment
            } else {
                shade_tone(shade)
            };
            grid.put(row, column, ch, tone);
        }
    }

    /// One glow: the trail, a ring, a piece of confetti.
    ///
    /// A terminal cannot blend, so the brightness decides the mark rather than the
    /// distance from the middle. In colour it decides the hue as well, which is the
    /// one thing a cell can do that a lit pixel cannot be told twice about: the
    /// window draws a spark in the hue the simulation sent, and so does this, with
    /// the shader's own drift -- the clock, and how far from the middle it is.
    fn glow(&self, grid: &mut Grid, frame: &Frame, glow: &Glow) {
        let ch = if glow.alpha > 0.66 {
            '*'
        } else if glow.alpha > 0.4 {
            '+'
        } else if glow.alpha > 0.2 {
            '.'
        } else {
            return;
        };
        let Some((row, column)) = cell(grid, glow.pos[0], glow.pos[1]) else {
            return;
        };
        if self.colour {
            let x = glow.pos[0] / grid.width().max(1) as f32 * 2.0 - 1.0;
            let y = glow.pos[1] / grid.height().max(1) as f32 * 2.0 - 1.0;
            let across = (x * x + y * y).sqrt();
            let hue = glow.hue + frame.time * HUE_DRIFT + across * HUE_ACROSS;
            grid.paint(row, column, ch, self.fade(rainbow(hue), frame.dim));
            return;
        }
        let tone = if frame.dim > QUIET {
            Tone::Comment
        } else {
            Tone::Function
        };
        grid.put(row, column, ch, tone);
    }

    /// The corner label and the way out, along the bottom row.
    ///
    /// The window's own sentence, in the window's own order: the material and the
    /// page on the left, the hint on the right when the kitten has given up.
    fn label(&self, grid: &mut Grid, frame: &Frame) {
        let row = grid.height().saturating_sub(1);
        let mut text = frame.label.clone();
        if frame.asleep {
            text.push_str(" · the kitten is asleep");
        }
        text.push_str(" · Esc leaves");
        grid.text(row, 1, &text, Tone::Comment);
    }
}

/// The cell a point of the page falls on, with the page's own axes: `x` right,
/// `y` up from the bottom.
/// The middle of a set of boxes, in cells: where the kitten is.
///
/// The mean of her boxes rather than the mean of her extremities: the tail is a
/// long way behind the rump, and a picture anchored on the average of everything
/// would walk with its feet in front of the animal.
fn middle_of(blocks: &[Block]) -> Option<(f32, f32)> {
    let (first, rest) = blocks.split_first()?;
    let sum = rest.iter().fold((first.pos[0], first.pos[1]), |sum, block| {
        (sum.0 + block.pos[0], sum.1 + block.pos[1])
    });
    let count = blocks.len() as f32;
    Some((sum.0 / count, sum.1 / count))
}

fn cell(grid: &Grid, x: f32, y: f32) -> Option<(usize, usize)> {
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
        return None;
    }
    let column = x.round() as usize;
    let row = grid.height().checked_sub(1 + y.round() as usize)?;
    (column < grid.width()).then_some((row, column))
}

#[cfg(test)]
mod tests {
    use super::*;
    use nn_shared::color::Rgb;
    use crate::screen::Cell;

    fn playground() -> Playground {
        Playground::new(7, [80, 24], &Theme::DARK, false)
    }

    fn in_colour() -> Playground {
        Playground::new(7, [80, 24], &Theme::DARK, true)
    }

    fn screen(play: &Playground) -> String {
        let mut grid = Grid::new(80, 24);
        play.draw(&mut grid);
        (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Every colour the page put on the screen, in the order the cells are read.
    fn inks(play: &Playground) -> Vec<Rgb> {
        let mut grid = Grid::new(80, 24);
        play.draw(&mut grid);
        let mut found = Vec::new();
        for row in 0..24 {
            for column in 0..80 {
                if let Some(ink) = grid.get(row, column).ink {
                    found.push(ink);
                }
            }
        }
        found
    }

    #[test]
    fn the_page_is_drawn_as_characters_on_the_whole_screen() {
        let mut play = playground();
        play.step(0.1, [80, 24]);
        let text = screen(&play);
        let glyphs = text.chars().filter(|ch| *ch != ' ' && *ch != '\n').count();
        assert!(glyphs > 100, "the page drew {glyphs} characters");
        // And the way out is on the last row, in the window's own words.
        assert!(text.lines().last().unwrap_or_default().contains("Esc leaves"));
    }

    /// A frame with the kitten standing on a cell of its own, at `x` and `y`.
    ///
    /// One box is enough: she is drawn where the boxes put her feet, and a test
    /// that wants to read her picture should not depend on where a seeded page
    /// happened to walk her.
    fn standing(x: f32, y: f32) -> Frame {
        Frame {
            cards: Vec::new(),
            blocks: vec![Block {
                pos: [x, y, 0.0],
                size: [2.0, 2.5, 2.0],
                yaw: 0.0,
                shade: Shade::Fur,
            }],
            glows: Vec::new(),
            time: 0.0,
            camera: nn_core::playground::camera::Camera::default(),
            dim: 0.0,
            label: String::new(),
            asleep: false,
        }
    }

    /// One frame of the kitten, on a screen of her own, in the given mood.
    fn picture_text(play: &Playground, mood: Mood, shut: bool, tail: f32) -> String {
        let mut cat = Kitten::new(30.0, 8.0);
        cat.mood = mood;
        cat.blink = if shut { 1.0 } else { 0.0 };
        cat.tail = tail;
        let mut grid = Grid::new(80, 24);
        play.picture(&mut grid, 30.0, 8.0, &cat, 0.0);
        (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_kitten_is_a_small_cat_rather_than_a_block() {
        let text = picture_text(&playground(), Mood::Sit, false, 0.0);
        // The marks that say cat at a glance, in the order an animal is built:
        // ears, then eyes, then the tail under her feet. The order is the thing
        // that catches a picture drawn upside down.
        let ears = text.find("/\\_/\\").expect("no ears");
        let eyes = text.find('o').expect("no eyes");
        let nose = text.find('^').expect("no nose");
        let tail = text.find("~~~").expect("no tail");
        assert!(ears < eyes && eyes < nose && nose < tail, "{text}");
        // Small: six rows and nine cells, and the whole cat is in them.
        let rows: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
        assert_eq!(rows.len(), 6, "{text}");
        // Drawn in the characters a terminal has, not in blocks: the lines are
        // what make the face, and a silhouette has nothing to read.
        assert!(!text.contains('█'), "{text}");
        // The face everybody knows, over four thin legs and a body.
        assert!(text.contains("( o.o )"), "{text}");
        assert!(text.contains("> ^ <"), "{text}");
        assert!(text.contains(" /|   |\\ "), "{text}");
        assert!(text.contains("(_|___|_)"), "{text}");
    }

    #[test]
    fn her_face_says_what_she_is_doing() {
        // Sitting: eyes open, muzzle at rest.
        let sitting = picture_text(&playground(), Mood::Sit, false, 0.0);
        assert!(sitting.contains("( o.o )"), "{sitting}");
        assert!(sitting.contains("> ^ <"), "{sitting}");
        // At a run: eyes screwed up and the mouth open, panting.
        let running = picture_text(&playground(), Mood::Chase, false, 0.0);
        assert!(running.contains("( ^.^ )"), "{running}");
        assert!(running.contains("> o <"), "{running}");
        assert!(!running.contains("( o.o )"), "{running}");
        // A pounce is the one moment her eyes are round.
        let pounce = picture_text(&playground(), Mood::Pounce, false, 0.0);
        assert!(pounce.contains("( O.O )"), "{pounce}");
        assert!(pounce.contains("> o <"), "{pounce}");
        // Asleep: eyes shut, muzzle asleep, and two z's over her head.
        let asleep = picture_text(&playground(), Mood::Sleep, true, 0.0);
        assert!(asleep.contains("( -.- )"), "{asleep}");
        assert!(asleep.contains("> . <"), "{asleep}");
        assert_eq!(asleep.matches('z').count(), 2, "{asleep}");
        // A blink is the same eyes without the sleep: no z's, muzzle as usual.
        let blink = picture_text(&playground(), Mood::Sit, true, 0.0);
        assert!(blink.contains("( -.- )"), "{blink}");
        assert_eq!(blink.matches('z').count(), 0, "{blink}");
        assert!(blink.contains("> ^ <"), "{blink}");
        // Washing her face is a paw over the eyes, which is the same two cells
        // and no sleep.
        let washing = picture_text(&playground(), Mood::Groom, false, 0.0);
        assert!(washing.contains("( -.- )"), "{washing}");
        assert_eq!(washing.matches('z').count(), 0, "{washing}");
    }

    #[test]
    fn her_tail_waves_on_the_simulation_s_clock() {
        let play = playground();
        let mut seen = Vec::new();
        for quarter in 0..4 {
            let phase = quarter as f32 * std::f32::consts::FRAC_PI_2;
            let text = picture_text(&play, Mood::Sit, false, phase);
            let row = text
                .lines()
                .find(|line| line.contains("~~"))
                .expect("no tail");
            seen.push(row.trim().to_string());
        }
        seen.sort();
        seen.dedup();
        assert!(seen.len() >= 3, "the tail never moved: {seen:?}");
    }

    #[test]
    fn she_stands_where_the_simulation_puts_her_feet() {
        // The middle of her boxes is a line above the ledge, so the paws are the
        // cells under it. On a 24-row screen with her middle at 12, the top of her
        // head is row 7, the legs are row 10 and the tail is the row below them.
        let play = playground();
        let mut grid = Grid::new(80, 24);
        play.kitten(&mut grid, &standing(40.0, 12.0));
        let text: Vec<String> = (0..24)
            .map(|row| (0..80).map(|c| grid.get(row, c).ch).collect())
            .collect();
        assert!(text[7].contains("/\\_/\\"), "{text:#?}");
        assert!(text[10].contains(" /|   |\\ "), "{text:#?}");
        assert!(text[11].contains("(_|___|_)"), "{text:#?}");
        assert!(text[12].contains("~~~"), "{text:#?}");
        // And she is not one cell wide: the head is nine cells of ears, at the
        // column her middle names.
        assert_eq!(text[7].find("/\\_/\\"), Some(38), "{text:#?}");
    }

    #[test]
    fn both_tiers_draw_the_same_cat_in_their_own_ink() {
        let mut cat = Kitten::new(30.0, 8.0);
        cat.mood = Mood::Chase;
        let mut plain = Grid::new(80, 24);
        playground().picture(&mut plain, 30.0, 8.0, &cat, 0.0);
        let mut colour = Grid::new(80, 24);
        in_colour().picture(&mut colour, 30.0, 8.0, &cat, 0.0);
        // The shape is the picture, so the two tiers cannot disagree about it:
        // only the ink under it differs.
        for row in 0..24 {
            for column in 0..80 {
                assert_eq!(
                    plain.get(row, column).ch,
                    colour.get(row, column).ch,
                    "the two tiers disagree at {row}, {column}"
                );
            }
        }
        // And the coloured one lit her with the window's own five colours, the
        // eye among them, which is what the plain tier cannot do.
        let mut found = Vec::new();
        for row in 0..24 {
            for column in 0..80 {
                if let Some(ink) = colour.get(row, column).ink {
                    found.push(ink);
                }
            }
        }
        assert!(found.contains(&shade_colour(Shade::Eye, &Theme::DARK)));
        assert!(found.contains(&shade_colour(Shade::Nose, &Theme::DARK)));
    }

    #[test]
    fn a_coloured_second_costs_about_what_a_plain_one_does() {
        // The number a terminal mode is paid for in. A frame is written by
        // difference and the page drifts, so what a second of it costs is a few
        // kilobytes either way: the cost of a colour per cell is one escape where
        // the tone was one escape, and the cards the page moves are the same cards.
        let second = |colour: bool| {
            let mut play = Playground::new(7, [80, 24], &Theme::DARK, colour);
            let mut frame = crate::screen::Frame::new(80, 24);
            play.step(0.1, [80, 24]);
            play.draw(frame.grid());
            let paint = frame.render().len();
            let tick = play.tick_ms() as f32 / 1000.0;
            let mut total = 0;
            for _ in 0..(1.0 / tick) as usize {
                play.step(tick, [80, 24]);
                play.draw(frame.grid());
                total += frame.render().len();
            }
            (paint, total)
        };
        let (plain_paint, plain) = second(false);
        let (colour_paint, colour) = second(true);
        println!(
            "a plain page: {plain_paint} bytes, then {plain} a second; \
             a coloured one: {colour_paint}, then {colour}"
        );
        // The first frame writes the screen. A second of moving writes about two
        // of them, and the cat is most of the difference: every row she climbs
        // repaints the strip she left and the strip she arrived on, which is
        // fifteen cells apiece. What the number is here to catch is the other
        // thing -- a frame that rewrites the whole screen rather than the part of
        // it that changed, which would be forty screens a second.
        assert!(plain < plain_paint * 4, "{plain} against {plain_paint}");
        assert!(colour < colour_paint * 4, "{colour} against {colour_paint}");
        // And the colour tier is not the more expensive of the two by more than
        // the extra frames it asks for.
        assert!(colour < plain * 2, "{colour} against {plain}");
    }

    #[test]
    fn a_quiet_page_fades_in_colour_and_changes_tone_in_characters() {
        // Five minutes of nobody touching anything, which is what fades the page:
        // `nn_core` walks it down to a little under half brightness over the minute
        // that follows four.
        let mut fresh = in_colour();
        fresh.step(0.1, [80, 24]);
        let fur = shade_colour(Shade::Fur, &Theme::DARK);
        assert!(inks(&fresh).contains(&fur), "no fur at rest");

        let mut quiet = in_colour();
        quiet.step(300.0, [80, 24]);
        let dim = quiet.world.frame(&quiet.input).dim;
        assert!(dim > QUIET, "the page did not fade: {dim}");
        // A colour fades rather than going out, because a colour is a number and
        // can be half way between two of them: the fur ends up part way to the
        // page, which is what the window's dimming amounts to.
        assert_eq!(quiet.fade(fur, 0.0), fur);
        assert_eq!(quiet.fade(fur, 1.0), Theme::DARK.background);
        assert_eq!(
            quiet.fade(fur, dim),
            mix(fur, Theme::DARK.background, dim)
        );
        // And the page is still drawn: a faded page is quieter, not empty.
        assert!(!inks(&quiet).is_empty(), "the faded page drew nothing");

        // The plain tier has no shades to fade with, so it gives the page up to one
        // tone at the end of the fade. Every character it draws is that tone.
        let mut plain = playground();
        plain.step(300.0, [80, 24]);
        assert!(inks(&plain).is_empty());
        let mut grid = Grid::new(80, 24);
        plain.draw(&mut grid);
        for row in 0..24 {
            for column in 0..80 {
                let cell = grid.get(row, column);
                if cell.ch != ' ' && cell.ch != Cell::CONT.ch {
                    let at = (row, column);
                    assert_eq!(cell.tone, Tone::Comment, "{cell:?} at {at:?}");
                }
            }
        }
    }

    #[test]
    fn the_colour_tier_asks_for_the_faster_clock() {
        assert_eq!(playground().tick_ms(), PLAIN_TICK_MS);
        assert_eq!(in_colour().tick_ms(), COLOUR_TICK_MS);
        assert!(!playground().colour);
        assert!(in_colour().colour);
        // The colour tier is the faster of the two, which is the whole of why it
        // asks for a number rather than sharing one.
        assert!(in_colour().tick_ms() < playground().tick_ms());
    }

    #[test]
    fn escape_is_the_mode_s_only_key_and_the_rest_only_wake_it() {
        let mut play = playground();
        play.step(4.0, [80, 24]);
        let before = play.input.input_age;
        assert!(!play.handle(Key::Char('x')));
        assert!(play.input.input_age < before, "a key did not wake the page");
        assert!(play.handle(Key::Escape));
    }

    #[test]
    fn a_grid_with_no_room_draws_nothing_and_does_not_panic() {
        let mut play = playground();
        play.step(0.1, [0, 0]);
        let mut grid = Grid::new(0, 0);
        play.draw(&mut grid);
        // And a point off the page is dropped rather than wrapped round to the
        // other side, which is what an unsigned cast would do.
        let grid = Grid::new(10, 5);
        assert!(cell(&grid, -1.0, 2.0).is_none());
        assert!(cell(&grid, 11.0, 2.0).is_none());
        assert!(cell(&grid, 1.0, 9.0).is_none());
        assert_eq!(cell(&grid, 1.0, 0.0), Some((4, 1)));
    }
}
