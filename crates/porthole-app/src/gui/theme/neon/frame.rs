use std::{cell::{Cell, RefCell}, rc::Rc};

use iced::advanced::{
    image::{Handle, Image, Renderer as _},
    layout, renderer,
    widget::{Tree, Widget},
};
use iced::{Color, Element, Length, Rectangle, Size, mouse, widget::stack};

use super::super::{Anchor, active, alpha};
use super::TubePalette;

const HALO: u32 = 48;
const RADIUS: u32 = super::PANEL_RADIUS as u32;
const CORNER: u32 = 2 * HALO;
const SIZE: u32 = CORNER * 2 + 96;
const CUTS: [u32; 4] = [0, CORNER, SIZE - CORNER, SIZE];
const TILES: [(usize, usize); 8] = [(0, 0), (1, 0), (2, 0), (0, 1), (2, 1), (0, 2), (1, 2), (2, 2)];

struct Light {
    colors: [Color; 3],
    tiles: [Handle; 8],
}

impl Light {
    fn new(colors: [Color; 3], range: (f32, f32), window: bool) -> Self {
        let palette = TubePalette::from_colors(colors);
        let half = SIZE as f32 * 0.5;
        // Only the straight runs stretch. The tube diameter, corner radius and falloff stay in UI pixels.
        let tiles = TILES.map(|(col, row)| {
            let tile = image::RgbaImage::from_fn(CUTS[col + 1] - CUTS[col], CUTS[row + 1] - CUTS[row], |x, y| {
                let x = (x + CUTS[col]) as f32 + 0.5;
                let y = (y + CUTS[row]) as f32 + 0.5;
                let dx = (x - half).abs() - (half - (HALO + RADIUS) as f32);
                let dy = (y - half).abs() - (half - (HALO + RADIUS) as f32);
                let distance = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - RADIUS as f32;
                // The client edge is a filled lip. Only freestanding panels have air outside the tube.
                let d = if window { (-distance - 0.5).max(0.0) } else { (distance + 0.5).abs() };
                let gaussian = |sigma: f32| (-0.5 * (d / sigma).powi(2)).exp();
                let core = gaussian(0.9);
                let bloom = 0.40 * gaussian(5.0) + 0.29 * gaussian(16.0);
                let opacity = (core + bloom).min(1.0);
                let span = (SIZE - 2 * HALO) as f32;
                let t = TubePalette::position((x - HALO as f32) / span, (y - HALO as f32) / span).clamp(0.0, 1.0);
                let t = range.0 + (range.1 - range.0) * t;
                let color = iced::theme::palette::mix(palette.at(t), Color::WHITE, core * if window { 0.34 } else { 0.77 });
                image::Rgba(alpha(color, colors[0].a * opacity).into_rgba8())
            });
            Handle::from_rgba(tile.width(), tile.height(), tile.into_raw())
        });
        Self { colors, tiles }
    }
}

enum Frame {
    Panel(Rc<Light>),
    Window,
    Measure(Rc<Cell<Option<Rectangle>>>, f32),
    Modal(Rc<Cell<Option<Rectangle>>>),
}

/// A fitting card's halo is painted outside its scroll viewport. Overflow follows the scrolled card.
pub(crate) struct ModalFrame(Option<Rc<Cell<Option<Rectangle>>>>);

impl ModalFrame {
    pub(crate) fn new() -> Self {
        Self(super::enabled().then(|| Rc::new(Cell::new(None))))
    }

    pub(crate) fn card<'a, M: 'a>(&self, card: Element<'a, M>, max_height: f32) -> Element<'a, M> {
        let Some(bounds) = &self.0 else { return card };
        stack![card, Element::new(Frame::Measure(bounds.clone(), max_height))]
            .width(Length::Shrink).height(Length::Shrink).into()
    }

    pub(crate) fn backdrop<'a, M: 'a>(self, backdrop: Element<'a, M>) -> Element<'a, M> {
        let Some(bounds) = self.0 else { return backdrop };
        stack![backdrop, Element::new(Frame::Modal(bounds))].into()
    }
}

fn light(anchor: Option<Anchor>, window: bool) -> Rc<Light> {
    let colors = {
        let t = &active().tokens;
        super::tube_colors(t)
    };
    let (slot, range) = match anchor {
        _ if window => (3, (0.0, 1.0)),
        Some(Anchor::Members) => (1, (0.0, 0.60)),
        Some(Anchor::Chat) => (2, (0.40, 1.0)),
        _ => (0, (0.0, 1.0)),
    };
    thread_local! { static LIGHTS: RefCell<[Option<Rc<Light>>; 4]> = const { RefCell::new([None, None, None, None]) }; }
    LIGHTS.with_borrow_mut(|lights| {
        if let Some(light) = &lights[slot]
            && light.colors == colors
        {
            return light.clone();
        }
        let light = Rc::new(Light::new(colors, range, window));
        lights[slot] = Some(light.clone());
        light
    })
}

pub(crate) fn window_rim<'a, M: 'a>(page: Element<'a, M>, joined: bool) -> Element<'a, M> {
    if joined && super::enabled() { stack![page, Element::new(Frame::Window)].into() } else { page }
}

pub(crate) fn framed<'a, M: 'a>(face: Element<'a, M>, anchor: Option<Anchor>) -> Element<'a, M> {
    if !super::enabled() { return face; }
    let light = light(anchor, false);
    stack![face, Element::new(Frame::Panel(light))].into()
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Frame {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        let size = <Self as Widget<M, iced::Theme, iced::Renderer>>::size(self);
        layout::atomic(limits, size.width, size.height)
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: layout::Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        match self {
            Self::Window => {
                let area = layout.bounds();
                if let Some(clip) = area.intersection(viewport) {
                    outline(renderer, area.shrink(0.75), clip, true);
                }
            }
            Self::Panel(light) => light.paint(renderer, layout.bounds(), viewport),
            Self::Measure(slot, max_height) => {
                let bounds = layout.bounds();
                if bounds.height <= *max_height {
                    slot.set(Some(bounds));
                } else {
                    slot.set(None);
                    light(None, false).paint(renderer, bounds, viewport);
                }
            }
            Self::Modal(slot) => {
                if let Some(bounds) = slot.take() {
                    light(None, false).paint(renderer, bounds, viewport);
                }
            }
        }
    }
}

pub(super) fn outline(renderer: &mut iced::Renderer, bounds: Rectangle, clip: Rectangle, window: bool) {
    use iced::advanced::Renderer as _;
    renderer.with_layer(clip, |renderer| light(None, window).paint(renderer, bounds, &clip));
}

impl Light {
    fn paint(&self, renderer: &mut iced::Renderer, bounds: Rectangle, viewport: &Rectangle) {
        let cuts = |start: f32, length: f32| {
            // Keep a straight section between the corner tiles, including on shallow headers.
            let r = (HALO as f32).min(length * 0.36);
            [
                start - r,
                start + r,
                start + length - r,
                start + length + r,
            ]
        };
        let xs = cuts(bounds.x, bounds.width);
        let ys = cuts(bounds.y, bounds.height);
        for ((col, row), tile) in TILES.into_iter().zip(&self.tiles) {
            let rect = Rectangle {
                x: xs[col],
                y: ys[row],
                width: xs[col + 1] - xs[col],
                height: ys[row + 1] - ys[row],
            };
            if rect.width > 0.0 && rect.height > 0.0 && rect.intersects(viewport) {
                renderer.draw_image(Image::new(tile.clone()).snap(true), rect, rect);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_corner_is_filled_up_to_the_native_frame() {
        let colors = [Color::from_rgb8(90, 220, 255); 3];
        let alpha = |window| {
            let light = Light::new(colors, (0.0, 1.0), window);
            let Handle::Rgba { width, pixels, .. } = &light.tiles[0] else { unreachable!() };
            pixels[((HALO * width + HALO) * 4 + 3) as usize]
        };
        assert_eq!(alpha(true), 255);
        assert!(alpha(false) < 160);
    }

    #[test]
    fn light_falls_off_outside_the_tube() {
        let light = Light::new(
            [
                Color::from_rgb8(90, 220, 255),
                Color::from_rgb8(180, 114, 255),
                Color::from_rgb8(239, 132, 188),
            ],
            (0.0, 1.0), false,
        );
        let Handle::Rgba {
            width, height, pixels, ..
        } = &light.tiles[1]
        else {
            unreachable!()
        };
        let top = image::RgbaImage::from_raw(*width, *height, pixels.to_vec()).unwrap();
        let alpha_at = |distance| top.get_pixel(40, HALO - distance)[3];
        assert!(alpha_at(0) > 240);
        assert!(alpha_at(3) > alpha_at(9));
        assert!(alpha_at(6) > 4);
        assert!(alpha_at(16) > 24);
        assert!(alpha_at(42) < 5);
        assert!(top.get_pixel(40, HALO + 16)[3] > 24);
        assert!(top.get_pixel(0, HALO - 1)[1] > top.get_pixel(top.width() - 1, HALO - 1)[1]);
    }
}
