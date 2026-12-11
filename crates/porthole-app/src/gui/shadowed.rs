//! Text with a dark copy one pixel down and right under it. A stack would do the same, but each of
//! its upper children is a layer of its own, with its own buffers and draw calls, and the window
//! shows dozens of these.

mod glow;

use iced::advanced::layout::{self, Layout};
use iced::advanced::{graphics, image, renderer};
use iced::advanced::{Renderer as _, image::Renderer as _};
use iced::advanced::widget::{Tree, Widget};
use iced::{Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

pub struct Shadowed<'a, Message> {
    effect: Option<(u8, f32)>,
    /// The shadow first, so the text is drawn over it.
    children: [Element<'a, Message>; 2],
}

impl<'a, Message> Shadowed<'a, Message> {
    pub fn new(shadow: impl Into<Element<'a, Message>>, text: impl Into<Element<'a, Message>>) -> Self {
        Self { children: [shadow.into(), text.into()], effect: None }
    }

    pub fn with_effect(mut self, style: u8, phase: f32) -> Self {
        self.effect = Some((style, phase));
        self
    }
}

impl<Message> Widget<Message, Theme, Renderer> for Shadowed<'_, Message> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        if matches!(self.effect, Some((5 | 6, _))) {
            iced::advanced::widget::tree::Tag::of::<Option<glow::Glow>>()
        } else {
            iced::advanced::widget::tree::Tag::stateless()
        }
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        if matches!(self.effect, Some((5 | 6, _))) {
            iced::advanced::widget::tree::State::new(None::<glow::Glow>)
        } else {
            iced::advanced::widget::tree::State::None
        }
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        self.children[1].as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let [shadow, text] = &mut self.children;
        // As the stack this replaces: the text gets the whole room, the shadow one pixel less.
        let text = text.as_widget_mut().layout(&mut tree.children[1], renderer, limits);
        let shadow = shadow
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &limits.shrink(Size::new(1.0, 1.0)))
            .move_to(Point::new(1.0, 1.0));
        if let Some((style @ (5 | 6), _)) = self.effect {
            let face = tree.children[1].state.downcast_ref::<iced::advanced::widget::text::State<graphics::text::Paragraph>>();
            let cache = tree.state.downcast_mut::<Option<glow::Glow>>();
            if !cache.as_ref().is_some_and(|g| g.matches(face, style)) {
                *cache = glow::Glow::new(face, text.size(), style);
            }
        }
        let max = limits.max();
        let size = Size::new((text.size().width + 1.0).min(max.width), (text.size().height + 1.0).min(max.height));
        layout::Node::with_children(size, vec![shadow, text])
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        for (index, ((child, state), layout)) in self.children.iter().zip(&tree.children).zip(layout.children()).enumerate() {
            if index == 1 && let Some((design, phase)) = self.effect {
                // Clip a single shaped paragraph so ligatures and right-to-left names stay intact.
                let bounds = layout.bounds();
                if matches!(design, 2 | 4) {
                    let ink = super::theme::name_style_color(design, phase);
                    child.as_widget().draw(state, renderer, theme, &renderer::Style { text_color: ink }, layout, cursor, viewport);
                    let speck = |renderer: &mut Renderer, x: f32, y: f32, w: f32, h: f32, color| {
                        if let Some(bounds) = (Rectangle { x, y, width: w, height: h }).intersection(viewport) {
                            renderer.fill_quad(renderer::Quad { bounds, ..Default::default() }, color);
                        }
                    };
                    for (position, offset) in [(0.18, 0.0), (0.59, 0.67), (0.85, 0.31)] {
                        let t = (phase + offset).fract();
                        let x = bounds.x + position * bounds.width;
                        if design == 2 {
                            let y = bounds.y + bounds.height * (0.88 - t * 0.75);
                            let heat = (std::f32::consts::PI * t).sin();
                            speck(renderer, x + t * 2.0, y, 1.4, 2.0, iced::Color::from_rgba(1.0, 0.55, 0.12, heat));
                        } else {
                            let glint = (1.0 - (t - 0.5).abs() * 3.8).max(0.0);
                            if glint > 0.0 {
                                let y = bounds.y + (0.22 + offset * 0.45) * bounds.height;
                                let light = iced::Color::from_rgba(1.0, 1.0, 0.94, glint);
                                let reach = bounds.height * 0.24 * glint;
                                speck(renderer, x - reach, y, 1.0 + reach * 2.0, 1.0, light);
                                speck(renderer, x, y - reach * 1.25, 1.0, 1.0 + reach * 2.5, light);
                                speck(renderer, x - 1.0, y - 1.0, 3.0, 3.0, iced::Color::from_rgba(1.0, 0.91, 0.62, glint * 0.5));
                            }
                        }
                    }
                    continue;
                }
                if matches!(design, 5 | 6) {
                    let ink = super::theme::name_style_color(design, phase);
                    if let Some(glow) = tree.state.downcast_ref::<Option<glow::Glow>>() {
                        let opacity = if design == 5 {
                            0.79 + 0.21 * (phase * std::f32::consts::TAU).cos()
                        } else {
                            ink.g
                        };
                        let bounds = Rectangle { x: bounds.x - glow.inset(), y: bounds.y - glow.inset(),
                            width: glow.size.width, height: glow.size.height };
                        if let Some(clip) = bounds.intersection(viewport) {
                            renderer.draw_image(image::Image::new(&glow.handle).opacity(opacity), bounds, clip);
                        }
                    }
                    child.as_widget().draw(state, renderer, theme, &renderer::Style { text_color: ink }, layout, cursor, viewport);
                    continue;
                }
                if design == 0 {
                    // A moving reflection across the face of embossed gold lettering.
                    let bands = 8;
                    let center = 0.48 + 0.32 * (phase * std::f32::consts::TAU).sin();
                    for i in 0..bands {
                        let fraction = i as f32 / bands as f32;
                        let y = (bounds.y + bounds.height * fraction).floor();
                        let edge = bounds.y + bounds.height * (i + 1) as f32 / bands as f32;
                        let end = if i + 1 == bands { edge.ceil() } else { edge.floor() };
                        let band = Rectangle { y, height: end - y, ..bounds };
                        if let Some(clip) = band.intersection(viewport) {
                            let distance = (fraction - center) / 0.20;
                            let shine = (-distance * distance).exp();
                            let gold = iced::Color::from_rgb(0.86 + 0.14 * shine, 0.59 + 0.40 * shine, 0.17 + 0.74 * shine);
                            child.as_widget().draw(state, renderer, theme, &renderer::Style { text_color: gold }, layout, cursor, &clip);
                        }
                    }
                    continue;
                }
                if design == 7 {
                    let ink = iced::Color::from_rgb8(234, 178, 76);
                    child.as_widget().draw(state, renderer, theme, &renderer::Style { text_color: ink }, layout, cursor, viewport);
                    // Fine grains blink independently within the strokes of the shaped text.
                    let step = 4.0;
                    let count = (bounds.width / step).ceil() as usize;
                    for grain in 0..count {
                        let t = (phase + grain as f32 * 0.381_966).fract();
                        if t > 0.33 { continue; }
                        let gleam = (std::f32::consts::PI * t / 0.33).sin();
                        let x = bounds.x + grain as f32 * step;
                        let y = bounds.y + bounds.height * (0.22 + (grain * 7 % 11) as f32 * 0.045);
                        let grain = Rectangle { x, y, width: 3.2, height: 3.5 };
                        if let Some(clip) = grain.intersection(viewport) {
                            let gold = iced::Color::from_rgb(1.0, 0.79 + gleam * 0.21, 0.44 + gleam * 0.56);
                            child.as_widget().draw(state, renderer, theme, &renderer::Style { text_color: gold }, layout, cursor, &clip);
                        }
                    }
                    continue;
                }
                let bands = (bounds.width / 3.0).ceil().clamp(8.0, 32.0) as usize;
                for i in 0..bands {
                    let x = (bounds.x + bounds.width * i as f32 / bands as f32).floor();
                    let edge = bounds.x + bounds.width * (i + 1) as f32 / bands as f32;
                    let end = if i + 1 == bands { edge.ceil() } else { edge.floor() };
                    let band = Rectangle { x, width: end - x, ..bounds };
                    if let Some(clip) = band.intersection(viewport) {
                        let color = super::theme::name_style_color(design, phase - i as f32 / bands as f32 * 0.9);
                        child.as_widget().draw(state, renderer, theme, &renderer::Style { text_color: color }, layout, cursor, &clip);
                    }
                }
                continue;
            }
            child.as_widget().draw(state, renderer, theme, style, layout, cursor, viewport);
        }
    }
}

impl<'a, Message: 'a> From<Shadowed<'a, Message>>
    for Element<'a, Message>
{
    fn from(shadowed: Shadowed<'a, Message>) -> Self {
        Element::new(shadowed)
    }
}
