pub(crate) mod entries;

use crate::RENDER_SHADER_LAYOUT_HASH;
use anyhow::{Context, Result, ensure};
use parking_lot::RwLock;
use serde::Deserialize;
use std::{
    borrow::Cow,
    collections::HashMap,
    ops::Range,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

/// One device's choice of shader code in a renderer set.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs)]
pub enum RenderShaderVariant {
    Dxbc,
    Dxil,
    Storage,
    Webgl,
    Macos,
    Ios,
    Simulator,
}

#[derive(Deserialize)]
struct Header {
    layout: String,
    hooks: u32,
    compiler: String,
    source: String,
    blobs: Vec<usize>,
    modules: Vec<Module>,
}

#[derive(Deserialize)]
struct Module {
    variant: RenderShaderVariant,
    entries: Vec<String>,
    blob: usize,
}

const HOOKS_VERSION: u32 = 1;

impl RenderShaderVariant {
    /// The variant used by the host's default renderer.
    pub const fn native() -> Self {
        if cfg!(windows) {
            Self::Dxil
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else if cfg!(all(target_os = "ios", target_env = "sim")) {
            Self::Simulator
        } else if cfg!(target_os = "ios") {
            Self::Ios
        } else {
            Self::Storage
        }
    }

    #[doc(hidden)]
    pub fn required(self) -> &'static [&'static str] {
        use RenderShaderVariant::*;
        match self {
            Dxbc | Dxil => entries::HLSL,
            Macos | Ios | Simulator => entries::METAL,
            Storage => entries::WGSL,
            Webgl => entries::WEBGL,
        }
    }
}

type Index = HashMap<RenderShaderVariant, HashMap<String, Range<usize>>>;

/// Precompiled renderer modules sharing the scene's instance layout.
#[derive(Debug)]
pub struct RenderShaderSet {
    bytes: Cow<'static, [u8]>,
    entries: Index,
    layout: [u8; 32],
}

impl RenderShaderSet {
    /// Validates a complete set for the running host, including its fallback devices.
    pub fn for_host(bytes: impl Into<Cow<'static, [u8]>>) -> Result<Self> {
        Self::for_backend(bytes, RenderShaderVariant::native())
    }

    fn for_backend(
        bytes: impl Into<Cow<'static, [u8]>>,
        variant: RenderShaderVariant,
    ) -> Result<Self> {
        let set = Self::parse(bytes)?;
        ensure!(
            set.entries.contains_key(&variant)
                && (variant != RenderShaderVariant::Dxil
                    || set.entries.contains_key(&RenderShaderVariant::Dxbc)),
            "incompatible renderer shader set, rebuild the complete set for this platform"
        );
        Ok(set)
    }

    /// Validates a packed set. A static byte slice is used in place.
    pub fn parse(bytes: impl Into<Cow<'static, [u8]>>) -> Result<Self> {
        let bytes = bytes.into();
        let prefix = bytes
            .get(..12)
            .context("incomplete renderer shader header")?;
        ensure!(
            &prefix[..4] == b"SKRS",
            "expected a renderer shader set (SKRS)"
        );
        let version = u32::from_le_bytes(prefix[4..8].try_into()?);
        ensure!(
            version == 1,
            "unsupported renderer shader set version {version}, rebuild the set for this host"
        );
        let length = u32::from_le_bytes(prefix[8..12].try_into()?) as usize;
        let json = bytes[12..]
            .get(..length)
            .context("truncated renderer shader header")?;
        let header: Header =
            serde_json::from_slice(json).context("invalid renderer shader header")?;
        ensure!(
            header.layout == RENDER_SHADER_LAYOUT_HASH,
            "renderer instance layout differs, rebuild the shader set for this host"
        );
        ensure!(
            header.hooks == HOOKS_VERSION,
            "unsupported renderer hooks version {}, rebuild the shader set for this host",
            header.hooks
        );
        ensure!(
            !header.compiler.is_empty()
                && header.source.len() == 64
                && header.source.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid renderer shader build metadata"
        );
        let mut layout = [0; 32];
        for (i, byte) in layout.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&header.layout[2 * i..2 * i + 2], 16)?;
        }
        let mut offset = 12 + length;
        let mut blobs = Vec::with_capacity(header.blobs.len());
        for len in header.blobs {
            ensure!(len > 0, "empty renderer shader blob");
            let end = offset
                .checked_add(len)
                .filter(|&end| end <= bytes.len())
                .context("truncated renderer shader blob")?;
            blobs.push(offset..end);
            offset = end;
        }
        ensure!(
            offset == bytes.len(),
            "unlisted bytes after the renderer shader set"
        );
        let mut used = vec![false; blobs.len()];
        let mut entries = Index::new();
        ensure!(
            !header.modules.is_empty(),
            "the renderer shader set is empty"
        );
        use RenderShaderVariant::*;
        for module in header.modules {
            let range = blobs
                .get(module.blob)
                .context("invalid renderer shader blob index")?;
            let code = &bytes[range.clone()];
            used[module.blob] = true;
            ensure!(!module.entries.is_empty(), "empty renderer shader module");
            match module.variant {
                Dxil | Dxbc => {
                    ensure!(
                        module.entries.len() == 1,
                        "a D3D12 shader holds one entry point"
                    );
                    check_d3d(code, module.variant, &module.entries[0])?;
                }
                Storage | Webgl => {
                    let source = std::str::from_utf8(code).context("renderer WGSL is not UTF-8")?;
                    for entry in &module.entries {
                        ensure!(
                            source.contains(&format!("fn {entry}(")),
                            "missing WGSL entry point {entry}"
                        );
                    }
                }
                Macos | Ios | Simulator => {
                    ensure!(code.starts_with(b"MTLB"), "invalid Metal library")
                }
            }
            let variant = entries.entry(module.variant).or_default();
            for entry in module.entries {
                ensure!(
                    !entry.is_empty()
                        && entry
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                    "invalid renderer entry point {entry:?}"
                );
                ensure!(
                    variant.insert(entry.clone(), range.clone()).is_none(),
                    "duplicate renderer entry point {entry}"
                );
            }
        }
        ensure!(used.iter().all(|&b| b), "unused renderer shader blob");
        if entries.contains_key(&Dxil) {
            ensure!(
                entries.keys().all(|v| matches!(v, Dxil | Dxbc)),
                "mixed renderer backends"
            );
            if let Some(dxbc) = entries.get(&Dxbc) {
                let dxil = &entries[&Dxil];
                ensure!(
                    dxbc.len() == dxil.len() && dxbc.keys().all(|k| dxil.contains_key(k)),
                    "DXBC and DXIL entry points differ, rebuild the renderer shader set"
                );
            }
        } else if entries.contains_key(&Storage) || entries.contains_key(&Webgl) {
            ensure!(
                entries.contains_key(&Storage)
                    && entries.contains_key(&Webgl)
                    && entries.len() == 2,
                "expected both wgpu transports, rebuild the renderer shader set"
            );
        } else {
            ensure!(
                entries.len() == 1 && !entries.contains_key(&Dxbc),
                "expected a Metal library or DXIL programs, rebuild the renderer shader set"
            );
        }
        for (&variant, modules) in &entries {
            for &name in variant.required() {
                ensure!(
                    modules.contains_key(name),
                    "missing {variant:?} entry point {name}, rebuild the renderer shader set"
                );
            }
            if matches!(variant, Macos | Ios | Simulator) {
                // Each Metal pipeline looks up both functions in the vertex stage's library.
                for &(vertex, fragment) in entries::METAL_PAIRS {
                    ensure!(
                        modules[vertex] == modules[fragment],
                        "Metal stages {vertex} and {fragment} must share a library, rebuild the renderer shader set"
                    );
                }
            }
            ensure!(
                modules.contains_key("final_color_vertex")
                    == modules.contains_key("final_color_fragment"),
                "incomplete finalColor shader"
            );
        }
        Ok(Self {
            bytes,
            entries,
            layout,
        })
    }

    /// SHA-256 of the instance layout used to build this set.
    pub fn layout_hash(&self) -> [u8; 32] {
        self.layout
    }

    /// The host ABI for application hooks in this set.
    pub fn hooks_version(&self) -> u32 {
        HOOKS_VERSION
    }

    /// The module containing this entry point for the selected device.
    pub fn module(&self, variant: RenderShaderVariant, entry: &str) -> Option<&[u8]> {
        self.entries
            .get(&variant)?
            .get(entry)
            .map(|range| &self.bytes[range.clone()])
    }

    /// WGSL for this transport, including the entry point's companion stages.
    pub fn wgsl(&self, texture: bool, entry: &str) -> Option<&str> {
        let variant = if texture {
            RenderShaderVariant::Webgl
        } else {
            RenderShaderVariant::Storage
        };
        self.module(variant, entry)
            .map(|bytes| std::str::from_utf8(bytes).expect("validated WGSL"))
    }

    /// Both stages of a D3D12 program. The name precedes the stage suffix.
    pub fn stages(&self, variant: RenderShaderVariant, name: &str) -> Option<(&[u8], &[u8])> {
        Some((
            self.module(variant, &format!("{name}_vertex"))?,
            self.module(variant, &format!("{name}_fragment"))?,
        ))
    }
}

pub(super) fn check_d3d(code: &[u8], variant: RenderShaderVariant, entry: &str) -> Result<()> {
    let word = |at: usize| -> Result<u32> {
        let bytes = code
            .get(at..)
            .and_then(|b| b.get(..4))
            .context("truncated D3D12 shader")?;
        Ok(u32::from_le_bytes(bytes.try_into()?))
    };
    ensure!(
        code.starts_with(b"DXBC") && word(24)? as usize == code.len(),
        "invalid D3D12 container for {entry}"
    );
    let count = word(28)? as usize;
    ensure!(
        count <= (code.len() - 32) / 4,
        "truncated D3D12 chunk table"
    );
    let dxil = variant == RenderShaderVariant::Dxil;
    let shader = if dxil { b"DXIL" } else { b"SHEX" };
    let mut found = false;
    for i in 0..count {
        let at = word(32 + 4 * i)? as usize;
        let chunk = code
            .get(at..)
            .filter(|c| c.len() >= 8)
            .context("truncated D3D12 chunk")?;
        let length = word(at + 4)? as usize;
        ensure!(length <= chunk.len() - 8, "truncated D3D12 chunk");
        if &chunk[..4] == shader {
            ensure!(length >= 4 && !found, "invalid D3D12 shader chunk");
            let model = word(at + 8)?;
            let stage = u32::from(entry.ends_with("_vertex"));
            let version = if dxil { 0x60 } else { 0x51 };
            ensure!(
                model == (stage << 16) | version,
                "wrong shader model or stage for {entry}"
            );
            found = true;
        }
    }
    ensure!(found, "missing {variant:?} code for {entry}");
    Ok(())
}

static SHADERS: OnceLock<RwLock<Arc<RenderShaderSet>>> = OnceLock::new();
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Installs a shader set before host startup selects the default renderer.
pub fn set_render_shaders(set: RenderShaderSet) -> Result<()> {
    SHADERS.set(RwLock::new(Arc::new(set))).map_err(|_| {
        anyhow::anyhow!("a renderer or shader set is already active, use reload_render_shaders")
    })
}

/// Replaces the active set without removing device support from existing windows.
pub fn reload_render_shaders(set: RenderShaderSet) -> Result<()> {
    let mut current = SHADERS
        .get()
        .context("install a renderer shader set before reloading it")?
        .write();
    for variant in current.entries.keys() {
        ensure!(
            set.entries.contains_key(variant),
            "replacement renderer set lacks {variant:?} support"
        );
    }
    *current = Arc::new(set);
    GENERATION.fetch_add(1, Ordering::Release);
    Ok(())
}

/// The shader set in use and the most recent replacement this renderer tried.
#[derive(Clone)]
pub struct RenderShaders {
    seen_generation: u64,
    set: Option<Arc<RenderShaderSet>>,
}

impl RenderShaders {
    /// Takes a snapshot without installing a default set.
    pub fn current() -> Self {
        let current = SHADERS.get().map(RwLock::read);
        Self {
            seen_generation: GENERATION.load(Ordering::Acquire),
            set: current.as_deref().cloned(),
        }
    }

    fn for_backend(
        variant: RenderShaderVariant,
        cache: &'static OnceLock<Arc<RenderShaderSet>>,
        bytes: &'static [u8],
    ) -> Self {
        let default = || {
            cache
                .get_or_init(|| {
                    Arc::new(
                        RenderShaderSet::for_backend(bytes, variant)
                            .expect("bundled renderer shader set"),
                    )
                })
                .clone()
        };
        #[cfg(any(test, feature = "test-support"))]
        if SHADERS.get().is_none()
            && let Ok(target) = std::env::var("SK_RENDER_TEST_SET")
        {
            SHADERS.get_or_init(|| {
                RwLock::new(Arc::new(
                    crate::shader_fixture::shader_set(&target).expect("renderer test set"),
                ))
            });
        }
        // A headless wgpu renderer must not claim the native window renderer's slot.
        if variant == RenderShaderVariant::native() {
            SHADERS.get_or_init(|| RwLock::new(default()));
        }
        let mut snapshot = Self::current();
        // Headless wgpu and a native renderer can share a process, but not a bytecode format.
        if !snapshot
            .set()
            .is_some_and(|set| set.entries.contains_key(&variant))
        {
            snapshot.set = Some(default());
        }
        snapshot
    }

    /// The installed set or the default for wgpu's two transports.
    pub fn for_wgpu() -> Self {
        static DEFAULT: OnceLock<Arc<RenderShaderSet>> = OnceLock::new();
        Self::for_backend(
            RenderShaderVariant::Storage,
            &DEFAULT,
            sk_render_shaders::WGPU,
        )
    }

    /// The installed set or the default D3D12 shaders.
    #[cfg(any(windows, test))]
    pub fn for_d3d12() -> Self {
        static DEFAULT: OnceLock<Arc<RenderShaderSet>> = OnceLock::new();
        Self::for_backend(
            RenderShaderVariant::Dxil,
            &DEFAULT,
            sk_render_shaders::D3D12,
        )
    }

    /// The installed set or the default libraries for this Apple target.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    pub fn for_metal() -> Self {
        static DEFAULT: OnceLock<Arc<RenderShaderSet>> = OnceLock::new();
        #[cfg(target_os = "macos")]
        let bytes = sk_render_shaders::MACOS;
        #[cfg(all(target_os = "ios", target_env = "sim"))]
        let bytes = sk_render_shaders::IOS_SIMULATOR;
        #[cfg(all(target_os = "ios", not(target_env = "sim")))]
        let bytes = sk_render_shaders::IOS;
        Self::for_backend(RenderShaderVariant::native(), &DEFAULT, bytes)
    }

    /// Selects the process renderer before the host opens its first window.
    pub fn for_host() -> Self {
        #[cfg(windows)]
        return Self::for_d3d12();
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        return Self::for_metal();
        #[cfg(not(any(windows, target_os = "macos", target_os = "ios")))]
        Self::for_wgpu()
    }

    /// Checks for a replacement without locking on unchanged frames.
    pub fn changed(&self) -> bool {
        self.seen_generation != GENERATION.load(Ordering::Acquire)
    }

    /// Keep the working modules and skip this candidate until a newer set arrives.
    pub fn skip_rejected(&mut self, candidate: &Self) {
        self.seen_generation = candidate.seen_generation;
    }

    /// The modules retained by this renderer.
    pub fn set(&self) -> Option<&RenderShaderSet> {
        self.set.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use RenderShaderVariant::*;
    use serde_json::{Value, json};
    use sk_render_shaders::{D3D12, IOS, IOS_SIMULATOR, MACOS, WGPU};

    fn fixture(edit: impl FnOnce(&mut Value)) -> Vec<u8> {
        let mut header = json!({
            "layout": RENDER_SHADER_LAYOUT_HASH, "hooks": HOOKS_VERSION, "compiler": "test",
            "source": "a".repeat(64), "blobs": [4],
            "modules": [{"variant": "macos", "entries": entries::METAL, "blob": 0}],
        });
        edit(&mut header);
        let header = header.to_string();
        let mut bytes = b"SKRS".to_vec();
        bytes.extend(1u32.to_le_bytes());
        bytes.extend((header.len() as u32).to_le_bytes());
        bytes.extend(header.as_bytes());
        bytes.extend(b"MTLB");
        bytes
    }

    #[test]
    fn rejects_other_hosts_and_malformed_sets() {
        let mut bytes = fixture(|_| {});
        assert!(RenderShaderSet::parse(bytes.clone()).is_ok());
        for n in 0..bytes.len() {
            assert!(RenderShaderSet::parse(bytes[..n].to_vec()).is_err());
        }
        bytes[4] = 2;
        assert!(
            RenderShaderSet::parse(bytes.clone())
                .unwrap_err()
                .to_string()
                .contains("version")
        );
        bytes[4] = 1;
        bytes.push(0);
        assert!(RenderShaderSet::parse(bytes).is_err());
        for (bad, expected) in [
            (fixture(|h| h["layout"] = json!("invalid")), "layout"),
            (fixture(|h| h["hooks"] = json!(2)), "hooks"),
            (
                fixture(|h| h["modules"][0]["entries"] = json!(["quad_fragment"])),
                "quad_vertex",
            ),
            (fixture(|h| h["modules"][0]["blob"] = json!(1)), "index"),
            (
                fixture(|h| {
                    let duplicate = h["modules"][0].clone();
                    h["modules"].as_array_mut().unwrap().push(duplicate);
                }),
                "duplicate",
            ),
            (fixture(|h| h["blobs"] = json!([usize::MAX])), "truncated"),
        ] {
            let reason = RenderShaderSet::parse(bad).unwrap_err().to_string();
            assert!(reason.contains(expected), "{reason}");
        }
    }

    #[test]
    fn metal_rejects_split_pipelines_before_replacing_the_active_set() {
        let mut bytes = fixture(|header| {
            let entries = header["modules"][0]["entries"].as_array_mut().unwrap();
            entries.retain(|name| name != "quad_fragment");
            header["modules"].as_array_mut().unwrap().push(json!({
                "variant": "macos", "entries": ["quad_fragment"], "blob": 1
            }));
            header["blobs"] = json!([4, 4]);
        });
        bytes.extend(b"MTLB");
        let error = RenderShaderSet::parse(bytes).unwrap_err();
        assert!(error.to_string().contains("quad_fragment"));
    }

    #[test]
    fn apple_libraries_cover_the_metal_stages_on_each_platform() {
        for (variant, bytes) in [(Macos, MACOS), (Ios, IOS), (Simulator, IOS_SIMULATOR)] {
            let set = RenderShaderSet::parse(bytes).unwrap();
            for entry in entries::METAL {
                let library = set.module(variant, entry).unwrap();
                let name = format!("{entry}\0");
                assert!(
                    library.windows(name.len()).any(|s| s == name.as_bytes()),
                    "{variant:?} library does not export {entry}"
                );
            }
        }
    }

    #[test]
    fn supports_both_device_paths() {
        let directx = RenderShaderSet::parse(D3D12).unwrap();
        let web = RenderShaderSet::parse(WGPU).unwrap();
        assert_eq!(directx.layout_hash(), web.layout_hash());
        assert_eq!(directx.hooks_version(), web.hooks_version());
        for variant in [Dxbc, Dxil] {
            for entry in crate::effect_id::FRAGMENTS {
                assert!(directx.module(variant, entry).unwrap().starts_with(b"DXBC"));
            }
            let (vs, ps) = directx.stages(variant, "quad").unwrap();
            assert!(vs.starts_with(b"DXBC") && ps.starts_with(b"DXBC"));
            assert_ne!(vs, ps);
        }
        for variant in [Storage, Webgl] {
            let code = web.module(variant, "quad_vertex").unwrap();
            assert_eq!(code, web.module(variant, "quad_fragment").unwrap());
            assert!(std::str::from_utf8(code).unwrap().contains("@fragment"));
        }
    }

    #[test]
    fn only_a_complete_set_for_this_host_can_be_installed_by_an_embedder() {
        let native = RenderShaderVariant::native();
        for (variant, bytes) in [
            (Dxil, D3D12),
            (Storage, WGPU),
            (Macos, MACOS),
            (Ios, IOS),
            (Simulator, IOS_SIMULATOR),
        ] {
            assert_eq!(RenderShaderSet::for_host(bytes).is_ok(), variant == native);
        }
    }

    #[test]
    fn live_sets_keep_old_frames_and_reject_incomplete_replacements() {
        if RenderShaderVariant::native() != Storage {
            assert!(
                RenderShaders::for_wgpu()
                    .set()
                    .unwrap()
                    .wgsl(true, "quad_fragment")
                    .is_some()
            );
            assert!(RenderShaders::current().set().is_none());
        }
        set_render_shaders(RenderShaderSet::parse(D3D12).unwrap()).unwrap();
        let mut old = RenderShaders::current();
        assert!(
            RenderShaders::for_d3d12()
                .set()
                .unwrap()
                .stages(Dxbc, "quad")
                .is_some()
        );
        assert!(
            RenderShaders::for_wgpu()
                .set()
                .unwrap()
                .wgsl(false, "quad_vertex")
                .is_some()
        );
        assert!(!old.changed());
        assert!(set_render_shaders(RenderShaderSet::parse(WGPU).unwrap()).is_err());
        assert!(reload_render_shaders(RenderShaderSet::parse(WGPU).unwrap()).is_err());
        assert!(!old.changed());
        reload_render_shaders(RenderShaderSet::parse(D3D12).unwrap()).unwrap();
        assert!(old.changed());
        assert!(old.set().unwrap().stages(Dxbc, "quad").is_some());
        let rejected = RenderShaders::current();
        assert!(!rejected.changed());
        let active = old.clone();
        old.skip_rejected(&rejected);
        assert!(!old.changed());
        assert!(std::ptr::eq(old.set().unwrap(), active.set().unwrap()));
        assert!(!std::ptr::eq(old.set().unwrap(), rejected.set().unwrap()));
        reload_render_shaders(RenderShaderSet::parse(D3D12).unwrap()).unwrap();
        old.skip_rejected(&rejected);
        assert!(old.changed());
    }
}
