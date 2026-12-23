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
    (
        "pass",
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/pass.wgsl"),
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/pass.json"),
    ),
    (
        "kernel",
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/kernel.wgsl"),
        include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/kernel.json"),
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

fn wgsl_type(m: &naga::Module, ty: naga::Handle<naga::Type>) -> String {
    let scalar = |s: naga::Scalar| match (s.kind, s.width) {
        (naga::ScalarKind::Float, 4) => "f32",
        (naga::ScalarKind::Float, 2) => "f16",
        (naga::ScalarKind::Sint, 4) => "i32",
        (naga::ScalarKind::Uint, 4) => "u32",
        (naga::ScalarKind::Bool, _) => "bool",
        other => panic!("scalar {other:?}"),
    };
    match &m.types[ty].inner {
        naga::TypeInner::Scalar(s) => scalar(*s).to_string(),
        naga::TypeInner::Vector { size, scalar: s } => {
            format!("vec{}<{}>", *size as u8, scalar(*s))
        }
        other => panic!("io type {other:?}"),
    }
}

fn builtin_name(b: naga::BuiltIn) -> &'static str {
    match b {
        naga::BuiltIn::Position { .. } => "position",
        naga::BuiltIn::VertexIndex => "vertex_index",
        naga::BuiltIn::InstanceIndex => "instance_index",
        naga::BuiltIn::FrontFacing => "front_facing",
        naga::BuiltIn::FragDepth => "frag_depth",
        naga::BuiltIn::SampleIndex => "sample_index",
        naga::BuiltIn::SampleMask => "sample_mask",
        naga::BuiltIn::GlobalInvocationId => "global_invocation_id",
        naga::BuiltIn::LocalInvocationId => "local_invocation_id",
        naga::BuiltIn::LocalInvocationIndex => "local_invocation_index",
        naga::BuiltIn::WorkGroupId => "workgroup_id",
        naga::BuiltIn::NumWorkGroups => "num_workgroups",
        other => panic!("builtin {other:?}"),
    }
}

/// An entry point's arguments or result as naga sees them, struct members flattened, in the
/// shape the CLI writes the interface in.
fn naga_io(
    m: &naga::Module,
    binding: Option<&naga::Binding>,
    ty: naga::Handle<naga::Type>,
    out: &mut Vec<Value>,
) {
    match (binding, &m.types[ty].inner) {
        (Some(naga::Binding::BuiltIn(b)), _) => {
            out.push(serde_json::json!({ "builtin": builtin_name(*b), "type": wgsl_type(m, ty) }))
        }
        (
            Some(naga::Binding::Location {
                location,
                interpolation,
                blend_src,
                ..
            }),
            _,
        ) => out.push(serde_json::json!({
            "location": location,
            "type": wgsl_type(m, ty),
            "flat": *interpolation == Some(naga::Interpolation::Flat),
            "blendSrc": blend_src,
        })),
        (None, naga::TypeInner::Struct { members, .. }) => {
            for member in members {
                naga_io(m, member.binding.as_ref(), member.ty, out);
            }
        }
        (None, other) => panic!("unbound io {other:?}"),
    }
}

fn cli_io(list: &Value) -> Vec<Value> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|v| match v.get("builtin") {
            Some(_) => v.clone(),
            None => serde_json::json!({
                "location": v["location"],
                "type": v["type"],
                "flat": v["interpolate"].as_str().is_some_and(|i| i.starts_with("flat")),
                "blendSrc": v.get("blendSrc").cloned().unwrap_or(Value::Null),
            }),
        })
        .collect()
}

#[test]
fn the_interface_a_set_lists_is_nagas_entry_point_io() {
    for (name, wgsl, json) in SETS {
        let m = module(name, wgsl);
        let reflection: Value = serde_json::from_str(json).unwrap();
        for ep in reflection["entryPoints"].as_array().unwrap() {
            let entry = ep["name"].as_str().unwrap();
            let e = m.entry_points.iter().find(|e| e.name == entry).unwrap();
            let mut inputs = Vec::new();
            for arg in &e.function.arguments {
                naga_io(&m, arg.binding.as_ref(), arg.ty, &mut inputs);
            }
            let mut outputs = Vec::new();
            if let Some(result) = &e.function.result {
                naga_io(&m, result.binding.as_ref(), result.ty, &mut outputs);
            }
            let sorted = |mut v: Vec<Value>| {
                v.sort_by_key(|v| v.to_string());
                v
            };
            assert_eq!(
                sorted(cli_io(&ep["interface"]["inputs"])),
                sorted(inputs),
                "{name}: {entry} inputs"
            );
            assert_eq!(
                sorted(cli_io(&ep["interface"]["outputs"])),
                sorted(outputs),
                "{name}: {entry} outputs"
            );
            if e.stage == naga::ShaderStage::Compute {
                let size: Vec<u32> = ep["workgroupSize"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|n| n.as_u64().unwrap() as u32)
                    .collect();
                assert_eq!(size, e.workgroup_size, "{name}: {entry} workgroup size");
            }
        }
    }
}

/// `layout.json` as `sk build` writes it with blobs, the blob files' bytes beside it.
fn with_blobs() -> (String, Vec<(String, Vec<u8>)>) {
    use sha2::{Digest, Sha256};
    let mut reflection: Value = serde_json::from_str(SETS[1].2).unwrap();
    let files = vec![
        ("layout.simulate.spv".to_string(), vec![3, 2, 35, 7]),
        ("layout.simulate.dxil".to_string(), b"DXBC".to_vec()),
    ];
    let sum = |i: usize| hex::encode(Sha256::digest(&files[i].1));
    reflection["header"] = serde_json::json!({
        "naga": "31.0.1",
        "bindingScheme": 1,
        "targets": ["spirv", "dxil"],
        "capabilities": ["CUBE_ARRAY_TEXTURES"],
        "facts": {
            "spirv": { "version": "1.0", "capabilities": ["Shader"], "force-point-size": true },
            "dxil": { "shader-model": "6.0", "arguments": ["-HV", "2018"] },
        },
    });
    reflection["blobs"] = serde_json::json!([
        { "entryPoint": "simulate", "backend": "spirv", "pipeline": {}, "function": "simulate",
          "file": files[0].0, "sha256": sum(0) },
        { "entryPoint": "simulate", "backend": "dxil", "pipeline": { "fragmentInputs": [3, 0] },
          "function": "simulate", "file": files[1].0, "sha256": sum(1), "shaderModel": "5.1" },
    ]);
    (reflection.to_string(), files)
}

fn reader(
    files: Vec<(String, Vec<u8>)>,
) -> impl Fn(&str) -> Option<Vec<u8>> + Send + Sync + 'static {
    move |file| {
        files
            .iter()
            .find(|(f, _)| f == file)
            .map(|(_, b)| b.clone())
    }
}

#[test]
fn a_reflection_with_blobs_gives_the_host_their_keys_and_reads_only_the_listed_bytes() {
    use sk_runtime::redjs_webgpu::shader_set::{Backend, BlobKey, Fact, Stage};
    let (json, files) = with_blobs();
    let blobs = set::blobs(&json, reader(files.clone())).expect("the blobs parse");
    assert_eq!(blobs.header.naga, "31.0.1");
    let spirv = &blobs
        .header
        .facts
        .iter()
        .find(|(b, _)| *b == Backend::Spirv)
        .unwrap()
        .1;
    assert!(spirv.contains(&("version".into(), Fact::Text("1.0".into()))));
    assert!(spirv.contains(&("force-point-size".into(), Fact::Flag(true))));
    let simulate = &blobs.entry_points[0];
    assert_eq!(
        (simulate.stage, simulate.workgroup_size),
        (Stage::Compute, Some([4, 4, 1]))
    );
    assert_eq!(simulate.workgroup_storage, Some(64));
    assert_eq!(blobs.blobs[0].key, BlobKey::Any);
    assert_eq!(
        blobs.blobs[1].key,
        BlobKey::FragmentInputs(Some(vec![0, 3]))
    );
    assert_eq!(
        (blobs.blobs[0].shader_model, blobs.blobs[1].shader_model),
        (None, Some((5, 1)))
    );
    assert_eq!((blobs.read)(&blobs.blobs[0]), Some(files[0].1.clone()));

    let mut changed = files;
    changed[0].1.push(0);
    let blobs = set::blobs(&json, reader(changed)).unwrap();
    assert_eq!((blobs.read)(&blobs.blobs[0]), None);
}

#[test]
fn blobs_the_host_cannot_read_leave_the_set_on_its_wgsl() {
    let (json, files) = with_blobs();
    let edit = |f: &dyn Fn(&mut Value)| {
        let mut v: Value = serde_json::from_str(&json).unwrap();
        f(&mut v);
        set::blobs(&v.to_string(), reader(files.clone())).is_none()
    };
    assert!(edit(&|v| v["blobs"] = serde_json::json!([])));
    assert!(edit(&|v| v["blobs"][0]["file"] = "../outside.spv".into()));
    assert!(edit(
        &|v| v["blobs"][0]["pipeline"] = serde_json::json!({ "tessellation": true })
    ));
    assert!(edit(&|v| v["blobs"][0]["backend"] = "wgsl".into()));
    assert!(edit(&|v| v["blobs"][1]["shaderModel"] = "six".into()));
    assert!(edit(&|v| v["entryPoints"][0]["interface"] = Value::Null));
    for name in ["simu\0late", "", "1simulate", "simulate()", "sïmulate"] {
        assert!(
            edit(&|v| v["blobs"][0]["function"] = name.into()),
            "{name:?}"
        );
        assert!(
            edit(&|v| v["blobs"][0]["entryPoint"] = name.into()),
            "{name:?}"
        );
        assert!(
            edit(&|v| v["entryPoints"][0]["name"] = name.into()),
            "{name:?}"
        );
    }
    assert!(!edit(&|_| {}));
}

#[test]
fn workgroup_storage_is_what_wgpu_counts() {
    let mut checked = 0;
    for (name, wgsl, json) in SETS {
        let m = naga::front::wgsl::parse_str(wgsl).unwrap();
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&m)
        .unwrap();
        let reflection: Value = serde_json::from_str(json).unwrap();
        for ep in reflection["entryPoints"].as_array().unwrap() {
            if ep["stage"] != "compute" {
                continue;
            }
            let entry = ep["name"].as_str().unwrap();
            let index = m.entry_points.iter().position(|e| e.name == entry).unwrap();
            let used = info.get_entry_point(index);
            // As wgpu-core's validation counts it.
            let wgpu: u64 = m
                .global_variables
                .iter()
                .filter(|(h, v)| v.space == naga::AddressSpace::WorkGroup && !used[*h].is_empty())
                .map(|(_, v)| u64::from(m.types[v.ty].inner.size(m.to_ctx())).next_multiple_of(16))
                .sum();
            assert_eq!(
                ep["interface"]["workgroupStorage"].as_u64(),
                Some(wgpu),
                "{name}: {entry}"
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "no compute entry point was checked");
}

/// A Metal blob never runs a stage that uses a storage buffer: the bindings a set lists must be
/// every one naga sees the entry point use.
#[test]
fn the_bindings_a_set_lists_are_the_ones_naga_sees_each_entry_point_use() {
    let mut checked = 0;
    for (name, wgsl, json) in SETS {
        let m = naga::front::wgsl::parse_str(wgsl).unwrap();
        let info = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&m)
        .unwrap();
        let reflection: Value = serde_json::from_str(json).unwrap();
        for ep in reflection["entryPoints"].as_array().unwrap() {
            let entry = ep["name"].as_str().unwrap();
            let index = m.entry_points.iter().position(|e| e.name == entry).unwrap();
            let used = info.get_entry_point(index);
            let mut naga: Vec<(u32, u32)> = m
                .global_variables
                .iter()
                .filter(|(h, _)| !used[*h].is_empty())
                .filter_map(|(_, v)| v.binding.as_ref().map(|b| (b.group, b.binding)))
                .collect();
            naga.sort_unstable();
            let mut listed: Vec<(u32, u32)> = ep["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| {
                    (
                        b["group"].as_u64().unwrap() as u32,
                        b["binding"].as_u64().unwrap() as u32,
                    )
                })
                .collect();
            listed.sort_unstable();
            assert_eq!(listed, naga, "{name}: {entry}");
            checked += 1;
        }
    }
    assert!(checked > 0, "no entry point was checked");
}

#[test]
fn a_metal_vertex_key_and_the_bindings_of_an_entry_point_parse() {
    use sk_runtime::redjs_webgpu::shader_set::{BlobKey, VertexBufferKey};
    let (json, files) = with_blobs();
    let mut v: Value = serde_json::from_str(&json).unwrap();
    v["blobs"][1]["backend"] = "metallib".into();
    v["blobs"][1]["function"] = "simulate_".into();
    v["blobs"][1]["pipeline"] = serde_json::json!({
        "buffers": [{ "arrayStride": 12, "stepMode": "instance", "attributes": [
            { "format": "uint32", "offset": 8, "shaderLocation": 1 },
            { "format": "float32x2", "offset": 0, "shaderLocation": 0 },
        ] }, null],
        "points": false,
    });
    let blobs = set::blobs(&v.to_string(), reader(files.clone())).expect("the blobs parse");
    assert_eq!(blobs.blobs[1].function, "simulate_");
    let attribute = |format, offset, shader_location| wgpu::VertexAttribute {
        format,
        offset,
        shader_location,
    };
    assert_eq!(
        blobs.blobs[1].key,
        BlobKey::MetalVertex {
            buffers: vec![
                Some(VertexBufferKey {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: vec![
                        attribute(wgpu::VertexFormat::Float32x2, 0, 0),
                        attribute(wgpu::VertexFormat::Uint32, 8, 1),
                    ],
                }),
                None,
            ],
            points: false,
        }
    );
    let listed: Vec<(u32, u32)> = v["entryPoints"][0]["bindings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            (
                b["group"].as_u64().unwrap() as u32,
                b["binding"].as_u64().unwrap() as u32,
            )
        })
        .collect();
    assert!(!listed.is_empty());
    assert_eq!(blobs.entry_points[0].bindings, Some(listed));

    v["entryPoints"][0]
        .as_object_mut()
        .unwrap()
        .remove("bindings");
    let blobs = set::blobs(&v.to_string(), reader(files)).expect("the blobs parse");
    assert_eq!(blobs.entry_points[0].bindings, None);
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
fn acceleration_structures_and_binding_arrays_are_the_layouts_naga_sees() {
    let native: &[(&str, &str, &str)] = &[
        (
            "rays",
            include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/rays.wgsl"),
            include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/rays.json"),
        ),
        (
            "atlas",
            include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/atlas.wgsl"),
            include_str!("../../../../../packages/cli/test/fixtures/gpu-shader/atlas.json"),
        ),
    ];
    let mut native_entries = 0;
    for (name, wgsl, json) in native {
        let m = module(name, wgsl);
        let reflection: Value = serde_json::from_str(json).unwrap();
        let features: Vec<String> = reflection["features"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap().to_string())
            .collect();
        assert_eq!(set::features(json).ok(), Some(features), "{name}");
        let Ok(groups) = set::groups(json) else {
            panic!("{name}: the reflection does not parse");
        };
        for group in groups {
            for entry in group.entries {
                let (_, var) = m
                    .global_variables
                    .iter()
                    .find(|(_, v)| {
                        v.binding.as_ref().map(|b| (b.group, b.binding))
                            == Some((group.index, entry.binding))
                    })
                    .unwrap_or_else(|| panic!("{name}: nothing is bound at {}", entry.binding));
                match &m.types[var.ty].inner {
                    naga::TypeInner::BindingArray { size, .. } => {
                        let naga::ArraySize::Constant(n) = size else {
                            panic!("{name}: {} is unsized", entry.name);
                        };
                        assert_eq!(entry.count, Some(*n), "{name}: {}", entry.name);
                        native_entries += 1;
                    }
                    naga::TypeInner::AccelerationStructure { .. } => {
                        assert!(
                            matches!(entry.ty, wgpu::BindingType::AccelerationStructure { .. }),
                            "{name}: {}",
                            entry.name
                        );
                        assert_eq!(entry.count, None, "{name}: {}", entry.name);
                        native_entries += 1;
                    }
                    _ => assert_eq!(entry.count, None, "{name}: {}", entry.name),
                }
            }
        }
    }
    assert_eq!(native_entries, 3);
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
fn a_pass_names_entry_points_of_its_stages_and_a_kernel_nagas_workgroup_size() {
    use sk_runtime::redjs_webgpu::shader_set::SetPass;
    let stage = |m: &naga::Module, entry: &str| {
        m.entry_points
            .iter()
            .find(|e| e.name == entry)
            .map(|e| (e.stage, e.workgroup_size))
    };
    let mut kinds = Vec::new();
    for (name, wgsl, json) in SETS {
        let Ok(pass) = set::pass(json) else {
            panic!("{name}: the pass does not parse");
        };
        let m = module(name, wgsl);
        match pass {
            None => {}
            Some(SetPass::Fullscreen { vertex, fragment }) => {
                assert_eq!(
                    stage(&m, &vertex).map(|s| s.0),
                    Some(naga::ShaderStage::Vertex),
                    "{name}"
                );
                assert_eq!(
                    stage(&m, &fragment).map(|s| s.0),
                    Some(naga::ShaderStage::Fragment),
                    "{name}"
                );
                kinds.push("fullscreen");
            }
            Some(SetPass::Kernel {
                entry_point,
                workgroup_size,
            }) => {
                assert_eq!(
                    stage(&m, &entry_point),
                    Some((naga::ShaderStage::Compute, workgroup_size)),
                    "{name}"
                );
                kinds.push("compute");
            }
        }
    }
    assert_eq!(kinds, ["fullscreen", "compute"]);

    let mut reflection: Value = serde_json::from_str(SETS[3].2).unwrap();
    reflection["pass"]["workgroupSize"] = serde_json::json!([8, 0, 1]);
    assert!(set::pass(&reflection.to_string()).is_err());
    reflection["pass"] =
        serde_json::json!({ "kind": "compute", "entryPoint": "a\0b", "workgroupSize": [1, 1, 1] });
    assert!(set::pass(&reflection.to_string()).is_err());
}

#[test]
fn a_worker_loads_a_shader_set_on_its_own_device_and_runs_it() {
    use std::time::{Duration, Instant};

    use sk_runtime::runtime::{PUMP_MICROTASKS, PUMP_TIMERS};
    use sk_runtime::JsRuntime;

    #[cfg(windows)]
    let _dx12 = crate::shared_gpu::conversion::tests::DX12
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let key = format!("worker-kernel-{}", std::process::id());
    let shaders = crate::slot::for_tests().join("shaders");
    std::fs::create_dir_all(&shaders).unwrap();
    let wgsl = "@group(0) @binding(0) var<storage, read_write> out: array<u32>;\n\
                @compute @workgroup_size(4) fn main(@builtin(global_invocation_id) id: vec3u) \
                { out[id.x] = id.x * 3u + 1u; }\n";
    let json = serde_json::json!({
        "version": 1,
        "groups": [{ "name": "data", "group": 0, "entries": [{
            "name": "out", "binding": 0, "visibility": 4,
            "layout": { "buffer": { "type": "storage", "hasDynamicOffset": false, "minBindingSize": 0 } },
        }] }],
        "pass": { "kind": "compute", "entryPoint": "main", "workgroupSize": [4, 1, 1] },
    });
    struct Written(std::path::PathBuf, Vec<std::path::PathBuf>);
    impl Drop for Written {
        fn drop(&mut self) {
            for file in &self.1 {
                let _ = std::fs::remove_file(file);
            }
            crate::slot::tidy_tests(&self.0);
        }
    }
    let mut written = Written(shaders, Vec::new());
    for (ext, text) in [("wgsl", wgsl.to_string()), ("json", json.to_string())] {
        let file = written.0.join(format!("{key}.{ext}"));
        written.1.push(file.clone());
        std::fs::write(file, text).unwrap();
    }

    let body = format!(
        "(async () => {{
           const adapter = await navigator.gpu.requestAdapter();
           if (!adapter) return postMessage('no adapter');
           const d = await adapter.requestDevice();
           const shader = __sk_std.gpu.loadShader(d, {{ key: {key:?} }});
           const out = d.createBuffer({{ size: 32, usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_SRC }});
           const read = d.createBuffer({{ size: 32, usage: GPUBufferUsage.MAP_READ | GPUBufferUsage.COPY_DST }});
           const pipeline = d.createComputePipeline({{ layout: shader.pipelineLayout, compute: shader.compute }});
           const encoder = d.createCommandEncoder();
           const pass = encoder.beginComputePass();
           pass.setPipeline(pipeline);
           pass.setBindGroup(0, shader.bindGroup('data', {{ out }}));
           pass.dispatchWorkgroups(...shader.dispatchSize(8));
           pass.end();
           encoder.copyBufferToBuffer(out, 0, read, 0, 32);
           d.queue.submit([encoder.finish()]);
           await read.mapAsync(GPUMapMode.READ);
           postMessage(Array.from(new Uint32Array(read.getMappedRange())).join(','));
         }})().catch((e) => postMessage('failed: ' + e));"
    );
    let got = sk_runtime::testing::on_js_thread(move || {
        JsRuntime::with(|rt| {
            crate::stdlib::install(rt);
            let context = rt.ctx();
            context
                .eval(&format!(
                    "globalThis.__gpuGot = []; \
                     globalThis.__gpuWorker = new Worker('data:text/javascript,' + encodeURIComponent({body:?})); \
                     __gpuWorker.onmessage = (e) => __gpuGot.push(e.data); \
                     __gpuWorker.onerror = (e) => __gpuGot.push('failed: ' + e.message); 0"
                ))
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut got = None;
            while got.is_none() && Instant::now() < deadline {
                rt.pump(PUMP_TIMERS | PUMP_MICROTASKS);
                got = context
                    .eval("__gpuGot.length ? String(__gpuGot[0]) : ''")
                    .and_then(|v| context.read_string(v))
                    .ok()
                    .filter(|s| !s.is_empty());
                std::thread::sleep(Duration::from_millis(2));
            }
            context.eval("__gpuWorker.terminate(); 0").unwrap();
            got
        })
    });
    drop(written);
    let got = got.expect("the worker posted nothing");
    if got == "no adapter" {
        // The convention of redjs's GPU tests: a CI job that installed a driver makes a skip a failure.
        assert!(
            std::env::var("REDJS_REQUIRE_VULKAN").as_deref() != Ok("1"),
            "a GPU adapter is required: the worker found none"
        );
        eprintln!("skipped: no WebGPU adapter, so the worker's shader set was not run");
        return;
    }
    assert_eq!(got, "1,4,7,10,13,16,19,22");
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
