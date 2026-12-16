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

//! The little effects that answer a keystroke.
//!
//! Three of them, all drawn as the same rectangles every other piece of chrome
//! is drawn with: a ring that spreads out from the caret like a drop in water,
//! a handful of sparks thrown off it, and a flame that gutters over it and goes
//! out.
//!
//! Every function here is pure geometry and a clock: no device, no texture, no
//! frame state. That is what lets a test walk the whole of an effect at any age
//! and say what it should look like, and what keeps the drawing code in `view`
//! to one call per effect.

use std::time::Duration;

use crate::quad::QuadInstance;

/// How long each effect lives.
///
/// A keystroke is not an event worth watching for long: at forty words a minute
/// a key lands every 250 ms, and an effect that outlived that would be three
/// effects at once. Each is over before the next one starts.
pub const RIPPLE_LIFE: Duration = Duration::from_millis(360);
pub const SPARKS_LIFE: Duration = Duration::from_millis(320);
pub const WICK_LIFE: Duration = Duration::from_millis(260);

/// Which effect a keystroke set off.
///
/// One enum rather than three lists of particles in the view: a burst is a kind,
/// a place and a clock, and the drawing is one call that asks the kind what it
/// looks like at that age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ripple,
    Sparks,
    Wick,
}

impl Kind {
    /// How long a burst of this kind lives.
    pub fn life(self) -> Duration {
        match self {
            Kind::Ripple => RIPPLE_LIFE,
            Kind::Sparks => SPARKS_LIFE,
            Kind::Wick => WICK_LIFE,
        }
    }

    /// The rectangles of a burst of this kind, `age` after it started.
    pub fn instances(
        self,
        cx: f32,
        cy: f32,
        age: Duration,
        ink: [f32; 4],
        seed: u32,
        scale: f32,
    ) -> Vec<QuadInstance> {
        match self {
            Kind::Ripple => ripple(cx, cy, age, ink, scale),
            Kind::Sparks => sparks(cx, cy, age, ink, seed, scale),
            Kind::Wick => wick(cx, cy, age, scale),
        }
    }
}

/// How far the ring reaches, in pixels at scale one.
const RIPPLE_REACH: f32 = 56.0;

/// How many sparks one keystroke throws.
const SPARKS: usize = 10;

/// The ring a keystroke leaves, `age` after it: two circles, the outer one
/// leading and faint, the inner one a beat behind it.
///
/// Two rather than one because one is a circle and two are a wave: the second is
/// at seven tenths of the first's radius and a little brighter, so the eye reads
/// a crest and a trough rather than a single edge.
///
/// Each is a single rectangle with the ring flag on it, and the fragment shader
/// draws the circle: a ring of dots needed eighty of them to stop reading as a
/// stop sign, and this is one quad at any radius.
///
/// `scale` is the display's, so a dense screen gets a ring the same size in
/// points rather than in pixels.
pub fn ripple(cx: f32, cy: f32, age: Duration, ink: [f32; 4], scale: f32) -> Vec<QuadInstance> {
    let life = RIPPLE_LIFE.as_secs_f32();
    let t = (age.as_secs_f32() / life).clamp(0.0, 1.0);
    if t >= 1.0 {
        return Vec::new();
    }
    let fade = (1.0 - t).powi(2);
    // The square root again: a drop leaves fast and slows as it goes.
    let reach = RIPPLE_REACH * scale * (0.2 + 0.8 * t.sqrt());
    let mut crest = ink;
    crest[3] = ink[3] * fade * 0.55;
    let mut trough = ink;
    trough[3] = ink[3] * fade;
    vec![
        QuadInstance::ring(cx, cy, reach, crest),
        QuadInstance::ring(cx, cy, reach * 0.68, trough),
    ]
}

/// A small hash of an integer to a number in `0..1`.
///
/// The sparks need a direction each and they have to be the same directions on
/// every frame of one burst and different from one burst to the next, which is
/// what a hash of the index and the seed is. A random number generator would do
/// the same thing with a copy of its state in the view.
fn scatter(seed: u32, index: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B9) ^ index.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2545_F491);
    x ^= x >> 13;
    (x & 0xFFFF) as f32 / 65535.0
}

/// The sparks thrown off a keystroke, `age` after it.
///
/// `seed` picks the directions: one number per burst, so the same burst throws
/// the same sparks in every frame it is drawn and the next one throws different
/// ones. Each spark is a short streak, four pixels long and half as wide, on its
/// way out and slowing -- the square root again, for the same reason.
pub fn sparks(
    cx: f32,
    cy: f32,
    age: Duration,
    ink: [f32; 4],
    seed: u32,
    scale: f32,
) -> Vec<QuadInstance> {
    let life = SPARKS_LIFE.as_secs_f32();
    let t = (age.as_secs_f32() / life).clamp(0.0, 1.0);
    if t >= 1.0 {
        return Vec::new();
    }
    let fade = (1.0 - t).powi(2);
    let reach = 45.0 * scale * t.sqrt();
    let mut out = Vec::with_capacity(SPARKS);
    for index in 0..SPARKS {
        // Upwards more than downwards: a spark falls and an ember rises, and
        // what a keystroke throws goes out and up.
        let angle = scatter(seed, index as u32) * std::f32::consts::TAU;
        let lift = 0.35;
        let dx = angle.cos();
        let dy = angle.sin() - lift;
        let length = (6.0 + scatter(seed, index as u32 + 64) * 6.0) * scale;
        let x = cx + dx * reach - length / 2.0;
        let y = cy + dy * reach - length / 2.0;
        // A streak leans along its own path, which rectangles cannot do: the
        // longer side is the axis of travel rounded to one of the two, and at
        // four pixels the eye reads a direction either way.
        let horizontal = dx.abs() > dy.abs();
        let (w, h) = if horizontal {
            (length, (2.0 * scale).max(2.0))
        } else {
            ((2.0 * scale).max(2.0), length)
        };
        let warm = scatter(seed, index as u32 + 128);
        let colour = [
            ink[0] * 0.35 + 1.0 * 0.65,
            ink[1] * 0.35 + 0.85 * 0.65 * warm.max(0.35),
            ink[2] * 0.35,
            ink[3] * fade,
        ];
        out.push(QuadInstance::flat([x, y, w, h], colour));
    }
    out
}

/// The flame over the caret, `age` after a keystroke.
///
/// Three rectangles stacked, each narrower and shorter than the one below it,
/// which is a candle flame at four pixels wide. It does not move: it *grows* for
/// the first third of its life and then goes out, and the flicker is the alpha
/// of the middle rectangle, which is where a flame is brightest.
pub fn wick(cx: f32, cy: f32, age: Duration, scale: f32) -> Vec<QuadInstance> {
    let life = WICK_LIFE.as_secs_f32();
    let t = (age.as_secs_f32() / life).clamp(0.0, 1.0);
    if t >= 1.0 {
        return Vec::new();
    }
    // Up fast, out slow: the flame reaches its height in a third of the time and
    // spends the rest of the life going out.
    let rise = if t < 0.33 { t / 0.33 } else { 1.0 };
    let fade = if t < 0.33 {
        1.0
    } else {
        (1.0 - (t - 0.33) / 0.67).powi(2)
    };
    let width = (6.0 * scale).max(4.0);
    let base = cy - 3.0 * scale;
    let mut out = Vec::with_capacity(3);
    for (index, (narrower, taller)) in [(1.0, 1.0), (0.7, 1.7), (0.4, 2.2)].iter().enumerate() {
        let w = (width * narrower).max(1.0);
        let h = (6.0 * scale * taller * rise).max(3.0);
        let x = cx - w / 2.0;
        let y = base - h - index as f32 * h * 0.45;
        // A flame is not one colour: the heart is nearly white and the tip is
        // the colour of a coal.
        let heat = [1.0, 0.72 - 0.12 * index as f32, 0.24 + 0.06 * index as f32];
        let alpha = fade * (0.85 - 0.22 * index as f32);
        out.push(QuadInstance::flat(
            [x, y, w, h],
            [heat[0], heat[1], heat[2], alpha],
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: [f32; 4] = [0.8, 0.9, 1.0, 0.9];

    #[test]
    fn a_ripple_is_two_rings_that_spread_and_fade() {
        let half = RIPPLE_LIFE / 2;
        let born = ripple(100.0, 50.0, Duration::ZERO, INK, 1.0);
        let middle = ripple(100.0, 50.0, half, INK, 1.0);
        let late = ripple(100.0, 50.0, RIPPLE_LIFE * 9 / 10, INK, 1.0);
        assert_eq!(born.len(), 2, "a crest and a trough");
        // Each is one rectangle with the ring flag on it, centred on the caret:
        // the circle is the shader's, not a polygon of quads.
        for ring in &born {
            assert_eq!(ring.noise, 3.0);
            assert!((ring.rect[0] + ring.rect[2] / 2.0 - 100.0).abs() < 0.01);
            assert!((ring.rect[1] + ring.rect[3] / 2.0 - 50.0).abs() < 0.01);
        }
        // And the trough is inside the crest.
        assert!(born[0].rect[2] > born[1].rect[2]);

        // How far out a ring reaches, which is half its width.
        let reach = |list: &[QuadInstance]| list[0].rect[2] / 2.0;
        // At nought it is already off the centre -- a drop does not start as a
        // point -- and it spreads from there.
        assert!(reach(&born) > 0.0 && reach(&born) < reach(&middle), "{} {}", reach(&born), reach(&middle));
        assert!(reach(&middle) < reach(&late), "{} {}", reach(&middle), reach(&late));
        assert!(reach(&late) <= RIPPLE_REACH + 1.0, "{}", reach(&late));

        // And fainter as it goes.
        assert!(born[1].color[3] > middle[1].color[3]);
        assert!(middle[1].color[3] > late[1].color[3]);

        // A ripple that is over draws nothing, and a denser display draws it
        // bigger rather than smaller.
        assert!(ripple(0.0, 0.0, RIPPLE_LIFE, INK, 1.0).is_empty());
        let dense = ripple(100.0, 50.0, half, INK, 2.0);
        assert!(reach(&dense) > reach(&middle));
    }

    #[test]
    fn sparks_go_out_and_up_and_are_not_the_same_twice() {
        let burst = sparks(40.0, 30.0, Duration::ZERO, INK, 7, 1.0);
        assert_eq!(burst.len(), SPARKS);
        let mid = sparks(40.0, 30.0, SPARKS_LIFE / 2, INK, 7, 1.0);
        let centre = |list: &[QuadInstance]| {
            list.iter()
                .map(|spark| {
                    (spark.rect[0] + spark.rect[2] / 2.0, spark.rect[1] + spark.rect[3] / 2.0)
                })
                .collect::<Vec<_>>()
        };
        let born_at = centre(&burst);
        let half_way = centre(&mid);
        let spread = |points: &[(f32, f32)]| {
            points
                .iter()
                .map(|(x, y)| ((x - 40.0).powi(2) + (y - 30.0).powi(2)).sqrt())
                .fold(0.0f32, f32::max)
        };
        assert!(spread(&half_way) > spread(&born_at));
        // They rise: the average spark is above where it started.
        let lift = |points: &[(f32, f32)]| {
            points.iter().map(|(_, y)| 30.0 - y).sum::<f32>() / points.len() as f32
        };
        assert!(lift(&half_way) > 0.0, "{}", lift(&half_way));
        // A different seed is a different handful.
        let other = centre(&sparks(40.0, 30.0, SPARKS_LIFE / 2, INK, 8, 1.0));
        assert_ne!(half_way, other);
        // And it goes out exactly at the end of its life.
        assert!(sparks(40.0, 30.0, SPARKS_LIFE, INK, 7, 1.0).is_empty());
        // Four pixels long and shorter than that across, whichever way it lies.
        for spark in &mid {
            assert!(spark.rect[2] >= 1.0 && spark.rect[3] >= 1.0, "{:?}", spark.rect);
            assert!(
                (spark.rect[2] - spark.rect[3]).abs() > 0.5,
                "a streak is not a square: {:?}",
                spark.rect
            );
        }
    }

    #[test]
    fn a_wick_rises_then_goes_out() {
        let start = wick(10.0, 100.0, Duration::ZERO, 1.0);
        assert_eq!(start.len(), 3, "a flame of three rectangles");
        let tall = wick(10.0, 100.0, WICK_LIFE / 3, 1.0);
        let top = |list: &[QuadInstance]| {
            list.iter().map(|part| part.rect[1]).fold(f32::MAX, f32::min)
        };
        // Rising means the coldest, topmost part starts lower and ends higher.
        assert!(top(&tall) < top(&start), "{} {}", top(&tall), top(&start));
        // The tip is hotter in colour than the heart and dimmer in ink.
        assert!(tall[0].color[1] > tall[2].color[1]);
        assert!(tall[0].color[3] > tall[2].color[3]);
        let dying = wick(10.0, 100.0, WICK_LIFE * 9 / 10, 1.0);
        assert!(dying[0].color[3] < tall[0].color[3]);
        assert!(wick(0.0, 0.0, WICK_LIFE, 1.0).is_empty());
    }
}
