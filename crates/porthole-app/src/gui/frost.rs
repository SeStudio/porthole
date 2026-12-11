//! The blurred backdrop seen through a panel: drawn where the window-sized picture would be and
//! clipped to the panel, so the glass needs no per-frame blur.

use iced::advanced::image::{self, Image};
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::{Element, Length, Rectangle, Size, mouse};

/// Each rounded corner is stepped in by rows about this tall, up to MAX_CORNER_ROWS.
const CORNER_ROW_PX: f32 = 4.0;
const MAX_CORNER_ROWS: usize = 8;

/// The CPU compositor refills a window-sized mask for every clip layer, so there the glass is one
/// square layer.
fn software() -> bool {
    static SOFTWARE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SOFTWARE.get_or_init(|| std::env::var("ICED_BACKEND").is_ok_and(|b| b == "tiny-skia"))
}

pub struct Frost {
    handle: image::Handle,
    radius: f32,
    scene: Option<(super::theme::weather::Weather, u32)>,
    window: Option<Size>,
    tile: Option<u32>,
}

pub fn frost(handle: image::Handle, radius: f32) -> Frost {
    Frost { handle, radius, scene: None, window: None, tile: None }
}

impl Frost {
    pub fn for_window(mut self, size: Size, frame: u32, use_sheet: bool) -> Self {
        self.scene = super::theme::frost_weather().map(|weather| (weather, frame));
        if use_sheet && let Some(sheet) = super::theme::frost_sheet() {
            self.handle = sheet;
            self.tile = Some(frame % 60);
        }
        self.window = Some(size);
        self
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer> for Frost
where
    Renderer: image::Renderer<Handle = image::Handle>,
{
    fn size(&self) -> Size<Length> {
        Size { width: Length::Fill, height: Length::Fill }
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let Some(size) = renderer.measure_image(&self.handle) else { return };
        let (w, h) = if self.tile.is_some() { (80.0, 45.0) } else { (size.width as f32, size.height as f32) };
        if w < 1.0 || h < 1.0 {
            return;
        }
        // Covers the window the way the sharp picture behind it does, so the two line up.
        let window = self.window.map_or(*viewport, |size| Rectangle::with_size(size));
        let scale = (window.width / w).max(window.height / h);
        let (dw, dh) = (w * scale, h * scale);
        let picture = Rectangle { x: window.center_x() - dw / 2.0, y: window.center_y() - dh / 2.0, width: dw, height: dh };
        let picture = if let Some(n) = self.tile {
            Rectangle { x: picture.x - (n % 6) as f32 * dw, y: picture.y - (n / 6) as f32 * dh, width: dw * 6.0, height: dh * 10.0 }
        } else { picture };
        let Some(b) = layout.bounds().intersection(viewport) else { return };
        if let Some((scene, frame)) = &self.scene {
            renderer.with_layer(b, |renderer| {
                renderer.draw_image(Image::new(self.handle.clone()), picture, b);
                scene.paint(renderer, *frame, window, b);
            });
            return;
        }
        if software() {
            renderer.with_layer(b, |renderer| renderer.draw_image(Image::new(self.handle.clone()), picture, b));
            return;
        }
        let r = self.radius.min(b.width / 2.0).min(b.height / 2.0).max(0.0);
        // Each band reaches OVERLAP into its inner neighbour: at a fractional UI scale the band edges
        // fall between pixels and round apart, which left a hairline of the sharp picture between
        // them. The overlap redraws the same pixels, so it never shows; the outer edges stay put.
        const OVERLAP: f32 = 1.0;
        let mut bands = vec![Rectangle { x: b.x, y: b.y + r - OVERLAP, width: b.width, height: b.height - 2.0 * r + 2.0 * OVERLAP }];
        let rows = ((r / CORNER_ROW_PX).ceil() as usize).clamp(1, MAX_CORNER_ROWS);
        let step = r / rows as f32;
        for i in 0..rows {
            let rise = r - (i as f32 + 0.5) * step;
            let inset = r - (r * r - rise * rise).max(0.0).sqrt();
            let width = b.width - 2.0 * inset;
            bands.push(Rectangle { x: b.x + inset, y: b.y + i as f32 * step, width, height: step + OVERLAP });
            bands.push(Rectangle { x: b.x + inset, y: b.y + b.height - (i as f32 + 1.0) * step - OVERLAP, width, height: step + OVERLAP });
        }
        for band in bands.into_iter().filter(|band| band.width > 0.0 && band.height > 0.0) {
            renderer.with_layer(band, |renderer| {
                renderer.draw_image(Image::new(self.handle.clone()), picture, band);
            });
        }
    }
}

impl<'a, Message, Theme, Renderer> From<Frost> for Element<'a, Message, Theme, Renderer>
where
    Renderer: image::Renderer<Handle = image::Handle> + 'a,
{
    fn from(frost: Frost) -> Self {
        Element::new(frost)
    }
}
