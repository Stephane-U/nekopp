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

//! The render pass.
//!
//! Owns every GPU resource that outlives a frame and knows how to draw one frame
//! of the editor into a texture view. It does not know about windows or surfaces,
//! which is what lets the benchmark drive it offscreen.

use cosmic_text::{FontSystem, SwashCache};
use glyphon::{Cache, Resolution, TextArea, TextAtlas, TextRenderer, Viewport};
use nn_core::Editor;
use nn_shared::dock::Panel;

use crate::pluginpanel::PluginPanels;

use crate::browser::Browser;
use crate::changelog::ChangeHistory;
use crate::charset::CharPanel;
use crate::chrome::Chrome;
use crate::complete::{CompletionPopup, ParamHint};
use crate::context::ContextMenu;
use crate::about::AboutBox;
use crate::confirm::Confirm;
use crate::peeker::DocumentPeeker;
use crate::findbar::FindBar;
use crate::finddialog::FindDialog;
use crate::folder::FolderPanel;
use crate::functionlist::FunctionList;
use crate::layout::{self, Docked, Rect, Split};
use crate::menu::MenuBar;
use crate::pluginlist::PluginList;
use crate::prefs::Preferences;
use crate::playground::Playground;
use crate::print::PrintPreview;
use crate::styles::StyleConfigurator;
use crate::udldialog::UdlDialog;
use crate::shortcuts::Shortcuts;
use crate::prompt::PromptBar;
use crate::iconrender::IconRenderer;
use crate::quad::QuadRenderer;
use crate::theme::{Theme, ToGpu};
use crate::docpanel::DocumentPanel;
use crate::results::ResultsPanel;
use crate::statusbar::StatusBar;
use crate::tabbar::TabBar;
use crate::toolbar::Toolbar;
use crate::toolbarlist::ToolbarList;
use crate::hashdialog::HashDialog;
use crate::tooltip::Tooltip;
use crate::view::EditorView;

/// The font size every piece of window furniture is shaped with, at scale 1.
///
/// The menu bar, the toolbar, the tab strip, the status bar and the panels are
/// built at startup with the metrics this implies, and are rebuilt only when the
/// display's density changes. Zoom does not touch them, which is deliberate: zoom
/// is a property of the document, not of the window. Notepad++ behaves the same
/// way — `Ctrl` and the wheel make the text bigger and leave the furniture where
/// it is — and it is the only reading that makes sense, because a menu bar that
/// grew with the font would push the text off the bottom of the window at 40px.
pub const UI_FONT_SIZE: f32 = 15.0;

/// The line height every piece of window furniture is laid out with.
///
/// Must match the metrics the chrome widgets are constructed with in `main.rs`;
/// the two are kept in step by that file using these constants rather than
/// repeating the numbers. The renderer needs the value because it is what turns
/// a bar's height into a number of pixels, and it must not be the document's
/// line height: the bars would grow while their text stayed 15px, which is what
/// left the menu bar 59px tall with a 15px label pinned to its top edge.
pub const UI_LINE_HEIGHT: f32 = 20.0;

/// The two numbers the window furniture is built with, at one display density.
///
/// A pair rather than two parameters because they are always needed together and
/// always in the same ratio: a caller that scaled the line height and forgot the
/// font size would get a bar with a 15px label floating in a 40px row, which is
/// exactly the fault the constants above were split apart to stop.
///
/// Rounded to whole pixels, because that is the size the glyphs are rasterised
/// at and a fractional one lands on half a pixel: `cosmic-text` will honour 18.75
/// but the stems come out smeared where 19 would have been sharp. The rounding is
/// the reason this is not simply a multiplier kept in `State`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiMetrics {
    /// The size every piece of furniture is shaped at, in pixels.
    pub font_size: f32,
    /// The height of one row of it, in pixels.
    pub line_height: f32,
}

impl UiMetrics {
    /// The furniture metrics a display of `scale` density asks for, at the size
    /// the constants name.
    pub fn at(scale: f32) -> Self {
        Self::at_size(scale, UI_FONT_SIZE)
    }

    /// The furniture metrics for a display of `scale` density and an interface
    /// size of `size` pixels at scale 1.
    ///
    /// The line height follows the size by the same four-thirds the document
    /// uses, so one number describes the whole window and a reader who raises it
    /// gets rows that hold their labels rather than labels that overlap. At the
    /// default it is fifteen and twenty -- `UI_FONT_SIZE` and `UI_LINE_HEIGHT`
    /// exactly -- which is why the row can be said to change nothing until it is
    /// moved.
    pub fn at_size(scale: f32, size: f32) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let size = if size.is_finite() && size > 0.0 {
            size
        } else {
            UI_FONT_SIZE
        };
        let font_size = (size * scale).round();
        Self {
            font_size,
            line_height: (font_size * 4.0 / 3.0).round(),
        }
    }

    /// How far this is from the size the constants describe.
    ///
    /// Read back off the line height rather than kept as a third field: it is the
    /// number the icons and the hit tests are scaled by, and two answers to "how
    /// big is everything" would be one too many.
    pub fn scale(self) -> f32 {
        self.line_height / UI_LINE_HEIGHT
    }

    /// The metrics `cosmic-text` wants for a buffer of this furniture.
    pub fn metrics(self) -> cosmic_text::Metrics {
        cosmic_text::Metrics::new(self.font_size, self.line_height)
    }
}

/// How much larger than the plain furniture a set of metrics is.
///
/// The widgets are handed `cosmic_text::Metrics` and nothing else, so this is how
/// one of them asks "how big am I" when it has a length to lay out that is not
/// text: a tab's minimum width, a dialog's narrowest box, the column a folder tree
/// takes. Every one of those was a constant in pixels, and every one of them
/// clipped its content the moment the text around it doubled.
pub fn scale_of(metrics: cosmic_text::Metrics) -> f32 {
    if metrics.line_height > 0.0 {
        metrics.line_height / UI_LINE_HEIGHT
    } else {
        1.0
    }
}

impl Default for UiMetrics {
    fn default() -> Self {
        Self::at(1.0)
    }
}

/// The advance width of one character of the window furniture, at `metrics`.
///
/// The chrome widgets lay their right-aligned runs out in cells -- the status
/// bar's encoding, its end-of-line and its insert/overwrite label sit at the
/// window's edge by counting characters -- so a cell that is not the width the
/// font actually advances puts the last of them past that edge, where the frame
/// clips them. The document's cell is a different number whenever the interface
/// size is not the text size, which is why this measures its own rather than
/// borrowing the editor's.
pub fn cell_width(font_system: &mut FontSystem, metrics: cosmic_text::Metrics) -> f32 {
    const SAMPLE: &str = "0123456789";
    let mut buffer = cosmic_text::Buffer::new_empty(metrics);
    buffer.set_size(None, None);
    buffer.set_text(
        SAMPLE,
        &cosmic_text::Attrs::new().family(cosmic_text::Family::Monospace),
        cosmic_text::Shaping::Basic,
        None,
    );
    buffer.shape_until_scroll(font_system, false);
    let width = buffer
        .layout_runs()
        .next()
        .map(|run| run.line_w)
        .unwrap_or(0.0);
    if width > 0.0 {
        width / SAMPLE.len() as f32
    } else {
        // Nothing shaped: a rough monospace cell is still better than one pixel.
        metrics.font_size * 0.6
    }
}

/// One pane's mutable state, as the renderer needs it.
///
/// A struct rather than three parameters because the renderer takes a slice of
/// them: one entry for a single view, two for a split. The borrow checker is the
/// reason it is a slice of disjoint field borrows rather than a method on the
/// application state.
pub struct PaneRef<'a> {
    pub editor: &'a mut Editor,
    pub view: &'a mut EditorView,
    pub tabs: &'a mut TabBar,
}

/// The padding inside a docked panel's name strip, in pixels.
const DOCK_PADDING: f32 = 8.0;

/// The rectangle a panel's name is written in, inside its title bar.
fn title_text_rect(rect: Rect) -> Rect {
    let title = layout::title_rect(rect);
    Rect {
        x: title.x + DOCK_PADDING,
        y: title.y,
        width: (title.width - 2.0 * DOCK_PADDING).max(1.0),
        height: title.height,
    }
}

/// Queues the strips every placed panel wears: its splitter against the text and
/// the rule under its name.
///
/// A free function rather than a method so it can hold `&mut QuadRenderer` while
/// the frame's other fields stay borrowable.
fn push_dock_frames(
    quads: &mut QuadRenderer,
    tilt: &mut QuadRenderer,
    docked: &Docked,
    theme: &Theme,
    leaning: Option<Panel>,
) {
    for (panel, rect) in &docked.slots {
        let Some(edge) = docked.edge(*panel) else {
            continue;
        };
        // A panel that is leaning is a batch of its own: one projection per
        // draw, and the flat batch has the window's.
        let quads = if leaning == Some(*panel) {
            &mut *tilt
        } else {
            &mut *quads
        };
        let title = layout::title_rect(*rect);
        quads.push(
            title.x,
            title.y,
            title.width,
            title.height,
            theme.bar_background.to_linear(),
        );
        // A hairline under the name, so the strip reads as a bar rather than as
        // the first row of the list.
        quads.push(
            title.x,
            title.y + title.height - 1.0,
            title.width,
            1.0,
            theme.bar_border.to_linear(),
        );
        let grip = layout::grip_rect(*rect, edge);
        quads.push(
            grip.x,
            grip.y,
            grip.width,
            grip.height,
            theme.bar_border.to_linear(),
        );
    }
}

/// The same for a floating panel, which wears a frame all the way round: nothing
/// behind it belongs to it, so it needs an edge of its own.
fn push_float_frames(quads: &mut QuadRenderer, docked: &Docked, theme: &Theme) {
    for (_, rect) in &docked.floats {
        quads.push(
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            theme.background.to_linear(),
        );
        let title = layout::title_rect(*rect);
        quads.push(
            title.x,
            title.y,
            title.width,
            title.height,
            theme.bar_background.to_linear(),
        );
        // One rectangle round the whole float, drawn as four thin ones: the quad
        // renderer has no outline.
        for (x, y, width, height) in [
            (rect.x, rect.y, rect.width, 1.0),
            (rect.x, rect.y + rect.height - 1.0, rect.width, 1.0),
            (rect.x, rect.y, 1.0, rect.height),
            (rect.x + rect.width - 1.0, rect.y, 1.0, rect.height),
        ] {
            quads.push(x, y, width, height, theme.bar_border.to_linear());
        }
    }
}

/// The same text areas, every colour held back by `alpha`.
///
/// The chrome's glyphs are drawn from `default_color` rather than per-span
/// colours, so one pass over the areas is enough to fade a whole menu's text.
/// The custom glyphs are left alone: they are the tick and the arrow, they are
/// a dozen pixels of ink, and at the 15 per cent the row can take they do not
/// read differently enough to be worth owning a copy of the slice for.
fn faded(mut areas: Vec<glyphon::TextArea<'_>>, alpha: f32) -> Vec<glyphon::TextArea<'_>> {
    if alpha >= 1.0 {
        return areas;
    }
    for area in &mut areas {
        let colour = area.default_color;
        area.default_color = cosmic_text::Color::rgba(
            colour.r(),
            colour.g(),
            colour.b(),
            (f32::from(colour.a()) * alpha).round() as u8,
        );
    }
    areas
}

/// A glyphon colour as the linear RGBA our own pass wants.
///
/// cosmic-text hands out sRGB bytes; the atlas and the shader work in linear
/// light, which is what `Theme::to_linear` already gives the rectangles.
fn linear(colour: cosmic_text::Color) -> [f32; 4] {
    let channel = |value: u8| {
        let s = f32::from(value) / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    [
        channel(colour.r()),
        channel(colour.g()),
        channel(colour.b()),
        f32::from(colour.a()) / 255.0,
    ]
}

fn place_areas(
    glyphs: &mut crate::glyphs::GlyphRenderer,
    font_system: &mut cosmic_text::FontSystem,
    swash_cache: &mut cosmic_text::SwashCache,
    areas: &[TextArea<'_>],
    dy: f32,
    alpha: f32,
) -> usize {
        let mut placed = Vec::new();
        for area in areas {
            let mut colour = linear(area.default_color);
            // The page that is turning fades as it goes: a leaf that vanishes
            // edge-on is a leaf nobody saw leave.
            colour[3] *= alpha;
            let bounds = [
                area.bounds.left.max(0) as f32,
                area.bounds.top.max(0) as f32,
                area.bounds.right as f32,
                area.bounds.bottom as f32,
            ];
            for run in area.buffer.layout_runs() {
                for glyph in run.glyphs {
                    let physical =
                        glyph.physical((area.left, area.top + dy + run.line_y), area.scale);
                    placed.push((physical, colour, bounds));
                }
            }
        }
        let mut queued = 0;
        for (glyph, colour, bounds) in placed {
            let Some(image) = swash_cache.get_image(font_system, glyph.cache_key)
            else {
                continue;
            };
            if image.content != cosmic_text::SwashContent::Mask {
                continue;
            }
            let placement = image.placement;
            if placement.width == 0 || placement.height == 0 {
                continue;
            }
            let mut x = glyph.x + placement.left;
            let mut y = glyph.y - placement.top;
            let mut width = placement.width as i32;
            let mut height = placement.height as i32;
            let (mut left, mut top) = (0, 0);
            // Off the box entirely: nothing to draw.
            if (x as f32) > bounds[2] || ((x + width) as f32) < bounds[0] {
                continue;
            }
            if (y as f32) > bounds[3] || ((y + height) as f32) < bounds[1] {
                continue;
            }
            if (x as f32) < bounds[0] {
                let shift = bounds[0] as i32 - x;
                x = bounds[0] as i32;
                width -= shift;
                left = shift;
            }
            if (x + width) as f32 > bounds[2] {
                width = bounds[2] as i32 - x;
            }
            if (y as f32) < bounds[1] {
                let shift = bounds[1] as i32 - y;
                y = bounds[1] as i32;
                height -= shift;
                top = shift;
            }
            if (y + height) as f32 > bounds[3] {
                height = bounds[3] as i32 - y;
            }
            if width <= 0 || height <= 0 {
                continue;
            }
            // The clipped patch of the image: one byte per texel, row by row.
            let stride = placement.width as usize;
            let mut coverage = Vec::with_capacity((width * height) as usize);
            for row in top..top + height {
                let from = row as usize * stride + left as usize;
                coverage.extend_from_slice(&image.data[from..from + width as usize]);
            }
            let rect = [
                x as f32,
                y as f32,
                width as f32,
                height as f32,
            ];
            if glyphs
                .place(&coverage, width as u32, height as u32, rect, colour)
                .is_some()
            {
                queued += 1;
            }
        }
        queued
    }

/// The name strips of the placed panels, as text areas.
///
/// `floating` says which of the two passes they belong to: a docked panel's name
/// is drawn with the editor, a floating one's in the overlay's pass, because the
/// float covers glyphs.
///
/// Each name comes with the panel it belongs to, because a panel that is leaning
/// has its name drawn by a different pass than the rest: a leaning box with a
/// flat label in it is the one thing this row must not draw.
fn dock_titles_with_panels<'a>(
    titles: &'a [(nn_shared::dock::Panel, cosmic_text::Buffer)],
    docked: &Docked,
    floating: bool,
    ui: f32,
    theme: &Theme,
) -> Vec<(nn_shared::dock::Panel, TextArea<'a>)> {
    let placed: Vec<(nn_shared::dock::Panel, Rect)> = if floating {
        docked.floats.clone()
    } else {
        docked.slots.clone()
    };
    placed
        .into_iter()
        .filter_map(|(panel, rect)| {
            let buffer = titles
                .iter()
                .find(|(name, _)| *name == panel)
                .map(|(_, buffer)| buffer)?;
            let area = title_text_rect(rect);
            let text = TextArea {
                buffer,
                left: area.x,
                top: area.y + (area.height - ui) * 0.5,
                scale: 1.0,
                bounds: glyphon::TextBounds {
                    left: area.x as i32,
                    top: area.y as i32,
                    right: (area.x + area.width) as i32,
                    bottom: (area.y + area.height) as i32,
                },
                default_color: theme.bar_label.to_cosmic(),
                custom_glyphs: &[],
            };
            Some((panel, text))
        })
        .collect()
}

/// The same, without the panels.
fn dock_title_areas<'a>(
    titles: &'a [(nn_shared::dock::Panel, cosmic_text::Buffer)],
    docked: &Docked,
    floating: bool,
    ui: f32,
    theme: &Theme,
) -> Vec<TextArea<'a>> {
    dock_titles_with_panels(titles, docked, floating, ui, theme)
        .into_iter()
        .map(|(_, area)| area)
        .collect()
}

/// How long a cross-fade between two buffers lasts.
///
/// Long enough to read as a change of page rather than a cut, short enough that
/// typing in the new buffer is not delayed by it: the fade is drawn over the new
/// frame, so the text is already there and legible underneath.
pub const FADE: std::time::Duration = std::time::Duration::from_millis(140);

/// Blends the frame that was on screen over the one just drawn.
///
/// Full-screen triangle, one texture lookup, one uniform. The previous frame is
/// kept in a texture of our own because the swapchain's copy is gone the moment
/// it is presented.
const FADE_SHADER: &str = r#"
// Four scalars rather than one scalar and a `vec3`: a `vec3` has an alignment
// of 16 and rounds the struct up to 32 bytes, where the uniform buffer here is
// the 16 a single float and its three of padding need.
struct Alpha {
    value: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
};

@group(0) @binding(0) var frame_tex: texture_2d<f32>;
@group(0) @binding(1) var frame_sampler: sampler;
@group(0) @binding(2) var<uniform> alpha: Alpha;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(corners[vi], 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(frame_tex));
    let colour = textureSample(frame_tex, frame_sampler, vec2<f32>(at.x, at.y) / size);
    return vec4<f32>(colour.rgb, alpha.value);
}
"#;

/// Draws the editor.
pub struct Renderer {
    quads: QuadRenderer,
    /// A second quad batch drawn after the text, for anything that has to cover
    /// glyphs: an open menu, a tooltip, a popup.
    overlay: QuadRenderer,
    /// The toolbar's icons, drawn from a vector atlas.
    icons: IconRenderer,
    font_system: FontSystem,
    swash_cache: SwashCache,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    viewport: Viewport,
    /// One shaped name per panel, for the title bars the dock draws.
    ///
    /// Kept here rather than in the panels because the strip is the dock's, not
    /// the panel's: a panel that knew where it was docked would be a second
    /// answer to the question `Dock` already answers.
    dock_titles: Vec<(nn_shared::dock::Panel, cosmic_text::Buffer)>,
    /// The last frame presented, kept so a cross-fade has something to blend.
    kept_frame: Option<Kept>,
    /// The other texture, so a frame that has to copy *and* blend in the same
    /// turn -- a scroll's trail -- does not read the one it is writing.
    spare_frame: Option<Kept>,
    /// How strongly the previous frame is laid over this one while the text is
    /// moving: the scroll's motion blur.
    trail: f32,
    fade_pipeline: wgpu::RenderPipeline,
    fade_bind_layout: wgpu::BindGroupLayout,
    fade_uniform: wgpu::Buffer,
    fade_sampler: wgpu::Sampler,
    /// When the cross-fade in flight started, if any.
    fade_started: Option<std::time::Instant>,
    /// Whether the frame kept for the effects is frozen.
    ///
    /// A menu is blurred out of the frame that was on screen before it opened.
    /// Once a second menu is opened over the first, that frame holds the first
    /// menu, and the blur draws it under the new one -- a menu that fades out
    /// over half a second where another was opened. Frozen while anything is
    /// open, the kept frame stays the page as it was, which is what "the window
    /// behind this" has always meant.
    hold_frame: bool,
    /// Our own glyph drawing, and the line the comparison puts through it.
    glyphs: crate::glyphs::GlyphRenderer,
    /// The window behind the overlays, blurred: `Backdrop Blur`.
    glass: crate::glass::GlassRenderer,
    /// The rectangles of a panel that is leaning, drawn after the flat ones and
    /// through a projection of their own.
    late: crate::quad::QuadRenderer,
    /// The rectangles of a window a dialog opens over itself -- the list behind a
    /// row, the effects window -- drawn after the dialog's own text and before
    /// their own. A dialog's panel goes in the overlay and its rows in the
    /// chrome pass, so a child window is the one thing neither batch can hold:
    /// its panel has to be above the parent's rows and below its own.
    chrome: crate::quad::QuadRenderer,
    /// The page that is turning: a copy of the frame taken when the turn began,
    /// folded away over the new page. Copied once, because the kept frame is
    /// rewritten every frame and a leaf that folded a picture of itself would
    /// never run out of leaves.
    page_frame: Option<(wgpu::Texture, wgpu::TextureView)>,
    /// Whether the leaf for the turn in flight has been copied yet.
    page_leaf: bool,
    glyph_demo: Option<cosmic_text::Buffer>,
    /// Whether the hidden comparison is on: `NPP_GLYPH_DEMO=1` at launch.
    glyph_demo_on: bool,
    /// The target's format, for the textures the fade reads and writes.
    format: wgpu::TextureFormat,
    /// Whether frames are being kept for a cross-fade.
    ///
    /// A copy of the whole target every frame is not free, so it only happens
    /// while the row that uses it is on. With it off, a frame costs exactly what
    /// it cost before the fade existed.
    keep_frames: bool,
}

/// How much of the window the glass backdrop keeps under it.
///
/// Not one: a window that went entirely soft under a dialog would hide the
/// document the reader is still looking at, and not zero either, or the blur
/// would be a picture of nothing.
const GLASS_ALPHA: f32 = 0.78;

/// How far the glass is pulled towards the page colour.
///
/// A blur of black text on a dark page is a dark blur; a third of the page's own
/// colour behind it is what makes a dropdown's words readable over it.
const GLASS_TINT: f32 = 0.30;

/// A frame kept on the GPU: the texture, a view of it and the bind group that
/// lets the fade shader read it.
struct Kept {
    texture: wgpu::Texture,
    /// The same texture as the blur pass reads it. A bind group cannot hand its
    /// texture back, so the view is made once and kept beside it.
    view: wgpu::TextureView,
    bind: wgpu::BindGroup,
}

impl Kept {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        layout: &wgpu::BindGroupLayout,
        uniform: &wgpu::Buffer,
        sampler: &wgpu::Sampler,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kept frame"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            // `COPY_SRC` as well as the destination: the page that turns is a
            // copy of this frame, taken on the frame the turn begins.
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kept frame"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        });
        Self {
            texture,
            view,
            bind,
        }
    }
}

impl Renderer {
    /// Builds the pipelines and glyph atlas for a target of `format`.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self::with_font_system(device, queue, format, crate::fonts::font_system())
    }

    /// The same, with a font system already built.
    ///
    /// Scanning the installed fonts costs more than everything else this
    /// constructor does, and it needs nothing but the CPU, so the caller can
    /// start it on a thread while the graphics device is being opened and hand
    /// the answer over here. That is why this exists: to keep the two waits
    /// running at the same time instead of one after the other.
    pub fn with_font_system(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        font_system: FontSystem,
    ) -> Self {
        let quads = QuadRenderer::new(device, format);
        let overlay = QuadRenderer::new(device, format);
        // The atlas is built at the size the default font implies; the first
        // frame resizes it if the window turns out to be on a denser display.
        let icons = IconRenderer::new(device, queue, format, 23);
        let cache = Cache::new(device);
        let mut atlas = TextAtlas::new(device, queue, &cache, format);
        let dock_titles = Vec::new();
        let text_renderer =
            TextRenderer::new(&mut atlas, device, wgpu::MultisampleState::default(), None);
        let viewport = Viewport::new(device, &cache);

        // The cross-fade: a layout, a uniform, a sampler and one pipeline.
        let fade_bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fade"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let fade_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fade alpha"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let fade_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fade"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });
        let fade_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fade"),
            source: wgpu::ShaderSource::Wgsl(FADE_SHADER.into()),
        });
        let fade_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fade"),
            bind_group_layouts: &[Some(&fade_bind_layout)],
            immediate_size: 0,
        });
        let fade_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fade"),
            layout: Some(&fade_layout),
            vertex: wgpu::VertexState {
                module: &fade_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &fade_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            quads,
            overlay,
            icons,
            font_system,
            swash_cache: SwashCache::new(),
            atlas,
            text_renderer,
            viewport,
            dock_titles,
            kept_frame: None,
            spare_frame: None,
            trail: 0.0,
            fade_pipeline,
            fade_bind_layout,
            fade_uniform,
            fade_sampler,
            fade_started: None,
            hold_frame: false,
            glyphs: crate::glyphs::GlyphRenderer::new(device, format),
            glass: crate::glass::GlassRenderer::new(device, format),
            late: crate::quad::QuadRenderer::new(device, format),
            chrome: crate::quad::QuadRenderer::new(device, format),
            page_frame: None,
            page_leaf: false,
            glyph_demo: None,
            glyph_demo_on: std::env::var("NPP_GLYPH_DEMO").is_ok_and(|value| value != "0"),
            format,
            keep_frames: false,
        }
    }

/// The font system, for measuring text before the first frame.
    pub fn font_system(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Says whether frames are kept so a change of buffer can blend.
    ///
    /// Turning it off drops the frames already kept: a reader who turns the row
    /// off should not see one last fade from a frame the window no longer has a
    /// reason to hold.
    pub fn set_keep_frames(&mut self, keep: bool) {
        if keep == self.keep_frames {
            return;
        }
        self.keep_frames = keep;
        if !keep {
            self.fade_started = None;
            self.kept_frame = None;
            self.spare_frame = None;
        }
    }

    /// A texture of the target's size, ready to receive a copy of a frame.
    fn kept(&self, device: &wgpu::Device, width: u32, height: u32) -> Kept {
        Kept::new(
            device,
            self.format,
            width,
            height,
            &self.fade_bind_layout,
            &self.fade_uniform,
            &self.fade_sampler,
        )
    }

    /// How much of the previous frame a moving document leaves behind it.
    ///
    /// A frame of light left on the page while the text glides: the cheapest
    /// motion blur there is, because it is the texture the cross-fade already
    /// keeps and the triangle that already draws it. Cleared to zero when the
    /// text stops, so a still page costs nothing.
    pub fn set_trail(&mut self, trail: f32) {
        self.trail = trail.clamp(0.0, 0.9);
    }

    /// Starts a cross-fade from the frame on screen to the one drawn next.
    ///
    /// Called when the buffer in front changes: the reader sees the page they
    /// left fade into the one they asked for instead of a cut, and the fade is
    /// drawn over the new frame, so the new text is legible from its first
    /// pixel.
    pub fn begin_fade(&mut self) {
        self.fade_started = Some(std::time::Instant::now());
    }

    /// Whether a cross-fade is still in flight, so the caller keeps drawing.
    pub fn fading(&self) -> bool {
        self.fade_started
            .is_some_and(|start| start.elapsed() < FADE)
    }

    /// Drops every frame kept for an effect: the cross-fade's, the trail's, the
    /// page turn's and the glass's.
    ///
    /// A setting that changes what the page looks like -- the tube, the grain,
    /// the backdrop -- is drawn into a window whose backdrop blur still holds the
    /// page from before it changed, and the frame that follows blends a little of
    /// that one back in. The result is a page that creeps from the old brightness
    /// to the new over four or five frames, which reads as a slow dissolve where
    /// a switch was pressed. Nothing kept, nothing to blend: the next frame is the
    /// whole answer.
    pub fn forget_frames(&mut self) {
        self.fade_started = None;
        self.spare_frame = None;
        // The glass reads the kept frame, and while an overlay holds the copy
        // back nothing would fill it again: a texture dropped here and never
        // written is a black veil over the window rather than a blur of it,
        // which is what stepping a chrome value with the dialog open looked
        // like. Held, the frame the blur reads is the one it was already
        // reading, which is the page as it was before the dialog.
        if !self.hold_frame {
            self.kept_frame = None;
        }
    }

    /// Says whether the kept frame is frozen: true while an overlay is open, so
    /// the blur behind it is the page rather than the previous overlay.
    pub fn set_hold_frame(&mut self, hold: bool) {
        self.hold_frame = hold;
    }

    /// Tells glyphon the target size.
    pub fn resize(&mut self, queue: &wgpu::Queue, width: u32, height: u32) {
        self.viewport.update(queue, Resolution { width, height });
    }

    /// Places a run of glyphon text areas through our own pass.
    ///
    /// Same arithmetic glyphon does -- the glyph's own physical position, the
    /// image's placement, and the four clips that keep a line inside its box --
    /// because a panel that is sliding in still has to clip its rows to its own
    /// edge. The colour comes from the area, converted from the sRGB the atlas
    /// and this pass both expect.

    /// Shapes one name per panel, for the dock's title bars.
    ///
    /// The label is the dock's (`Panel::label`) rather than a panel's own, so the
    /// strip and the View row that moves it say the same word.
    fn prepare_dock_titles(&mut self, ui: f32, plugins: &PluginPanels) {
        use cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping};
        let metrics = Metrics::new(ui * 0.8, ui);
        for panel in nn_shared::dock::Panel::ALL {
            let buffer = match self
                .dock_titles
                .iter_mut()
                .find(|(name, _)| *name == panel)
            {
                Some((_, buffer)) => buffer,
                None => {
                    self.dock_titles
                        .push((panel, Buffer::new_empty(metrics)));
                    let index = self.dock_titles.len() - 1;
                    &mut self.dock_titles[index].1
                }
            };
            if buffer.metrics() != metrics {
                buffer.set_metrics(metrics);
                buffer.set_text("", &Attrs::new(), Shaping::Basic, None);
            }
            // A plugin's panel is called what the plugin called it; the five
            // this build owns wear the dock's word, so the strip and the View
            // row that moves it say the same thing.
            let label = match panel.plugin() {
                Some(slot) => plugins.title(slot),
                None => panel.label(),
            };
            if buffer.lines.len() == 1 && buffer.lines[0].text() == label {
                continue;
            }
            buffer.set_text(
                label,
                &Attrs::new().family(Family::SansSerif),
                Shaping::Basic,
                None,
            );
            buffer.shape_until_scroll(&mut self.font_system, false);
        }
    }

    /// Draws one frame of `panes` into `target`.
    ///
    /// The argument list is the frame: every widget that draws something, plus
    /// the target. Bundling them into a struct would move the same list one
    /// indirection away without making it shorter.
    ///
    /// `panes` holds one entry for a single view and two for a split. The bars —
    /// menu, toolbar, prompt, find, results, status, function list — are window
    /// furniture and are drawn once, spanning the whole width; only the editor
    /// and its tab strip are per pane.
    ///
    /// `panes` is ordered by focus: `panes[0]` is the one the caret is in, which
    /// is what the status bar reads. `focused_second` says where that pane sits
    /// on screen, so the document that is being edited stays in its own half of
    /// the window when the focus moves to the other one.
    ///
    /// `docked` is where the five panels are this frame: the renderer places
    /// them where it says and nowhere else, so a panel moved by a drag or a menu
    /// row is drawn where the next hit test will look for it.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        target_texture: &wgpu::Texture,
        panes: &mut [PaneRef<'_>],
        split: Split,
        ratio: f32,
        focused_second: bool,
        pane_dims: (f32, f32),
        panel_washes: &[(Panel, f32)],
        chrome_alpha: f32,
        find: &mut FindBar,
        dialog: &mut FindDialog,
        menu: &mut MenuBar,
        toolbar: &mut Toolbar,
        prompt: &mut PromptBar,
        status: &mut StatusBar,
        results: &mut ResultsPanel,
        docs: &mut DocumentPanel,
        history: &mut ChangeHistory,
        charset: &mut CharPanel,
        functions: &mut FunctionList,
        folder: &mut FolderPanel,
        plugin_panels: &mut PluginPanels,
        complete: &mut CompletionPopup,
        param_hint: &mut ParamHint,
        tooltip: &mut Tooltip,
        context: &mut ContextMenu,
        peeker: &mut DocumentPeeker,
        about: &mut AboutBox,
        confirm: &mut Confirm,
        prefs: &mut Preferences,
        plugin_list: &mut PluginList,
        toolbar_list: &mut ToolbarList,
        hash_dialog: &mut HashDialog,
        print: &mut PrintPreview,
        styles: &mut StyleConfigurator,
        udl: &mut UdlDialog,
        shortcuts: &mut Shortcuts,
        browser: &mut Browser,
        playground: &mut Playground,
        chrome: &Chrome,
        docked: &layout::Docked,
        ui: f32,
        cursor_y: f32,
        width: f32,
        height: f32,
        menu_motion: f32,
        panel_shadows: bool,
        backdrop_glass: bool,
        panel_tilt: Option<(Panel, f32)>,
        page_turn: Option<f32>,
    ) {
        // The playground is not a layer over the window: it replaces it. Taking
        // the whole frame rather than drawing over the editor is what lets the
        // mode hide the tabs, the menu and the document behind it without any of
        // them being laid out, prepared or painted.
        if playground.is_active() {
            let theme = panes[0].view.theme();
            self.render_playground(device, queue, target, playground, &theme, width, height);
            return;
        }
        // The chrome's measurements are the same for every pane, so they are read
        // once from the first one. `Theme` is `Copy`, which is what lets the rest
        // of this function talk about colours without holding a borrow on a view
        // it is about to mutate.
        let padding = panes[0].view.padding();
        let char_width = panes[0].view.char_width();
        let theme = panes[0].view.theme();
        // Two line heights exist in this window and the distinction matters. The
        // document's belongs to the view and changes with zoom; `ui` belongs to
        // the window, and changes only when the display's density does. Every bar
        // below is measured and laid out with `ui`, so zooming moves the text and
        // nothing else. Passing the document's height here is what made the menu
        // bar grow to 59px at 40px while its labels stayed 15px, and it also
        // rebuilt the toolbar's icon atlas on every notch.

        // Which furniture is on screen. Every height below is zero when its bar
        // is hidden, so the layout arithmetic needs no special case: a hidden
        // bar simply occupies nothing and the panes grow to fill the space.
        let show_menu = chrome.shows_menu(cursor_y, ui);
        let show_toolbar = chrome.shows_toolbar();
        let show_tabs = chrome.shows_tabs();
        let show_status = chrome.shows_status();
        let show_prompt = chrome.shows_prompt();
        // Which panels are on screen is the dock's answer now: `State` asks the
        // chrome and the panel, and hands this frame a `Docked`. Nothing here
        // decides where a panel goes.
        let show_minimap = chrome.shows_minimap();

        let status_height = if show_status {
            status.height(ui)
        } else {
            0.0
        };
        // The bar is measured after it is prepared: a button's width comes from
        // the shaped label, and a first frame laid out with the widths still at
        // zero fits every button on one row while the frame itself draws two --
        // the second row then hangs over the status bar. Preparing here also
        // sizes the label column, which the fields are placed against.
        find.prepare(&mut self.font_system);
        let bar_height = find.height(width, ui, padding);
        let menu_height = if show_menu {
            menu.height(ui)
        } else {
            0.0
        };
        let toolbar_height = if show_toolbar {
            toolbar.height(ui)
        } else {
            0.0
        };
        let tab_height = if show_tabs {
            panes[0].tabs.height(ui)
        } else {
            0.0
        };
        // The vertical strip takes width instead of height, and each pane has its
        // own column, so the inset is per pane rather than per window.
        let tab_width = if show_tabs {
            panes[0].tabs.width()
        } else {
            0.0
        };
        let prompt_height = if show_prompt {
            prompt.height(ui, padding)
        } else {
            0.0
        };
        let bars_top = menu_height + toolbar_height;

        // The area the panes divide between them: what the dock leaves of the
        // window once the bars and the panels have taken their bands. The find
        // bar is inside it, above the bottom docks, which is where it has always
        // been.
        let editor_area = docked.editor;
        let panes_top = editor_area.y;
        let panes_height = (editor_area.height - bar_height).max(1.0);
        // The text column is capped and centred in distraction-free mode. The
        // inset is applied to the whole pane area before it is divided, not to
        // each pane afterwards: insetting each half of a split would take twice
        // the margin out of half the width and could leave a pane a pixel wide.
        // Applied here, the gutter, the caret, the selection rectangles and the
        // hit testing all move together and none of them can disagree.
        let inset = chrome.inset(width, char_width);
        let left = editor_area.x + inset;
        let (first, second) = layout::panes(
            split,
            left,
            panes_top,
            (editor_area.width - 2.0 * inset).max(1.0),
            panes_height,
            ratio,
        );
        let rects = [
            Some(layout::inset_left(first, tab_width)),
            second.map(|rect| layout::inset_left(rect, tab_width)),
        ];

        self.prepare_dock_titles(ui, plugin_panels);
        self.quads.begin();
        self.late.begin();
        self.chrome.begin();
        self.glyphs.begin();
        self.glass.begin();
        // Where the dropdowns have to fit: the renderer is the only thing that
        // knows the surface's height, and the menu's hit tests read it back
        // between frames.
        menu.set_window_height(height);
        menu.settle(ui);
        menu.prepare(&mut self.font_system);
        for pane in panes.iter_mut() {
            pane.tabs.prepare(&mut self.font_system);
        }
        prompt.prepare(&mut self.font_system);
        status.update(panes[0].editor);
        status.prepare(&mut self.font_system);
        // The lists are fitted to the rectangle the dock gave them before they
        // are shaped: how many rows a panel shows is the thickness the reader
        // dragged it to, not a constant.
        for (panel, area) in [
            (Panel::Results, docked.content(Panel::Results)),
            (Panel::DocumentList, docked.content(Panel::DocumentList)),
            (Panel::ChangeHistory, docked.content(Panel::ChangeHistory)),
        ] {
            let Some(area) = area else { continue };
            match panel {
                Panel::Results => {
                    results.fit(area.height);
                    results.prepare(&mut self.font_system, area.width);
                }
                Panel::DocumentList => {
                    docs.fit(area.height);
                    docs.prepare(&mut self.font_system, area.width);
                }
                Panel::ChangeHistory => {
                    history.fit(area.height);
                    history.prepare(&mut self.font_system, area.width);
                }
                _ => {}
            }
        }
        for slot in plugin_panels.open_slots() {
            let Some(area) = docked.content(Panel::Plugin(slot)) else {
                continue;
            };
            plugin_panels.fit(slot, area.height);
            plugin_panels.prepare(&mut self.font_system, slot, area.width);
        }
        for (panel, area) in [
            (Panel::FunctionList, docked.content(Panel::FunctionList)),
            (Panel::Folder, docked.content(Panel::Folder)),
        ] {
            let Some(area) = area else { continue };
            match panel {
                Panel::FunctionList => {
                    functions.prepare(&mut self.font_system, area.width, area.height)
                }
                Panel::Folder => folder.prepare(&mut self.font_system, area.width, area.height),
                _ => {}
            }
        }
        complete.set_viewport(height);
        complete.prepare(&mut self.font_system);
        param_hint.set_viewport(height);
        param_hint.prepare(&mut self.font_system, &theme);
        dialog.set_viewport(width, height);
        dialog.prepare(&mut self.font_system, find);
        tooltip.set_viewport(width, height);
        tooltip.prepare(&mut self.font_system, &theme);
        context.set_viewport(width, height);
        context.prepare(&mut self.font_system);
        peeker.set_viewport(width, height);
        peeker.prepare(&mut self.font_system);
        about.set_viewport(width, height);
        about.prepare(&mut self.font_system, &theme);
        confirm.set_viewport(width, height);
        confirm.prepare(&mut self.font_system, &theme);
        prefs.set_viewport(width, height);
        prefs.prepare(&mut self.font_system);
        plugin_list.set_viewport(width, height);
        plugin_list.prepare(&mut self.font_system);
        toolbar_list.set_viewport(width, height);
        toolbar_list.prepare(&mut self.font_system);
        hash_dialog.set_viewport(width, height);
        hash_dialog.prepare(&mut self.font_system, &theme);
        print.set_viewport(width, height);
        print.prepare(&mut self.font_system);
        styles.set_viewport(width, height);
        styles.prepare(&mut self.font_system);
        udl.set_viewport(width, height);
        udl.prepare(&mut self.font_system, &theme);
        shortcuts.set_viewport(width, height);
        shortcuts.prepare(&mut self.font_system);
        browser.set_viewport(width, height);
        browser.prepare(&mut self.font_system);
        charset.set_viewport(width, height);
        charset.prepare(&mut self.font_system);

        // The editor paints its own background over the whole window, so every
        // bar is queued after it. The menu goes last: an open dropdown has to
        // cover the tab strip and the text, not sit under them.
        //
        // Each pane is told where it lives before it prepares, because a view
        // emits absolute coordinates: it has to know its own origin, its own
        // height, and how much of its right edge the function list is covering.
        //
        // `panes` is ordered by focus and `rects` by position, and the two are
        // not the same order once the focused pane is the one on the right (or
        // at the bottom): a click there moves the focus, and moving the focus
        // must not move the documents. `position` is what maps one to the other.
        let pane_count = panes.len();
        for (index, pane) in panes.iter_mut().enumerate() {
            let position = if focused_second {
                pane_count - 1 - index
            } else {
                index
            };
            let Some(rect) = rects[position] else { continue };
            pane.view.set_origin(rect.x, rect.y);
            pane.view.minimap_mut().set_suppressed(!show_minimap);
            // The function list is a dock now, and the pane area already stops
            // where it begins, so the view reserves nothing on its right.
            pane.view.set_right_dock(0.0);
            pane.view.set_content_top(tab_height + prompt_height);
            pane.view
                .set_text_height(rect.height - tab_height - prompt_height);
            pane.view.resize(pane.editor, rect.width, rect.height);
            pane.view
                .prepare(pane.editor, &mut self.font_system, &mut self.quads);
            // The width, not the y: the strip's bounds are what clips its
            // titles, and passing the pane's top edge here clipped every title
            // to the first few characters.
            if show_tabs {
                // The column sits to the left of the pane's text, so the strip's
                // own origin is the pane's left edge before the inset.
                let column = pane.tabs.width();
                pane.tabs
                    .set_bounds(rect.x - column, rect.y, rect.width + column);
                pane.tabs.push_quads(&mut self.quads, ui, &theme);
            }
        }
        if let Some(divider) = layout::divider(
            split,
            left,
            panes_top,
            (editor_area.width - 2.0 * inset).max(1.0),
            panes_height,
            ratio,
        ) {
            self.quads.push(
                divider.x,
                divider.y,
                divider.width,
                divider.height,
                theme.divider.to_linear(),
            );
        }
        if show_toolbar {
            toolbar.push_quads(&mut self.quads, width, menu_height, ui, &theme);
        }
        // One atlas, one upload, one draw call for every vector glyph on screen:
        // the toolbar's thirty-two buttons and the tab strip's crosses, pins and
        // pencils. The atlas is rebuilt only when the icon size changes, which is
        // when the font or the display density does.
        let wanted = toolbar.icon_size(ui).round() as u32;
        self.icons.set_size(device, queue, wanted);
        self.icons.begin();
        if show_toolbar {
            toolbar.push_icons(&mut self.icons, width, menu_height, ui, &theme);
        }
        if show_tabs {
            for pane in panes.iter() {
                pane.tabs.push_icons(&mut self.icons, ui, &theme);
            }
        }
        self.icons.upload(device, queue, width, height);
        if show_prompt {
            prompt.push_quads(
            &mut self.quads,
            width,
                bars_top + tab_height,
                ui,
                padding,
                &theme,
            );
        }
        find.push_quads(
            &mut self.quads,
            width,
            editor_area.y + editor_area.height - bar_height,
            ui,
            padding,
            &theme,
        );
        // Every panel the dock placed, in the rectangle it was given: its
        // content in `content_rect`, its name and its splitter in the two strips
        // above and beside it. Floating panels go in the overlay instead, below.
        // From here to the menu bar the batch is the chrome's, and the row that
        // makes it see-through is one multiplier on the batch rather than a
        // parameter of six widgets.
        self.quads.set_alpha(chrome_alpha);
        // The panel that is leaning this frame, and the projection its batch is
        // drawn through: a few degrees about its own middle, settling every frame
        // until it is flat.
        //
        // The page that is turning: the frame as it was, folded up about the top
        // of the text and faded out. The leaf is a copy of the frame that was on
        // screen when the turn began.
        let turning = page_turn.map(|t| {
            let eased = t * t * (3.0 - 2.0 * t);
            (
                crate::glyphs::Projection::ortho(width, height).fold(
                    panes_top,
                    // Its height goes from all of it to a fifth, and its width in
                    // by a tenth: a leaf turning away, not a leaf flying at you.
                    (1.0 - 0.8 * eased).max(0.0),
                    (1.0 - 0.1 * eased).max(0.0),
                    width,
                    height,
                ),
                // Out over the whole turn. A page squeezed into a tenth of its
                // height is a page of needles, and the fade is what keeps the
                // last of it from being seen as one.
                (1.0 - eased).clamp(0.0, 1.0),
            )
        });
        // One glyph camera a frame, and the page turn is the one that matters.
        let leaning = if turning.is_some() {
            None
        } else {
            panel_tilt.and_then(|(panel, angle)| {
                if angle.abs() < 0.01 {
                    return None;
                }
                // Floating panels draw their frame in the overlay, not in this
                // batch, so a float leaning would be a frame left behind.
                if !docked.slots.iter().any(|(docked, _)| *docked == panel) {
                    return None;
                }
                let area = docked.rect(panel)?;
                let pivot = area.y + area.height / 2.0;
                // One panel away: the far edge comes in by about a fiftieth of
                // the width, which is a lean you can see and not a billboard.
                let eye = area.width.max(area.height).max(1.0);
                // Leaning back rather than forward: the panel's far edge goes
                // away from the reader, which is the way a panel arrives from
                // behind the window rather than out of it.
                let projection = crate::glyphs::Projection::ortho(width, height).tilt_about(
                    angle, width, height, pivot, eye,
                );
                Some((panel, area, projection))
            })
        };
        push_dock_frames(
            &mut self.quads,
            &mut self.late,
            docked,
            &theme,
            leaning.map(|(panel, _, _)| panel),
        );
        for (panel, area) in docked
            .slots
            .iter()
            .filter_map(|(panel, _)| docked.content(*panel).map(|content| (*panel, content)))
        {
            // A panel that is leaning is drawn with its frame, in the late batch:
            // its content has to follow the same projection or the rows would
            // stay flat inside a leaning box.
            let quads = if leaning.map(|(leaning, _, _)| leaning) == Some(panel) {
                &mut self.late
            } else {
                &mut self.quads
            };
            match panel {
                Panel::Results => results.push_quads(quads, area, &theme),
                Panel::DocumentList => docs.push_quads(quads, area, ui, &theme),
                Panel::ChangeHistory => history.push_quads(quads, area, &theme),
                Panel::FunctionList => functions.push_quads(quads, area, &theme),
                Panel::Folder => folder.push_quads(quads, area, &theme),
                Panel::Plugin(slot) => plugin_panels.push_quads(quads, slot, area, &theme),
            }
        }
        if show_status {
            status.push_quads(
                &mut self.quads,
                width,
                height - status_height,
                ui,
                &theme,
            );
        }
        if show_menu {
            menu.push_quads(&mut self.quads, width, ui, &theme);
        }
        self.quads.set_alpha(1.0);
        self.quads.upload(device, queue, width, height);

        self.overlay.begin();
        // The unfocused pane, washed with the page's own colour: one rectangle in
        // the overlay, so it lies over that pane's glyphs and under everything a
        // menu, a tooltip or a floating panel draws over it. The page colour
        // rather than black, so a light theme dims towards light.
        for (position, dim) in [pane_dims.0, pane_dims.1].into_iter().enumerate() {
            if dim <= 0.0 {
                continue;
            }
            let Some(rect) = rects[position] else { continue };
            let colour = theme.background.to_linear();
            let alpha = colour[3] * dim.min(1.0);
            // The tab strip is the pane's too, and a bright strip over a dimmed
            // page reads as the wash having missed.
            let top = rect.y - if show_tabs { tab_height } else { 0.0 };
            self.overlay.push(
                rect.x,
                top,
                rect.width,
                rect.height + (rect.y - top),
                [colour[0], colour[1], colour[2], alpha],
            );
        }
        // A panel that is arriving under a fade or a zoom is washed with the page
        // colour until it is in: same layer as the pane wash, so it lies over the
        // panel's text and under everything opened on top of it.
        for (panel, wash) in panel_washes {
            let Some(rect) = docked.rect(*panel) else {
                continue;
            };
            let colour = theme.background.to_linear();
            self.overlay.push(
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                [colour[0], colour[1], colour[2], colour[3] * wash.min(1.0)],
            );
        }
        self.overlay.set_alpha(chrome_alpha);
        // A floating panel is over the text, so it belongs to the overlay: its
        // frame, its content and its name are drawn above the glyphs of the
        // document it covers.
        push_float_frames(&mut self.overlay, docked, &theme);
        for (panel, area) in docked
            .floats
            .iter()
            .filter_map(|(panel, _)| docked.content(*panel).map(|content| (*panel, content)))
        {
            match panel {
                Panel::Results => results.push_quads(&mut self.overlay, area, &theme),
                Panel::DocumentList => docs.push_quads(&mut self.overlay, area, ui, &theme),
                Panel::ChangeHistory => history.push_quads(&mut self.overlay, area, &theme),
                Panel::FunctionList => functions.push_quads(&mut self.overlay, area, &theme),
                Panel::Folder => folder.push_quads(&mut self.overlay, area, &theme),
                Panel::Plugin(slot) => {
                    plugin_panels.push_quads(&mut self.overlay, slot, area, &theme)
                }
            }
        }
        menu.push_dropdown_quads(
            &mut self.overlay,
            ui,
            &theme,
            width,
            menu_motion,
            panel_shadows,
        );
        complete.push_quads(&mut self.overlay, ui, &theme);
        // The hint sits under the caret, which is where the popup also opens, so
        // it goes above the popup: when both are up the hint is the one you are
        // reading while you type the arguments.
        param_hint.push_quads(&mut self.overlay, ui, &theme);
        // Above the completion popup: a right-click while the list is open has
        // to put the menu on top of it, not behind it.
        context.push_quads(&mut self.overlay, ui, &theme);
        // The tooltip hangs off the toolbar, which is drawn in the first pass,
        // so it has to be in the overlay to cover it. It goes above the popups
        // and below the modals: a label is an annotation on the window, and a
        // dialog is a replacement for it.
        tooltip.push_quads(&mut self.overlay, ui, &theme);
        // The dialogs are the reader's whole attention for as long as they are
        // up, so the veil stops here: a box of text with the document showing
        // through it is harder to read for no gain.
        self.overlay.set_alpha(1.0);
        // The search sheet is a dialog, so it goes above the tooltip and below
        // the peeker and the About box, which answer to a key and cover more.
        dialog.push_quads(&mut self.overlay, find, ui, &theme);
        // The peeker covers the window, so it goes above the context menu.
        peeker.push_quads(&mut self.overlay, ui, &theme);
        // The About box is a dialog, so it goes above the peeker and below the
        // print preview, which is the only thing that covers a whole window.
        about.push_quads(&mut self.overlay, ui, &theme);
        // The question box answers a keystroke the moment it is asked, so it
        // goes above every other dialog: nothing may be clicked through it.
        confirm.push_quads(&mut self.overlay, ui, &theme);
        // The print preview covers the whole window, so it goes above every
        // other overlay: nothing should be visible through a sheet of paper.
        print.push_quads(&mut self.overlay, &theme);
        // The shortcut editor is opened from the preferences dialog and covers
        // it, so only one of the two is ever painted.
        if !shortcuts.is_open() {
            // The toolbar customizer is opened from that panel and covers it,
            // the way the shortcut editor does.
            if !toolbar_list.is_open() {
                prefs.push_quads(&mut self.overlay, &mut self.chrome, &theme, panel_shadows);
            }
            plugin_list.push_quads(&mut self.overlay, &theme);
            toolbar_list.push_quads(&mut self.overlay, &theme);
        }
        shortcuts.push_quads(&mut self.overlay, &theme);
        // The Generate dialog is opened from the Tools menu and covers the
        // window like the rest: nothing behind it may be clicked through.
        hash_dialog.push_quads(&mut self.overlay, &theme);
        styles.push_quads(&mut self.overlay, &theme);
        udl.push_quads(&mut self.overlay, &theme);
        browser.push_quads(&mut self.overlay, &theme);
        // The character grid is a palette, not a modal: it is opened from the
        // Edit menu while the caret is in the text and stays up while several
        // characters are picked, so it goes above everything else.
        charset.push_quads(&mut self.overlay, &theme);
        self.overlay.upload(device, queue, width, height);
        self.chrome.upload(device, queue, width, height);

        let mut areas: Vec<TextArea<'_>> = Vec::new();
        let mut leaning_areas: Vec<TextArea<'_>> = Vec::new();
        for pane in panes.iter() {
            if show_tabs {
                areas.extend(pane.tabs.text_areas(ui, &theme));
            }
            areas.extend(pane.view.text_areas(&*pane.editor));
        }
        if show_prompt {
            areas.extend(prompt.text_areas(
                width,
                bars_top + tab_height,
                ui,
                padding,
                &theme,
            ));
        }
        areas.extend(find.text_areas(
            width,
            editor_area.y + editor_area.height - bar_height,
            ui,
            padding,
            &theme,
        ));
        for (panel, area) in docked
            .slots
            .iter()
            .filter_map(|(panel, _)| docked.content(*panel).map(|content| (*panel, content)))
        {
            // A leaning panel's words cannot be drawn by glyphon: its shader has
            // no projection. They go through our pass instead, in the same batch
            // order, right after the panel's rectangles.
            let leaning_here = leaning.map(|(leaning, _, _)| leaning) == Some(panel);
            let target = if leaning_here {
                &mut leaning_areas
            } else {
                &mut areas
            };
            match panel {
                Panel::Results => {
                    target.extend(faded(results.text_areas(area, ui, padding, &theme), chrome_alpha))
                }
                Panel::DocumentList => {
                    target.extend(faded(docs.text_areas(area, ui, &theme), chrome_alpha))
                }
                Panel::ChangeHistory => {
                    target.extend(faded(history.text_areas(area, ui, padding, &theme), chrome_alpha))
                }
                Panel::FunctionList => {
                    target.extend(faded(functions.text_areas(area, padding, &theme), chrome_alpha))
                }
                Panel::Folder => {
                    target.extend(faded(folder.text_areas(area, padding, &theme), chrome_alpha))
                }
                Panel::Plugin(slot) => {
                    target.extend(faded(plugin_panels.text_areas(slot, area, padding, &theme), chrome_alpha))
                }
            }
        }
        // The leaning panel's name, drawn with the panel and through our own
        // pass: it is read before the drop shadow of anything else and it has to
        // lean with the box it is written on.
        if let Some(name) = leaning.map(|(panel, _, _)| panel) {
            leaning_areas.extend(
                dock_titles_with_panels(&self.dock_titles, docked, false, ui, &theme)
                    .into_iter()
                    .filter(|(panel, _)| *panel == name)
                    .map(|(_, text)| text),
            );
        }
        // The comparison the plan asks for, when `NPP_GLYPH_DEMO` is set: one
        // line drawn twice, once by glyphon and once by us, an inch apart. The
        // two are the same buffer, so any difference is the drawing and not the
        // shaping.
        if self.glyph_demo_on {
            let demo = self.glyph_demo.get_or_insert_with(|| {
                let mut buffer = cosmic_text::Buffer::new(
                    &mut self.font_system,
                    cosmic_text::Metrics::new(15.0, 20.0),
                );
                buffer.set_text(
                    "The quick brown fox jumps over the lazy dog 0123456789",
                    &cosmic_text::Attrs::new().family(cosmic_text::Family::Monospace),
                    cosmic_text::Shaping::Advanced,
                    None,
                );
                // `set_text` only marks the buffer dirty in cosmic-text 0.19;
                // without this the layout has no runs and there is nothing to
                // rasterise.
                buffer.shape_until_scroll(&mut self.font_system, false);
                buffer
            });
            areas.push(glyphon::TextArea {
                buffer: demo,
                left: 40.0,
                top: 300.0,
                scale: 1.0,
                bounds: glyphon::TextBounds {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                },
                default_color: theme.foreground.to_cosmic(),
                custom_glyphs: &[],
            });
        }
        if show_menu {
            areas.extend(faded(menu.text_areas(width, ui, &theme), chrome_alpha));
        }
        if show_status {
            areas.extend(faded(
                status.text_areas(width, height - status_height, ui, padding, &theme),
                chrome_alpha,
            ));
        }
        if let Err(err) = self.text_renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            areas,
            &mut self.swash_cache,
        ) {
            eprintln!("npp: text prepare failed: {err:?}");
        }

        // The backdrop is blurred before the frame is drawn, from the frame
        // that is already on screen: a whole frame is the only one there is, and
        // a window under a dialog has not moved since.
        let glass_up = backdrop_glass && self.kept_frame.is_some();
        if glass_up {
            let size = target_texture.size();
            let mut blur = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("backdrop blur"),
            });
            if let Some(kept) = &self.kept_frame {
                self.glass.blur(
                    device,
                    queue,
                    &mut blur,
                    &kept.view,
                    (size.width, size.height),
                );
            }
            let colour = theme.background.to_linear();
            self.glass.push(
                [0.0, 0.0, width, height],
                [colour[0], colour[1], colour[2], GLASS_TINT],
                GLASS_ALPHA,
            );
            self.glass.upload(device, queue, (width, height));
            queue.submit(Some(blur.finish()));
        }

        // A panel that is leaning: its words go through our own pass, because
        // glyphon's shader has no projection and a leaning box with a flat label
        // in it is worse than no lean at all.
        self.late.upload_through(
            device,
            queue,
            leaning
                .map(|(_, _, projection)| projection)
                .or(turning.map(|(projection, _)| projection))
                .unwrap_or_else(|| crate::glyphs::Projection::ortho(width, height)),
        );
        if let Some((_, _, projection)) = leaning {
            self.glyphs.set_projection(queue, projection);
            // The fields are borrowed one at a time: `areas` above still holds the
            // buffers the surfaces shaped, and `self` as a whole cannot be taken.
            let Self {
                glyphs,
                font_system,
                swash_cache,
                ..
            } = self;
            place_areas(glyphs, font_system, swash_cache, &leaning_areas, 0.0, 1.0);
            self.glyphs.upload(device, queue);
        }

        // The leaf is the frame that was there when the turn began, copied once:
        // the kept frame is rewritten every frame, so folding it directly would
        // fold a picture of the fold.
        let mut leaf = None;
        if let (Some(_), Some(kept)) = (turning, &self.kept_frame) {
            let size = target_texture.size();
            let stale = self
                .page_frame
                .as_ref()
                .is_none_or(|(texture, _)| texture.size() != size);
            // A fresh leaf when the window changed size, and otherwise only on
            // the frame the turn begins.
            let fresh = stale || !self.page_leaf;
            if stale {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("page turn"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                self.page_frame = Some((texture, view));
            }
            // Once, on the frame the turn begins. Copying again would take the
            // leaf for the frame that has the last leaf in it, and a page turning
            // into a picture of itself is a fan of its own lines.
            if fresh {
                if let Some((texture, _)) = &self.page_frame {
                    let mut copy = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("page turn copy"),
                    });
                    copy.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &kept.texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture,
                            mip_level: 0,
                            origin: wgpu::Origin3d::ZERO,
                            aspect: wgpu::TextureAspect::All,
                        },
                        size,
                    );
                    queue.submit(Some(copy.finish()));
                    self.page_leaf = true;
                }
            }
        }
        if turning.is_none() {
            self.page_leaf = false;
        }
        if self.page_leaf {
            leaf = self.page_frame.as_ref().map(|(_, view)| view);
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("frame"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("editor pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(theme.background.to_wgpu()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.quads.draw(&mut pass);
            if show_toolbar || show_tabs {
                self.icons.draw(&mut pass);
            }
            if let Err(err) = self.text_renderer.render(&self.atlas, &self.viewport, &mut pass) {
                eprintln!("npp: text render failed: {err:?}");
            }
            if let (Some(view), Some((projection, alpha))) = (leaf, turning) {
                // The leaf is a picture of the whole window and the projection
                // can swing its corners outside the pane: it is cut to the text
                // area, which is the only place a page belongs.
                pass.set_scissor_rect(
                    editor_area.x.max(0.0) as u32,
                    panes_top.max(0.0) as u32,
                    (editor_area.width.max(1.0)) as u32,
                    (panes_height.max(1.0)) as u32,
                );
                self.glass.draw_page(
                    device,
                    queue,
                    &mut pass,
                    view,
                    [editor_area.x, panes_top, editor_area.width, panes_height],
                    projection,
                    alpha,
                    (width, height),
                );
                // Everything after the leaf is drawn where it always was.
                let size = target_texture.size();
                pass.set_scissor_rect(0, 0, size.width, size.height);
            }
            if leaning.is_some() {
                // glyphon leaves its own scissor behind, the union of the areas
                // it just drew, and the leaning panel is not one of them: without
                // this the panel is drawn into the corner of the text it does not
                // cover and never appears.
                let size = target_texture.size();
                pass.set_scissor_rect(0, 0, size.width, size.height);
                self.late.draw(&mut pass);
                self.glyphs.draw(&mut pass);
            }
            if glass_up {
                // Over the page and not over the chrome. A menu bar that goes
                // soft under its own dropdown is the bar the reader just
                // clicked, and what a dropdown lies over is the page: the veil
                // stops at the text area, which is where the page is.
                pass.set_scissor_rect(
                    editor_area.x.max(0.0) as u32,
                    panes_top.max(0.0) as u32,
                    editor_area.width.max(1.0) as u32,
                    panes_height.max(1.0) as u32,
                );
                self.glass.draw(&mut pass, 0, self.glass.queued());
                let size = target_texture.size();
                pass.set_scissor_rect(0, 0, size.width, size.height);
            }
            self.overlay.draw(&mut pass);
        }
        // Submitted before the second prepare: glyphon recreates its vertex
        // buffer when the glyph count grows, and destroying a buffer that a
        // recorded but unsubmitted draw still references is a validation error.
        queue.submit(Some(encoder.finish()));

        // The menu is drawn in a second pass because glyphs and rectangles are
        // separate pipelines: a dropdown background queued with the editor's
        // rectangles would still be painted under the editor's text.
        // Only when a dropdown is open: the bar's own titles are already drawn in
        // the first pass, and a second pass costs a full prepare.
        let mut menu_areas = faded(menu.dropdown_areas(ui, &theme, width, menu_motion), chrome_alpha);
        // The leaning panel's name went through our own pass with the panel; the
        // rest stay flat, where they have always been.
        let leaning_name = leaning.map(|(panel, _, _)| panel);
        for (panel, text) in dock_titles_with_panels(&self.dock_titles, docked, false, ui, &theme) {
            if Some(panel) != leaning_name {
                menu_areas.push(text);
            }
        }
        menu_areas.extend(dock_title_areas(&self.dock_titles, docked, true, ui, &theme));
        for (panel, area) in docked
            .floats
            .iter()
            .filter_map(|(panel, _)| docked.content(*panel).map(|content| (*panel, content)))
        {
            match panel {
                Panel::Results => {
                    menu_areas.extend(results.text_areas(area, ui, padding, &theme))
                }
                Panel::DocumentList => menu_areas.extend(docs.text_areas(area, ui, &theme)),
                Panel::ChangeHistory => {
                    menu_areas.extend(history.text_areas(area, ui, padding, &theme))
                }
                Panel::FunctionList => {
                    menu_areas.extend(functions.text_areas(area, padding, &theme))
                }
                Panel::Folder => menu_areas.extend(folder.text_areas(area, padding, &theme)),
                Panel::Plugin(slot) => {
                    menu_areas.extend(plugin_panels.text_areas(slot, area, padding, &theme))
                }
            }
        }
        menu_areas.extend(faded(complete.text_areas(ui, &theme), chrome_alpha));
        menu_areas.extend(faded(param_hint.text_areas(ui, &theme), chrome_alpha));
        menu_areas.extend(faded(tooltip.text_areas(ui, &theme), chrome_alpha));
        menu_areas.extend(dialog.text_areas(find, ui, &theme));
        menu_areas.extend(faded(context.text_areas(ui, &theme), chrome_alpha));
        menu_areas.extend(peeker.text_areas(ui, &theme));
        menu_areas.extend(about.text_areas(ui, &theme));
        menu_areas.extend(confirm.text_areas(ui, &theme));
        if !shortcuts.is_open() {
            if !toolbar_list.is_open() {
                menu_areas.extend(prefs.text_areas(&theme));
            }
            menu_areas.extend(plugin_list.text_areas(&theme));
            menu_areas.extend(toolbar_list.text_areas(&theme));
        }
        menu_areas.extend(print.text_areas(&theme));
        menu_areas.extend(shortcuts.text_areas(&theme));
        menu_areas.extend(hash_dialog.text_areas(&theme));
        menu_areas.extend(styles.text_areas(&theme));
        menu_areas.extend(udl.text_areas(&theme));
        menu_areas.extend(browser.text_areas(&theme));
        menu_areas.extend(browser.filter_areas(&theme));
        menu_areas.extend(charset.text_areas(&theme));
        if !menu_areas.is_empty() {
            if let Err(err) = self.text_renderer.prepare(
                device,
                queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                menu_areas,
                &mut self.swash_cache,
            ) {
                eprintln!("npp: menu prepare failed: {err:?}");
            }
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("menu"),
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("menu pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Err(err) = self.text_renderer.render(&self.atlas, &self.viewport, &mut pass) {
                eprintln!("npp: menu render failed: {err:?}");
            }
            drop(pass);
            queue.submit(Some(encoder.finish()));
        }

        // The windows a dialog opens over itself -- the list behind a row, the
        // effects window -- and then their words.
        //
        // Two passes, and only while one of them is up: a window's panel has to
        // be above the dialog's rows, and its rows above its own panel, and the
        // batches above put the parent's words last. The panels are queued in a
        // batch of their own for exactly this gap.
        if self.chrome.queued() > 0 {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("chrome above"),
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("chrome above pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.chrome.draw(&mut pass);
            drop(pass);
            queue.submit(Some(encoder.finish()));

            let above = prefs.above_text_areas(&theme);
            if !above.is_empty() {
                if let Err(err) = self.text_renderer.prepare(
                    device,
                    queue,
                    &mut self.font_system,
                    &mut self.atlas,
                    &self.viewport,
                    above,
                    &mut self.swash_cache,
                ) {
                    eprintln!("npp: window prepare failed: {err:?}");
                }
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("chrome above text"),
                });
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("chrome above text pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if let Err(err) = self.text_renderer.render(&self.atlas, &self.viewport, &mut pass) {
                    eprintln!("npp: window render failed: {err:?}");
                }
                drop(pass);
                queue.submit(Some(encoder.finish()));
            }
        }

        // The other half of the comparison: the same buffer through our own
        // atlas, our own pipeline and our own projection, drawn under glyphon's
        // copy. Nothing else in the window goes through it yet.
        if self.glyph_demo_on {
            self.glyphs.begin();
            self.glyphs.set_projection(
                queue,
                crate::glyphs::Projection::ortho(width, height),
            );
            let colour = theme.foreground.to_linear();
            // The buffer's layout is read before the cache is borrowed: the two
            // live in this struct, and the rasteriser needs it mutably.
            let mut placed = Vec::new();
            if let Some(demo) = &self.glyph_demo {
                if let Some(run) = demo.layout_runs().next() {
                    for glyph in run.glyphs {
                        placed.push(glyph.physical((40.0, 332.0 + run.line_y), 1.0));
                    }
                }
            }
            for glyph in placed {
                let Some(image) = self.swash_cache.get_image(&mut self.font_system, glyph.cache_key)
                else {
                    continue;
                };
                if image.content != cosmic_text::SwashContent::Mask {
                    continue;
                }
                let placement = image.placement;
                if placement.width == 0 || placement.height == 0 {
                    continue;
                }
                let rect = [
                    glyph.x as f32 + placement.left as f32,
                    glyph.y as f32 - placement.top as f32,
                    placement.width as f32,
                    placement.height as f32,
                ];
                let coverage = image.data.clone();
                let (w, h) = (placement.width, placement.height);
                self.glyphs
                    .place(&coverage, w, h, rect, [colour[0], colour[1], colour[2], 1.0]);
            }
            self.glyphs.upload(device, queue);
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("glyph demo"),
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("glyph demo pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            self.glyphs.draw(&mut pass);
            drop(pass);
            queue.submit(Some(encoder.finish()));
        }

        // Ends the frame for the glyph atlas, and it is not optional.
        //
        // glyphon's atlas is a packer with an LRU cache, and its only way to make
        // room for a new glyph is to evict one that is *not* in use. "In use" is
        // a set that `prepare` fills and `trim` empties, so a frame that never
        // trims leaves every glyph ever drawn marked as live: the packer cannot
        // evict anything, `try_allocate` fails, the atlas doubles until it hits
        // the device's maximum texture size, and then every `prepare` returns
        // `AtlasFull` and the whole text pass is dropped -- menu bar, document
        // and status bar at once, with nothing on screen to say why.
        //
        // Zooming is what made it reachable. Each font size rasterises its own
        // copy of every glyph, so stepping from 15px to 40px one notch at a time
        // caches twenty-six complete alphabets, and the atlas fills long before
        // the user has done anything unusual.
        //
        // Called once, after both passes, rather than between them: the second
        // pass draws dropdowns and modals, and a trim in the middle would let the
        // second `prepare` evict a glyph the first pass had just queued.
        self.atlas.trim();

        // The cross-fade, and the frame kept for the next one.
        //
        // One texture, and only one of the two things ever happens to it in a
        // frame: a frame drawn while a fade is in flight blends it over the new
        // one, and a frame drawn between fades copies the new one into it. That
        // is what makes it the frame that was on screen when the buffer
        // changed: copying while the blend runs would overwrite it with the page
        // each fade is supposed to be covering.
        //
        // Nothing kept and nothing to blend: the frame is done. This is the path
        // a reader who never turned the row on takes, and it has to cost what it
        // cost before there was a fade at all.
        if !self.keep_frames {
            self.fade_started = None;
            self.kept_frame = None;
            return;
        }
        let alpha = match self.fade_started {
            Some(start) => {
                let t = start.elapsed().as_secs_f32() / FADE.as_secs_f32();
                if t >= 1.0 {
                    self.fade_started = None;
                    0.0
                } else {
                    1.0 - t
                }
            }
            None => 0.0,
        };
        let size = target_texture.size();
        let wrong = |kept: &Option<Kept>| kept.as_ref().is_none_or(|k| k.texture.size() != size);
        if wrong(&self.kept_frame) {
            // A window that changed size has no frame worth keeping, and the
            // first frame of one has none either.
            self.kept_frame = Some(self.kept(device, size.width, size.height));
        }
        if self.trail > 0.0 && alpha <= 0.0 {
            // A trail copies this frame and blends the last one in the same turn,
            // so it needs a second texture: the copy must not land in the one the
            // blend reads. The two swap places every frame, which is cheaper than
            // a second copy and cannot drift.
            if wrong(&self.spare_frame) {
                self.spare_frame = Some(self.kept(device, size.width, size.height));
            }
            if let (Some(kept), Some(spare)) = (&self.kept_frame, &self.spare_frame) {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("trail"),
                });
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: target_texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &spare.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    size,
                );
                queue.write_buffer(
                    &self.fade_uniform,
                    0,
                    bytemuck::cast_slice(&[self.trail, 0.0, 0.0, 0.0]),
                );
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("trail pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.fade_pipeline);
                pass.set_bind_group(0, &kept.bind, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                queue.submit(Some(encoder.finish()));
                // The frame just copied is the one the next trail reads.
                std::mem::swap(&mut self.kept_frame, &mut self.spare_frame);
            }
            return;
        }
        if alpha > 0.0 {
            if let Some(kept) = &self.kept_frame {
                queue.write_buffer(
                    &self.fade_uniform,
                    0,
                    bytemuck::cast_slice(&[alpha, 0.0, 0.0, 0.0]),
                );
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("fade"),
                });
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("fade pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.fade_pipeline);
                pass.set_bind_group(0, &kept.bind, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                queue.submit(Some(encoder.finish()));
            }
            return;
        }
        let Some(kept) = &self.kept_frame else {
            return;
        };
        if self.hold_frame {
            // An overlay is open: the frame kept is the one from before it, and
            // copying this one would put the overlay itself into every blur that
            // follows.
            return;
        }
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("kept frame"),
        });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: target_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &kept.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            size,
        );
        queue.submit(Some(encoder.finish()));
    }

    /// Draws the playground, which is the whole window.
    ///
    /// Two passes rather than one, because glyphon's pipeline has no depth state
    /// and wgpu requires a pipeline's depth attachment to match the pass it is
    /// used in. So the room is drawn with a depth buffer, then the label is
    /// drawn on top of it with the depth attachment dropped and the colour
    /// loaded rather than cleared. One submit, so the two are one frame.
    #[allow(clippy::too_many_arguments)]
    fn render_playground(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        playground: &mut Playground,
        theme: &crate::theme::Theme,
        width: f32,
        height: f32,
    ) {
        playground.prepare(
            device,
            queue,
            &mut self.font_system,
            theme,
            width.max(1.0) as u32,
            height.max(1.0) as u32,
        );

        let areas = playground.text_areas(theme, height);
        if let Err(err) = self.text_renderer.prepare(
            device,
            queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            areas,
            &mut self.swash_cache,
        ) {
            eprintln!("npp: playground text failed: {err:?}");
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("playground"),
        });
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("playground pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(theme.background.to_wgpu()),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: playground.depth_view(),
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            // The borrow of the pass is taken by a `let mut` so the borrow of
            // `playground` for its depth view ends with the descriptor.
            let mut pass = pass;
            playground.draw(&mut pass);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("playground label"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Err(err) = self.text_renderer.render(&self.atlas, &self.viewport, &mut pass) {
                eprintln!("npp: playground label failed: {err:?}");
            }
        }
        queue.submit(Some(encoder.finish()));
        self.atlas.trim();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_furniture_doubles_with_the_display() {
        let one = UiMetrics::at(1.0);
        assert_eq!((one.font_size, one.line_height), (UI_FONT_SIZE, UI_LINE_HEIGHT));
        assert_eq!(one.scale(), 1.0);
        let two = UiMetrics::at(2.0);
        assert_eq!((two.font_size, two.line_height), (30.0, 40.0));
        assert_eq!(two.scale(), 2.0);
        assert_eq!(two.metrics(), cosmic_text::Metrics::new(30.0, 40.0));
        // Whole pixels, because that is the size a glyph is rasterised at: 18.75
        // would be honoured by the shaper and come out with smeared stems.
        let quarter = UiMetrics::at(1.25);
        assert_eq!((quarter.font_size, quarter.line_height), (19.0, 25.0));
    }

    #[test]
    fn the_interface_size_sets_both_numbers_and_starts_at_the_constants() {
        // The default is the pair the constants name, to the pixel: the row
        // changes nothing until it is moved.
        assert_eq!(UiMetrics::at(1.0), UiMetrics::at_size(1.0, UI_FONT_SIZE));
        assert_eq!(
            UiMetrics::at_size(1.0, UI_FONT_SIZE).line_height,
            UI_LINE_HEIGHT
        );
        // A larger interface is larger in both numbers, by the document's own
        // four-thirds, and a density still multiplies it.
        let larger = UiMetrics::at_size(1.0, 20.0);
        assert_eq!((larger.font_size, larger.line_height), (20.0, 27.0));
        assert_eq!(UiMetrics::at_size(2.0, 20.0).font_size, 40.0);
        // `scale()` reads back off the line height, so the icons follow.
        assert_eq!(larger.scale(), 1.35);
        // And a nonsense size is the default rather than a window of nothing.
        assert_eq!(UiMetrics::at_size(1.0, 0.0), UiMetrics::at(1.0));
        assert_eq!(UiMetrics::at_size(1.0, f32::NAN), UiMetrics::at(1.0));
    }

    #[test]
    fn a_ui_cell_is_measured_at_the_ui_size() {
        // The bar's right-hand labels are laid out in these cells, so the run
        // has to be the width the font advances at the size the labels are
        // drawn at. Borrowing the document's cell is what put `INS` and a
        // missing-font sentence past the window's edge, where they were
        // clipped: the two numbers differ by the interface size over the text
        // size, and nothing said so.
        let mut font_system = cosmic_text::FontSystem::new();
        let small = cell_width(&mut font_system, UiMetrics::at(1.0).metrics());
        let large = cell_width(&mut font_system, UiMetrics::at_size(1.0, 21.0).metrics());
        assert!(small > 1.0, "{small}");
        assert!(large > small * 1.2, "{large} against {small}");
        // Measured, not guessed: a monospace cell of a real face is not exactly
        // six tenths of the pixel size, and a bar that assumed it would drift.
        assert!(
            (large - 21.0 * 0.6).abs() < 2.0,
            "a cell of {large} at 21px is not a monospace cell"
        );
    }

    #[test]
    fn a_nonsense_scale_is_the_plain_one() {
        // Not zero: a window whose furniture is nothing is worse than a window
        // that ignored the display.
        let one = UiMetrics::at(1.0);
        assert_eq!(UiMetrics::at(0.0), one);
        assert_eq!(UiMetrics::at(-2.0), one);
        assert_eq!(UiMetrics::at(f32::NAN), one);
        assert_eq!(UiMetrics::default(), one);
    }
}
