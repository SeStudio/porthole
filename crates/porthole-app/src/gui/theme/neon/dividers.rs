use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use iced::advanced::{
    Renderer as _,
    image::{Handle, Image, Renderer as _},
    layout, renderer,
    widget::{Tree, Widget},
};
use iced::theme::palette::mix;
use iced::widget::{Space, container, stack};
use iced::{Color, Element, Length, Rectangle, Size, mouse};

use super::super::{active, alpha, overlay, panel};

#[derive(Clone, Copy)]
pub(crate) enum Seam {
    Header,
    Members,
    Sharing,
}

impl Seam {
    fn vertical(self) -> bool {
        matches!(self, Self::Members)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Boundary {
    Window,
    Panels,
    Scrolled,
}

type Slots = Rc<[Cell<Option<Rectangle>>; 3]>;

pub(crate) struct Dividers(Option<Slots>);

impl Dividers {
    pub(crate) fn new(joined: bool) -> Self {
        Self((joined && super::enabled()).then(Slots::default))
    }

    pub(crate) fn slot<'a, M: 'a>(&self, seam: Seam, span: f32) -> Element<'a, M> {
        let (w, h) = if seam.vertical() {
            (span.into(), Length::Fill)
        } else {
            (Length::Fill, span.into())
        };
        let neon = self.0.is_some();
        let fill = container(Space::new())
            .width(w)
            .height(h)
            .style(move |_| container::Style {
                background: (!neon).then(|| panel().into()),
                ..Default::default()
            });
        let mark: Element<'_, M> = if let Some(slots) = &self.0 {
            Element::new(Drawing::Mark(slots.clone(), seam))
        } else {
            let line = if seam.vertical() {
                Space::new().width(1).height(h)
            } else {
                Space::new().width(w).height(1)
            };
            let line = container(line).style(|_| container::Style {
                background: Some(overlay(0.18).into()),
                ..Default::default()
            });
            container(line).center_x(w).center_y(h).into()
        };
        stack![fill, mark].into()
    }

    pub(crate) fn header<'a, M: 'a>(&self, header: Element<'a, M>, gap: f32) -> Element<'a, M> {
        // A zero-height gutter is culled by iced. Its seam is still on the header's bottom edge.
        if gap == 0.0
            && let Some(slots) = &self.0
        {
            return stack![header, Element::new(Drawing::HeaderEdge(slots.clone()))].into();
        }
        header
    }

    pub(crate) fn finish<'a, M: 'a>(&self, panes: Element<'a, M>, boundary: Boundary) -> Element<'a, M> {
        let Some(slots) = &self.0 else { return panes };
        stack![panes, Element::new(Drawing::Light(slots.clone(), boundary))].into()
    }
}

pub(crate) fn section<'a, M: 'a>() -> Element<'a, M> {
    stack![
        Space::new().width(Length::Fill).height(1),
        Element::new(Drawing::Section)
    ]
    .into()
}

enum Drawing {
    Mark(Slots, Seam),
    HeaderEdge(Slots),
    Light(Slots, Boundary),
    Section,
}

impl<M> Widget<M, iced::Theme, iced::Renderer> for Drawing {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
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
            Self::Mark(slots, seam) => slots[*seam as usize].set(Some(layout.bounds())),
            Self::HeaderEdge(slots) => {
                let b = layout.bounds();
                slots[Seam::Header as usize].set(Some(Rectangle {
                    y: b.y + b.height,
                    height: 0.0,
                    ..b
                }));
            }
            Self::Section => {
                let b = layout.bounds();
                let y = b.center_y();
                let start = b.x;
                let end = b.x + b.width;
                let area = Rectangle {
                    x: start,
                    y: y - 8.0,
                    width: end - start,
                    height: 16.0,
                };
                for brush in &tubes().brushes {
                    brush.draw(renderer, area, *viewport, Run::Free, start, end, y, 0.38);
                }
            }
            Self::Light(slots, boundary) => {
                let [header, members, sharing] = slots.each_ref().map(Cell::take);
                let area = layout.bounds();
                let clip = match boundary {
                    Boundary::Panels => *viewport,
                    Boundary::Window | Boundary::Scrolled => {
                        let Some(clip) = area.intersection(viewport) else { return };
                        clip
                    }
                };
                let tubes = tubes();
                let top = header.map(|b| b.center_y());
                let bottom = sharing.map(|b| b.center_y());
                for brush in &tubes.brushes {
                    if brush.filament && *boundary != Boundary::Scrolled {
                        super::frame::outline(renderer, area.shrink(0.75), clip, *boundary == Boundary::Window);
                    }
                    for y in [top, bottom].into_iter().flatten() {
                        brush.draw(
                            renderer,
                            area,
                            clip,
                            Run::Across,
                            area.x + 0.75,
                            area.x + area.width - 0.75,
                            y,
                            1.0,
                        );
                    }
                    if let Some(b) = members {
                        brush.draw(
                            renderer,
                            area,
                            clip,
                            Run::Down,
                            top.unwrap_or(area.y + 0.75),
                            bottom.unwrap_or(area.y + area.height - 0.75),
                            b.center_x(),
                            1.0,
                        );
                    }
                }
            }
        }
    }
}

const STRIP: u32 = 111;
const SAMPLES: u32 = 64;

#[derive(Clone, Copy, PartialEq)]
enum Run {
    Across,
    Down,
    Free,
}

struct Tubes {
    colors: [Color; 3],
    brushes: [Brush; 2],
}

#[derive(Clone, Copy, PartialEq)]
enum Piece {
    End(Run, bool, u8),
    Straight(bool, u8, u8),
}

struct Brush {
    filament: bool,
    palette: TubePalette,
    pieces: RefCell<std::collections::VecDeque<(Piece, Handle)>>,
}

fn glow(tint: Color, distance: f32, filament: bool) -> image::Rgba<u8> {
    let gaussian = |sigma: f32| (-0.5 * (distance / sigma).powi(2)).exp();
    let light = if filament {
        alpha(mix(tint, Color::WHITE, 0.74 * gaussian(1.0)), gaussian(1.4))
    } else {
        alpha(tint, 0.36 * gaussian(21.0) + 0.55 * gaussian(6.5))
    };
    image::Rgba(alpha(light, light.a * tint.a).into_rgba8())
}

const BEND: f32 = 18.0;
const SPILL: f32 = 55.0;
const JOIN: f32 = BEND + 18.0;

// Distance to a tube running right from a quarter bend. Radius zero gives a round cap.
pub(in crate::gui::theme) fn bend_distance(u: f32, v: f32, radius: f32) -> f32 {
    let dx = u - radius;
    let dy = v + radius;
    let straight = dx.min(0.0).hypot(v);
    let arc = if dx <= 0.0 && dy >= 0.0 {
        (dx.hypot(dy) - radius).abs()
    } else {
        u.hypot(dy)
    };
    straight.min(arc)
}

impl Tubes {
    fn new(colors: [Color; 3]) -> Self {
        Self {
            colors,
            brushes: [Brush::new(colors, false), Brush::new(colors, true)],
        }
    }
}

impl Brush {
    fn new(colors: [Color; 3], filament: bool) -> Self {
        Self {
            filament,
            palette: TubePalette::from_colors(colors),
            pieces: Default::default(),
        }
    }

    fn cached(&self, key: Piece, render: impl FnOnce() -> image::RgbaImage) -> Handle {
        let mut pieces = self.pieces.borrow_mut();
        if let Some((_, image)) = pieces.iter().find(|(cached, _)| *cached == key) {
            return image.clone();
        }
        let pixels = render();
        let image = Handle::from_rgba(pixels.width(), pixels.height(), pixels.into_raw());
        if pieces.len() == 40 {
            pieces.pop_front();
        }
        pieces.push_back((key, image.clone()));
        image
    }

    fn straight(&self, upright: bool, from: u8, to: u8) -> Handle {
        self.cached(Piece::Straight(upright, from, to), || {
            let shades = std::array::from_fn::<_, { SAMPLES as usize }, _>(|i| {
                let t = i as f32 / (SAMPLES - 1) as f32;
                self.palette
                    .at((f32::from(from) * (1.0 - t) + f32::from(to) * t) / 96.0)
            });
            let pixels = image::RgbaImage::from_fn(SAMPLES, STRIP, |x, y| {
                glow(
                    shades[x as usize],
                    y.abs_diff(STRIP / 2) as f32,
                    self.filament,
                )
            });
            if upright {
                image::imageops::rotate90(&pixels)
            } else {
                pixels
            }
        })
    }

    fn end(&self, run: Run, last: bool, stop: u8) -> Handle {
        self.cached(Piece::End(run, last, stop), || {
            let ink = self.palette.at(f32::from(stop) / 96.0);
            let falloff =
                std::array::from_fn::<_, 241, _>(|i| glow(ink, i as f32 * 0.25, self.filament));
            let length = (SPILL + JOIN) as u32;
            let depth = (2.0 * SPILL + BEND) as u32;
            let (w, h) = if run == Run::Down {
                (depth, length)
            } else {
                (length, depth)
            };
            image::RgbaImage::from_fn(w, h, |x, y| {
                let (along, across) = if run == Run::Down { (y, x) } else { (x, y) };
                let along = if last { length - 1 - along } else { along };
                let u = along as f32 + 0.5 - SPILL;
                let v = across as f32 + 0.5 - (SPILL + BEND);
                let radius = if run == Run::Free { 0.0 } else { BEND };
                let index = (bend_distance(u, v, radius) * 4.0).round() as usize;
                let mut pixel = falloff.get(index).copied().unwrap_or(image::Rgba([0; 4]));
                if run == Run::Across {
                    // Ease into the lit side rail along the bend instead of painting a cap over it.
                    let t = (u.max(v + BEND) / BEND).clamp(0.0, 1.0);
                    pixel[3] = (f32::from(pixel[3]) * t * t * (3.0 - 2.0 * t)).round() as u8;
                }
                pixel
            })
        })
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        area: Rectangle,
        clip: Rectangle,
        run: Run,
        start: f32,
        end: f32,
        cross: f32,
        scale: f32,
    ) {
        let span = end - start;
        if span <= 0.0 || area.width <= 0.0 || area.height <= 0.0 {
            return;
        }
        let scale = scale.min(span / (2.0 * BEND));
        let upright = run == Run::Down;
        let rect = |along, across, length, depth| {
            if upright {
                Rectangle {
                    x: across,
                    y: along,
                    width: depth,
                    height: length,
                }
            } else {
                Rectangle {
                    x: along,
                    y: across,
                    width: length,
                    height: depth,
                }
            }
        };
        let position = |along| {
            let (x, y) = if upright {
                (cross, along)
            } else {
                (along, cross)
            };
            (TubePalette::position((x - area.x) / area.width, (y - area.y) / area.height)
                .clamp(0.0, 1.0)
                * 96.0)
                .round() as u8
        };
        let paint =
            |renderer: &mut iced::Renderer, image: Handle, bounds: Rectangle, region: Rectangle| {
                if let Some(clip) = region.intersection(&clip) {
                    renderer.with_layer(clip, |renderer| {
                        renderer.draw_image(Image::new(image).snap(true), bounds, clip)
                    });
                }
            };
        if upright {
            // Internal T-junctions share the horizontal filament at each end.
            let width = STRIP as f32 * scale;
            let region = rect(start, cross - width * 0.5, span, width);
            paint(renderer, self.straight(true, position(start), position(end)), region, region);
            return;
        }
        let reach = (JOIN * scale).min(span * 0.5);
        for (last, at, tangent) in [(false, start, start + reach), (true, end, end - reach)] {
            let head = if last {
                at - JOIN * scale
            } else {
                at - SPILL * scale
            };
            let bounds = rect(
                head,
                cross - (SPILL + BEND) * scale,
                (SPILL + JOIN) * scale,
                (2.0 * SPILL + BEND) * scale,
            );
            let from = if last { tangent } else { head };
            let region = rect(
                from,
                cross - (SPILL + BEND) * scale,
                reach + SPILL * scale,
                (2.0 * SPILL + BEND) * scale,
            );
            paint(
                renderer,
                self.end(run, last, position(tangent)),
                bounds,
                region,
            );
        }
        if span > 2.0 * reach {
            let texture = self.straight(upright, position(start + reach), position(end - reach));
            let depth = STRIP as f32 * scale;
            let region = rect(
                start + reach,
                cross - depth * 0.5,
                span - 2.0 * reach,
                depth,
            );
            paint(renderer, texture, region, region);
        }
    }
}

fn tubes() -> Rc<Tubes> {
    let t = &active().tokens;
    let colors = super::tube_colors(t);
    thread_local! { static CACHE: RefCell<Option<Rc<Tubes>>> = const { RefCell::new(None) }; }
    CACHE.with_borrow_mut(|cache| {
        if let Some(tubes) = cache
            && tubes.colors == colors
        {
            return tubes.clone();
        }
        let tubes = Rc::new(Tubes::new(colors));
        *cache = Some(tubes.clone());
        tubes
    })
}

const BLUE_STOP: f32 = 0.34;
const VIOLET_STOP: f32 = 0.66;

pub(in crate::gui::theme) struct TubePalette([Color; 4]);

impl TubePalette {
    const ACROSS: f32 = 0.58;
    const UP: f32 = 1.0 - Self::ACROSS;

    pub(in crate::gui::theme) fn position(x: f32, y: f32) -> f32 {
        Self::ACROSS * x + Self::UP * (1.0 - y)
    }

    pub(in crate::gui::theme) fn new(t: &super::super::Tokens) -> Self {
        Self::from_colors(super::tube_colors(t))
    }

    pub(super) fn from_colors(colors: [Color; 3]) -> Self {
        let [cyan, violet, pink] = colors.map(|c| super::super::to_hsl(c.r, c.g, c.b));
        let turn = (violet.0 - cyan.0 + 180.0).rem_euclid(360.0) - 180.0;
        let blue = (
            (cyan.0 + turn * 0.52).rem_euclid(360.0),
            (cyan.1 + violet.1) * 0.5,
            0.5,
        );
        Self([cyan, blue, violet, pink].map(|(h, s, _)| {
            let (r, g, b) = super::super::from_hsl(h, (s * 1.3).min(1.0), 0.56);
            Color::from_rgba(r, g, b, colors[0].a)
        }))
    }

    pub(in crate::gui::theme) fn at(&self, t: f32) -> Color {
        let [cyan, blue, violet, pink] = self.0;
        if t < BLUE_STOP {
            mix(cyan, blue, t / BLUE_STOP)
        } else if t < VIOLET_STOP {
            mix(blue, violet, (t - BLUE_STOP) / (VIOLET_STOP - BLUE_STOP))
        } else {
            mix(violet, pink, (t - VIOLET_STOP) / (1.0 - VIOLET_STOP))
        }
    }
}
