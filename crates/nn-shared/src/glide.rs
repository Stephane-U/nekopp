// Neko++ -- a GPU-rendered text editor.
// Copyright (C) 2026 Stéphane Urdy
//
// This program is free software: you can redistribute it and/or modify it under
// the terms of the GNU General Public License as published by the Free Software
// Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful, but WITHOUT
// ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS
// FOR A PARTICULAR PURPOSE. See the GNU General Public License for more
// details.
//
// You should have received a copy of the GNU General Public License along with
// this program. If not, see <https://www.gnu.org/licenses/>.

//! Motion: how a jump in the view becomes a short glide.
//!
//! A glide is two positions and a curve. Nothing here knows what is moving --
//! the wheel, a page turn, the minimap, a tab -- so the same four presets serve
//! every effect, and a test can step the clock instead of waiting.
//!
//! The one rule every curve obeys: a glide that is over is *on* its
//! destination, to the float. A curve that lands a fraction of a pixel short
//! leaves the text half a pixel above the top edge, and a reader sees the line
//! that should be whole.

use std::time::{Duration, Instant};

use crate::theme::Theme;

/// The four curves a glide can follow, chosen once for the whole window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    /// Ease-out cubic over 260 ms: the default, and the one that reads as
    /// weight. Slow enough to be seen as movement rather than as a jump -- a
    /// wheel notch is three lines, and three lines in 180 ms is a flicker.
    Gentle,
    /// Ease-out quad over 90 ms, for a step that has to feel like typing.
    Snappy,
    /// A damped spring over 200 ms, one overshoot, landing exactly.
    Spring,
    /// No curve at all over 140 ms: the frames, and nothing else.
    Linear,
}

impl Motion {
    /// Every preset, in the order the Preferences row steps through them.
    pub const ALL: [Motion; 4] = [
        Motion::Gentle,
        Motion::Snappy,
        Motion::Spring,
        Motion::Linear,
    ];

    /// The name the Preferences row shows and `settings.txt` writes.
    pub fn label(self) -> &'static str {
        match self {
            Motion::Gentle => "Gentle",
            Motion::Snappy => "Snappy",
            Motion::Spring => "Spring",
            Motion::Linear => "Linear",
        }
    }

    /// Reads a name back, for a `settings.txt` written by hand.
    ///
    /// Unknown names fall back to the default rather than failing: a file with
    /// one row nobody recognises is still a file with eighty others that work.
    pub fn parse(text: &str) -> Motion {
        match text.trim().to_ascii_lowercase().as_str() {
            "snappy" => Motion::Snappy,
            "spring" => Motion::Spring,
            "linear" => Motion::Linear,
            _ => Motion::Gentle,
        }
    }

    /// The number of pixels a preset's own duration is measured against.
    ///
    /// Three lines of a 20 px font, which is what one notch of a wheel moves
    /// here: the shortest travel that is meant to be *seen* rather than merely
    /// arrived at.
    pub const NOMINAL_TRAVEL: f32 = 60.0;

    /// The furthest a travel may stretch the preset's clock.
    pub const LONGEST_STRETCH: f32 = 2.0;

    /// The clock a travel of `dy` pixels gets, from this preset.
    pub fn travel_duration(self, dy: f32) -> Duration {
        let travel = dy.abs() / Motion::NOMINAL_TRAVEL;
        let stretch = travel.sqrt().clamp(1.0, Motion::LONGEST_STRETCH);
        self.duration().mul_f32(stretch)
    }

    /// How long a glide between two positions takes.
    pub fn duration(self) -> Duration {
        match self {
            Motion::Gentle => Duration::from_millis(260),
            Motion::Snappy => Duration::from_millis(90),
            Motion::Spring => Duration::from_millis(200),
            Motion::Linear => Duration::from_millis(140),
        }
    }

    /// Where the glide stands at `t` of the way through, `t` in `0..=1`.
    ///
    /// Values above one are the spring's overshoot; callers clamp the *result*
    /// to the document, never the curve.
    pub fn ease(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        // A glide that is over is on its destination, exactly. Every arm ends
        // here, so no curve can land a fraction short of the target.
        if t >= 1.0 {
            return 1.0;
        }
        match self {
            Motion::Gentle => 1.0 - (1.0 - t).powi(3),
            Motion::Snappy => 1.0 - (1.0 - t).powi(2),
            Motion::Linear => t,
            // A damped cosine: it leaves zero at full speed, crosses the
            // target, comes back about six per cent too far, and the `t >= 1`
            // above is what makes it land. 9 is how quick the first crossing
            // is (at t = pi/9, a third of the way through) and 8 is how fast
            // the wobble dies: e^-2.79 is 0.061, which is the six per cent the
            // test below holds it to.
            Motion::Spring => 1.0 - (-8.0 * t).exp() * (9.0 * t).cos(),
        }
    }
}

/// How a panel that appears arrives.
///
/// One row rather than one row per layer: the dock, the menus and the buffers
/// all arrive the same way, and a reader who likes a slide likes it everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transition {
    /// There is nothing to watch: the panel is there on the next frame.
    None,
    /// Full thickness from the first frame, washing over from the page colour.
    Fade,
    /// Full opacity from the first frame, growing out of its edge.
    #[default]
    Slide,
    /// Both at once, and a ninth of the way in already, which is what makes it
    /// read as coming forward rather than as sliding.
    Zoom,
}

impl Transition {
    /// Every preset, in the order the Preferences row steps through them.
    pub const ALL: [Transition; 4] = [
        Transition::None,
        Transition::Fade,
        Transition::Slide,
        Transition::Zoom,
    ];

    /// How much of the panel's thickness it has when it arrives, from 0 to 1.
    pub fn thickness(self, t: f32) -> f32 {
        match self {
            Transition::None | Transition::Fade => 1.0,
            // A zoom starts most of the way there: a panel that grows from
            // nothing but also fades reads as a slide with a wash, and the
            // difference between the two presets is the point of having both.
            Transition::Zoom => 0.88 + 0.12 * t,
            Transition::Slide => t,
        }
    }

    /// How much page colour is still over it, from 0 to 1.
    pub fn wash(self, t: f32) -> f32 {
        match self {
            Transition::None | Transition::Slide => 0.0,
            Transition::Fade | Transition::Zoom => 1.0 - t,
        }
    }

    /// The name the Preferences row shows and `settings.txt` writes.
    pub fn label(self) -> &'static str {
        match self {
            Transition::None => "None",
            Transition::Fade => "Fade",
            Transition::Slide => "Slide",
            Transition::Zoom => "Zoom",
        }
    }

    /// Reads a name back, for a `settings.txt` written by hand.
    pub fn parse(text: &str) -> Transition {
        match text.trim().to_ascii_lowercase().as_str() {
            "none" => Transition::None,
            "fade" => Transition::Fade,
            "zoom" => Transition::Zoom,
            _ => Transition::Slide,
        }
    }
}


/// A position gliding from where it was to where it is going.
///
/// Pure geometry and a start time: the caller owns the frame clock and asks
/// [`Glide::position`] once per frame. Nothing here requests a repaint, which
/// is deliberate -- the one bug that has already cost a core in this program is
/// a deadline that woke the loop with no work behind it.
#[derive(Debug, Clone, Copy)]
pub struct Glide {
    from: f32,
    to: f32,
    started: Instant,
    motion: Motion,
    /// How long this glide takes. The preset's own duration, unless the caller
    /// asked for a shorter one: one line of travel is 90 ms whatever curve was
    /// chosen, or typing after an arrow feels like the window is catching up.
    duration: Duration,
}

impl Glide {
    /// Starts a glide from `from` to `to` at `now`, over the preset's duration.
    pub fn new(from: f32, to: f32, motion: Motion, now: Instant) -> Glide {
        Glide::new_timed(from, to, motion, motion.duration(), now)
    }

    /// Starts a glide whose clock grows with the distance it has to cover.
    ///
    /// The preset is the time a *step* takes -- three lines, which is one notch
    /// of a wheel. A page is thirteen steps, and covering it on the same clock
    /// is a blur with no shape to it: past a certain speed the eye sees a jump
    /// whatever the frames in between. The clock therefore scales with the
    /// square root of the travel, floored at the preset and capped at twice it,
    /// so a notch stays snappy and a page turn is something you can watch
    /// arrive.
    pub fn for_travel(from: f32, to: f32, motion: Motion, now: Instant) -> Glide {
        let duration = motion.travel_duration(to - from);
        Glide::new_timed(from, to, motion, duration, now)
    }

    /// Starts a glide with a duration of its own.
    ///
    /// The curve is unchanged: a line of travel is the same shape as a page,
    /// just shorter, and a reader who picked the spring keeps the spring.
    pub fn new_timed(
        from: f32,
        to: f32,
        motion: Motion,
        duration: Duration,
        now: Instant,
    ) -> Glide {
        Glide {
            from,
            to,
            started: now,
            motion,
            duration: duration.max(Duration::from_millis(1)),
        }
    }

    /// How long this glide takes.
    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// Where the glide is going.
    pub fn target(&self) -> f32 {
        self.to
    }

    /// Moves the destination without restarting the clock.
    ///
    /// A second wheel notch extends the glide rather than replacing it: the
    /// curve continues from where it is, and the speed rises to cover the
    /// longer distance in what is left of the half period. Restarting instead
    /// would make a fast wheel feel like it was dragging behind, one 260 ms
    /// sweep per notch.
    pub fn retarget(&mut self, to: f32) {
        self.to = to;
    }

    /// The position at `now`.
    pub fn position(&self, now: Instant) -> f32 {
        let duration = self.duration.as_secs_f32();
        if duration <= 0.0 {
            return self.to;
        }
        let t = now.saturating_duration_since(self.started).as_secs_f32() / duration;
        let eased = self.motion.ease(t);
        self.from + (self.to - self.from) * eased
    }

    /// Whether the glide has arrived, which is when the caller stops asking for
    /// frames.
    pub fn is_done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= self.duration
    }
}

/// A palette swap on the glide's clock.
///
/// Small on purpose: what a cross-fade is, is "the old colours, the new ones,
/// and a curve between", and putting that in three fields here is what lets it
/// be tested without a window. The window keeps one of these for the length of
/// a swap and asks it for the palette of the frame it is about to draw.
#[derive(Debug, Clone, Copy)]
pub struct Fade {
    /// 0 at the old palette and 1 at the new one, eased by the preset.
    glide: Glide,
    from: Theme,
    to: Theme,
}

impl Fade {
    /// Starts a fade from `from` to `to` at `now`, over the preset's duration.
    pub fn new(from: Theme, to: Theme, motion: Motion, now: Instant) -> Fade {
        Fade {
            glide: Glide::new(0.0, 1.0, motion, now),
            from,
            to,
        }
    }

    /// Starts a fade on a clock of its own.
    pub fn new_timed(
        from: Theme,
        to: Theme,
        motion: Motion,
        duration: Duration,
        now: Instant,
    ) -> Fade {
        Fade {
            glide: Glide::new_timed(0.0, 1.0, motion, duration, now),
            from,
            to,
        }
    }

    /// The palette of the frame at `now`, and whether the fade has finished.
    ///
    /// The last step is exact rather than merely close: a fade that stopped at
    /// 0.999 would leave one unit of the old colour on screen for good.
    pub fn step(&self, now: Instant) -> (Theme, bool) {
        if self.glide.is_done(now) {
            return (self.to, true);
        }
        let t = self.glide.position(now);
        (Theme::blend(self.from, self.to, t), false)
    }

    /// Where the fade is going.
    pub fn target(&self) -> Theme {
        self.to
    }
}

/// The speed a flick carries on at, once the wheel has stopped.
///
/// A wheel notch is a step, not a gesture: forty of them in half a second is a
/// flick, and this is the part that keeps the text moving after the last one.
/// Off by default, because a trackpad already sends momentum of its own and two
/// momenta make the page run away.
#[derive(Debug, Clone, Copy)]
pub struct Inertia {
    /// How far the document was moving, in pixels a millisecond.
    velocity: f32,
    /// How far that would carry once the wheel stops, worked out when the
    /// notch arrived: by the time the glide has landed, the wheel has been
    /// still for longer than the window above, and asking then would always
    /// answer nothing.
    coast: f32,
    /// When the last notch arrived.
    at: Instant,
}

impl Inertia {
    /// The gap between two notches past which nothing is added up.
    ///
    /// A reader who waits longer than this is scrolling deliberately, notch by
    /// notch, and a fling on top of that would overshoot everything they aimed
    /// at. Eighty milliseconds is about the gap a hand leaves at the end of a
    /// flick.
    pub const WINDOW: Duration = Duration::from_millis(80);

    /// How long the coast after the last notch lasts.
    pub const COAST: Duration = Duration::from_millis(420);

    /// The fastest a coast may be, in pixels a second.
    ///
    /// A page of text is about 800 pixels: this is a little over two pages a
    /// second, which is fast and still readable. Without a ceiling a trackpad
    /// that reports a big delta would throw the document across the file.
    pub const MAX_SPEED: f32 = 1800.0;

    /// Records a notch of `dy` pixels at `now`, or forgets the one before if it
    /// was too long ago to be part of the same movement.
    pub fn notch(previous: Option<Inertia>, dy: f32, now: Instant) -> Inertia {
        let velocity = match previous {
            Some(last) if now.saturating_duration_since(last.at) < Inertia::WINDOW => {
                let elapsed = now
                    .saturating_duration_since(last.at)
                    .as_secs_f32()
                    .max(0.001);
                // A running average rather than the last pair alone: one slow
                // notch in the middle of a flick should slow the coast, not
                // stop it dead.
                let speed = dy / elapsed;
                last.velocity * 0.35 + speed * 0.65
            }
            // A lone notch, or one after a pause: no speed yet. Coasting after
            // a single click of the wheel would carry a reader past the line
            // they were aiming at.
            _ => 0.0,
        };
        Inertia {
            velocity,
            coast: Inertia::travel(velocity),
            at: now,
        }
    }

    /// The distance a speed carries over the coast, in pixels.
    ///
    /// Half the speed times the length of the coast is the area under a ramp
    /// down to nothing, which is the shape of the ease-out the glide uses.
    /// Below a walking pace there is no coast at all: a reader turning the
    /// wheel a notch at a time is aiming at a line, not throwing the page.
    fn travel(velocity: f32) -> f32 {
        let speed = velocity.clamp(-Inertia::MAX_SPEED, Inertia::MAX_SPEED);
        if speed.abs() < 120.0 {
            return 0.0;
        }
        speed * Inertia::COAST.as_secs_f32() * 0.5
    }

    /// How far the coast would carry, in pixels, and which way.
    ///
    /// Zero when the flick was too slow to be one.
    pub fn coast(&self) -> f32 {
        self.coast
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curve_starts_at_zero_and_lands_exactly_on_one() {
        for motion in Motion::ALL {
            assert_eq!(motion.ease(0.0), 0.0, "{:?} did not start at zero", motion);
            assert_eq!(
                motion.ease(1.0),
                1.0,
                "{:?} did not land exactly on its target",
                motion
            );
            // Past the end is the end: a caller that overshoots the clock by a
            // frame must not see the curve carry on.
            assert_eq!(motion.ease(1.5), 1.0, "{:?} kept going past one", motion);
        }
    }

    #[test]
    fn the_eased_curves_never_go_backwards() {
        // The spring is the exception and is checked on its own below; these
        // three are what a reader sees as "smooth" rather than "bouncy".
        for motion in [Motion::Gentle, Motion::Snappy, Motion::Linear] {
            let mut last = 0.0;
            for step in 0..=100 {
                let value = motion.ease(step as f32 / 100.0);
                assert!(
                    value >= last - f32::EPSILON,
                    "{:?} went backwards at {}",
                    motion,
                    step
                );
                last = value;
            }
        }
    }

    #[test]
    fn the_spring_overshoots_and_still_lands() {
        let mut peak: f32 = 0.0;
        for step in 0..100 {
            peak = peak.max(Motion::Spring.ease(step as f32 / 100.0));
        }
        assert!(
            peak > 1.02,
            "the spring did not overshoot: its peak was {peak}"
        );
        assert!(
            peak < 1.12,
            "the spring overshot too far: its peak was {peak}"
        );
        assert_eq!(Motion::Spring.ease(1.0), 1.0);
    }

    #[test]
    fn a_glide_is_on_its_target_when_it_says_it_is_done() {
        let start = Instant::now();
        for motion in Motion::ALL {
            let glide = Glide::new(10.0, 110.0, motion, start);
            let end = start + motion.duration();
            assert_eq!(glide.position(start), 10.0, "{:?} did not start", motion);
            assert_eq!(
                glide.position(end),
                110.0,
                "{:?} did not land on its target",
                motion
            );
            assert!(glide.is_done(end), "{:?} was not done at its own end", motion);
            assert!(
                !glide.is_done(start),
                "{:?} claimed to be done before it started",
                motion
            );
        }
    }

    #[test]
    fn a_long_travel_gets_a_longer_clock_than_a_notch() {
        let start = Instant::now();
        // One notch is the travel the preset is written for, and it is not
        // stretched: a wheel that took 600 ms a notch would be unusable.
        let notch = Glide::for_travel(0.0, 60.0, Motion::Gentle, start);
        assert_eq!(notch.duration(), Motion::Gentle.duration());

        // A page is longer, and still bounded.
        let page = Glide::for_travel(0.0, 800.0, Motion::Gentle, start);
        assert!(
            page.duration() > notch.duration(),
            "a page took no longer than a notch"
        );
        let ceiling = Motion::Gentle.duration().mul_f32(Motion::LONGEST_STRETCH);
        assert!(page.duration() <= ceiling, "{:?}", page.duration());

        // The far end of a file is the ceiling, not a multiple of it.
        let file = Glide::for_travel(0.0, 100_000.0, Motion::Gentle, start);
        assert_eq!(file.duration(), ceiling);
        // And a small move is never quicker than the preset: a two-line nudge
        // is already as fast as this preset goes.
        let nudge = Glide::for_travel(0.0, 4.0, Motion::Gentle, start);
        assert_eq!(nudge.duration(), Motion::Gentle.duration());
    }

    #[test]
    fn retargeting_keeps_the_clock_and_moves_the_destination() {
        let start = Instant::now();
        let mut glide = Glide::new(0.0, 100.0, Motion::Gentle, start);
        let halfway = start + Motion::Gentle.duration() / 2;
        let before = glide.position(halfway);
        glide.retarget(300.0);
        assert_eq!(glide.target(), 300.0);
        let after = glide.position(halfway);
        assert!(
            after > before,
            "the retarget did not pull the position forward: {before} -> {after}"
        );
        assert_eq!(glide.position(start + Motion::Gentle.duration()), 300.0);
    }

    #[test]
    fn a_shorter_duration_keeps_the_curve_and_lands_on_time() {
        // One line of travel is 90 ms whatever was chosen: the same curve,
        // measured against a shorter clock. A spring still springs.
        let start = Instant::now();
        let short = Duration::from_millis(90);
        for motion in Motion::ALL {
            let glide = Glide::new_timed(0.0, 20.0, motion, short, start);
            assert_eq!(glide.duration(), short);
            assert_eq!(glide.position(start), 0.0);
            assert_eq!(glide.position(start + short), 20.0);
            assert!(glide.is_done(start + short), "{:?} overran", motion);
            assert!(!glide.is_done(start + short / 2), "{:?} was early", motion);
            // Halfway through a 90 ms glide is halfway in the curve, not in
            // the preset's own 260: the shape is the same, the clock is not.
            // The spring is past its target by the midpoint -- that is what an
            // overshoot is -- so the ceiling here is a sanity bound, not a rule.
            let mid = glide.position(start + short / 2);
            assert!(mid > 0.0 && mid < 24.0, "{:?} stood still at {mid}", motion);
        }
    }

    #[test]
    fn a_fade_starts_on_the_old_palette_and_ends_on_the_new_one() {
        let start = Instant::now();
        let fade = Fade::new_timed(
            Theme::DARK,
            Theme::LIGHT,
            Motion::Linear,
            Duration::from_millis(200),
            start,
        );
        // The first frame is the palette the reader had, not a blend of it.
        let (first, done) = fade.step(start);
        assert_eq!(first, Theme::DARK);
        assert!(!done);

        // Halfway is strictly between the two, and it is a real blend rather
        // than one of the ends: the background of the dark theme is not the
        // background of the light one.
        let (half, done) = fade.step(start + Duration::from_millis(100));
        assert!(!done);
        assert_ne!(half, Theme::DARK);
        assert_ne!(half, Theme::LIGHT);
        assert!(half.background.0 > Theme::DARK.background.0);
        assert!(half.background.0 < Theme::LIGHT.background.0);

        // The last frame is the new palette exactly, and it says so.
        let (last, done) = fade.step(start + Duration::from_millis(200));
        assert!(done);
        assert_eq!(last, Theme::LIGHT);
        assert_eq!(fade.target(), Theme::LIGHT);
        // And it stays there: a deadline that has passed does not go back.
        assert_eq!(fade.step(start + Duration::from_secs(9)), (Theme::LIGHT, true));
    }

    #[test]
    fn a_slow_wheel_does_not_coast_and_a_flick_does() {
        let start = Instant::now();
        // One notch, then eighty milliseconds later another: deliberate, so
        // the coast is nothing.
        let one = Inertia::notch(None, 60.0, start);
        assert!(one.coast().abs() < 1.0, "one notch coasted");
        let same = Inertia::notch(Some(one), 60.0, start + Duration::from_millis(80));
        assert!(same.coast().abs() < 1.0, "a step-by-step wheel coasted");

        // Four notches 16 ms apart are a flick: the coast is real, it goes the
        // way the wheel went, and it is bounded.
        let mut flick = Inertia::notch(None, 60.0, start);
        for step in 1..4 {
            flick = Inertia::notch(
                Some(flick),
                60.0,
                start + Duration::from_millis(16 * step),
            );
        }
        let coast = flick.coast();
        assert!(coast > 100.0, "a flick did not coast: {coast}");
        assert!(coast < 800.0, "the coast was unbounded: {coast}");
        // The distance does not decay on its own: it is decided at the notch,
        // because the glide lands long after the wheel has stopped.
        assert_eq!(flick.coast(), coast);
    }

    #[test]
    fn the_coast_never_exceeds_its_ceiling() {
        let start = Instant::now();
        let one = Inertia::notch(None, 4000.0, start);
        let two = Inertia::notch(Some(one), 4000.0, start + Duration::from_millis(16));
        let coast = two.coast();
        assert!(
            coast <= Inertia::MAX_SPEED * Inertia::COAST.as_secs_f32(),
            "the coast was not capped: {coast}"
        );
    }

    #[test]
    fn the_names_round_trip_through_the_settings_file() {
        for motion in Motion::ALL {
            assert_eq!(Motion::parse(motion.label()), motion);
        }
        // A hand-written file has its own spelling, and an unknown one is not
        // allowed to make the file unreadable.
        assert_eq!(Motion::parse("  SNAPPY "), Motion::Snappy);
        assert_eq!(Motion::parse("wobble"), Motion::Gentle);
    }
}
