use super::{native::Scope, request, JsRuntime};
use crate::js::{Result as JsResult, Value};
use redjs::{capi::JSClassRef, webapi::util};
use serde_json::{json, Value as Data};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
};

#[derive(Default, Clone)]
struct Registry {
    next: u64,
    sets: BTreeMap<u64, Data>,
    bindings: BTreeMap<u64, Binding>,
}

#[derive(Clone)]
struct Binding {
    set: u64,
    group: String,
    slot: String,
    ty: String,
}
type State = Arc<Mutex<Registry>>;

fn registry(js: &Scope) -> (Value, State) {
    static CLASS: OnceLock<usize> = OnceLock::new();
    let g = js.c.raw();
    let global = js.c.global();
    // SAFETY: the private object and its class always carry State. Clone before calling any JS.
    unsafe {
        let class = *CLASS.get_or_init(|| util::make_host_class::<State>("ShaderRegistry") as usize)
            as JSClassRef;
        let obj = js.slot(global, "shaders");
        if let Some(state) = util::host_data::<State>(g, class, obj.0) {
            return (obj, state.clone());
        }
        let proto = util::define_class_unpublished(
            g,
            &util::ClassSpec {
                name: "ShaderRegistry",
                arity: 0,
                construct: None,
                parent_proto: 0,
                methods: &[],
                getters: &[],
                accessors: &[],
            },
        )
        .proto;
        let state = State::default();
        let obj = js.keep(Value(util::host_create(g, class, proto, state.clone())));
        js.attach(global, "shaders", obj);
        (obj, state)
    }
}

fn deref(js: &Scope, obj: Value, key: &str) -> Value {
    let weak = js.get(obj, key);
    if weak.is_undefined() {
        return weak;
    }
    js.call(weak, "deref", &[]).unwrap_or(Value::undefined())
}

fn collect(js: &Scope, obj: Value, state: &State) -> Registry {
    let mut snapshot = state.lock().unwrap().clone();
    let mut expired = vec![];
    snapshot.bindings.retain(|id, _| {
        let live = !deref(js, js.get(obj, &id.to_string()), "group").is_undefined();
        if !live {
            expired.push(*id)
        }
        live
    });
    let bound: std::collections::BTreeSet<_> = snapshot.bindings.values().map(|b| b.set).collect();
    snapshot.sets.retain(|id, _| {
        let live = bound.contains(id) || !deref(js, obj, &id.to_string()).is_undefined();
        if !live {
            expired.push(*id)
        }
        live
    });
    for id in expired {
        let _ = js.builtin("Reflect", "deleteProperty", &[obj, js.str(&id.to_string())]);
        let mut r = state.lock().unwrap();
        r.sets.remove(&id);
        r.bindings.remove(&id);
    }
    snapshot
}

#[cfg(feature = "webgpu")]
fn weak(js: &Scope, v: Value) -> JsResult<Value> {
    js.c.construct(js.read(js.c.global(), "WeakRef")?, &[v])
        .map(|v| js.keep(v))
}

#[cfg(feature = "webgpu")]
fn keys(js: &Scope, v: Value) -> Vec<String> {
    let Ok(keys) = js.builtin("Object", "keys", &[v]) else {
        return vec![];
    };
    (0..js.c.array_length(keys).unwrap_or_default())
        .map(|i| js.text(js.index(keys, i)))
        .collect()
}

fn data(js: &Scope, v: Value) -> Data {
    js.builtin("JSON", "stringify", &[v])
        .ok()
        .and_then(|s| serde_json::from_str(&js.text(s)).ok())
        .unwrap_or_default()
}

#[cfg(feature = "webgpu")]
fn register(js: &Scope, device: Value, spec: Value, shader: Value) -> JsResult<()> {
    let (obj, state) = registry(js);
    collect(js, obj, &state);
    let set = {
        let mut r = state.lock().unwrap();
        r.next += 1;
        r.next
    };
    let structs = js.get(spec, "structs");
    let structs: Vec<_> = keys(js, structs)
        .into_iter()
        .map(|name| {
            let hints = js.get(js.get(structs, &name), "hints");
            let mut entry = json!({"name":name});
            if !hints.is_undefined() {
                entry["hints"] = data(js, hints)
            }
            entry
        })
        .collect();
    let entry = json!({"id":set,"key":js.field(spec,"key"),"structs":structs,"bindings":[]});
    js.set(obj, &set.to_string(), weak(js, shader)?)?;
    state.lock().unwrap().sets.insert(set, entry);
    let bind = js.read(shader, "bindGroup")?;
    let fun = js.callback("bindGroup", 2, move |js, args| {
        let group = js.forward(args)?;
        let name = js.text(args.arg(0));
        let slots = js.get(js.slot(args.callee(), "buffers"), &name);
        let (obj, state) = registry(js);
        if state.lock().unwrap().bindings.len() >= 256 {
            collect(js, obj, &state);
        }
        for slot in keys(js, slots) {
            let writer = js.get(args.arg(1), &slot);
            let editable = !js.get(writer, "struct").is_undefined()
                && js.c.kind(js.get(writer, "upload")) == 9
                && js.c.kind(js.get(writer, "set")) == 9;
            let refs = js.keep(js.c.object());
            let Ok(reference) = weak(js, group) else {
                continue;
            };
            let _ = js.set(refs, "group", reference);
            let _ = js.set(refs, "device", js.slot(args.callee(), "device"));
            if editable && let Ok(w) = weak(js, writer) {
                let _ = js.set(refs, "writer", w);
            }
            let binding = Binding {
                set,
                group: name.clone(),
                ty: js.field(slots, &slot),
                slot,
            };
            let id = {
                let mut r = state.lock().unwrap();
                r.next += 1;
                r.next
            };
            if js.set(obj, &id.to_string(), refs).is_ok() {
                state.lock().unwrap().bindings.insert(id, binding);
            }
        }
        Ok(group)
    });
    js.attach(fun, "original", bind);
    js.attach(fun, "device", weak(js, device)?);
    js.attach(fun, "buffers", js.get(spec, "bufferStructs"));
    js.c.define(shader, &js.c.atom("bindGroup"), fun, 1 | 2)
}

#[cfg(feature = "webgpu")]
pub(crate) unsafe fn loaded(g: *mut std::ffi::c_void, device: u64, spec: u64, shader: u64) {
    // SAFETY: loadShader owns this context and all three arguments until return.
    let c = unsafe { crate::js::Context::from_raw(g) };
    let js = Scope::new(&c);
    if register(&js, Value(device), Value(spec), js.keep(Value(shader))).is_err() {
        sk_tree::log::record("warn", "Shader inspection unavailable. Reload the shader.")
    }
}

fn components(ty: &str) -> usize {
    match ty.strip_prefix("vec").and_then(|t| t.chars().next()) {
        Some('2') => 2,
        Some('3') => 3,
        Some('4') => 4,
        _ => 1,
    }
}
fn read(js: &Scope, writer: Value, member: Value) -> JsResult<Vec<f64>> {
    let ty = js.field(js.get(member, "type"), "wgsl");
    let ctor = if ty.contains("u32") {
        "Uint32Array"
    } else if ty.contains("i32") {
        "Int32Array"
    } else if ty.contains("f16") {
        "Float16Array"
    } else {
        "Float32Array"
    };
    let n = components(&ty);
    let offset = js.get(writer, "byteOffset").as_number().unwrap_or_default()
        + js.get(member, "offset").as_number().unwrap_or_default();
    let view = js.keep(js.c.construct(
        js.read(js.c.global(), ctor)?,
        &[
            js.read(writer, "buffer")?,
            Value::number(offset),
            Value::number(n as f64),
        ],
    )?);
    (0..n)
        .map(|i| js.c.to_number(js.index(view, i as u32)))
        .collect()
}

fn input(hint: &Data, n: usize, value: Option<&str>) -> Result<Vec<f64>, String> {
    let error = || format!("Enter {n} numeric components.");
    let input = match value {
        Some(s) => serde_json::from_str(s).map_err(|_| error())?,
        None => hint
            .get("default")
            .cloned()
            .unwrap_or_else(|| json!(vec![0; n])),
    };
    let values = input
        .as_array()
        .map_or_else(|| std::slice::from_ref(&input), Vec::as_slice);
    if values.len() != n {
        return Err(error());
    }
    values
        .iter()
        .map(|v| {
            let x = v.as_f64().filter(|x| x.is_finite()).ok_or_else(error)?;
            if value.is_some()
                && let (Some(min), Some(max)) =
                    (hint["range"][0].as_f64(), hint["range"][1].as_f64())
                && !(min..=max).contains(&x)
            {
                return Err("Use the displayed range.".into());
            }
            Ok(x)
        })
        .collect()
}

fn fields(js: &Scope, writer: Value) -> Vec<(Value, Data)> {
    let spec = js.get(writer, "struct");
    let members = js.get(spec, "members");
    let hints = js.get(spec, "hints");
    (0..js.c.array_length(members).unwrap_or_default())
        .filter_map(|i| {
            let m = js.index(members, i);
            let name = js.field(m, "name");
            let hint = js.get(hints, &name);
            if hint.is_undefined() {
                return None;
            }
            let mut hint = data(js, hint);
            if !hint.is_object() {
                return None;
            }
            hint["name"] = json!(name);
            Some((m, hint))
        })
        .collect()
}

fn query(js: &Scope, args: request::Shaders) -> Result<Data, String> {
    let (obj, state) = registry(js);
    let mut snapshot = collect(js, obj, &state);
    let op = args.op.as_deref().unwrap_or("list");
    let mut pending = op != "list";
    for (id, b) in snapshot.bindings {
        let refs = js.get(obj, &id.to_string());
        let writer = deref(js, refs, "writer");
        let editable = !writer.is_undefined();
        let mut values = vec![];
        if editable {
            let edit = pending && args.binding == Some(id as f64);
            for (member, mut field) in fields(js, writer) {
                let mut v = read(js, writer, member).map_err(|e| js.error(e))?;
                if edit
                    && field["name"].as_str() == args.field.as_deref()
                    && matches!(op, "set" | "reset")
                {
                    let device = deref(js, refs, "device");
                    if device.is_undefined() {
                        break;
                    }
                    let numbers = input(
                        &field,
                        v.len(),
                        (op == "set").then_some(args.value.as_deref().unwrap_or_default()),
                    )?;
                    let value = if numbers.len() == 1 {
                        Value::number(numbers[0])
                    } else {
                        let array =
                            js.keep(js.c.array(numbers.len() as u32).map_err(|e| js.error(e))?);
                        for (i, n) in numbers.into_iter().enumerate() {
                            js.c.set_index(array, i as u32, Value::number(n))
                                .map_err(|e| js.error(e))?;
                        }
                        array
                    };
                    js.call(
                        writer,
                        "set",
                        &[js.str(args.field.as_deref().unwrap_or_default()), value],
                    )
                    .and_then(|w| js.call(w, "upload", &[device]))
                    .map_err(|e| js.error(e))?;
                    v = read(js, writer, member).map_err(|e| js.error(e))?;
                    pending = false;
                }
                field["value"] = json!(v);
                values.push(field)
            }
            if edit && pending {
                return Err("Choose a hinted field and set or reset.".into());
            }
        }
        if let Some(set) = snapshot.sets.get_mut(&b.set) {
            set["bindings"].as_array_mut().unwrap().push(json!({
                "binding":id, "group":b.group, "slot":b.slot, "type":b.ty,
                "editable":editable, "fields":values
            }));
        }
    }
    if pending {
        return Err("Binding expired. Refresh shaders.".into());
    }
    Ok(Data::Array(snapshot.sets.into_values().collect()))
}

pub(super) fn command(args: request::Shaders) -> Result<Data, String> {
    JsRuntime::with(|rt| query(&Scope::new(rt.ctx()), args))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hinted_values_validate_width_and_range() {
        let hint = json!({"range":[0,1],"default":[0.5,0.25]});
        assert_eq!(
            input(&hint, components("vec2<f32>"), None).unwrap(),
            [0.5, 0.25]
        );
        for s in ["1", "[true,0]", "[0,2]", "[0,1,0]"] {
            assert!(input(&hint, 2, Some(s)).is_err())
        }
        assert_eq!(input(&hint, 1, Some("1")).unwrap(), [1.]);
    }
}
