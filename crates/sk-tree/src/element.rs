//! Elements an embedding program registers a tag for. In the page such an element is a `<div>`; a
//! [`NativeElement`] of the program paints a picture between its background and its children, and
//! hears its input before the page. The picture is recorded once and kept on the GPU, so a pan or a
//! zoom presents the last scene again with another matrix.
//!
//! This API is unstable: it may change in a minor release.

mod access;
mod anchors;
mod boxes;
mod canvas;
mod images;
mod input;
mod kept;
mod looks;
mod text;

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use gpui::{point, px, AnyElement, App, Bounds, CursorStyle, IntoElement as _, Pixels, Window};
use gpui::{Refineable as _, Styled as _, VnDrawingPlace};
use sk_runtime::redjs::api::{Context, Value as JsValue};

pub use crate::surface::KeyCode;
pub use access::{AccessAction, AccessNode, AccessTree};
pub(crate) use anchors::{drawn, in_picture};
pub use canvas::{Align, Baseline, Canvas, Radii, Shadow, TextMetrics, Width};
pub use images::{Image, ImageError, ImageFilter};
pub(crate) use input::wants_motion;
pub(crate) use input::{handled, passes, tap};
pub use input::{ElementInput, Handled, Pointer, PointerKind};
pub use kept::{PartKey, View};
pub use looks::StyledBox;
pub use sk_css::Token;
pub use text::{TextMemory, TextZoom};

pub use gpui::{
    hsla, linear_color_stop, linear_gradient, point as at, rgb, rgba, Background,
    CursorStyle as Cursor, Hsla, Point, Role, SharedString, Size, TouchPhase,
};

use crate::tree::{self, Node, Tree};
use crate::windows::{self, WinKey};
use kept::{Kept, Source, Value};

/// A rectangle, in CSS pixels or the units of a world.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(&self, at: Point<f32>) -> bool {
        (self.x..self.x + self.width).contains(&at.x)
            && (self.y..self.y + self.height).contains(&at.y)
    }

    fn bounds(self) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(self.x), px(self.y)),
            size: gpui::size(px(self.width), px(self.height)),
        }
    }
}

impl From<Bounds<Pixels>> for Rect {
    fn from(b: Bounds<Pixels>) -> Self {
        let [x, y, width, height] =
            [b.origin.x, b.origin.y, b.size.width, b.size.height].map(f32::from);
        Self::new(x, y, width, height)
    }
}

/// What the program does for one element of its tag. It is made when the element is first laid out,
/// dropped with it, and lives on the UI thread. A panic in one of these methods ends it: the element
/// shows no picture from then on.
pub trait NativeElement: 'static {
    /// Records the picture. It runs again after [`ElementContext::repaint`] and when something it
    /// read has changed; a pan, a zoom and a moved part do not need it.
    fn paint(&mut self, canvas: &mut Canvas) {
        let _ = canvas;
    }

    fn update(&mut self, change: Change, cx: &mut ElementContext) {
        let _ = (change, cx);
    }

    /// Hears the element's input before the page does.
    fn input(&mut self, event: &ElementInput, cx: &mut ElementContext) -> Handled {
        let _ = (event, cx);
        Handled::No
    }

    /// Describes what the picture shows to assistive technology, when some comes. Later changes are
    /// told with [`ElementContext::describe`]. Without assistive technology it never runs.
    fn describe(&mut self, tree: &mut AccessTree) {
        let _ = tree;
    }

    /// Whether the pointer at `at`, in CSS pixels of the content box, is over the element. Where it
    /// is not, the pointer reaches what lies behind.
    fn hit(&self, at: Point<f32>) -> bool {
        let _ = at;
        true
    }
}

/// Why [`NativeElement::update`] is called.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Change<'a> {
    /// The content box or the scale of the window.
    Size,
    /// The element can be seen, or cannot any more ([`ElementContext::visible`]).
    Visible,
    /// The attributes of these names.
    Attributes(&'a [SharedString]),
    /// The CSS variables of these names, among those read with `token`.
    Tokens(&'a [SharedString]),
    /// The frame after [`ElementContext::animate`], with the time since the last one.
    Frame(Duration),
    /// [`ElementHandle::wake`] was called.
    Woken,
}

type Make = Box<dyn Fn(&mut ElementContext) -> Box<dyn NativeElement> + Send + Sync>;

/// An event as the program declared it, with the type the page's typings give its detail.
#[doc(hidden)]
pub struct Declared {
    pub name: String,
    pub detail: TypeId,
    pub detail_name: &'static str,
}

struct Registration {
    events: Vec<Declared>,
    make: Make,
}

static ANY: AtomicBool = AtomicBool::new(false);
static REGISTERED: RwLock<Vec<(String, Arc<Registration>)>> = RwLock::new(Vec::new());

/// Why a tag cannot be registered.
#[doc(hidden)]
pub fn tag_problem(tag: &str) -> Option<String> {
    let letters = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    let formed = tag.starts_with(|c: char| c.is_ascii_lowercase())
        && !tag.ends_with('-')
        && tag.chars().all(letters);
    if !formed || !tag.contains('-') {
        return Some(format!(
            "the element name {tag:?} needs small letters and a hyphen in it, as in \"node-graph\""
        ));
    }
    tag.starts_with("sk-").then(|| {
        format!("the element name {tag:?} is Skathi's: names that start with \"sk-\" are taken")
    })
}

/// Registers `tag` with the events its elements send. A tag registered before is replaced for the
/// elements made from now on.
#[doc(hidden)]
pub fn register(tag: &str, events: Vec<Declared>, make: Make) -> Result<(), String> {
    if let Some(problem) = tag_problem(tag) {
        return Err(problem);
    }
    let registration = Arc::new(Registration { events, make });
    let mut registered = REGISTERED.write().unwrap_or_else(PoisonError::into_inner);
    registered.retain(|(known, _)| known != tag);
    registered.push((tag.to_owned(), registration));
    ANY.store(true, Ordering::Release);
    gpui::vn_expect_drawings();
    Ok(())
}

fn registration(tag: &str) -> Option<Arc<Registration>> {
    if !ANY.load(Ordering::Relaxed) || !tag.contains('-') {
        return None;
    }
    let registered = REGISTERED.read().unwrap_or_else(PoisonError::into_inner);
    let mut registered = registered.iter();
    registered
        .find(|(known, _)| known == tag)
        .map(|(_, r)| r.clone())
}

/// Is `node` an element of a registered tag?
pub(crate) fn is_native(t: &Tree, node: &Node) -> bool {
    ANY.load(Ordering::Relaxed) && registration(t.name(node.tag)).is_some()
}

/// The listeners that let an element say it handled an event.
pub(crate) fn listens(node: &Node) -> tree::Listeners {
    let computed = node.computed.as_ref();
    let inert = computed.is_some_and(|cs| cs.extras.pointer_events_none == Some(true));
    let pointer = (1 << tree::EV_MOUSEDOWN) | (1 << tree::EV_MOUSEUP) | (1 << tree::EV_WHEEL);
    (1 << tree::EV_KEYDOWN) | if inert { 0 } else { pointer }
}

/// The payload of an event as a JS value, made when the event is sent.
#[doc(hidden)]
pub type Detail = Box<dyn FnOnce(&Context) -> Option<JsValue>>;

type Encoder = fn(&dyn erased_serde::Serialize) -> Option<Detail>;

static ENCODER: OnceLock<Encoder> = OnceLock::new();

/// How [`ElementContext::emit`] turns its data into a JS value.
#[doc(hidden)]
pub fn set_event_encoder(encoder: Encoder) {
    let _ = ENCODER.set(encoder);
}

enum Action {
    Emit(String, Detail),
    Focus,
    Cursor(Option<CursorStyle>),
}

struct Instance {
    /// `None` while one of its methods runs, and after one panicked.
    object: Option<Box<dyn NativeElement>>,
    kept: Kept,
    live: Live,
}

/// The state around the picture.
struct Live {
    serial: u64,
    window: WinKey,
    events: Arc<Registration>,
    /// The attributes as the element last heard of them, with their write counters.
    attributes: Vec<(u32, String, u32)>,
    actions: Vec<Action>,
    cursor: Option<CursorStyle>,
    animate: bool,
    last_frame: Option<Instant>,
    autoscroll: Option<f32>,
    woken: bool,
    /// The version of the drawing on screen.
    shown: u64,
    /// The version of the anchors its children were placed by.
    anchored: u64,
    /// The content box as it was last laid out, and the transform it is under.
    content: (Bounds<Pixels>, gpui::TransformationMatrix),
    /// The content box's top left from the border box's, before any transform.
    inset: Point<Pixels>,
    pointer: input::PointerState,
    time_ns: u64,
}

thread_local! {
    static INSTANCES: RefCell<HashMap<u32, Instance>> = RefCell::default();
}

static SERIAL: AtomicU64 = AtomicU64::new(1);
static WOKEN: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

pub(crate) fn none_live() -> bool {
    !ANY.load(Ordering::Relaxed) || INSTANCES.with_borrow(HashMap::is_empty)
}

fn with<R>(id: u32, f: impl FnOnce(&mut Instance) -> R) -> Option<R> {
    INSTANCES.with_borrow_mut(|all| all.get_mut(&id).map(f))
}

fn ids_in(window: WinKey) -> Vec<u32> {
    INSTANCES.with_borrow(|all| {
        let here = all.iter().filter(|(_, i)| i.live.window == window);
        here.map(|(id, _)| *id).collect()
    })
}

/// Wakes an element from any thread.
#[derive(Clone, Debug)]
pub struct ElementHandle {
    id: u32,
    serial: u64,
}

impl ElementHandle {
    /// Calls [`NativeElement::update`] with [`Change::Woken`] before the next frame. Several calls
    /// before it make one.
    pub fn wake(&self) {
        let mut woken = WOKEN.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = (self.id, self.serial);
        if !woken.contains(&entry) {
            woken.push(entry);
        }
        drop(woken);
        sk_runtime::frames::wake();
    }
}

/// What an element may ask of Skathi in its methods. Events, focus and the cursor take effect once
/// the method has returned.
pub struct ElementContext<'a> {
    window: &'a mut Window,
    app: &'a mut App,
    kept: &'a mut Kept,
    live: &'a mut Live,
}

impl ElementContext<'_> {
    /// The content box in CSS pixels.
    pub fn size(&self) -> Size<f32> {
        let (width, height) = self.kept.place.size;
        gpui::size(width, height)
    }

    /// Device pixels to a CSS pixel in the element's window.
    pub fn scale_factor(&self) -> f32 {
        self.kept.place.scale_factor
    }

    pub fn visible(&self) -> bool {
        self.kept.place.visible
    }

    /// Whether the user asked for less motion. Skathi does not stop the element's animation itself.
    pub fn reduced_motion(&self) -> bool {
        tree::read_tree(|t| env_of(t, self.kept.id)).reduce_motion
    }

    pub fn attribute(&mut self, name: &str) -> Option<String> {
        let source = Source::Attribute(name.to_owned().into());
        match tree::read_tree(|t| self.kept.source(t, source)).1 {
            Value::Attribute(value) => value,
            Value::Token(_) => None,
        }
    }

    /// The computed value of a CSS variable on the element. From now on a change of it calls
    /// [`NativeElement::update`] with [`Change::Tokens`].
    pub fn token(&mut self, name: &str) -> Option<Token> {
        let source = Source::Token(name.to_owned().into());
        match tree::read_tree(|t| self.kept.source(t, source)).1 {
            Value::Token(token) => token,
            Value::Attribute(_) => None,
        }
    }

    /// Pans or zooms the world `name`. Nothing is painted again.
    pub fn set_view(&mut self, world: &str, view: View) {
        self.kept.set_view(world, view);
    }

    pub fn view(&self, world: &str) -> View {
        self.kept.view_of(world)
    }

    /// Moves a part, in the units of its world, from where it was painted. The move stays until the
    /// next one, also when the part is recorded again.
    pub fn move_part(&mut self, key: impl Into<PartKey>, offset: Point<f32>) {
        self.kept.move_part(&key.into(), offset);
    }

    /// Fades a part item by item: what lies under another item of it shows through.
    pub fn fade_part(&mut self, key: impl Into<PartKey>, opacity: f32) {
        self.kept.fade_part(&key.into(), opacity);
    }

    /// Calls [`NativeElement::paint`] once before the next frame.
    pub fn repaint(&mut self) {
        self.kept.dirty = true;
    }

    /// Records one part anew without a call of [`NativeElement::paint`]. The next `paint` keeps it
    /// if it passes the same `revision`. A part that was never painted has no place in the picture
    /// yet, and the picture is painted instead.
    pub fn record_part(
        &mut self,
        key: impl Into<PartKey>,
        revision: u64,
        paint: impl FnOnce(&mut Canvas),
    ) {
        let Some((key, mut part)) = self.kept.parts.remove_entry(&key.into()) else {
            return self.repaint();
        };
        part.revision = revision;
        Canvas::new(self.kept, self.window, self.app).record(&mut part, paint);
        self.kept.parts.insert(key, part);
        self.kept.looks.sweep();
        self.kept.say_advice();
    }

    /// Sends a DOM event with `detail` to the element. It does not bubble. The program declares it
    /// with `Builder::event::<T>`, for the same `T`.
    pub fn emit<T: serde::Serialize + 'static>(&mut self, name: &str, detail: &T) {
        let declared = self.live.events.events.iter().find(|e| e.name == name);
        let own = std::any::type_name::<T>();
        let problem = match declared {
            None => Some("is not declared".to_owned()),
            Some(event) if event.detail != TypeId::of::<T>() => Some(format!(
                "is declared with a detail of {}",
                event.detail_name
            )),
            Some(_) => None,
        };
        if let Some(problem) = problem {
            let message = format!(
                "the event {name:?} {problem}, so it was not sent with one of {own}: the builder \
                 needs `.event::<{own}>({:?}, {name:?})`",
                &*self.kept.tag
            );
            return self.kept.advise(name, &message);
        }
        let detail = ENCODER.get().and_then(|encode| encode(&detail));
        match detail {
            Some(detail) => self
                .live
                .actions
                .push(Action::Emit(name.to_owned(), detail)),
            None => {
                let message = format!("the detail of the event {name:?} has no form in JavaScript");
                self.kept.advise(name, &message);
            }
        }
    }

    /// Sends the pointer that is pressed to this element until it is let go of, also from outside
    /// the element and the window. Without a pressed pointer nothing happens. When something takes
    /// the pointer away, [`ElementInput::PointerCancel`] says so.
    pub fn capture_pointer(&mut self) {
        input::capture(self.kept.id, self.live, self.window);
    }

    /// While the pointer is captured and nearer to an edge of the content box than `margin`, or past
    /// it, sends [`ElementInput::Autoscroll`] each frame. `None` ends it, as does the release.
    pub fn autoscroll(&mut self, margin: Option<f32>) {
        self.live.autoscroll = margin;
        if margin.is_some() {
            sk_runtime::frames::wake();
        }
    }

    /// The cursor over the element, in place of what its CSS says; `None` for that again.
    pub fn cursor(&mut self, cursor: impl Into<Option<CursorStyle>>) {
        let cursor = cursor.into();
        if self.live.cursor != cursor {
            self.live.cursor = cursor;
            self.live.actions.push(Action::Cursor(cursor));
        }
    }

    /// Gives the element the keyboard, if it can have it (`tabindex`).
    pub fn focus(&mut self) {
        self.live.actions.push(Action::Focus);
    }

    /// Calls [`NativeElement::update`] with [`Change::Frame`] on the next frame, while the element
    /// can be seen.
    pub fn animate(&mut self) {
        self.live.animate = true;
        sk_runtime::frames::wake();
    }

    pub fn handle(&self) -> ElementHandle {
        ElementHandle {
            id: self.kept.id,
            serial: self.live.serial,
        }
    }

    /// When the input being heard happened, in the clock of `surface::monotonic_ns`.
    pub fn time_ns(&self) -> u64 {
        self.live.time_ns
    }
}

/// A node that was freed has no style, and one that was never shown none yet.
fn is_styled(t: &Tree, id: u32) -> bool {
    t.node(id).is_some_and(|n| n.computed.is_some())
}

pub(crate) fn env_of(t: &Tree, id: u32) -> sk_css::Env {
    if !windows::any_secondary() {
        return tree::env();
    }
    windows::env_of(windows::window_of_node_in(t, id)).unwrap_or_else(tree::env)
}

/// Runs `f` on the element's object. `None` when it has none, or one of its methods is running.
fn run<R>(
    id: u32,
    window: &mut Window,
    app: &mut App,
    f: impl FnOnce(&mut dyn NativeElement, &mut ElementContext) -> R,
) -> Option<R> {
    let mut instance = INSTANCES.with_borrow_mut(|all| all.remove(&id))?;
    let mut object = instance.object.take();
    let out = object.as_mut().and_then(|object| {
        let mut cx = ElementContext {
            window,
            app,
            kept: &mut instance.kept,
            live: &mut instance.live,
        };
        match catch_unwind(AssertUnwindSafe(|| f(&mut **object, &mut cx))) {
            Ok(out) => Some(out),
            Err(panic) => {
                failed(&mut instance.kept, &*panic);
                None
            }
        }
    });
    match out {
        Some(_) => instance.object = object,
        None => drop_object(object),
    }
    INSTANCES.with_borrow_mut(|all| all.insert(id, instance));
    out
}

fn failed(kept: &mut Kept, panic: &(dyn Any + Send)) {
    let said = panic
        .downcast_ref::<&str>()
        .map(|said| (*said).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    log::error!("<{}> panicked: {said}", kept.tag);
    kept.clear();
    kept.dirty = false;
    let message = format!("its code panicked, so it shows no picture and hears no input: {said}");
    kept.advise("panic", &message);
}

/// The program's `Drop` may panic too.
fn drop_object(object: Option<Box<dyn NativeElement>>) {
    if catch_unwind(AssertUnwindSafe(|| drop(object))).is_err() {
        log::error!("an element panicked while it was dropped");
    }
}

fn update(id: u32, change: Change, window: &mut Window, app: &mut App) {
    run(id, window, app, |object, cx| object.update(change, cx));
}

fn paint(id: u32, window: &mut Window, app: &mut App) {
    if with(id, |i| i.kept.dirty) != Some(true) {
        return;
    }
    run(id, window, app, |object, cx| {
        let mut canvas = Canvas::new(cx.kept, cx.window, cx.app);
        object.paint(&mut canvas);
        canvas.finish();
    });
}

/// The layer that shows the picture, first among the element's children.
pub(crate) fn layer(id: u32, node: &Node, style: &gpui::StyleRefinement) -> AnyElement {
    let mut own = Box::<gpui::Style>::default();
    own.refine(style);
    let attributes = node.props.clone();
    // The children are placed by its anchors, so it is up to date before they prepaint.
    let layer = gpui::canvas(
        move |bounds, window, app| {
            let rem = window.rem_size();
            let scrolled = crate::render::scroll_handle_of(id).map(|h| h.offset());
            let mut border_box = bounds.extend(own.border_widths.to_pixels(rem));
            border_box.origin -= scrolled.unwrap_or_default();
            let boxes = own.vn_mask_boxes(border_box, rem);
            let light = own.vn_light_limit.or(window.vn_light_limit());
            refresh(id, &boxes, light, attributes, window, app);
            boxes
        },
        move |_, boxes, window, app| show(id, boxes, window, app),
    );
    layer.absolute().inset_0().into_any_element()
}

/// Brings the element up to date with the page.
fn refresh(
    id: u32,
    [border, _, content]: &gpui::VnMaskBoxes,
    light: Option<f32>,
    attributes: Vec<(u32, String, u32)>,
    window: &mut Window,
    app: &mut App,
) {
    let size = (content.0.size.width.into(), content.0.size.height.into());
    let place = kept::Place {
        size,
        scale_factor: window.scale_factor(),
        visible: true,
    };
    if INSTANCES.with_borrow(|all| !all.contains_key(&id)) {
        make(id, place, light, attributes, window, app);
    } else {
        follow(id, place, light, attributes, window, app);
    }
    paint(id, window, app);
    with(id, |i| {
        i.live.window = windows::key(window);
        i.live.inset = content.0.origin - border.0.origin;
        i.live.content = (content.0, window.element_transform());
        i.live.anchored = i.kept.anchors.version();
    });
    access::show(id, window, app);
}

/// Paints its picture into the frame being drawn.
fn show(id: u32, [_, padding, content]: gpui::VnMaskBoxes, window: &mut Window, app: &mut App) {
    // Only painting knows the limit of every ancestor.
    let light = window.vn_light_limit();
    with(id, |i| i.kept.set_light(light));
    paint(id, window, app);
    let shown = with(id, |i| {
        i.live.shown = i.kept.drawing.lock().version();
        (i.kept.drawing.clone(), i.live.actions.is_empty())
    });
    let Some((drawing, settled)) = shown else {
        return;
    };
    if !settled {
        settle_later(window);
    }
    let mut mask = gpui::ContentMask::rect(padding.0);
    mask.corner_radii = padding.1;
    window.with_content_mask(Some(mask), |window| {
        let place = VnDrawingPlace {
            bounds: padding.0,
            origin: content.0.origin,
        };
        window.vn_paint_drawing(place, &drawing);
    });
}

fn make(
    id: u32,
    place: kept::Place,
    light: Option<f32>,
    attributes: Vec<(u32, String, u32)>,
    window: &mut Window,
    app: &mut App,
) {
    let tag = tree::read_tree(|t| {
        t.node(id)
            .map(|n| SharedString::from(t.name(n.tag).to_owned()))
    });
    let Some((tag, registration)) = tag.and_then(|tag| Some((tag.clone(), registration(&tag)?)))
    else {
        return;
    };
    let mut kept = Kept::new(id, tag);
    kept.place = place;
    kept.light = light;
    tree::read_tree(|t| kept.follow(t, Instant::now()));
    let mut live = Live {
        serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        window: windows::key(window),
        events: registration.clone(),
        attributes,
        actions: Vec::new(),
        cursor: None,
        animate: false,
        last_frame: None,
        autoscroll: None,
        woken: false,
        shown: 0,
        anchored: 0,
        content: Default::default(),
        inset: Point::default(),
        pointer: Default::default(),
        time_ns: 0,
    };
    let mut cx = ElementContext {
        window,
        app,
        kept: &mut kept,
        live: &mut live,
    };
    let object = match catch_unwind(AssertUnwindSafe(|| (registration.make)(&mut cx))) {
        Ok(object) => Some(object),
        Err(panic) => {
            failed(&mut kept, &*panic);
            None
        }
    };
    let instance = Instance { object, kept, live };
    INSTANCES.with_borrow_mut(|all| all.insert(id, instance));
}

fn follow(
    id: u32,
    place: kept::Place,
    light: Option<f32>,
    attributes: Vec<(u32, String, u32)>,
    window: &mut Window,
    app: &mut App,
) {
    let changed = with(id, |i| {
        i.kept.set_light(light);
        let old = std::mem::replace(&mut i.kept.place, place);
        let resized = old.size != place.size || old.scale_factor != place.scale_factor;
        if resized {
            i.kept.mark_read(|r| r.size);
        }
        i.kept.mark_read(|r| r.loading);
        let named = |of: &[(u32, String, u32)], other: &[(u32, String, u32)]| {
            let only = of
                .iter()
                .filter(|(key, value, _)| !other.iter().any(|(k, v, _)| k == key && v == value));
            only.map(|(key, ..)| *key).collect::<Vec<u32>>()
        };
        let mut names = named(&attributes, &i.live.attributes);
        names.extend(named(&i.live.attributes, &attributes));
        names.sort_unstable();
        names.dedup();
        i.live.attributes = attributes;
        tree::read_tree(|t| {
            let names: Vec<SharedString> = names
                .into_iter()
                .map(|key| t.name(key).to_owned().into())
                .collect();
            (
                resized,
                !old.visible,
                names,
                i.kept.follow(t, Instant::now()),
            )
        })
    });
    let Some((resized, appeared, names, tokens)) = changed else {
        return;
    };
    if appeared {
        update(id, Change::Visible, window, app);
    }
    if resized {
        update(id, Change::Size, window, app);
    }
    if !names.is_empty() {
        update(id, Change::Attributes(&names), window, app);
    }
    if !tokens.is_empty() {
        update(id, Change::Tokens(&tokens), window, app);
    }
}

/// What an element asked for while a frame was drawn is done after it.
fn settle_later(window: &mut Window) {
    window.on_next_frame(|window, app| {
        for id in ids_in(windows::key(window)) {
            settle(id, window, app);
        }
    });
}

/// Does what the element asked for in its last methods. Never inside a draw.
fn settle(id: u32, window: &mut Window, app: &mut App) {
    // An event may have the element ask for more; what it asks for forever waits for the next frame.
    for _ in 0..8 {
        let actions = with(id, |i| std::mem::take(&mut i.live.actions)).unwrap_or_default();
        if actions.is_empty() {
            return;
        }
        for action in actions {
            match action {
                Action::Emit(name, detail) => {
                    crate::render::js_emit(id, &name, detail, window, app)
                }
                Action::Focus => {
                    crate::render::queue_focus(id);
                    crate::render::apply_pending_focus(window, app);
                }
                Action::Cursor(Some(cursor)) => {
                    if let Some(hitbox) = crate::render::pick_hitbox(window, id) {
                        window.vn_set_hitbox_cursor(hitbox.id, cursor, app);
                    }
                }
                // Only a draw asks the page for its own.
                Action::Cursor(None) => window.refresh(),
            }
        }
    }
}

/// The cursor the element asked for.
pub(crate) fn cursor(id: u32) -> Option<CursorStyle> {
    if none_live() {
        return None;
    }
    with(id, |i| i.live.cursor).flatten()
}

/// Once a frame and window, before the draw: what changed without the page is recorded, and the
/// last scene is presented again.
pub(crate) fn tick(window: &mut Window, app: &mut App) {
    // The memory of an image is given back by a frame, also after its element went away.
    let images = ANY.load(Ordering::Relaxed) && images::changed(window);
    if images {
        present(window);
    }
    if none_live() {
        return;
    }
    let here = windows::key(window);
    let primary = windows::is_primary(here);
    let now = Instant::now();
    let woken = std::mem::take(&mut *WOKEN.lock().unwrap_or_else(PoisonError::into_inner));
    let elsewhere = INSTANCES.with_borrow_mut(|all| {
        let mut elsewhere = false;
        for (id, serial) in woken {
            if let Some(i) = all.get_mut(&id).filter(|i| i.live.serial == serial) {
                i.live.woken = true;
            }
        }
        for i in all.values().filter(|i| i.live.window != here) {
            let due = i.kept.drawing.lock().rests_at().is_some_and(|at| at <= now);
            elsewhere |= i.live.woken || due || images;
        }
        elsewhere
    });
    if elsewhere && primary {
        crate::render::repaint_other_windows(app);
    }
    // The document is hidden with its main window; another one shows its elements by itself.
    let hidden = primary && crate::live::page_hidden() || !window.is_visible();
    input::sync(window, app);
    for id in ids_in(here) {
        tick_one(id, hidden, now, window, app);
    }
}

fn tick_one(id: u32, hidden: bool, now: Instant, window: &mut Window, app: &mut App) {
    // A script may have freed the node since the last draw; the instance goes with the next one.
    if !tree::read_tree(|t| is_styled(t, id)) {
        return;
    }
    let here = windows::key(window);
    let seen = !hidden
        && tree::read_tree(|t| t.connected(id) && !crate::render::in_display_none(t, id))
        && crate::live::visible(id, here);
    let Some((appeared, woken, animate, since)) = with(id, |i| {
        let appeared = std::mem::replace(&mut i.kept.place.visible, seen) != seen;
        let woken = std::mem::take(&mut i.live.woken);
        let animate = seen && std::mem::take(&mut i.live.animate);
        let last = i.live.last_frame.take();
        let since = last.map_or(Duration::ZERO, |last| now - last);
        (appeared, woken, animate, since)
    }) else {
        return;
    };
    if appeared {
        update(id, Change::Visible, window, app);
    }
    if woken {
        update(id, Change::Woken, window, app);
    }
    if animate {
        update(id, Change::Frame(since), window, app);
        with(id, |i| i.live.last_frame = i.live.animate.then_some(now));
    }
    input::autoscroll(id, since_last(since), window, app);
    let tokens = with(id, |i| {
        tree::read_tree(|t| match i.kept.looks.states_stand(t) {
            true => Vec::new(),
            false => i.kept.follow(t, now),
        })
    });
    if let Some(tokens) = tokens.filter(|tokens| !tokens.is_empty()) {
        update(id, Change::Tokens(&tokens), window, app);
    }
    if seen {
        paint(id, window, app);
    }
    settle(id, window, app);
    if seen {
        access::follow(id, window);
    }
    let anchors = with(id, |i| {
        let version = i.kept.anchors.version();
        std::mem::replace(&mut i.live.anchored, version) != version
    });
    if seen && windows::is_primary(here) {
        crate::anchor::follow_drawing(id, anchors == Some(true), now, window);
    }
    let Some((moved, rests_at, again)) = with(id, |i| {
        let drawing = i.kept.drawing.lock();
        let version = drawing.version();
        let rests_at = drawing.rests_at();
        let due = rests_at.is_some_and(|at| at <= now) || drawing.is_unfinished();
        let moved = std::mem::replace(&mut i.live.shown, version) != version;
        (
            moved || due,
            rests_at,
            i.live.animate || input::autoscrolls(&i.live),
        )
    }) else {
        return;
    };
    if !seen {
        return;
    }
    if moved {
        present(window);
    }
    if again {
        window.want_frame();
        next_frame(window);
    }
    if let Some(at) = rests_at.filter(|at| *at > now) {
        sk_runtime::frames::wake_at(at);
    }
}

/// A pause between two frames counts as one of them at most.
fn since_last(since: Duration) -> Duration {
    since.min(Duration::from_millis(50))
}

/// Shows what changed in a picture: the last scene again, or a draw where a window cannot do that.
fn present(window: &mut Window) {
    if windows::is_primary(windows::key(window)) {
        crate::live::note(crate::live::Shown::Present);
    } else {
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// Has [`tick`] run on the next frame.
fn next_frame(window: &mut Window) {
    if windows::is_primary(windows::key(window)) {
        sk_runtime::frames::wake();
    } else {
        window.on_next_frame(|window, _| window.refresh());
    }
}

/// After input: what it changed is shown with the next frame.
fn changed_by_input(id: u32, window: &mut Window) {
    let changed = with(id, |i| {
        i.kept.dirty
            || i.kept.drawing.lock().version() != i.live.shown
            || i.live.animate
            || i.kept.anchors.version() != i.live.anchored
            || i.kept.access.as_ref().is_some_and(|a| a.is_changed())
    });
    if changed == Some(true) {
        window.want_frame();
        match windows::is_primary(windows::key(window)) {
            true => sk_runtime::frames::wake(),
            false => window.refresh(),
        }
    }
}

fn forget(gone: impl Fn(u32, &Instance) -> bool) {
    let gone: Vec<Instance> = INSTANCES.with_borrow_mut(|all| {
        let ids: Vec<u32> = all
            .iter()
            .filter(|(id, i)| gone(**id, i))
            .map(|(id, _)| *id)
            .collect();
        ids.iter().filter_map(|id| all.remove(id)).collect()
    });
    for instance in gone {
        drop_object(instance.object);
    }
}

/// The nodes that are not `live` were freed.
pub(crate) fn gc(live: impl Fn(u32) -> bool) {
    if !none_live() {
        forget(|id, _| !live(id));
    }
}

/// The document went away.
pub(crate) fn navigated() {
    forget(|_, _| true);
}

/// Compares the tags the app was built with, `listed`, with those the program registers. Returns
/// what is wrong with the list.
#[doc(hidden)]
pub fn stale_list(listed: &[String]) -> Option<String> {
    let registered = REGISTERED.read().unwrap_or_else(PoisonError::into_inner);
    let known = |tag: &String| registered.iter().any(|(known, _)| known == tag);
    let gone: Vec<&str> = listed.iter().filter(|t| !known(t)).map(|t| &**t).collect();
    let mut new = registered.iter().map(|(tag, _)| tag);
    let new: Vec<&str> = new
        .by_ref()
        .filter(|tag| !listed.contains(tag))
        .map(|t| &**t)
        .collect();
    let tags = |of: &[&str]| {
        of.iter()
            .map(|t| format!("<{t}>"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut said = Vec::new();
    if !new.is_empty() {
        said.push(format!(
            "this program registers {}, which the app was built without: the page takes them for \
             components",
            tags(&new)
        ));
    }
    if !gone.is_empty() {
        said.push(format!(
            "the app was built for {}, which this program does not register: they are plain boxes",
            tags(&gone)
        ));
    }
    (!said.is_empty()).then(|| {
        format!(
            "{}. Run `sk types --exe <program>` and build the app again",
            said.join("; ")
        )
    })
}
