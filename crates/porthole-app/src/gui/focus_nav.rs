//! Moving focus without a mouse: Tab order, arrows by position on screen, and keeping the focused
//! control in view. The widgets themselves take focus and react to Enter in the patched
//! iced_widget (vendor/iced/widget/src/focus.rs).

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable, TextInput};
use iced::advanced::widget::{self, Id, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Length, Rectangle, Size, Task, Vector, mouse};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Next,
    Previous,
    Up,
    Down,
    Left,
    Right,
}

/// The page keys: they scroll, and never move focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Up,
    Down,
    Home,
    End,
    /// A controller's scroll stick: a small move, repeated while it is held.
    NudgeUp,
    NudgeDown,
}

/// Room left between a control and the edge of its scroll area when it is brought into view.
const VIEW_MARGIN: f32 = 16.0;
/// Past this far off to the side, the next row loses to a control straight ahead.
const FAR_SIDEWAYS: f32 = 240.0;

/// The id of a screen's main action: where focus starts when nothing has it yet.
pub const PRIMARY: &str = "focus-primary";
/// The id of window chrome (a card's back and close): never where focus starts.
pub const CHROME: &str = "focus-chrome";
/// The id of a control's small companion (the "?" beside a field): reached with Left and Right
/// from its row, never a stop on the way up or down.
pub const ASIDE: &str = "focus-aside";
/// The id of a text box that is not a one-line field (the note in a report): typed into like any
/// field, so the on-screen keyboard opens for it too.
pub const TEXT_AREA: &str = "focus-text-area";
/// The id a `reader` takes focus under.
const READER: &str = "focus-reader";
/// How far one press moves the text in a reader, of its visible height.
const READER_STEP: f32 = 0.5;
const NUDGE_STEP: f32 = 0.12;
/// The id the page under a modal announces itself with; its state says whether it starts or ends.
const COVERED: &str = "focus-covered";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Plain,
    Primary,
    Chrome,
    Aside,
}

#[derive(Debug, Clone)]
struct Spot {
    /// Where it is drawn: its layout bounds minus the scrolling around it.
    drawn: Rectangle,
    /// Its layout bounds, in the space of the scroll area holding it.
    bounds: Rectangle,
    focused: bool,
    text: bool,
    role: Role,
    /// A reader's own scroll area, by order of appearance.
    reads: Option<usize>,
    /// The scroll areas around it, outermost first: (order of appearance, viewport, translation).
    scrollers: Vec<(usize, Rectangle, Vector)>,
}

/// What the first pass learns: every focusable control and where it is.
#[derive(Debug, Clone, Default)]
pub struct Map {
    spots: Vec<Spot>,
    /// Every scroll area by order of appearance: its viewport, content and current translation.
    areas: Vec<(Rectangle, Rectangle, Vector)>,
    /// The scroll areas under an open modal, which nothing may move.
    covered: Vec<usize>,
}

impl Map {

    pub fn has_focus(&self) -> bool {
        self.focused().is_some()
    }

    pub fn focused_text_input(&self) -> Option<Rectangle> {
        self.spots.iter().find(|s| s.focused && s.text).map(|s| s.drawn)
    }

    fn focused(&self) -> Option<usize> {
        self.spots.iter().position(|s| s.focused)
    }

    /// Up and down on a focused reader move its text; focus leaves only from the text's end.
    fn read_on(&self, step: Move) -> Option<Apply> {
        let focused = self.focused()?;
        let area = self.spots[focused].reads?;
        let (viewport, content, translation) = *self.areas.get(area)?;
        let room = (content.height - viewport.height).max(0.0);
        let by = match step {
            Move::Down => (viewport.height * READER_STEP).min(room - translation.y),
            Move::Up => -(viewport.height * READER_STEP).min(translation.y),
            // As in a long list: Right goes to its end and Left to its start, in one press.
            Move::Right => room - translation.y,
            Move::Left => -translation.y,
            _ => return None,
        };
        (by.abs() > 0.5).then(|| Apply { target: focused, scroll: vec![(area, Vector::new(0.0, by))], seen: 0, scrollers: 0 })
    }

    fn target(&self, step: Move) -> Option<usize> {
        let count = self.spots.len();
        if count == 0 {
            return None;
        }
        let current = self.focused();
        // A reader spans its row: once its text is at an end, Right goes on as Down does and Left
        // as Up does, not sideways to whatever shares the row.
        let step = match (step, current.and_then(|i| self.spots[i].reads)) {
            (Move::Right, Some(_)) => Move::Down,
            (Move::Left, Some(_)) => Move::Up,
            _ => step,
        };
        match (step, current) {
            (Move::Next, Some(i)) => Some((i + 1) % count),
            (Move::Previous, Some(i)) => Some((i + count - 1) % count),
            (_, None) => Some(self.start()),
            (Move::Left | Move::Right, Some(i)) => self
                .nearest(i, step)
                .or_else(|| self.out_of_list(i, step))
                .or_else(|| self.chrome_past(i, step))
                .or_else(|| self.wrapped(i, step))
                .or(Some(i)),
            (_, Some(i)) => self.next_row(i, step).or_else(|| self.chrome_above(i, step)).or_else(|| self.wrapped(i, step)).or(Some(i)),
        }
    }

    /// Whether Up and Down may land on `j`: never on a card's back and close, and on a "?" only
    /// when it is alone on its row.
    fn a_stop(&self, j: usize) -> bool {
        let spot = &self.spots[j];
        match spot.role {
            Role::Chrome => false,
            Role::Aside => !self.spots.iter().enumerate().any(|(k, other)| {
                k != j && !matches!(other.role, Role::Chrome | Role::Aside) && span_gap(spot.drawn.y, spot.drawn.height, other.drawn.y, other.drawn.height) == 0.0
            }),
            _ => true,
        }
    }

    /// Right from the last control of a row: the card's close button, the one way to it by
    /// direction.
    fn chrome_past(&self, i: usize, step: Move) -> Option<usize> {
        if step != Move::Right || self.spots[i].role == Role::Chrome {
            return None;
        }
        let chrome = self.spots.iter().enumerate().filter(|(_, s)| s.role == Role::Chrome);
        chrome.max_by(|a, b| a.1.drawn.x.total_cmp(&b.1.drawn.x)).map(|(j, _)| j)
    }

    /// Up from a card's top row: its close or back button, the nearer one, before wrapping round.
    fn chrome_above(&self, i: usize, step: Move) -> Option<usize> {
        if step != Move::Up || self.spots[i].role == Role::Chrome {
            return None;
        }
        let a = self.spots[i].drawn;
        self.spots
            .iter()
            .enumerate()
            .filter(|(j, s)| s.role == Role::Chrome && s.drawn.y + s.drawn.height <= a.y + 0.5 && self.in_reach(i, *j))
            .min_by(|x, y| (x.1.drawn.center_x() - a.center_x()).abs().total_cmp(&(y.1.drawn.center_x() - a.center_x()).abs()))
            .map(|(j, _)| j)
    }

    /// Whether focus may go from `from` to `to` by position. An entry scrolled out of a list is
    /// still laid out where it would be drawn, over or under whatever sits past the list's edge,
    /// so from outside the list it would be taken for a neighbour of that.
    fn in_reach(&self, from: usize, to: usize) -> bool {
        let (a, b) = (&self.spots[from], &self.spots[to]);
        let mut shift = Vector::ZERO;
        b.scrollers.iter().all(|&(index, viewport, translation)| {
            let seen = Rectangle { x: viewport.x - shift.x, y: viewport.y - shift.y, ..viewport };
            shift = shift + translation;
            a.scrollers.iter().any(|(shared, _, _)| *shared == index)
                || (span_gap(seen.y, seen.height - 2.0, b.drawn.y, b.drawn.height) == 0.0 && span_gap(seen.x, seen.width - 2.0, b.drawn.x, b.drawn.width) == 0.0)
        })
    }

    /// Up or down. The nearest control that way is the one straight above or below, which in a
    /// form can lie two rows away when the row between is a short control off to the side. So the
    /// next row in the order the controls were laid out wins when it lies wholly before that one.
    fn next_row(&self, i: usize, step: Move) -> Option<usize> {
        let a = self.spots[i].drawn;
        let before = |r: Rectangle| if step == Move::Down { r.center_y() > a.center_y() + 1.0 } else { r.center_y() < a.center_y() - 1.0 };
        let order: Vec<usize> = if step == Move::Down { (i + 1..self.spots.len()).collect() } else { (0..i).rev().collect() };
        let order: Vec<usize> = order.into_iter().filter(|&j| self.in_reach(i, j) && self.a_stop(j)).collect();
        let nearest = self.nearest(i, step);
        let Some(first) = order.iter().position(|&j| before(self.spots[j].drawn)) else { return nearest };
        // Down from the top row (the header, a card's title bar) enters what is below at its main
        // action, else at its beginning, wherever that is: not at whatever sits under the button.
        if step == Move::Down && !self.spots.iter().any(|s| s.drawn.y + s.drawn.height <= a.y + 0.5) {
            let main = self.spots.iter().position(|s| s.role == Role::Primary && before(s.drawn)).unwrap_or(order[first]);
            // A second row of the header itself still comes first.
            let between = nearest.filter(|&n| self.spots[n].drawn.y + self.spots[n].drawn.height <= self.spots[main].drawn.y + 0.5);
            return Some(between.unwrap_or(main));
        }
        let lead = self.spots[order[first]].drawn;
        let row = order[first..].iter().copied().take_while(|&j| span_gap(lead.y, lead.height, self.spots[j].drawn.y, self.spots[j].drawn.height) == 0.0);
        let in_row = row.min_by(|&x, &y| {
            let miss = |j: usize| (span_gap(a.x, a.width, self.spots[j].drawn.x, self.spots[j].drawn.width), (self.spots[j].drawn.center_x() - a.center_x()).abs());
            miss(x).0.total_cmp(&miss(y).0).then(miss(x).1.total_cmp(&miss(y).1))
        })?;
        let Some(nearest) = nearest else { return Some(in_row) };
        let (r, n) = (self.spots[in_row].drawn, self.spots[nearest].drawn);
        let wholly_before = if step == Move::Down { r.y + r.height <= n.y + 0.5 } else { r.y >= n.y + n.height - 0.5 };
        // The next row wins, unless it lies far off to the side while a control is straight ahead.
        let far_off = span_gap(a.x, a.width, r.x, r.width) > FAR_SIDEWAYS && span_gap(a.x, a.width, n.x, n.width) == 0.0;
        Some(if wholly_before && !far_off { in_row } else { nearest })
    }

    /// Past the last control that way: on to the far end, as a menu does. Left and right stay on
    /// the row; up and down take the control nearest in line on the first or last row.
    fn wrapped(&self, i: usize, step: Move) -> Option<usize> {
        let a = self.spots[i].drawn;
        let sideways = matches!(step, Move::Left | Move::Right);
        let others = || {
            self.spots.iter().enumerate().filter(move |(j, s)| *j != i && s.role != Role::Chrome && self.in_reach(i, *j) && (sideways || self.a_stop(*j))).map(|(j, s)| (j, s.drawn))
        };
        match step {
            Move::Left | Move::Right => {
                let row = others().filter(|(_, b)| span_gap(a.y, a.height, b.y, b.height) == 0.0);
                if step == Move::Right { row.min_by(|x, y| x.1.x.total_cmp(&y.1.x)) } else { row.max_by(|x, y| x.1.x.total_cmp(&y.1.x)) }.map(|(j, _)| j)
            }
            Move::Up | Move::Down => {
                let edge = |b: &Rectangle| if step == Move::Down { b.y } else { -(b.y + b.height) };
                let far = others().map(|(_, b)| edge(&b)).min_by(f32::total_cmp)?;
                others()
                    .filter(|(_, b)| edge(b) <= far + 8.0)
                    .min_by(|x, y| {
                        let off = |b: &Rectangle| (span_gap(a.x, a.width, b.x, b.width), (b.center_x() - a.center_x()).abs());
                        off(&x.1).0.total_cmp(&off(&y.1).0).then(off(&x.1).1.total_cmp(&off(&y.1).1))
                    })
                    .map(|(j, _)| j)
            }
            _ => None,
        }
    }

    /// The controls in the same innermost list as `i`, in order, and that list's viewport; None
    /// outside a list. A list holds only part of what the area around it holds (chrome aside): a
    /// card's or page's own scrolling body holds all of it, and is not one.
    fn list_of(&self, i: usize) -> Option<(Vec<usize>, Rectangle)> {
        let scrollers = &self.spots[i].scrollers;
        let &(list, viewport, _) = scrollers.last()?;
        let inside = |area: Option<usize>| -> Vec<usize> {
            (0..self.spots.len())
                .filter(|&j| self.spots[j].role != Role::Chrome)
                .filter(|&j| area.is_none_or(|k| self.spots[j].scrollers.iter().any(|(s, _, _)| *s == k)))
                .collect()
        };
        let members = inside(Some(list));
        let around = inside(scrollers.len().checked_sub(2).map(|p| scrollers[p].0));
        (members.len() < around.len()).then_some((members, viewport))
    }

    /// Left or right with nothing beside it in a list: Right skips past the list, Left goes to its
    /// first entry, and from there out before it.
    fn out_of_list(&self, i: usize, step: Move) -> Option<usize> {
        let (members, _) = self.list_of(i)?;
        let (first, last) = (*members.first()?, *members.last()?);
        match step {
            Move::Right => (last + 1 < self.spots.len()).then_some(last + 1),
            Move::Left if i != first => Some(first),
            Move::Left => first.checked_sub(1),
            _ => None,
        }
    }

    /// Where focus starts: the screen's main action, else its first control that is not chrome.
    fn start(&self) -> usize {
        self.spots
            .iter()
            .position(|s| s.role == Role::Primary)
            .or_else(|| self.spots.iter().position(|s| s.role != Role::Chrome))
            .unwrap_or(0)
    }

    /// The next control that way, preferring the same row (or column): edge to edge distance,
    /// with anything off to the side counted far heavier than distance along.
    fn nearest(&self, from: usize, step: Move) -> Option<usize> {
        let a = self.spots[from].drawn;
        self.spots
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != from && self.in_reach(from, *i))
            .filter_map(|(i, spot)| {
                let b = spot.drawn;
                // (gap along the move, how far the two miss each other across it, centre offset across)
                let (ahead, gap, miss, offset) = match step {
                    Move::Right => (b.center_x() > a.center_x() + 1.0, b.x - (a.x + a.width), span_gap(a.y, a.height, b.y, b.height), b.center_y() - a.center_y()),
                    Move::Left => (b.center_x() < a.center_x() - 1.0, a.x - (b.x + b.width), span_gap(a.y, a.height, b.y, b.height), b.center_y() - a.center_y()),
                    Move::Down => (b.center_y() > a.center_y() + 1.0, b.y - (a.y + a.height), span_gap(a.x, a.width, b.x, b.width), b.center_x() - a.center_x()),
                    Move::Up => (b.center_y() < a.center_y() - 1.0, a.y - (b.y + b.height), span_gap(a.x, a.width, b.x, b.width), b.center_x() - a.center_x()),
                    _ => return None,
                };
                // Left and right stay on the row: a control on another row is not "to the right".
                let sideways = matches!(step, Move::Left | Move::Right);
                if !ahead || (sideways && miss > 0.0) || (!sideways && !self.a_stop(i)) {
                    return None;
                }
                Some((i, gap.max(0.0) + 6.0 * miss + 0.25 * offset.abs()))
            })
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(i, _)| i)
    }
}

/// How far apart two spans are along one axis; 0 when they overlap.
fn span_gap(a_start: f32, a_size: f32, b_start: f32, b_size: f32) -> f32 {
    (b_start - (a_start + a_size)).max(a_start - (b_start + b_size)).max(0.0)
}

/// Moves focus, shows the ring, and scrolls the new control into view. One task: the move is
/// planned and applied in the same pass over the widgets, not a frame later.
pub fn move_focus<M: Send + 'static>(step: Move) -> Task<M> {
    iced::widget::focus::set_visible(true);
    iced::advanced::widget::operate(Moving { walk: Walk::default(), step }).discard()
}

/// Walks the tree, then chains the planned move so the runtime applies it at once.
struct Moving {
    walk: Walk,
    step: Move,
}

impl Operation<()> for Moving {
    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        Operation::<()>::custom(&mut self.walk, id, bounds, state);
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
        let walk = &mut self.walk;
        Operation::<()>::traverse(walk, operate);
    }

    fn scrollable(&mut self, id: Option<&Id>, bounds: Rectangle, content: Rectangle, translation: Vector, state: &mut dyn Scrollable) {
        Operation::<()>::scrollable(&mut self.walk, id, bounds, content, translation, state);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        Operation::<()>::text_input(&mut self.walk, id, bounds, state);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        Operation::<()>::focusable(&mut self.walk, id, bounds, state);
    }

    fn finish(&self) -> Outcome<()> {
        match plan(&self.walk.map, self.step) {
            Some(apply) => Outcome::Chain(Box::new(apply)),
            None => Outcome::None,
        }
    }
}

/// The second pass of a move: which control takes focus, and how its scroll area moves.
pub(super) fn plan(map: &Map, step: Move) -> Option<Apply> {
    if let Some(read) = map.read_on(step) {
        return Some(read);
    }
    let target = map.target(step)?;
    let spot = &map.spots[target];
    // Innermost first: bring the control into its own list, then that spot into each list around it.
    // Layout bounds ignore scrolling, so a list's new translation moves the spot for the next one out.
    let mut rect = spot.bounds;
    let mut scroll = Vec::new();
    for &(index, viewport, translation) in spot.scrollers.iter().rev() {
        let visible = Rectangle { x: viewport.x + translation.x, y: viewport.y + translation.y, ..viewport };
        let dy = bring_into_view(rect.y, rect.height, visible.y, visible.height);
        let dx = bring_into_view(rect.x, rect.width, visible.x, visible.width);
        if dx != 0.0 || dy != 0.0 {
            scroll.push((index, Vector::new(dx, dy)));
        }
        rect.x -= translation.x + dx;
        rect.y -= translation.y + dy;
    }
    Some(Apply { target, scroll, seen: 0, scrollers: 0 })
}

/// Scrolls the list the focused control is in by a page, or to its top or end; the area around it
/// when that list cannot move that way. Focus stays where it is.
pub fn page_scroll<M: Send + 'static>(page: Page) -> Task<M> {
    iced::advanced::widget::operate(Paging { walk: Walk::default(), page }).discard()
}

/// The scroll a page key makes, keeping focus where it is; None when nothing around the focused
/// control can move that way.
pub(super) fn page_step(map: &Map, page: Page) -> Option<Apply> {
    let by = |index: usize| {
        let (viewport, content, translation) = *map.areas.get(index)?;
        let room = (content.height - viewport.height).max(0.0);
        let by = match page {
            Page::Down => (viewport.height * 0.9).min(room - translation.y),
            Page::Up => -(viewport.height * 0.9).min(translation.y),
            Page::NudgeDown => (viewport.height * NUDGE_STEP).min(room - translation.y),
            Page::NudgeUp => -(viewport.height * NUDGE_STEP).min(translation.y),
            Page::Home => -translation.y,
            Page::End => room - translation.y,
        };
        (by.abs() > 0.5).then_some((index, Vector::new(0.0, by)))
    };
    let focused = map.focused();
    let around = focused.and_then(|f| {
        let spot = &map.spots[f];
        spot.reads.into_iter().chain(spot.scrollers.iter().rev().map(|&(index, _, _)| index)).find_map(by)
    });
    // Nothing around the focus moves (or nothing has it): the largest area on top that can. Text
    // with no control in it is reached this way.
    let scroll = around.or_else(|| {
        (0..map.areas.len())
            .filter(|index| !map.covered.contains(index))
            .filter_map(by)
            .max_by(|a, b| {
                let size = |i: usize| map.areas[i].0.width * map.areas[i].0.height;
                size(a.0).total_cmp(&size(b.0))
            })
    })?;
    Some(Apply { target: focused.unwrap_or(usize::MAX), scroll: vec![scroll], seen: 0, scrollers: 0 })
}

struct Paging {
    walk: Walk,
    page: Page,
}

impl Operation<()> for Paging {
    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        Operation::<()>::custom(&mut self.walk, id, bounds, state);
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
        Operation::<()>::traverse(&mut self.walk, operate);
    }

    fn scrollable(&mut self, id: Option<&Id>, bounds: Rectangle, content: Rectangle, translation: Vector, state: &mut dyn Scrollable) {
        Operation::<()>::scrollable(&mut self.walk, id, bounds, content, translation, state);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        Operation::<()>::text_input(&mut self.walk, id, bounds, state);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        Operation::<()>::focusable(&mut self.walk, id, bounds, state);
    }

    fn finish(&self) -> Outcome<()> {
        match page_step(&self.walk.map, self.page) {
            Some(apply) => Outcome::Chain(Box::new(apply)),
            None => Outcome::None,
        }
    }
}

/// Reads where everything focusable is, for the on-screen keyboard and for tests.
pub fn map() -> Task<Map> {
    iced::advanced::widget::operate(Collect::default())
}

pub fn unfocus<M: Send + 'static>() -> Task<M> {
    iced::widget::focus::set_visible(false);
    iced::advanced::widget::operate(Apply { target: usize::MAX, scroll: Vec::new(), seen: 0, scrollers: 0 })
}

fn bring_into_view(start: f32, size: f32, view_start: f32, view_size: f32) -> f32 {
    let (end, view_end) = (start + size, view_start + view_size);
    // Too tall to fit, or above the view: line its top up; below the view: line its bottom up.
    if size + 2.0 * VIEW_MARGIN >= view_size || start - VIEW_MARGIN < view_start {
        start - VIEW_MARGIN - view_start
    } else if end + VIEW_MARGIN > view_end {
        end + VIEW_MARGIN - view_end
    } else {
        0.0
    }
}

/// The first pass of a move, as an operation that returns what it found.
#[derive(Default)]
struct Collect(pub(super) Walk);

impl Operation<Map> for Collect {
    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        Operation::<Map>::custom(&mut self.0, id, bounds, state);
    }

    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Map>)) {
        self.0.traverse(operate);
    }

    fn scrollable(&mut self, id: Option<&Id>, bounds: Rectangle, content: Rectangle, translation: Vector, state: &mut dyn Scrollable) {
        Operation::<Map>::scrollable(&mut self.0, id, bounds, content, translation, state);
    }

    fn text_input(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn TextInput) {
        Operation::<Map>::text_input(&mut self.0, id, bounds, state);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        Operation::<Map>::focusable(&mut self.0, id, bounds, state);
    }

    fn finish(&self) -> Outcome<Map> {
        Outcome::Some(self.0.map.clone())
    }
}

/// Walks the tree noting every focusable control.
#[derive(Default)]
pub(super) struct Walk {
    pub(super) map: Map,
    /// Scroll areas around the current point of the walk: (order, viewport, its translation).
    scrollers: Vec<(usize, Rectangle, Vector)>,
    seen_scrollers: usize,
    entering: Option<(usize, Rectangle, Vector)>,
    last_text: Option<Rectangle>,
    covered: bool,
}

impl<T> Operation<T> for Walk {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        let entered = self.entering.take();
        if let Some(scroller) = entered {
            self.scrollers.push(scroller);
        }
        operate(self);
        if entered.is_some() {
            self.scrollers.pop();
        }
    }

    fn scrollable(&mut self, _id: Option<&Id>, bounds: Rectangle, content: Rectangle, translation: Vector, _state: &mut dyn Scrollable) {
        self.entering = Some((self.seen_scrollers, bounds, translation));
        self.map.areas.push((bounds, content, translation));
        if self.covered {
            self.map.covered.push(self.seen_scrollers);
        }
        self.seen_scrollers += 1;
    }

    fn custom(&mut self, id: Option<&Id>, _bounds: Rectangle, state: &mut dyn std::any::Any) {
        if id.is_some_and(|id| *id == Id::new(COVERED))
            && let Some(covered) = state.downcast_ref::<bool>()
        {
            self.covered = *covered;
        }
    }

    fn text_input(&mut self, _id: Option<&Id>, bounds: Rectangle, _state: &mut dyn TextInput) {
        self.last_text = Some(bounds);
    }

    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Focusable) {
        let role = match id {
            Some(id) if *id == Id::new(PRIMARY) => Role::Primary,
            Some(id) if *id == Id::new(CHROME) => Role::Chrome,
            Some(id) if *id == Id::new(ASIDE) => Role::Aside,
            _ => Role::Plain,
        };
        let shift = self.scrollers.iter().fold(Vector::ZERO, |sum, (_, _, t)| sum + *t);
        let drawn = Rectangle { x: bounds.x - shift.x, y: bounds.y - shift.y, ..bounds };
        self.map.spots.push(Spot {
            drawn,
            bounds,
            focused: state.is_focused(),
            text: self.last_text.take() == Some(bounds) || id.is_some_and(|id| *id == Id::new(TEXT_AREA)),
            role,
            // A reader announces itself just before the scroll area it wraps.
            reads: id.is_some_and(|id| *id == Id::new(READER)).then_some(self.seen_scrollers),
            scrollers: self.scrollers.clone(),
        });
    }
}

pub(super) struct Apply {
    target: usize,
    scroll: Vec<(usize, Vector)>,
    seen: usize,
    scrollers: usize,
}

impl<T> Operation<T> for Apply {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn scrollable(&mut self, _id: Option<&Id>, bounds: Rectangle, content: Rectangle, _translation: Vector, state: &mut dyn Scrollable) {
        if let Some((_, by)) = self.scroll.iter().find(|(index, _)| *index == self.scrollers) {
            state.scroll_by(widget::operation::scrollable::AbsoluteOffset { x: by.x, y: by.y }, bounds, content);
        }
        self.scrollers += 1;
    }

    fn focusable(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Focusable) {
        if self.seen == self.target {
            state.focus();
        } else {
            state.unfocus();
        }
        self.seen += 1;
    }
}

/// The page under an open modal: no control in it takes focus or a key press, and the focus it
/// had comes back when the modal closes.
pub fn inert<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    inert_if(true, content)
}

/// Inert only while `active`; the same widget either way, so the tree keeps its state.
pub fn inert_if<'a, Message: 'a>(active: bool, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Inert { content: content.into(), active })
}

struct Inert<'a, Message> {
    content: Element<'a, Message>,
    active: bool,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Inert<'_, Message> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        if self.active {
            let id = Id::new(COVERED);
            operation.custom(Some(&id), layout.bounds(), &mut true);
            self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, &mut Blind(operation));
            operation.custom(Some(&id), layout.bounds(), &mut false);
        } else {
            self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // Modifier changes still reach the page, or it keeps a Shift released while the modal was up.
        if self.active && matches!(event, Event::Keyboard(e) if !matches!(e, iced::keyboard::Event::ModifiersChanged(_))) {
            return;
        }
        // Its focus is kept, not shown: hidden here too, or a focused control's tip opens over the modal.
        iced::widget::focus::hide_rings(self.active);
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        iced::widget::focus::hide_rings(false);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        iced::widget::focus::hide_rings(self.active);
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        iced::widget::focus::hide_rings(false);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

/// A box of text too long to show at once, as a stop for the keyboard and the controller: nothing
/// in it takes focus, so without this it could only be scrolled by mouse or finger. `content` is
/// the scroll area, or a container directly around it.
pub fn reader<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Reader { content: content.into() })
}

struct Reader<'a, Message> {
    content: Element<'a, Message>,
}

#[derive(Default)]
struct ReaderFocus(bool);

impl Focusable for ReaderFocus {
    fn is_focused(&self) -> bool {
        self.0
    }

    fn focus(&mut self) {
        self.0 = true;
    }

    fn unfocus(&mut self) {
        self.0 = false;
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Reader<'_, Message> {
    fn tag(&self) -> widget::tree::Tag {
        widget::tree::Tag::of::<ReaderFocus>()
    }

    fn state(&self) -> widget::tree::State {
        widget::tree::State::new(ReaderFocus::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        operation.focusable(Some(&Id::new(READER)), layout.bounds(), tree.state.downcast_mut::<ReaderFocus>());
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let pressed = matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)) | Event::Touch(iced::touch::Event::FingerPressed { .. }));
        if pressed {
            tree.state.downcast_mut::<ReaderFocus>().0 = false;
        }
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        if tree.state.downcast_ref::<ReaderFocus>().0 && iced::widget::focus::visible() {
            iced::widget::focus::draw_ring(renderer, layout.bounds(), 6.0, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<iced::advanced::overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

/// Passes every operation on except focus, so the page's scroll positions and text still answer.
struct Blind<'a, T>(&'a mut dyn Operation<T>);

impl<T> Operation<T> for Blind<'_, T> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        self.0.traverse(&mut |inner| operate(&mut Blind(inner)));
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.0.container(id, bounds);
    }

    fn scrollable(&mut self, id: Option<&Id>, bounds: Rectangle, content: Rectangle, translation: Vector, state: &mut dyn Scrollable) {
        self.0.scrollable(id, bounds, content, translation, state);
    }

    fn text(&mut self, id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.0.text(id, bounds, text);
    }

    fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn std::any::Any) {
        self.0.custom(id, bounds, state);
    }

    fn finish(&self) -> Outcome<T> {
        self.0.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(focused: usize, rects: &[(f32, f32, f32, f32)]) -> Map {
        let spots = rects
            .iter()
            .enumerate()
            .map(|(i, &(x, y, width, height))| {
                let drawn = Rectangle { x, y, width, height };
                Spot { drawn, bounds: drawn, focused: i == focused, text: false, role: Role::Plain, reads: None, scrollers: Vec::new() }
            })
            .collect();
        Map { spots, areas: Vec::new(), covered: Vec::new() }
    }

    // A form: a list on the right of its row, a short checkbox, then a long one reaching under the list.
    const FORM: &[(f32, f32, f32, f32)] = &[(400.0, 0.0, 150.0, 30.0), (20.0, 40.0, 180.0, 24.0), (20.0, 80.0, 500.0, 24.0)];

    #[test]
    fn down_and_up_take_the_next_row_even_when_it_is_off_to_the_side() {
        assert_eq!(map(0, FORM).target(Move::Down), Some(1));
        assert_eq!(map(1, FORM).target(Move::Down), Some(2));
        assert_eq!(map(2, FORM).target(Move::Up), Some(1));
        assert_eq!(map(1, FORM).target(Move::Up), Some(0));
    }

    #[test]
    fn two_columns_keep_to_their_own_column() {
        // Left column rows first in layout order, then the right column's.
        let columns = &[(0.0, 0.0, 100.0, 20.0), (0.0, 30.0, 100.0, 20.0), (200.0, 0.0, 100.0, 20.0), (200.0, 25.0, 100.0, 20.0), (200.0, 50.0, 100.0, 20.0)];
        assert_eq!(map(2, columns).target(Move::Down), Some(3));
        assert_eq!(map(3, columns).target(Move::Down), Some(4));
        assert_eq!(map(4, columns).target(Move::Up), Some(3));
        assert_eq!(map(0, columns).target(Move::Down), Some(1));
    }

    #[test]
    fn down_from_the_header_enters_the_page_at_its_beginning() {
        // A button at the header's right end, the page's two tiles on the left, a side list under the button.
        let page = &[(700.0, 0.0, 30.0, 30.0), (50.0, 60.0, 200.0, 80.0), (260.0, 60.0, 200.0, 80.0), (650.0, 60.0, 120.0, 24.0)];
        assert_eq!(map(0, page).target(Move::Down), Some(1));
        assert_eq!(map(3, page).target(Move::Up), Some(0));
        // With a second header row under the button, that row is next.
        let two_rows = &[(700.0, 0.0, 30.0, 30.0), (700.0, 34.0, 30.0, 30.0), (50.0, 80.0, 200.0, 80.0), (650.0, 80.0, 120.0, 24.0)];
        assert_eq!(map(0, two_rows).target(Move::Down), Some(1));
    }

    #[test]
    fn a_move_past_the_edge_wraps_to_the_far_side() {
        let grid = &[(0.0, 0.0, 50.0, 20.0), (60.0, 0.0, 50.0, 20.0), (0.0, 30.0, 50.0, 20.0), (60.0, 30.0, 50.0, 20.0)];
        assert_eq!(map(1, grid).target(Move::Right), Some(0));
        assert_eq!(map(0, grid).target(Move::Left), Some(1));
        assert_eq!(map(3, grid).target(Move::Down), Some(1));
        assert_eq!(map(0, grid).target(Move::Up), Some(2));
        // Alone on its row: left and right stay.
        assert_eq!(map(0, &[(0.0, 0.0, 50.0, 20.0), (0.0, 30.0, 50.0, 20.0)]).target(Move::Right), Some(0));
    }

    fn area(view_height: f32, content_height: f32, at: f32) -> (Rectangle, Rectangle, Vector) {
        let rect = |height| Rectangle { x: 0.0, y: 0.0, width: 300.0, height };
        (rect(view_height), rect(content_height), Vector::new(0.0, at))
    }

    #[test]
    fn a_reader_scrolls_its_text_before_focus_moves_on() {
        let mut map = map(0, &[(0.0, 0.0, 300.0, 200.0), (0.0, 220.0, 80.0, 30.0)]);
        map.spots[0].reads = Some(0);
        map.areas = vec![area(200.0, 500.0, 0.0)];
        let step = plan(&map, Move::Down).unwrap();
        assert_eq!((step.target, step.scroll.clone()), (0, vec![(0, Vector::new(0.0, 100.0))]));
        assert!(plan(&map, Move::Up).is_some_and(|step| step.target == 1), "at the top, up leaves the reader");
        map.areas = vec![area(200.0, 500.0, 300.0)];
        assert_eq!(plan(&map, Move::Down).unwrap().target, 1);
        // Right from the end goes on to what is below, as Down does.
        assert_eq!(plan(&map, Move::Right).unwrap().target, 1);
        map.areas = vec![area(200.0, 500.0, 120.0)];
        let end = plan(&map, Move::Right).unwrap();
        assert_eq!((end.target, end.scroll.clone()), (0, vec![(0, Vector::new(0.0, 180.0))]), "Right jumps to the end of the text");
        let start = plan(&map, Move::Left).unwrap();
        assert_eq!((start.target, start.scroll.clone()), (0, vec![(0, Vector::new(0.0, -120.0))]), "Left jumps back to its start");
    }

    #[test]
    fn the_scroll_stick_moves_text_no_control_sits_in() {
        // The page under a modal, then the modal's own text, which is smaller.
        let mut map = map(usize::MAX, &[(0.0, 0.0, 80.0, 30.0)]);
        map.areas = vec![area(600.0, 2000.0, 0.0), area(300.0, 900.0, 0.0)];
        map.covered = vec![0];
        let step = page_step(&map, Page::NudgeDown).unwrap();
        assert_eq!(step.scroll, vec![(1, Vector::new(0.0, 36.0))]);
        assert!(page_step(&map, Page::NudgeUp).is_none());
        map.covered.clear();
        assert_eq!(page_step(&map, Page::Down).unwrap().scroll[0].0, 0);
    }

    #[test]
    fn entries_scrolled_out_of_a_list_are_not_neighbours_of_what_lies_past_it() {
        // A list 100 high showing two of its four entries, a button under it, another under that.
        let list = (0, Rectangle { x: 0.0, y: 0.0, width: 200.0, height: 100.0 }, Vector::ZERO);
        let mut map = map(4, &[
            (0.0, 0.0, 200.0, 40.0),
            (0.0, 50.0, 200.0, 40.0),
            (0.0, 100.0, 200.0, 40.0),
            (0.0, 150.0, 200.0, 40.0),
            (0.0, 110.0, 80.0, 30.0),
            (0.0, 160.0, 80.0, 30.0),
        ]);
        for entry in &mut map.spots[..4] {
            entry.scrollers = vec![list];
        }
        assert_eq!(map.target(Move::Down), Some(5));
        assert_eq!(map.target(Move::Up), Some(1));
        // Inside the list the hidden entries are next as before.
        map.spots[4].focused = false;
        map.spots[1].focused = true;
        assert_eq!(map.target(Move::Down), Some(2));
        assert_eq!(map.target(Move::Right), Some(4));
    }

    #[test]
    fn up_and_down_skip_the_question_marks_and_the_close_button() {
        // A card: close at the top right, then two rows of a field with a "?" at its right, then a
        // "?" alone on its row.
        let mut map = map(1, &[
            (460.0, 0.0, 30.0, 30.0),
            (20.0, 50.0, 300.0, 30.0),
            (440.0, 54.0, 24.0, 24.0),
            (20.0, 100.0, 300.0, 30.0),
            (440.0, 104.0, 24.0, 24.0),
            (440.0, 150.0, 24.0, 24.0),
        ]);
        map.spots[0].role = Role::Chrome;
        for aside in [2, 4, 5] {
            map.spots[aside].role = Role::Aside;
        }
        let from = |map: &Map, i: usize, step| {
            let mut map = map.clone();
            map.spots.iter_mut().enumerate().for_each(|(j, s)| s.focused = j == i);
            map.target(step)
        };
        assert_eq!(from(&map, 1, Move::Down), Some(3));
        assert_eq!(from(&map, 2, Move::Down), Some(3), "down from a ? goes to the next field, not the next ?");
        assert_eq!(from(&map, 3, Move::Down), Some(5), "a ? alone on its row is a stop");
        assert_eq!(from(&map, 1, Move::Up), Some(0), "up from the first row is the close button above it");
        assert_eq!(from(&map, 0, Move::Up), Some(5), "up from the close button wraps to the bottom");
        assert_eq!(from(&map, 1, Move::Right), Some(2));
        assert_eq!(from(&map, 2, Move::Right), Some(0), "right from the row's end is the close button");
        assert_eq!(from(&map, 0, Move::Down), Some(1));
    }
}
