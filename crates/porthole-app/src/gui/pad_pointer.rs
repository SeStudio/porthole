//! Porthole's own pointer for a controller's touchpad on a Wayland desktop (see steam_focus). Moves
//! go from the controller thread straight into the window (iced_winit::inject), not through the
//! app's update and a new view, so it keeps up with the touchpad; inject smooths them out to the
//! screen's frames. The layer here draws the desktop's cursor where the window thinks the mouse
//! is, while inject keeps the system one hidden: until a real mouse moves, which takes over at
//! once, or the window loses focus.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::advanced::image::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::{Color, Element, Event, Length, Point, Rectangle, Size, Vector, mouse};
use iced_winit::inject::{self, Pointer};

const DOT: f32 = 12.0;

struct State {
    window: Size,
    gesture: Option<Gesture>,
    gestures_logged: u8,
}

/// How Steam paced one stroke on the pad, for the log: the smoothing in inject sizes itself to it.
struct Gesture {
    started: Instant,
    last: Instant,
    gaps_us: Vec<u32>,
}

const GESTURE_PAUSE: Duration = Duration::from_millis(500);
const GESTURES_LOGGED: u8 = 3;

static STATE: Mutex<State> = Mutex::new(State { window: Size::new(800.0, 600.0), gesture: None, gestures_logged: 0 });
/// The last frame showed the pointer: the next mouse event redraws, in case it should go.
static DRAWN: AtomicBool = AtomicBool::new(false);

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_window_size(width: f32, height: f32) {
    state().window = Size::new(width, height);
}

/// Where it is, else where the real mouse was, else the middle of the window.
fn start(s: &State) -> Point {
    inject::target().unwrap_or(Point::new(s.window.width / 2.0, s.window.height / 2.0))
}

/// By `dx`, `dy` layout units.
pub fn moved(dx: f32, dy: f32) {
    let mut s = state();
    let from = start(&s);
    let at = Point::new((from.x + dx).clamp(0.0, (s.window.width - 1.0).max(0.0)), (from.y + dy).clamp(0.0, (s.window.height - 1.0).max(0.0)));
    let finished = note_move(&mut s, Instant::now());
    drop(s);
    inject::push(Pointer::MovedTo(at));
    if let Some(line) = finished {
        crate::logbook::line(&line);
    }
}

/// The log line of the stroke this move ended, if it is one of the first few long ones.
fn note_move(s: &mut State, now: Instant) -> Option<String> {
    let mut finished = None;
    if let Some(g) = s.gesture.take_if(|g| now.duration_since(g.last) > GESTURE_PAUSE)
        && g.gaps_us.len() >= 20
        && s.gestures_logged < GESTURES_LOGGED
    {
        s.gestures_logged += 1;
        let mut gaps = g.gaps_us;
        gaps.sort_unstable();
        let ms = |us: u32| f64::from(us) / 1000.0;
        finished = Some(format!(
            "controller pointer: {} moves in {:.2} s, gaps median {:.1} ms, 90% under {:.1} ms, longest {:.1} ms, glide pace {:.1} ms",
            gaps.len() + 1,
            g.last.duration_since(g.started).as_secs_f64(),
            ms(gaps[gaps.len() / 2]),
            ms(gaps[gaps.len() * 9 / 10]),
            ms(gaps[gaps.len() - 1]),
            inject::pace().as_secs_f64() * 1000.0,
        ));
    }
    match &mut s.gesture {
        Some(g) => {
            g.gaps_us.push(u32::try_from(now.duration_since(g.last).as_micros()).unwrap_or(u32::MAX));
            g.last = now;
        }
        None => s.gesture = Some(Gesture { started: now, last: now, gaps_us: Vec::new() }),
    }
    finished
}

pub fn button(button: mouse::Button, pressed: bool) {
    let at = start(&state());
    if !inject::active() {
        inject::push(Pointer::MovedTo(at));
    }
    inject::push(Pointer::Button(button, pressed));
}

/// Back to the real mouse, as when the window loses focus.
pub fn release() {
    inject::release();
}

/// Over everything, laid out apart from the page, taking no clicks.
pub fn layer<'a, Message: 'a>() -> Element<'a, Message> {
    Element::new(Layer)
}

struct Layer;

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Layer {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if matches!(event, Event::Mouse(_)) && (inject::active() || DRAWN.load(Ordering::Relaxed)) {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &iced::Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn overlay<'b>(
        &'b mut self,
        _tree: &'b mut Tree,
        _layout: Layout<'b>,
        _renderer: &iced::Renderer,
        _viewport: &Rectangle,
        _translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let shown = inject::active();
        if !shown {
            DRAWN.store(false, Ordering::Relaxed);
        }
        shown.then(|| overlay::Element::new(Box::new(Mark)))
    }
}

/// The cursor itself, as an overlay so it shows over open menus too. Its layout is empty, so it
/// never covers what lies under it.
struct Mark;

impl<Message> overlay::Overlay<Message, iced::Theme, iced::Renderer> for Mark {
    fn layout(&mut self, _renderer: &iced::Renderer, _bounds: Size) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn draw(&self, renderer: &mut iced::Renderer, _theme: &iced::Theme, _style: &renderer::Style, _layout: Layout<'_>, cursor: mouse::Cursor) {
        let Some(at) = cursor.position() else { return };
        DRAWN.store(true, Ordering::Relaxed);
        match super::pad_cursor::cursor() {
            Some(c) => {
                let bounds = Rectangle::new(Point::new(at.x - c.hot.0, at.y - c.hot.1), Size::new(c.width, c.height));
                renderer.draw_image(iced::advanced::image::Image::new(c.handle.clone()), bounds, bounds);
            }
            None => renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(Point::new(at.x - DOT / 2.0, at.y - DOT / 2.0), Size::new(DOT, DOT)),
                    border: iced::Border { radius: (DOT / 2.0).into(), width: 1.5, color: Color::from_rgba(0.0, 0.0, 0.0, 0.7) },
                    ..Default::default()
                },
                Color::WHITE,
            ),
        }
    }
}
