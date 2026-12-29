//! The part of `mem` shared by the Windows and macOS ports: units, row shapes,
//! and everything read from an allocator or a live structure rather than the OS.

use gpui::{App, Window};
use sk_runtime::JsRuntime;

use sk_devtools_proto::memory as wire;

#[cfg(not(feature = "mini"))]
unsafe extern "C" {
    fn mi_stats_get_json(buf_size: usize, buf: *mut std::ffi::c_char) -> *mut std::ffi::c_char;
}

pub(super) fn mb(bytes: f64) -> f64 {
    (bytes / 1048576.0 * 10.0).round() / 10.0
}

pub(super) fn bytes(v: f64) -> f64 {
    v.max(0.0).round()
}

pub(super) fn ms(t: std::time::Instant) -> f64 {
    (t.elapsed().as_secs_f64() * 10_000.0).round() / 10.0
}

pub(super) fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or("").to_string()
}

pub(super) fn item(label: impl Into<String>, b: f64) -> wire::Item {
    wire::Item {
        label: label.into(),
        bytes: bytes(b),
        info: false,
    }
}

/// A row that is not a slice of its category: another accountant's figure
/// shown beside the slices it overlaps.
pub(super) fn info(label: impl Into<String>, b: f64) -> wire::Item {
    wire::Item {
        label: label.into(),
        bytes: bytes(b),
        info: true,
    }
}

pub(super) fn category(
    key: &str,
    label: &str,
    b: f64,
    note: &str,
    items: Vec<wire::Item>,
) -> wire::Category {
    wire::Category {
        key: key.into(),
        label: label.into(),
        bytes: bytes(b),
        note: note.into(),
        items,
        resident_bytes: None,
        resident_private_bytes: None,
    }
}

pub(super) fn with_resident(mut c: wire::Category, r: Option<[f64; 2]>) -> wire::Category {
    if let Some([private, shared]) = r {
        c.resident_bytes = Some(bytes(private + shared));
        c.resident_private_bytes = Some(bytes(private));
    }
    c
}

/// The `current` of `"name": { "total": .., "peak": .., "current": N }` in
/// mimalloc's JSON.
#[cfg(not(feature = "mini"))]
pub(super) fn mi_current(json: &str, name: &str) -> Option<f64> {
    let at = json.find(&format!("\"{name}\":"))?;
    let rest = &json[at..];
    let cur = rest.find("\"current\":")? + "\"current\":".len();
    let digits: String = rest[cur..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse().ok()
}

#[derive(Default)]
pub(super) struct Mimalloc {
    pub(super) committed: f64,
    /// Live allocations: `malloc_normal` + `malloc_huge`.
    #[cfg(not(feature = "mini"))]
    pub(super) live: f64,
    pub(super) json: Option<wire::Mimalloc>,
}

#[cfg(feature = "mini")]
pub(super) fn mimalloc() -> Mimalloc {
    Mimalloc::default()
}

#[cfg(not(feature = "mini"))]
pub(super) fn mimalloc() -> Mimalloc {
    let mut buf = vec![0u8; 64 * 1024];
    let p = unsafe { mi_stats_get_json(buf.len(), buf.as_mut_ptr().cast()) };
    if p.is_null() {
        return Mimalloc::default();
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let text = String::from_utf8_lossy(&buf[..len]);
    let committed = mi_current(&text, "committed").unwrap_or(0.0);
    let normal = mi_current(&text, "malloc_normal").unwrap_or(0.0);
    let huge = mi_current(&text, "malloc_huge").unwrap_or(0.0);
    Mimalloc {
        committed,
        live: normal + huge,
        json: Some(wire::Mimalloc {
            committed_mb: mb(committed),
            reserved_mb: mb(mi_current(&text, "reserved").unwrap_or(0.0)),
            malloc_normal_mb: mb(normal),
            malloc_huge_mb: mb(huge),
            pages: mi_current(&text, "pages").unwrap_or(0.0),
            threads: mi_current(&text, "threads").unwrap_or(0.0),
        }),
    }
}

pub(super) struct Jsc {
    pub(super) size: f64,
    pub(super) capacity: f64,
    pub(super) extra: f64,
    pub(super) json: wire::Jsc,
}

pub(super) fn jsc_stats() -> Jsc {
    JsRuntime::with(|rt| {
        let s = rt.ctx().heap_stats();
        let w = sk_runtime::redjs::web::idle_work_stats();
        let ms = |us: u64| (us as f64 / 1000.0 * 10.0).round() / 10.0;
        let idle_work = wire::IdleWork {
            run_loop_ms: ms(w.run_loop_us),
            run_loop_max_ms: ms(w.run_loop_max_us),
            sweeps: w.sweeps as f64,
            sweep_ms: ms(w.sweep_us),
            sweep_max_ms: ms(w.sweep_max_us),
        };
        Jsc {
            size: s.heap_size as f64,
            capacity: s.heap_capacity as f64,
            extra: s.extra_memory as f64,
            json: wire::Jsc {
                heap_size_mb: mb(s.heap_size as f64),
                heap_capacity_mb: mb(s.heap_capacity as f64),
                extra_memory_mb: mb(s.extra_memory as f64),
                objects: s.object_count as f64,
                protected: s.protected_object_count as f64,
                globals: s.global_object_count as f64,
                idle_work,
            },
        }
    })
}

/// `release_memory` (full collections, then pages back to the OS); with `code`,
/// also drops compiled code not running. Returns ms taken.
#[cfg(not(feature = "mini"))]
pub(super) fn collect(code: bool) -> f64 {
    let how = if code {
        crate::gc::Collection::ReleaseCode
    } else {
        crate::gc::Collection::Release
    };
    // SAFETY: devtools commands run on the JS thread.
    let taken = JsRuntime::with(|rt| unsafe { crate::gc::collect(rt.raw(), how) });
    (taken * 10.0).round() / 10.0
}

#[cfg(feature = "mini")]
pub(super) fn collect(_: bool) -> f64 {
    let start = std::time::Instant::now();
    crate::mini::collect_for_inspector();
    ms(start)
}

pub(super) struct Renderer {
    pub(super) targets: f64,
    /// Atlas texture bytes per kind: monochrome, polychrome, subpixel, half-float polychrome.
    pub(super) atlas: [f64; 4],
    pub(super) json: wire::Renderer,
}

pub(super) fn renderer(window: &Window) -> Renderer {
    let scale = window.scale_factor();
    let size = window.viewport_size();
    let (w, h) = (
        (f32::from(size.width) * scale).round() as f64,
        (f32::from(size.height) * scale).round() as f64,
    );
    // 32 bytes a pixel on both backends: 3 BGRA swap-chain buffers plus a
    // single-sample and a 4x MSAA path target.
    let targets = 32.0 * w * h;
    let mut per_kind = [0.0; 4];
    let atlas_json = match window.sprite_atlas_stats() {
        None => None,
        Some(a) => {
            let names = ["monochrome", "polychrome", "subpixel", "polychromeHdr"];
            let bpp = [1.0, 4.0, 4.0, 8.0];
            let mut kinds = std::collections::BTreeMap::new();
            let mut total = 0.0;
            for (i, k) in a.kinds.iter().enumerate().take(per_kind.len()) {
                per_kind[i] = k.bytes as f64;
                total += k.bytes as f64;
                kinds.insert(
                    names[i].into(),
                    wire::AtlasKind {
                        pages: f64::from(k.pages),
                        mb: mb(k.bytes as f64),
                        tiles: f64::from(k.tiles),
                        used_mb: mb(k.tile_pixels as f64 * bpp[i]),
                    },
                );
            }
            Some(wire::Atlas {
                kinds,
                total_mb: mb(total),
                keys: a.keys.into(),
                image_tiles: a.image_keys.into(),
                image_tiles_mb: mb(a.image_pixels as f64 * 4.0),
            })
        }
    };
    Renderer {
        targets,
        atlas: per_kind,
        json: wire::Renderer {
            device_pixels: vec![w, h],
            render_targets_mb: mb(targets),
            atlas: atlas_json,
        },
    }
}

pub(super) fn gpu_items(r: &Renderer) -> Vec<wire::Item> {
    let a = r.atlas;
    vec![
        item("sprite atlas: monochrome (glyphs)", a[0]),
        item("sprite atlas: polychrome (images, emoji, SVG)", a[1]),
        item("sprite atlas: subpixel (glyphs)", a[2]),
        item("sprite atlas: half-float polychrome (HDR surfaces)", a[3]),
        item(
            "render targets (swap chain + path MSAA, estimate)",
            r.targets,
        ),
    ]
}

pub(super) struct Images {
    pub(super) decoded: f64,
    pub(super) copies: f64,
    pub(super) json: wire::Images,
}

pub(super) fn images(cx: &App) -> Images {
    let (entries, image_entries, decoded, decoded_bytes) = cx.image_asset_stats();
    let r = sk_tree::devtools::image_stats();
    let res = sk_tree::devtools::residency_stats();
    let largest: Vec<wire::Image> = r
        .largest
        .iter()
        .map(|(nw, nh, dw, dh, b)| wire::Image {
            natural: vec![f64::from(*nw), f64::from(*nh)],
            drawn: vec![f64::from(*dw), f64::from(*dh)],
            mb: mb(*b as f64),
        })
        .collect();
    Images {
        decoded: decoded_bytes as f64,
        copies: r.copies_bytes as f64,
        json: wire::Images {
            gpui_asset_cache: wire::AssetCache {
                entries: entries as f64,
                image_entries: image_entries as f64,
                decoded: decoded as f64,
                decoded_mb: mb(decoded_bytes as f64),
            },
            painted: if r.tracking {
                wire::Painted::Stats(wire::PaintedStats {
                    live: r.live as f64,
                    live_mb: mb(r.live_bytes as f64),
                    live_at_drawn_size_mb: mb(r.live_bytes_at_drawn as f64),
                    oversized4x: r.oversized as f64,
                    oversized4x_mb: mb(r.oversized_bytes as f64),
                    full_size_in_atlas: r.full_in_atlas as f64,
                    full_size_in_atlas_mb: mb(r.full_in_atlas_bytes as f64),
                    gone: r.gone as f64,
                    largest,
                })
            } else {
                wire::Painted::Off(
                    "off — the Rust heap is not being counted (SK_MEMSTATS=0, or a prod build)"
                        .into(),
                )
            },
            resample_copies: wire::Copies {
                copies: r.copies as f64,
                mb: mb(r.copies_bytes as f64),
                in_flight: r.copies_in_flight as f64,
            },
            residency: wire::Residency {
                known: res.known as f64,
                reduced: res.reduced as f64,
                reduced_freed_mb: mb(res.reduced_freed as f64),
                restored: res.restored as f64,
                evicted: res.evicted as f64,
                evicted_freed_mb: mb(res.evicted_freed as f64),
                kept_full: wire::KeptFull {
                    not_still: res.kept_full.not_still as f64,
                    undrawn: res.kept_full.undrawn as f64,
                    young: res.kept_full.young as f64,
                    drawn_large: res.kept_full.drawn_large as f64,
                    no_copy: res.kept_full.no_copy as f64,
                    small_saving: res.kept_full.small_saving as f64,
                    canvas_read: res.kept_full.canvas_read as f64,
                    full_res_window: res.kept_full.full_res_window as f64,
                },
            },
        },
    }
}

pub(super) fn tree() -> (wire::Tree, f64) {
    let m = sk_tree::devtools::tree_mem();
    let per = |b: usize| {
        if m.nodes > 0 {
            Some((b as f64 / m.nodes as f64).round())
        } else {
            None
        }
    };
    (
        wire::Tree {
            nodes: m.nodes as f64,
            elements: m.elements as f64,
            texts: m.texts as f64,
            anchors: m.anchors as f64,
            slots: m.slots as f64,
            computed: m.computed as f64,
            estimate_mb: mb(m.total_bytes as f64),
            bytes_per_node: per(m.total_bytes),
            parts: wire::TreeParts {
                slab_mb: mb(m.slot_bytes as f64),
                owned_mb: mb(m.owned_bytes as f64),
                computed_structs_mb: mb(m.computed_bytes as f64),
                refinements: m.refinements as f64,
                refinements_mb: mb(m.refinement_bytes as f64),
                vars_maps: m.vars_maps as f64,
                var_entries: m.var_entries as f64,
                vars_mb: mb(m.vars_bytes as f64),
                inline_styles: m.inlines as f64,
                inline_mb: mb(m.inline_bytes as f64),
                names: m.names as f64,
            },
        },
        m.total_bytes as f64,
    )
}

/// Every value is a count or, for a name ending in `Bytes`, bytes.
pub(super) fn side() -> Vec<(&'static str, u64)> {
    let mut o = sk_tree::devtools::side_stats();
    let (rows, row_bytes, records, held, meta, evicted) = super::net::mem_stats();
    o.push(("netRows", rows as u64));
    o.push(("netRowBytes", row_bytes as u64));
    o.push(("netRecords", records as u64));
    o.push(("netBodyBytes", held as u64));
    o.push(("netMetaBytes", meta as u64));
    o.push(("netBodiesEvicted", evicted));
    o
}

pub(super) fn side_json(side: &[(&'static str, u64)]) -> std::collections::BTreeMap<String, u64> {
    side.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

#[cfg(not(feature = "lottie"))]
pub(super) fn stickers() -> Option<wire::Stickers> {
    None
}

/// `null` until `<sk-sticker>` has been used.
#[cfg(feature = "lottie")]
pub(super) fn stickers() -> Option<wire::Stickers> {
    let Some(s) = sk_sticker::stats() else {
        return None;
    };
    let n = |v: usize| v as f64;
    Some(wire::Stickers {
        sources: n(s.sources),
        file_bytes: bytes(s.file_bytes as f64),
        engines: n(s.engines),
        engine_bytes: bytes(s.engine_bytes as f64),
        targets: n(s.targets),
        visible_targets: n(s.visible_targets),
        frame_bytes: bytes(s.frame_bytes as f64),
        loops: n(s.loops),
        loops_complete: n(s.loops_complete),
        cache_bytes: bytes(s.cache_bytes as f64),
        cache_budget_bytes: bytes(s.cache_budget as f64),
        drawn: s.drawn as f64,
        from_cache: s.from_cache as f64,
        loads: s.loads as f64,
        failures: s.failures as f64,
    })
}

pub(super) fn stylesheet_compiles() -> wire::Stylesheets {
    let (compiles, compile_ms, compile_source, compile_growth) = sk_tree::perf::sheet_compiles();
    wire::Stylesheets {
        compiles: compiles as f64,
        ms: compile_ms.round(),
        source_bytes: bytes(compile_source as f64),
        net_growth_bytes: compile_growth.map(|g| g as f64),
    }
}

pub(super) fn rust_json(rust: Option<(i64, i64, i64, u64)>) -> wire::RustHeap {
    match rust {
        Some((live, blocks, peak, allocs)) => {
            let classes: Vec<wire::SizeClass> = crate::heapcount::classes()
                .into_iter()
                .map(|(upper, b, n)| wire::SizeClass {
                    up_to: if upper == u64::MAX {
                        None
                    } else {
                        Some(upper as f64)
                    },
                    bytes: bytes(b as f64),
                    blocks: n as f64,
                })
                .collect();
            wire::RustHeap::Stats(wire::RustStats {
                live_mb: mb(live as f64),
                blocks: blocks as f64,
                peak_mb: mb(peak as f64),
                allocations: allocs as f64,
                size_classes: classes,
            })
        }
        None => wire::RustHeap::Off(
            "off — SK_MEMSTATS=0, or a prod build (SK_MEMSTATS=1 turns it on)".into(),
        ),
    }
}

/// The Rust heap's slices, then the remainder of `live` nothing itemises. Each
/// port's `breakdown` appends the system-allocator rows.
pub(super) fn rust_items(
    live: f64,
    tree_bytes: f64,
    images: &Images,
    side: &[(&'static str, u64)],
) -> Vec<wire::Item> {
    let side = |name: &str| {
        side.iter()
            .find(|(k, _)| *k == name)
            .map_or(0.0, |(_, v)| *v as f64)
    };
    let mut rust_items = Vec::new();
    let parts = [
        ("retained tree (nodes, styles, vars) — estimate", tree_bytes),
        (
            "decoded images (gpui asset cache; a reduced one is its copy's size)",
            images.decoded,
        ),
        ("downscaled image copies (resample LRU)", images.copies),
        ("canvas surfaces (host copies)", side("canvasHostCopyBytes")),
        ("SVG colour rasters", side("svgColourRasterBytes")),
        (
            "encoded images held in memory, image src strings",
            side("imgEncodedInMemoryBytes") + side("imgSrcBytes"),
        ),
        (
            "web fonts (font file bytes)",
            side("fontFacesRegisteredBytes") + side("fontFacesLoadedNotRegisteredBytes"),
        ),
        (
            "devtools network tee (rows, bodies, metadata)",
            side("netRowBytes") + side("netBodyBytes") + side("netMetaBytes"),
        ),
        ("devtools log ring", side("logRingBytes")),
    ];
    let mut named: f64 = parts.iter().map(|(_, b)| *b).sum();
    for (label, b) in parts {
        rust_items.push(item(label, b));
    }
    // Each stylesheet compile leaks its source and lightningcss AST (the rules
    // borrow `'static` selectors from it), so the leftovers are measured per compile.
    let (compiles, _, _, growth) = sk_tree::perf::sheet_compiles();
    if let Some(g) = growth {
        rust_items.push(item(
            format!("stylesheet compiles since boot ({compiles}): what they left behind, net"),
            g as f64,
        ));
        named += g as f64;
    }
    rust_items.push(item(
        "rest of the Rust heap (gpui, the cascade, text layout caches, the JS bridge — not itemised)",
        live - named,
    ));
    rust_items
}
