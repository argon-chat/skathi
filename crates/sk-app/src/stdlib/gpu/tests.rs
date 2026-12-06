use serde_json::Value;
use sk_runtime::redjs_webgpu::video::wgpu::{self, naga};

use super::set;

/// The sets the CLI's tests compile (packages/cli/test/gpu-shader.test.ts writes them).
const SETS: &[(&str, &str, &str)] = &[
    (
        "scene",
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/scene.wgsl"),
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/scene.json"),
    ),
    (
        "layout",
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/layout.wgsl"),
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/layout.json"),
    ),
];

fn module(name: &str, wgsl: &str) -> naga::Module {
    let module = naga::front::wgsl::parse_str(wgsl).unwrap_or_else(|e| panic!("{name}: {e}"));
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .unwrap_or_else(|e| panic!("{name}: naga refuses the WGSL: {e:?}"));
    module
}

fn field_name(wgsl: &str) -> &str {
    wgsl.rsplit_once('_')
        .filter(|(_, n)| n.chars().all(|c| c.is_ascii_digit()))
        .map_or(wgsl, |(base, _)| base)
}

/// A Slang wrapper (`_MatrixStorage_*`, `_Array_std140_*`) is a struct of one array.
fn unwrapped(m: &naga::Module, ty: naga::Handle<naga::Type>) -> &naga::TypeInner {
    match &m.types[ty].inner {
        naga::TypeInner::Struct { members, .. }
            if members.len() == 1
                && m.types[ty].name.as_deref().is_some_and(|n| {
                    n.starts_with("_MatrixStorage_") || n.starts_with("_Array_")
                }) =>
        {
            &m.types[members[0].ty].inner
        }
        inner => inner,
    }
}

/// Every field of a reflected struct is where naga puts it, every strided array has naga's stride.
fn check_struct(
    name: &str,
    m: &naga::Module,
    ty: naga::Handle<naga::Type>,
    structs: &Value,
    js: &str,
) {
    let spec = &structs[js];
    let naga::TypeInner::Struct { members, span } = &m.types[ty].inner else {
        panic!("{name}: {js} is not a struct in the WGSL");
    };
    assert_eq!(
        spec["size"].as_u64(),
        Some(*span as u64),
        "{name}: size of {js}"
    );
    for field in spec["fields"].as_array().unwrap() {
        let (fname, ftype, offset) = (
            field[0].as_str().unwrap(),
            &field[1],
            field[2].as_u64().unwrap(),
        );
        let member = members
            .iter()
            .find(|mm| mm.name.as_deref().map(field_name) == Some(fname))
            .unwrap_or_else(|| panic!("{name}: {js}.{fname} is not in the WGSL"));
        assert_eq!(
            offset, member.offset as u64,
            "{name}: offset of {js}.{fname}"
        );
        let inner = unwrapped(m, member.ty);
        if let Some(text) = ftype.as_str() {
            if let Some((columns, rows)) = text
                .strip_prefix("mat")
                .and_then(|t| t.strip_suffix("<f32>"))
                .and_then(|t| t.split_once('x'))
            {
                let (columns, rows): (u32, u32) = (columns.parse().unwrap(), rows.parse().unwrap());
                let stride = if rows == 2 { 8 } else { 16 };
                match inner {
                    naga::TypeInner::Array {
                        size: naga::ArraySize::Constant(n),
                        stride: s,
                        ..
                    } => {
                        assert_eq!(
                            (n.get(), *s),
                            (columns, stride),
                            "{name}: {js}.{fname} as {text}"
                        )
                    }
                    naga::TypeInner::Matrix {
                        columns: c,
                        rows: r,
                        ..
                    } => {
                        assert_eq!(
                            (*c as u32, *r as u32),
                            (columns, rows),
                            "{name}: {js}.{fname}"
                        )
                    }
                    other => panic!("{name}: {js}.{fname} is {other:?} in the WGSL"),
                }
            }
        } else if let Some(stride) = ftype.get("stride").and_then(Value::as_u64) {
            let naga::TypeInner::Array {
                stride: s, size, ..
            } = inner
            else {
                panic!("{name}: {js}.{fname} is not an array in the WGSL");
            };
            assert_eq!(stride, *s as u64, "{name}: stride of {js}.{fname}");
            if let (Some(count), naga::ArraySize::Constant(n)) = (ftype["count"].as_u64(), size) {
                assert_eq!(count, n.get() as u64, "{name}: length of {js}.{fname}");
            }
        } else if let Some(inner_js) = ftype.get("struct").and_then(Value::as_str) {
            check_struct(name, m, member.ty, structs, inner_js);
        }
    }
}

#[test]
fn reflected_layouts_are_nagas_layout_of_the_emitted_wgsl() {
    for (name, wgsl, json) in SETS {
        let m = module(name, wgsl);
        let reflection: Value = serde_json::from_str(json).unwrap();
        let mut checked = 0;
        for group in reflection["groups"].as_array().unwrap() {
            for entry in group["entries"].as_array().unwrap() {
                let at = (
                    group["group"].as_u64().unwrap() as u32,
                    entry["binding"].as_u64().unwrap() as u32,
                );
                let (_, var) = m
                    .global_variables
                    .iter()
                    .find(|(_, v)| v.binding.as_ref().map(|b| (b.group, b.binding)) == Some(at))
                    .unwrap_or_else(|| panic!("{name}: nothing is bound at {at:?}"));
                if let Some(size) = entry["layout"]["buffer"]["minBindingSize"].as_u64() {
                    assert_eq!(
                        size,
                        m.types[var.ty].inner.size(m.to_ctx()) as u64,
                        "{name}: minBindingSize at {at:?}"
                    );
                }
                if let Some(js) = entry["struct"].as_str() {
                    let ty = match m.types[var.ty].inner {
                        naga::TypeInner::Array { base, .. } => base,
                        _ => var.ty,
                    };
                    check_struct(name, &m, ty, &reflection["structs"], js);
                    checked += 1;
                }
            }
        }
        assert!(checked > 0, "{name}: no struct was checked");
    }
}

/// The `@location` of each input of a WGSL entry point, by field name.
fn input_locations(m: &naga::Module, entry: &str) -> Vec<(String, u32)> {
    let ep = m
        .entry_points
        .iter()
        .find(|e| e.name == entry)
        .unwrap_or_else(|| panic!("{entry} is not an entry point of the WGSL"));
    let mut out = Vec::new();
    for arg in &ep.function.arguments {
        match (&arg.binding, &m.types[arg.ty].inner) {
            (Some(naga::Binding::Location { location, .. }), _) => out.push((
                field_name(arg.name.as_deref().unwrap_or("")).to_string(),
                *location,
            )),
            (None, naga::TypeInner::Struct { members, .. }) => {
                for member in members {
                    if let Some(naga::Binding::Location { location, .. }) = member.binding {
                        let name = field_name(member.name.as_deref().unwrap_or(""));
                        out.push((name.to_string(), location));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[test]
fn vertex_locations_are_the_entry_points_own() {
    let mut checked = 0;
    for (name, wgsl, json) in SETS {
        let m = module(name, wgsl);
        let reflection: Value = serde_json::from_str(json).unwrap();
        for ep in reflection["entryPoints"].as_array().unwrap() {
            let entry = ep["name"].as_str().unwrap();
            let actual = input_locations(&m, entry);
            let location_of = |field: &str| {
                let found: Vec<_> = actual.iter().filter(|(n, _)| n == field).collect();
                assert_eq!(
                    found.len(),
                    1,
                    "{name}: {entry} has one input named {field}"
                );
                found[0].1
            };
            for input in ep["inputs"].as_array().unwrap() {
                let Some(location) = input["location"].as_u64() else {
                    continue;
                };
                let field = input["name"].as_str().unwrap().rsplit('.').next().unwrap();
                assert_eq!(
                    location as u32,
                    location_of(field),
                    "{name}: {entry} input {field}"
                );
                checked += 1;
            }
            if ep["stage"] != "vertex" {
                continue;
            }
            for (js, spec) in reflection["structs"].as_object().unwrap() {
                for (field, location) in spec["locations"].as_object().into_iter().flatten() {
                    assert_eq!(
                        location.as_u64().unwrap() as u32,
                        location_of(field),
                        "{name}: {js}.{field} in {entry}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 4, "no location was checked");
}

#[test]
fn a_set_key_never_leaves_the_sets_folder() {
    for key in [
        "src/shaders/scene",
        "src/c#/blur",
        "src/a?b/x",
        "src/100%25/x",
        "external/0123abcd/x",
    ] {
        assert!(super::is_set_key(key), "{key}");
    }
    for key in [
        "",
        "../x",
        "a/../../x",
        "a/./b",
        "/etc/passwd",
        "C:/Windows/x",
        "C:x",
        "a\\..\\x",
        "\\\\server\\share\\x",
        "a//b",
    ] {
        assert!(!super::is_set_key(key), "{key}");
    }
}

#[test]
fn a_reflection_file_becomes_the_layouts_wgpu_takes() {
    for (name, _, json) in SETS {
        let Ok(groups) = set::groups(json) else {
            panic!("{name}: the reflection does not parse");
        };
        let reflection: Value = serde_json::from_str(json).unwrap();
        let expected = reflection["groups"].as_array().unwrap();
        assert_eq!(groups.len(), expected.len(), "{name}");
        for (group, want) in groups.iter().zip(expected) {
            assert_eq!(
                group.index as u64,
                want["group"].as_u64().unwrap(),
                "{name}"
            );
            for (entry, want) in group
                .entries
                .iter()
                .zip(want["entries"].as_array().unwrap())
            {
                let bits = want["visibility"].as_u64().unwrap();
                let stages = [
                    (1, wgpu::ShaderStages::VERTEX),
                    (2, wgpu::ShaderStages::FRAGMENT),
                    (4, wgpu::ShaderStages::COMPUTE),
                ];
                for (bit, stage) in stages {
                    assert_eq!(
                        entry.visibility.contains(stage),
                        bits & bit != 0,
                        "{name}: {}",
                        entry.name
                    );
                }
                match (entry.ty, &want["layout"]) {
                    (
                        wgpu::BindingType::Buffer {
                            min_binding_size,
                            has_dynamic_offset,
                            ..
                        },
                        layout,
                    ) => {
                        assert_eq!(
                            min_binding_size.map_or(0, |n| n.get()),
                            layout["buffer"]["minBindingSize"].as_u64().unwrap()
                        );
                        assert_eq!(
                            has_dynamic_offset,
                            layout["buffer"]["hasDynamicOffset"] == true
                        );
                    }
                    (wgpu::BindingType::StorageTexture { access, .. }, layout) => {
                        let access = match access {
                            wgpu::StorageTextureAccess::WriteOnly => "write-only",
                            wgpu::StorageTextureAccess::ReadOnly => "read-only",
                            _ => "read-write",
                        };
                        assert_eq!(
                            Some(access),
                            layout["storageTexture"]["access"].as_str(),
                            "{name}: {}",
                            entry.name
                        );
                    }
                    _ => {}
                }
            }
        }
    }
}

#[test]
fn a_reflection_tells_its_own_wgsl_from_another_build() {
    for (name, wgsl, json) in SETS {
        assert_eq!(set::describes(json, wgsl), Some(true), "{name}");
        let other = wgsl.replacen("Do not edit.", "Do not edit!", 1);
        assert_eq!(set::describes(json, &other), Some(false), "{name}");
        assert_eq!(
            set::describes(&json[..json.len() / 2], wgsl),
            None,
            "{name}"
        );
    }
}

#[test]
fn a_set_of_another_format_is_refused_and_blobs_are_left_alone() {
    let (_, _, json) = SETS[1];
    let mut reflection: Value = serde_json::from_str(json).unwrap();
    reflection["blobs"] = serde_json::json!([{ "entryPoint": "simulate", "backend": "dx12", "pipeline": {}, "file": "x.dxil" }]);
    assert!(set::groups(&reflection.to_string()).is_ok());
    reflection["version"] = 2.into();
    assert!(
        matches!(set::groups(&reflection.to_string()), Err(set::SetError::Version(v)) if v == 2.0)
    );
}
