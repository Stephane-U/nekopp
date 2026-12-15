//! Glyph drawing of our own: an atlas, the instances a glyph becomes, and the
//! projection those instances are drawn through.
//!
//! cosmic-text keeps the hard half -- shaping, line breaking, the subpixel
//! positions a run hands out -- and glyphon has been drawing the result. That
//! last part is the one thing the 3D rows cannot borrow: glyphon's shader is not
//! ours, so no amount of our code can make a letter lean. This module is the
//! replacement, one piece at a time, and it starts with the two halves that need
//! no GPU at all: where a rasterised glyph goes in the atlas, and the rectangle
//! it becomes on screen.
//!
//! Nothing draws through it yet; see `planning/animations-plan.md`, "The long
//! road", for the order the rest arrives in.

/// Where a rasterised glyph sits in the atlas: `[left, top, width, height]`.
pub type Cell = [u32; 4];

/// A shelf packer for glyph images.
///
/// Glyphs arrive a few dozen at a time and are mostly small; a shelf packer is
/// what glyphon uses and what the shapes want here: one row is filled left to
/// right until the next glyph does not fit, then a new row starts under the
/// tallest one so far. It wastes the space under a short glyph in a row of tall
/// ones, which is the price of never moving anything once it is drawn.
#[derive(Debug, Clone)]
pub struct Shelf {
    width: u32,
    height: u32,
    /// The left edge of the next glyph on the current shelf.
    x: u32,
    /// The top edge of the current shelf.
    y: u32,
    /// The height of the current shelf: the tallest glyph on it.
    tall: u32,
}

impl Shelf {
    /// An empty atlas of `width` by `height`.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            x: 0,
            y: 0,
            tall: 0,
        }
    }

    /// The atlas's own size, which grows when it is doubled.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Puts a `w` by `h` glyph in the atlas, or answers nothing when it is full.
    ///
    /// A glyph wider or taller than the whole atlas is refused rather than
    /// wrapped: a 400-pixel emoji in a 256-pixel atlas is not a packing problem,
    /// it is an atlas that is too small, and the caller doubles it.
    pub fn allocate(&mut self, w: u32, h: u32) -> Option<Cell> {
        if w == 0 || h == 0 || w > self.width || h > self.height {
            return None;
        }
        if self.x + w > self.width {
            // A new shelf, under the tallest glyph of the one just finished.
            self.y += self.tall;
            self.x = 0;
            self.tall = 0;
        }
        if self.y + h > self.height {
            return None;
        }
        let cell = [self.x, self.y, w, h];
        self.x += w;
        self.tall = self.tall.max(h);
        Some(cell)
    }

    /// Doubles the atlas, keeping every glyph where it was.
    ///
    /// The packer's own cursor does not move: the shelves already filled stay
    /// filled, and the doubled height is room for the ones that follow. A packer
    /// that reset would draw every glyph again, in a second atlas, at the cost of
    /// a frame's work in the middle of a scroll.
    pub fn grow(&mut self) {
        self.height *= 2;
    }
}

/// A glyph as the vertex shader wants it: a rectangle in the window, the patch of
/// atlas it reads, and its colour.
///
/// One instance per glyph rather than six vertices per glyph: the quad's own
/// corners are the shader's business, and a glyph is a rectangle, so the only
/// thing that changes between two of them is the four numbers here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphInstance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub colour: [f32; 4],
}

impl GlyphInstance {
    /// The instance a glyph becomes at `(x, y)`, given its cell in the atlas.
    ///
    /// The uv rectangle is the cell divided by the atlas, so the shader needs no
    /// knowledge of the atlas's size: a grown atlas is a new set of numbers, not
    /// a new pipeline.
    pub fn new(rect: [f32; 4], cell: Cell, atlas: (u32, u32), colour: [f32; 4]) -> Self {
        let (width, height) = (atlas.0.max(1) as f32, atlas.1.max(1) as f32);
        let [left, top, w, h] = cell;
        Self {
            rect,
            uv: [
                left as f32 / width,
                top as f32 / height,
                (left + w) as f32 / width,
                (top + h) as f32 / height,
            ],
            colour,
        }
    }
}

/// A 4x4 matrix in column-major order, which is what a uniform buffer wants.
///
/// The window is drawn in pixels with the origin at the top left, and the
/// projection is what turns that into the clip space the GPU expects. With no
/// tilt it is a scale and a flip; with a tilt it is the same, times a perspective
/// that brings the far edge in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection(pub [f32; 16]);

impl Projection {
    /// The window as it is today: a pixel space, y downwards, no perspective.
    pub fn ortho(width: f32, height: f32) -> Self {
        let (w, h) = (width.max(1.0), height.max(1.0));
        Self([
            2.0 / w,
            0.0,
            0.0,
            0.0,
            0.0,
            -2.0 / h,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            -1.0,
            1.0,
            0.0,
            1.0,
        ])
    }

    /// The same, with the plane leaned about the x axis by `degrees`.
    ///
    /// Positive leans the bottom of the window towards the reader and pushes the
    /// top away. Written out rather than composed from a rotation and a
    /// perspective: the divide has to be carried in `w`, and a rotation that is
    /// then divided is a different matrix from the one the GPU wants. The eye is
    /// one window height away, at the middle of the window -- nearer and a menu
    /// is a trapezoid rather than a panel, further and nothing is visible.
    ///
    /// Worked out for a pixel `(x, y)`: `r = y - cy` goes away from the reader by
    /// `r sin`, which puts `1 - r sin / eye` in `w`; `r` itself shortens to
    /// `r cos`; `x` reaches the eye divided by that `w`. The window's own
    /// projection is applied to the result.
    pub fn tilt(self, degrees: f32, width: f32, height: f32) -> Self {
        if degrees == 0.0 {
            return self;
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let (w, h) = (width.max(1.0), height.max(1.0));
        let cy = h / 2.0;
        let eye = h;
        Self([
            2.0 / w,
            0.0,
            0.0,
            0.0,
            0.0,
            -2.0 * cos / h,
            0.0,
            -sin / eye,
            0.0,
            0.0,
            1.0,
            0.0,
            -1.0,
            2.0 * cy * cos / h,
            0.0,
            1.0 + cy * sin / eye,
        ])
    }

    /// This matrix applied after `other`.
    pub fn then(self, other: Self) -> Self {
        let mut out = [0.0; 16];
        for column in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0;
                for at in 0..4 {
                    // Column-major: `other.0[at * 4 + row]` is row `row` of
                    // column `at`, and `self.0[column * 4 + at]` the same in this
                    // one.
                    sum += other.0[at * 4 + row] * self.0[column * 4 + at];
                }
                out[column * 4 + row] = sum;
            }
        }
        Self(out)
    }

    /// Where a pixel lands in clip space, divided through by w.
    ///
    /// The tests use it, and so does anything that needs to know whether a tilted
    /// panel is still inside the window.
    pub fn apply(&self, x: f32, y: f32) -> [f32; 2] {
        let m = &self.0;
        let w = m[3] * x + m[7] * y + m[15];
        let x = m[0] * x + m[4] * y + m[12];
        let y = m[1] * x + m[5] * y + m[13];
        [x / w, y / w]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shelves_fill_left_to_right_and_open_under_the_tallest_glyph() {
        let mut shelf = Shelf::new(64, 64);
        assert_eq!(shelf.allocate(10, 12), Some([0, 0, 10, 12]));
        assert_eq!(shelf.allocate(10, 8), Some([10, 0, 10, 8]));
        // The next one does not fit on the shelf, so it goes under the tallest
        // glyph of the one just filled -- twelve, not eight.
        assert_eq!(shelf.allocate(50, 6), Some([0, 12, 50, 6]));
    }

    #[test]
    fn a_glyph_past_the_atlas_is_refused_rather_than_wrapped() {
        let mut shelf = Shelf::new(32, 32);
        assert!(shelf.allocate(32, 10).is_some());
        // The shelf is full and the next one starts at ten, which leaves 22.
        assert!(shelf.allocate(32, 30).is_none());
        // Twice the atlas's height is not a packing problem.
        assert!(shelf.allocate(8, 33).is_none());
        // And nothing is zero-sized.
        assert!(shelf.allocate(0, 4).is_none());
    }

    #[test]
    fn growing_the_atlas_keeps_every_glyph_where_it_was() {
        let mut shelf = Shelf::new(16, 16);
        assert_eq!(shelf.allocate(16, 16), Some([0, 0, 16, 16]));
        assert!(shelf.allocate(16, 16).is_none());
        shelf.grow();
        assert_eq!(shelf.size(), (16, 32));
        // The cursor is where it was -- at the start of a new shelf under the
        // first -- so the next glyph lands under the one already drawn.
        assert_eq!(shelf.allocate(16, 16), Some([0, 16, 16, 16]));
    }

    #[test]
    fn an_instance_carries_the_cell_into_atlas_coordinates() {
        let instance = GlyphInstance::new([10.0, 20.0, 8.0, 9.0], [16, 32, 8, 9], (64, 128), [1.0, 0.5, 0.25, 1.0]);
        assert_eq!(instance.rect, [10.0, 20.0, 8.0, 9.0]);
        assert_eq!(instance.uv, [0.25, 0.25, 0.375, 0.3203125]);
        assert_eq!(instance.colour, [1.0, 0.5, 0.25, 1.0]);
    }

    #[test]
    fn the_ortho_projection_is_the_window_and_nothing_else() {
        let projection = Projection::ortho(100.0, 50.0);
        // Top left is the top left of clip space, bottom right the bottom right.
        assert_eq!(projection.apply(0.0, 0.0), [-1.0, 1.0]);
        assert_eq!(projection.apply(100.0, 50.0), [1.0, -1.0]);
        // The middle is the middle.
        assert_eq!(projection.apply(50.0, 25.0), [0.0, 0.0]);
    }

    #[test]
    fn a_tilt_brings_one_edge_in_and_pushes_the_other_out() {
        let height = 400.0;
        let flat = Projection::ortho(600.0, height);
        let tilted = flat.tilt(12.0, 600.0, height);
        // The top of the window is further away, so it shrinks towards the
        // middle; the bottom comes towards the reader and grows.
        let top = tilted.apply(0.0, 0.0)[0].abs();
        let bottom = tilted.apply(0.0, height)[0].abs();
        assert!(top < 1.0, "the top edge should be inside the window: {top}");
        assert!(bottom > 1.0, "the bottom edge should overhang: {bottom}");
        // A zero tilt is the identity, not a near miss.
        assert_eq!(flat.tilt(0.0, 600.0, height), flat);
    }

    #[test]
    fn a_tilt_keeps_the_middle_of_the_window_where_it_was() {
        let height = 400.0;
        let tilted = Projection::ortho(600.0, height).tilt(9.0, 600.0, height);
        let middle = tilted.apply(300.0, height / 2.0);
        assert!(middle[0].abs() < 0.001, "{middle:?}");
        assert!(middle[1].abs() < 0.001, "{middle:?}");
    }
}
