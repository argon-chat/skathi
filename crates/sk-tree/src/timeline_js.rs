//! `ScrollTimeline`, `ViewTimeline` and the `CSSUnitValue` their times are given in, with what the
//! `Animation` object (`waapi.ts`) asks about a timeline.

use std::cell::Cell;
use std::ffi::c_void;

use gpui::{App, Window};
use sk_css::timeline::{self as css, AnimationRange, ScriptTimeline, TimelineAxis};
use sk_runtime::host::global;
use sk_runtime::redjs::{
    api::{Error, Value},
    capi::JSClassRef,
    ffi::{redjs_protect, redjs_unprotect},
    glue,
    webapi::util::*,
};
use sk_runtime::{host_fn, JsRuntime};

use crate::native_dom::{method, node_by_id, node_id};
use crate::{timeline, tree};

/// Each unit and how it is written after the number.
const UNITS: &[(&str, &str)] = &[
    ("percent", "%"),
    ("px", "px"),
    ("number", ""),
    ("em", "em"),
    ("rem", "rem"),
    ("vw", "vw"),
    ("vh", "vh"),
    ("vmin", "vmin"),
    ("vmax", "vmax"),
    ("cm", "cm"),
    ("mm", "mm"),
    ("q", "q"),
    ("in", "in"),
    ("pt", "pt"),
    ("pc", "pc"),
    ("deg", "deg"),
    ("rad", "rad"),
    ("grad", "grad"),
    ("turn", "turn"),
    ("s", "s"),
    ("ms", "ms"),
];

struct Unit {
    value: f64,
    /// An index into [`UNITS`].
    unit: usize,
}

struct Timeline {
    axis: TimelineAxis,
    /// `None` for `source: null`, which is never active.
    of: Option<ScriptTimeline>,
}

#[derive(Clone, Copy, Default)]
struct Classes {
    unit: usize,
    unit_proto: u64,
    timeline: usize,
    scroll_proto: u64,
    view_proto: u64,
    /// Private names that keep the elements a timeline was made from alive.
    source: usize,
    subject: usize,
    hook: u64,
}

thread_local! {
    static CLASSES: Cell<Classes> = Cell::new(Classes::default());
}

fn unit_of(g: *mut c_void, value: u64) -> Option<(f64, &'static str, &'static str)> {
    let class = CLASSES.get().unit as JSClassRef;
    // SAFETY: the class brand is checked before the private data is read.
    unsafe { host_data::<Unit>(g, class, value) }
        .map(|u| (u.value, UNITS[u.unit].0, UNITS[u.unit].1))
}

fn unit_css(value: f64, suffix: &str) -> String {
    format!("{value}{suffix}")
}

fn percent(g: *mut c_void, value: f64) -> u64 {
    unit(g, CLASSES.get().unit_proto, value, 0)
}

fn unit(g: *mut c_void, proto: u64, value: f64, unit: usize) -> u64 {
    // SAFETY: the class and the prototype were made for this context by `install`.
    unsafe {
        host_create(
            g,
            CLASSES.get().unit as JSClassRef,
            proto,
            Unit { value, unit },
        )
    }
}

unsafe fn prototype(g: *mut c_void, new_target: u64, default: u64) -> Result<u64, ()> {
    if !is_cell(new_target) {
        return Ok(default);
    }
    let proto = unsafe { try_get(g, new_target, "prototype")? };
    Ok(if is_cell(proto) { proto } else { default })
}

host_fn!(fn unit_construct(g, args) {
    unsafe {
        let Ok(value) = to_number(g, args.arg(0).0) else { return UNDEF };
        let Ok(name) = to_js_string(g, args.arg(1).0) else { return UNDEF };
        let name = read_string(g, name).unwrap_or_default().to_ascii_lowercase();
        let Some(at) = UNITS.iter().position(|(unit, _)| *unit == name) else {
            return throw_type_error(g, &format!("Failed to construct 'CSSUnitValue': '{name}' is not a unit"));
        };
        if !value.is_finite() {
            return throw_type_error(g, "Failed to construct 'CSSUnitValue': the value is not a finite number");
        }
        match prototype(g, args.this().0, CLASSES.get().unit_proto) {
            Ok(proto) => unit(g, proto, value, at),
            Err(()) => UNDEF,
        }
    }
});

macro_rules! unit_getter {
    ($name:ident, |$g:ident, $unit:ident| $body:expr) => {
        host_fn!(fn $name(g, args) {
            let $g = g;
            match unit_of(g, args.this().0) {
                Some($unit) => $body,
                None => unsafe { throw_type_error(g, "Use a CSSUnitValue as the receiver") },
            }
        });
    };
}
unit_getter!(unit_value, |_g, u| enc_f64(u.0));
unit_getter!(unit_unit, |g, u| unsafe { js_string(g, u.1) });
unit_getter!(unit_text, |g, u| unsafe {
    js_string(g, &unit_css(u.0, u.2))
});

host_fn!(fn unit_set_value(g, args) {
    unsafe {
        let Ok(value) = to_number(g, args.arg(0).0) else { return UNDEF };
        let class = CLASSES.get().unit as JSClassRef;
        match host_data::<Unit>(g, class, args.this().0) {
            Some(_) if !value.is_finite() => {
                return throw_type_error(g, "CSSUnitValue.value takes a finite number");
            }
            Some(unit) => unit.value = value,
            None => return throw_type_error(g, "Use a CSSUnitValue as the receiver"),
        }
    }
    UNDEF
});

macro_rules! factory {
    ($name:ident, $index:literal) => {
        host_fn!(fn $name(g, args) {
            match unsafe { to_number(g, args.arg(0).0) } {
                Ok(value) if value.is_finite() => unit(g, CLASSES.get().unit_proto, value, $index),
                Ok(_) => unsafe { throw_type_error(g, "Pass a finite number") },
                Err(()) => UNDEF,
            }
        });
    };
}
factory!(css_percent, 0);
factory!(css_px, 1);

/// `value` as CSS text: a `CSSUnitValue` or anything that turns into a string.
unsafe fn css_text(g: *mut c_void, value: u64) -> Result<String, ()> {
    if let Some((value, _, suffix)) = unit_of(g, value) {
        return Ok(unit_css(value, suffix));
    }
    unsafe {
        let text = to_js_string(g, value)?;
        Ok(read_string(g, text).unwrap_or_default())
    }
}

unsafe fn axis_option(g: *mut c_void, options: u64, of: &str) -> Result<TimelineAxis, ()> {
    unsafe {
        let axis = try_get(g, options, "axis")?;
        if axis == UNDEF {
            return Ok(TimelineAxis::Block);
        }
        let text = css_text(g, axis)?;
        TimelineAxis::from_css(&text).ok_or_else(|| {
            throw_type_error(
                g,
                &format!("Failed to construct '{of}': axis takes 'block', 'inline', 'x' or 'y', not '{text}'"),
            );
        })
    }
}

unsafe fn create(
    g: *mut c_void,
    new_target: u64,
    default: u64,
    timeline: Timeline,
    keep: (usize, u64),
) -> u64 {
    unsafe {
        let Ok(proto) = prototype(g, new_target, default) else {
            return UNDEF;
        };
        let class = CLASSES.get().timeline as JSClassRef;
        let object = host_create(g, class, proto, timeline);
        named_slot_define(g, object, keep.0 as *mut c_void, keep.1);
        object
    }
}

host_fn!(fn scroll_construct(g, args) {
    unsafe {
        let options = args.arg(0).0;
        let c = CLASSES.get();
        let nullish = options == UNDEF || options == NULL;
        if !nullish && !is_cell(options) {
            return throw_type_error(g, "Failed to construct 'ScrollTimeline': pass an options object");
        }
        let (source, axis) = if nullish {
            (UNDEF, TimelineAxis::Block)
        } else {
            let Ok(axis) = axis_option(g, options, "ScrollTimeline") else { return UNDEF };
            let Ok(source) = try_get(g, options, "source") else { return UNDEF };
            (source, axis)
        };
        let node = match source {
            UNDEF => Some(tree::read_tree(|t| t.root)),
            NULL => None,
            element => match node_id(g, element) {
                Some(node) => Some(node),
                None => return throw_type_error(g, "Failed to construct 'ScrollTimeline': source is not an Element"),
            },
        };
        let of = node.map(|id| ScriptTimeline::Scroll {
            source: tree::with_tree(|t| t.hold_node(id)),
            axis,
        });
        create(g, args.this().0, c.scroll_proto, Timeline { axis, of }, (c.source, source))
    }
});

unsafe fn is_array(g: *mut c_void, value: u64) -> bool {
    unsafe {
        is_cell(value) && {
            let array = get(g, global(g), "Array");
            call(g, get(g, array, "isArray"), array, &[value]) == Ok(TRUE)
        }
    }
}

unsafe fn inset_option(g: *mut c_void, options: u64) -> Result<css::ViewInset, ()> {
    unsafe {
        let value = try_get(g, options, "inset")?;
        if value == UNDEF {
            return Ok(css::NO_INSET);
        }
        let length = if is_array(g, value) {
            array_len(g, value)
        } else {
            0
        };
        let text = if length > 0 {
            let mut parts = Vec::new();
            for i in 0..length {
                parts.push(css_text(g, get_i(g, value, i))?);
            }
            parts.join(" ")
        } else {
            css_text(g, value)?
        };
        css::parse_inset(&text).ok_or_else(|| {
            throw_type_error(
                g,
                "Failed to construct 'ViewTimeline': inset takes one or two of 'auto', a length or a percentage",
            );
        })
    }
}

host_fn!(fn view_construct(g, args) {
    unsafe {
        let options = args.arg(0).0;
        let c = CLASSES.get();
        if !is_cell(options) {
            return throw_type_error(g, "Failed to construct 'ViewTimeline': pass an options object with a subject");
        }
        let Ok(axis) = axis_option(g, options, "ViewTimeline") else { return UNDEF };
        let Ok(inset) = inset_option(g, options) else { return UNDEF };
        let Ok(subject) = try_get(g, options, "subject") else { return UNDEF };
        let Some(node) = node_id(g, subject) else {
            return throw_type_error(g, "Failed to construct 'ViewTimeline': subject is not an Element");
        };
        let of = Some(ScriptTimeline::View {
            subject: tree::with_tree(|t| t.hold_node(node)),
            axis,
            inset,
        });
        create(g, args.this().0, c.view_proto, Timeline { axis, of }, (c.subject, subject))
    }
});

/// The timeline `value` is, `None` when it is no scroll or view timeline.
fn timeline_of(g: *mut c_void, value: u64) -> Option<Option<ScriptTimeline>> {
    let class = CLASSES.get().timeline as JSClassRef;
    // SAFETY: the class brand is checked before the private data is read.
    unsafe { host_data::<Timeline>(g, class, value) }.map(|t| t.of)
}

fn kept(g: *mut c_void, this: u64, slot: usize) -> u64 {
    // SAFETY: `this` passed the brand check of `timeline_of`.
    unsafe { named_slot_get(g, this, slot as *mut c_void) }
}

macro_rules! timeline_getter {
    ($name:ident, |$g:ident, $this:ident, $timeline:ident| $body:expr) => {
        host_fn!(fn $name(g, args) {
            let ($g, $this) = (g, args.this().0);
            match timeline_of(g, $this) {
                Some($timeline) => $body,
                None => unsafe { throw_type_error(g, "Use a ScrollTimeline or a ViewTimeline as the receiver") },
            }
        });
    };
}

timeline_getter!(timeline_source, |g, this, timeline| {
    let own = kept(g, this, CLASSES.get().source);
    match timeline {
        None => NULL,
        Some(_) if is_cell(own) => own,
        // SAFETY: the lookup is the runtime's own function.
        Some(timeline) => unsafe { node_by_id(g, timeline::scroller_of(&timeline).unwrap_or(0)) },
    }
});
host_fn!(fn timeline_axis(g, args) {
    unsafe {
        match host_data::<Timeline>(g, CLASSES.get().timeline as JSClassRef, args.this().0) {
            Some(timeline) => js_string(g, timeline.axis.as_css()),
            None => throw_type_error(g, "Use a ScrollTimeline or a ViewTimeline as the receiver"),
        }
    }
});
timeline_getter!(timeline_time, |g, _this, timeline| {
    let now = timeline.and_then(|t| timeline::read(&t));
    now.map_or(NULL, |now| percent(g, now.progress() * 100.0))
});
timeline_getter!(timeline_duration, |g, _this, _timeline| percent(g, 100.0));
timeline_getter!(view_subject, |g, this, _timeline| {
    kept(g, this, CLASSES.get().subject)
});

fn offset(g: *mut c_void, timeline: Option<ScriptTimeline>, end: usize) -> u64 {
    let now = timeline.and_then(|t| timeline::read(&t));
    now.map_or(NULL, |now| {
        unit(g, CLASSES.get().unit_proto, now.geometry.ends()[end], 1)
    })
}
timeline_getter!(view_start, |g, _this, timeline| offset(g, timeline, 0));
timeline_getter!(view_end, |g, _this, timeline| offset(g, timeline, 1));

fn range(g: *mut c_void, start: u64, end: u64) -> AnimationRange {
    let edge = |value: u64, at: f32| {
        // SAFETY: `value` is an argument of the running host call.
        let text = unsafe { read_string(g, value) }.unwrap_or_default();
        css::parse_range_edge(&text, at).flatten()
    };
    [edge(start, 0.0), edge(end, 1.0)]
}

// `[time, start, end]` of a range on a timeline, in percent of it; `null` while the timeline is
// inactive and `undefined` for any other object.
host_fn!(fn native_read(g, args) {
    let Some(timeline) = timeline_of(g, args.arg(0).0) else { return UNDEF };
    let Some(now) = timeline.and_then(|t| timeline::read(&t)) else { return NULL };
    let read = now.percent(&range(g, args.arg(1).0, args.arg(2).0));
    unsafe {
        let out = new_array(g);
        for (i, value) in read.into_iter().enumerate() {
            set_i(g, out, i as u32, enc_f64(value));
        }
        out
    }
});
// Where a keyframe attached to a range falls in the animation's own; `null` while that is unknown.
host_fn!(fn native_keyframe_offset(g, args) {
    let now = timeline_of(g, args.arg(0).0).flatten().and_then(|t| timeline::read(&t));
    // SAFETY: the value is an argument of the running host call.
    let text = unsafe { read_string(g, args.arg(3).0) }.unwrap_or_default();
    let at = now.zip(css::RangeOffset::from_css(&text)).and_then(|(now, offset)| {
        let range = now.geometry.attach(&range(g, args.arg(1).0, args.arg(2).0));
        now.geometry.keyframe(offset, range)
    });
    at.map_or(NULL, |at| enc_f64(f64::from(at)))
});
host_fn!(fn native_percent(g, args) { percent(g, args.arg(0).as_number().unwrap_or(0.0)) });
// The number in a percentage, `undefined` for anything else.
host_fn!(fn native_from_percent(g, args) {
    match unit_of(g, args.arg(0).0) {
        Some((value, "percent", _)) => enc_f64(value),
        _ => UNDEF,
    }
});
// One end of a range as CSS text, `undefined` when it is not one.
host_fn!(fn native_range_edge(g, args) {
    let value = args.arg(0).0;
    let at = if args.arg(1).as_bool() == Some(true) { 1.0 } else { 0.0 };
    unsafe {
        let named = is_cell(value)
            && unit_of(g, value).is_none()
            && glue::rjs_kind(g, value) >= 8;
        let text = if named {
            let Ok(name) = try_get(g, value, "rangeName") else { return UNDEF };
            let Ok(offset) = try_get(g, value, "offset") else { return UNDEF };
            let mut text = String::new();
            if name != UNDEF && name != NULL {
                let Ok(name) = css_text(g, name) else { return UNDEF };
                if name != "none" {
                    text = name;
                }
            }
            if offset != UNDEF {
                let Ok(offset) = css_text(g, offset) else { return UNDEF };
                text = format!("{text} {offset}");
            }
            text
        } else {
            let Ok(text) = css_text(g, value) else { return UNDEF };
            text
        };
        match css::parse_range_edge(text.trim(), at) {
            Some(edge) => js_string(g, &css::range_edge_css(&edge, at)),
            None => UNDEF,
        }
    }
});
// `Animation.rangeStart` or `rangeEnd` of that CSS text.
host_fn!(fn native_range_value(g, args) {
    let at = if args.arg(1).as_bool() == Some(true) { 1.0 } else { 0.0 };
    unsafe {
        let text = read_string(g, args.arg(0).0).unwrap_or_default();
        let Some(edge) = css::parse_range_edge(&text, at).flatten() else {
            return js_string(g, "normal");
        };
        let out = new_object(g, UNDEF);
        define(g, out, "rangeName", edge.name.map_or(NULL, |name| js_string(g, name.as_css())), 0);
        let offset = if edge.px == 0.0 {
            percent(g, css::percentage(edge.fraction))
        } else if edge.fraction == 0.0 {
            unit(g, CLASSES.get().unit_proto, f64::from(edge.px), 1)
        } else {
            js_string(g, &css::offset_css(&edge))
        };
        define(g, out, "offset", offset, 0);
        out
    }
});
// Puts script animation `id` on a scroll or view timeline, or back on the document's.
host_fn!(fn native_attach(g, args) {
    let id = args.arg(0).as_number().unwrap_or(0.0) as u32;
    let timeline = timeline_of(g, args.arg(1).0)
        .map(|timeline| (timeline, range(g, args.arg(2).0, args.arg(3).0)));
    tree::script_anim_attach(id, timeline);
    UNDEF
});
// `f(id, gone)` for every script animation whose timeline began, stopped or crossed an end of
// its range, or whose element is gone.
host_fn!(fn native_watch(g, args) {
    let f = args.arg(0).0;
    let mut classes = CLASSES.get();
    let old = std::mem::replace(&mut classes.hook, if is_cell(f) { f } else { 0 });
    CLASSES.set(classes);
    unsafe {
        if is_cell(f) {
            redjs_protect(g, f);
        }
        if old != 0 {
            redjs_unprotect(g, old);
        }
    }
    UNDEF
});
// Defines the two classes under `AnimationTimeline`, whose prototype it is given.
host_fn!(fn native_timelines(g, args) {
    unsafe {
        let mut c = CLASSES.get();
        let scroll = define_class(g, &ClassSpec {
            name: "ScrollTimeline",
            arity: 0,
            construct: Some(scroll_construct),
            parent_proto: args.arg(0).0,
            methods: &[],
            getters: &[
                ("source", timeline_source),
                ("axis", timeline_axis),
                ("currentTime", timeline_time),
                ("duration", timeline_duration),
            ],
            accessors: &[],
        });
        let view = define_class(g, &ClassSpec {
            name: "ViewTimeline",
            arity: 1,
            construct: Some(view_construct),
            parent_proto: scroll.proto,
            methods: &[],
            getters: &[
                ("subject", view_subject),
                ("startOffset", view_start),
                ("endOffset", view_end),
            ],
            accessors: &[],
        });
        (c.scroll_proto, c.view_proto) = (scroll.proto, view.proto);
        CLASSES.set(c);
    }
    UNDEF
});

pub(crate) fn dispatch(moves: Vec<(u32, bool)>, window: &mut Window, cx: &mut App) {
    let hook = CLASSES.get().hook;
    if hook == 0 || moves.is_empty() {
        return;
    }
    crate::render::js_wave_app(window, cx, || {
        JsRuntime::with(|rt| {
            for (id, gone) in moves {
                let args = [Value::number(f64::from(id)), Value::boolean(gone)];
                if let Err(Error::Exception(e)) =
                    rt.ctx().call(Value(hook), Value::undefined(), &args)
                {
                    let error = rt.describe(e);
                    crate::log::record("js", format!("{}\n{}", error.header, error.stack));
                }
            }
            rt.ctx().drain_microtasks();
        });
        true
    });
}

pub(crate) fn install(rt: &JsRuntime) {
    let g = rt.raw();
    // SAFETY: the values below belong to this context, and the prototypes stay protected.
    unsafe {
        let numeric = define_class(
            g,
            &ClassSpec {
                name: "CSSNumericValue",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[],
                getters: &[],
                accessors: &[],
            },
        );
        let unit = define_class(
            g,
            &ClassSpec {
                name: "CSSUnitValue",
                arity: 2,
                construct: Some(unit_construct),
                parent_proto: numeric.proto,
                methods: &[("toString", 0, unit_text)],
                getters: &[("unit", unit_unit)],
                accessors: &[("value", unit_value, unit_set_value)],
            },
        );
        CLASSES.set(Classes {
            unit: make_host_class::<Unit>("CSSUnitValue") as usize,
            unit_proto: unit.proto,
            timeline: make_host_class::<Timeline>("ScrollTimeline") as usize,
            source: context_private_key(g, "timeline source") as usize,
            subject: context_private_key(g, "timeline subject") as usize,
            ..Classes::default()
        });
        let namespace = get(g, global(g), "CSS");
        method(g, namespace, "percent", 1, css_percent);
        method(g, namespace, "px", 1, css_px);
        let core = get(g, global(g), "__sk_waapi_core");
        method(g, core, "read", 3, native_read);
        method(g, core, "keyframeOffset", 4, native_keyframe_offset);
        method(g, core, "percent", 1, native_percent);
        method(g, core, "fromPercent", 1, native_from_percent);
        method(g, core, "rangeEdge", 2, native_range_edge);
        method(g, core, "rangeValue", 2, native_range_value);
        method(g, core, "attach", 4, native_attach);
        method(g, core, "watch", 1, native_watch);
        method(g, core, "timelines", 1, native_timelines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_times_and_range_edges_are_checked() {
        sk_runtime::testing::on_js_thread(|| {
            JsRuntime::with(|rt| {
                crate::waapi::install(rt);
                crate::css_namespace::install(rt);
                crate::native_dom::install(rt);
                install(rt);
            });
            let js = |src: &str| {
                JsRuntime::with(|rt| {
                    let v = rt
                        .ctx()
                        .eval(src)
                        .unwrap_or_else(|e| panic!("{src}: {e:?}"));
                    rt.ctx().to_rust_string(v).unwrap()
                })
            };
            js("globalThis.core = __sk_waapi_core; globalThis.Base = class {}; \
                core.timelines(Base.prototype); \
                globalThis.kind = (f) => { try { f(); return \"ok\" } catch (e) { return e.name } }; 0");

            let throws = [
                "new ScrollTimeline(1)",
                "new ScrollTimeline({ axis: \"z\" })",
                "new ScrollTimeline({ source: {} })",
                "new ViewTimeline()",
                "new ViewTimeline({ subject: null })",
                "new ViewTimeline({ subject: {}, inset: \"red\" })",
                "new CSSUnitValue(1, \"lightyear\")",
                "new CSSUnitValue(NaN, \"px\")",
                "CSS.percent(1 / 0)",
                "CSS.percent(5).value = NaN",
                "ScrollTimeline.prototype.axis",
            ];
            for src in throws {
                assert_eq!(
                    js(&format!("kind(() => {{ {src} }})")),
                    "TypeError",
                    "{src}"
                );
            }

            assert_eq!(
                js("globalThis.st = new ScrollTimeline({ source: null, axis: \"x\" }); \
                    [st instanceof Base, st.axis, st.source, st.currentTime, st.duration, \
                     core.read(st, \"normal\", \"normal\"), core.read({}, \"normal\", \"normal\")].join()"),
                "true,x,,,100%,,"
            );
            assert_eq!(
                js(
                    "globalThis.un = new CSSUnitValue(2, \"PX\"); un.value = 3; \
                    [un, un.unit, un instanceof CSSNumericValue, core.fromPercent(un), \
                     core.fromPercent(CSS.percent(20)), core.fromPercent(20)].join()"
                ),
                "3px,px,true,,20,"
            );
            assert_eq!(
                js("[\"normal\", \"entry\", \"entry 25%\", CSS.percent(10), CSS.px(40), \
                      { rangeName: \"exit\", offset: CSS.percent(50) }, { offset: \"2px\" }, \"nope\", {}] \
                    .map(v => String(core.rangeEdge(v, false))).join(\"|\")"),
                "normal|entry|entry 25%|10%|40px|exit 50%|2px|undefined|undefined"
            );
            assert_eq!(
                js("[[\"cover 30%\", false], [\"entry\", true], [\"40px\", false], [\"normal\", true]] \
                    .map(([v, end]) => { const r = core.rangeValue(v, end); \
                        return r === \"normal\" ? r : `${r.rangeName} ${r.offset}` }).join(\"|\")"),
                "cover 30%|entry 100%|null 40px|normal"
            );
        });
    }
}
