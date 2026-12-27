//! An app's CSS effects and optional finalColor pass. The CSS registry
//! (`sk-effects`) reads the parameter schemas from the same [`AppEffects::manifest`] and numbers the
//! effects the same way: `effect_id::COUNT + index`, in manifest order.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context as _, bail};
use parking_lot::{Condvar, Mutex};

/// Names a directory of compiled app effects (`effects.json` and the shaders beside it).
/// A developer override: it wins over what the host installs with [`set_app_effects`].
pub const APP_EFFECTS_DIR_ENV: &str = "SK_EFFECTS_DIR";

/// App effect bundles contain portable WGSL and native fragment libraries for their target.
pub const APP_EFFECTS_SCHEMA: u32 = 18;

/// Older parameter schemas remain readable by the CSS registry.
pub fn supports_effects_schema(schema: u32) -> bool {
    matches!(schema, 14..=APP_EFFECTS_SCHEMA)
}

/// One file named by an app effect manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppEffectSource<T = String> {
    /// No file for this backend.
    Unlisted,
    /// The manifest refers to an absent file.
    Missing(String),
    /// A resolved shader.
    Present {
        /// The name in the manifest.
        file: String,
        /// WGSL text or native bytecode.
        data: T,
    },
}

/// A native fragment shader shared by the window and its pipeline workers.
pub type AppEffectBlob = AppEffectSource<Arc<[u8]>>;

impl<T> AppEffectSource<T> {
    /// The file name and its contents.
    pub fn get(&self, format: &str) -> anyhow::Result<(&str, &T)> {
        match self {
            Self::Unlisted => bail!("effects.json lists no {format} shader"),
            Self::Missing(file) => bail!("missing {format} shader {file}"),
            Self::Present { file, data } => Ok((file, data)),
        }
    }
}

/// One app effect as far as a renderer is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppEffect {
    /// The CSS function name.
    pub name: String,
    /// Decides the blend state and whether to break the pass for a snapshot.
    pub needs_backdrop: bool,
    /// The fragment stage binds a separate SkColors buffer.
    pub colors: bool,
    /// Whether it draws its element's painting.
    pub content: bool,
    /// Whether a second pipeline steps its history.
    pub history: bool,
    /// Direct3D shader model 6.0.
    pub dxil: AppEffectBlob,
    /// Direct3D shader model 5.1.
    pub dxbc: AppEffectBlob,
    /// The wgpu fragment module.
    pub wgsl: AppEffectSource,
    /// The Metal library for this platform.
    pub metallib: AppEffectBlob,
}

/// An app's effects and the parameter schemas used by the CSS registry.
#[derive(Debug)]
pub struct AppEffects {
    /// Where they came from, for messages.
    pub origin: String,
    /// The effects.json text.
    pub manifest: String,
    /// Optional output pass, independent of CSS effect IDs.
    pub final_color: Option<Arc<FinalColorShaders>>,
    effects: Vec<AppEffect>,
}

/// An app may supply only the two fixed output stages.
#[derive(Debug)]
pub struct FinalColorShaders {
    /// The portable module, also used without storage buffers.
    pub wgsl: Arc<str>,
    /// Vertex and fragment shaders for shader model 6.0.
    pub dxil: Option<[Arc<[u8]>; 2]>,
    /// Vertex and fragment shaders for shader model 5.1.
    pub dxbc: Option<[Arc<[u8]>; 2]>,
    /// Both stages for the target Apple platform.
    pub metallib: Option<Arc<[u8]>>,
}

/// A window's output pass for one frame.
#[derive(Clone, Debug)]
pub struct FinalColor {
    /// Shared across windows until the app reloads its shaders.
    pub shaders: Arc<FinalColorShaders>,
    /// Four app-defined float4 vectors.
    pub params: [f32; 16],
    /// Device pixels per logical pixel.
    pub scale_factor: f32,
    /// Seconds on the app's animation clock.
    pub time: f32,
}

impl FinalColor {
    /// The 96-byte OutputParams block shared by all three backends.
    pub fn uniforms(&self, width: u32, height: u32, hdr: bool) -> [f32; 24] {
        let mut block = [0.; 24];
        block[..5].copy_from_slice(&[
            width as f32,
            height as f32,
            self.scale_factor,
            f32::from_bits(u32::from(hdr)),
            self.time,
        ]);
        block[8..].copy_from_slice(&self.params);
        block
    }
}

#[derive(Default)]
pub(crate) struct WindowFinalColor {
    generation: Option<u64>,
    shaders: Option<Arc<FinalColorShaders>>,
    pub(crate) params: [f32; 16],
}

impl WindowFinalColor {
    pub(crate) fn frame(
        &mut self,
        scale_factor: f32,
        time: impl FnOnce() -> f32,
    ) -> Option<FinalColor> {
        let generation = app_effects_generation();
        if self.generation != Some(generation) {
            self.generation = Some(generation);
            self.shaders = app_effects().and_then(|app| app.final_color.clone());
        }
        Some(FinalColor {
            shaders: self.shaders.clone()?,
            params: self.params,
            scale_factor,
            time: time(),
        })
    }
}

#[derive(serde::Deserialize)]
struct RawManifest {
    schema: u32,
    target: Option<String>,
    effects: Vec<RawEffect>,
    #[serde(rename = "finalColor")]
    final_color: Option<RawFinalColor>,
}

#[derive(serde::Deserialize)]
struct RawFinalColor {
    #[serde(rename = "generatedSha256")]
    hashes: HashMap<String, String>,
}

impl RawFinalColor {
    fn load(
        mut self,
        target: &str,
        mut read: impl FnMut(&str) -> Result<Option<Arc<[u8]>>, String>,
    ) -> anyhow::Result<FinalColorShaders> {
        use crate::RenderShaderVariant::{Dxbc, Dxil};
        let mut file = |name: &str| -> anyhow::Result<Arc<[u8]>> {
            let data = read(name)
                .map_err(anyhow::Error::msg)?
                .with_context(|| format!("missing {name}"))?;
            anyhow::ensure!(
                self.hashes.remove(name) == Some(sha256_hex(&data)),
                "{name} does not match effects.json"
            );
            Ok(data)
        };
        let wgsl = file("render.wgsl")?;
        let text = std::str::from_utf8(&wgsl)?;
        anyhow::ensure!(
            text.contains("fn final_color_vertex(") && text.contains("fn final_color_fragment("),
            "render.wgsl needs both finalColor stages"
        );
        let mut shaders = FinalColorShaders {
            wgsl: Arc::from(text),
            dxil: None,
            dxbc: None,
            metallib: None,
        };
        match target {
            "windows" => {
                for (variant, ext, pair) in [
                    (Dxil, "dxil", &mut shaders.dxil),
                    (Dxbc, "dxbc", &mut shaders.dxbc),
                ] {
                    let vertex = file(&format!("render.vertex.{ext}"))?;
                    let fragment = file(&format!("render.fragment.{ext}"))?;
                    crate::render_shaders::check_d3d(&vertex, variant, "final_color_vertex")?;
                    crate::render_shaders::check_d3d(&fragment, variant, "final_color_fragment")?;
                    *pair = Some([vertex, fragment]);
                }
            }
            "macos" | "ios" | "simulator" => {
                let data = file("render.metallib")?;
                anyhow::ensure!(data.starts_with(b"MTLB"), "invalid render.metallib");
                shaders.metallib = Some(data);
            }
            "wgpu" => {}
            _ => bail!("unknown finalColor target {target}"),
        }
        anyhow::ensure!(self.hashes.is_empty(), "unexpected finalColor stages");
        Ok(shaders)
    }
}

#[derive(serde::Deserialize)]
struct RawParam {
    #[serde(default)]
    kind: String,
}

#[derive(serde::Deserialize)]
struct RawEffect {
    #[serde(default)]
    params: Vec<RawParam>,
    name: String,
    backdrop: bool,
    #[serde(default)]
    content: bool,
    #[serde(default)]
    history: bool,
    dxil: Option<String>,
    dxbc: Option<String>,
    wgsl: Option<String>,
    metallib: Option<String>,
    #[serde(default, rename = "generatedSha256")]
    hashes: HashMap<String, String>,
}

impl AppEffect {
    fn validate(&self, variant: crate::RenderShaderVariant) -> anyhow::Result<()> {
        use crate::RenderShaderVariant::*;
        let (file, text) = self.wgsl.get("WGSL")?;
        anyhow::ensure!(!text.trim().is_empty(), "empty WGSL module {file}");
        match variant {
            Dxil | Dxbc => {
                for (variant, (file, bytes)) in [
                    (Dxil, self.dxil.get("DXIL")?),
                    (Dxbc, self.dxbc.get("DXBC")?),
                ] {
                    crate::render_shaders::check_d3d(bytes, variant, "effect_fragment")
                        .with_context(|| format!("invalid fragment shader {file}"))?;
                }
            }
            Macos | Ios | Simulator => {
                let (file, bytes) = self.metallib.get("metallib")?;
                anyhow::ensure!(bytes.starts_with(b"MTLB"), "invalid Metal library {file}");
            }
            Storage => {}
        }
        Ok(())
    }
}

impl AppEffects {
    /// Resolves an in-memory manifest. A renderer may supply just the formats it uses.
    pub fn new(
        origin: impl Into<String>,
        manifest: impl Into<String>,
        files: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<Self, String> {
        let files: HashMap<_, _> = files.into_iter().collect();
        Self::load(origin.into(), manifest.into(), None, |name| {
            Ok(files.get(name).map(|data| Arc::from(data.as_slice())))
        })
    }

    fn load(
        origin: String,
        manifest: String,
        host: Option<crate::RenderShaderVariant>,
        mut read: impl FnMut(&str) -> Result<Option<Arc<[u8]>>, String>,
    ) -> Result<Self, String> {
        let raw: RawManifest = serde_json::from_str(&manifest)
            .map_err(|e| format!("{origin}: effects.json is not readable ({e})"))?;
        if raw.schema != APP_EFFECTS_SCHEMA {
            return Err(format!(
                "{origin}: effects.json uses schema {}. This host needs precompiled effects \
                 (schema {APP_EFFECTS_SCHEMA}). Rebuild the app with the matching version of `sk build`.",
                raw.schema
            ));
        }
        if let Some(variant) = host
            && (!raw.effects.is_empty() || raw.final_color.is_some())
        {
            use crate::RenderShaderVariant::*;
            let target = raw.target.as_deref().ok_or_else(|| {
                format!("{origin}: effects.json has no target. Rebuild the app with `sk build`.")
            })?;
            let compatible = match variant {
                Dxil | Dxbc => target == "windows",
                Macos => target == "macos",
                Ios => target == "ios",
                Simulator => target == "simulator",
                Storage => {
                    matches!(target, "wgpu" | "windows" | "macos" | "ios" | "simulator")
                }
            };
            if !compatible {
                return Err(format!(
                    "{origin}: effects are for {target}. Rebuild the app for this platform with `sk build`."
                ));
            }
        }
        let final_color = raw
            .final_color
            .map(|hook| {
                hook.load(raw.target.as_deref().unwrap_or_default(), &mut read)
                    .map(Arc::new)
                    .map_err(|error| {
                        format!("{origin}: finalColor: {error:#}. Rebuild the app with `sk build`.")
                    })
            })
            .transpose()?;
        let mut effects = Vec::with_capacity(raw.effects.len());
        for raw in raw.effects {
            let mut file = |name: Option<String>, format: &str| -> Result<AppEffectBlob, String> {
                let Some(file) = name else {
                    return Ok(AppEffectSource::Unlisted);
                };
                let Some(data) = read(&file)? else {
                    return Ok(AppEffectSource::Missing(file));
                };
                if host.is_some() || raw.hashes.contains_key(format) {
                    let actual = sha256_hex(&data);
                    if raw.hashes.get(format) != Some(&actual) {
                        return Err(format!(
                            "{origin}: {file} does not match effects.json. Rebuild the app with `sk build`."
                        ));
                    }
                }
                Ok(AppEffectSource::Present { file, data })
            };
            let wgsl = match file(raw.wgsl, "wgsl")? {
                AppEffectSource::Present { file, data } => {
                    let text = std::str::from_utf8(&data)
                        .map_err(|_|format!("{origin}: {file} is not valid WGSL text. Rebuild the app with `sk build`."))?;
                    AppEffectSource::Present {
                        file,
                        data: text.to_owned(),
                    }
                }
                AppEffectSource::Unlisted => AppEffectSource::Unlisted,
                AppEffectSource::Missing(name) => AppEffectSource::Missing(name),
            };
            let effect = AppEffect {
                dxil: file(raw.dxil, "dxil")?,
                dxbc: file(raw.dxbc, "dxbc")?,
                metallib: file(raw.metallib, "metallib")?,
                wgsl,
                needs_backdrop: raw.backdrop,
                colors: raw.params.iter().any(|p| p.kind == "colors"),
                content: raw.content,
                history: raw.history,
                name: raw.name,
            };
            if let Some(variant) = host {
                effect.validate(variant).map_err(|error| {
                    format!(
                        "{origin}: effect {}: {error:#}. Rebuild the app with `sk build`.",
                        effect.name
                    )
                })?;
            }
            effects.push(effect);
        }
        Ok(Self {
            origin,
            manifest,
            effects,
            final_color,
        })
    }

    /// Reads the effect entries in an app payload before the first window opens.
    pub fn from_payload(files: &[(&str, &[u8])]) -> Result<Option<Self>, String> {
        if files.is_empty() {
            return Ok(None);
        }
        let files: HashMap<_, _> = files.iter().copied().collect();
        let data = files.get("effects.json").ok_or(
            "The app has effect shaders without effects.json. Rebuild it with `sk build`.",
        )?;
        let manifest = std::str::from_utf8(data)
            .map_err(|_| "The app's effects.json is not UTF-8. Rebuild it with `sk build`.")?;
        Self::load(
            "the app's payload".into(),
            manifest.into(),
            Some(crate::RenderShaderVariant::native()),
            |name| Ok(files.get(name).copied().map(Arc::from)),
        )
        .map(Some)
    }

    /// Reads the manifest and its shader files from a development build.
    pub fn from_dir(dir: &std::path::Path) -> Result<Self, String> {
        let manifest_path = dir.join("effects.json");
        let manifest = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("{} could not be read ({e})", manifest_path.display()))?;
        Self::load(
            dir.display().to_string(),
            manifest,
            Some(crate::RenderShaderVariant::native()),
            |name| {
                if std::path::Path::new(name)
                    .file_name()
                    .and_then(|n| n.to_str())
                    != Some(name)
                {
                    return Err(format!(
                        "Invalid shader file name {name:?}. Rebuild the app with `sk build`."
                    ));
                }
                let path = dir.join(name);
                match std::fs::read(&path) {
                    Ok(bytes) => Ok(Some(bytes.into())),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(format!("{} could not be read ({e})", path.display())),
                }
            },
        )
    }

    /// In manifest order: effect id `effect_id::COUNT + index`.
    pub fn effects(&self) -> &[AppEffect] {
        &self.effects
    }

    /// Attach the manifest's default colour lists to a renderer test quad.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_default_colors(
        &self,
        index: usize,
        scene: &mut crate::Scene,
        quad: &mut crate::EffectQuad,
    ) -> anyhow::Result<()> {
        if !self.effects[index].colors {
            return Ok(());
        }
        #[derive(serde::Deserialize)]
        struct List {
            slot: usize,
            capacity: usize,
            stops: Vec<[f32; 4]>,
        }
        let manifest: serde_json::Value = serde_json::from_str(&self.manifest)?;
        let mut colors = Vec::new();
        for param in manifest["effects"][index]["params"].as_array().unwrap() {
            if param["kind"] == "colors" {
                let list: List = serde_json::from_value(param.clone())?;
                let end = colors.len() + list.capacity;
                quad.params[list.slot] = list.stops.len() as f32;
                colors.extend(list.stops);
                colors.resize(end, [0.; 4]);
            }
        }
        scene.set_effect_colors(quad, &colors);
        Ok(())
    }
}

struct Installed {
    read: bool,
    effects: Option<Arc<AppEffects>>,
}

static INSTALLED: Mutex<Installed> = Mutex::new(Installed {
    read: false,
    effects: None,
});
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn app_effects_dir() -> Option<std::path::PathBuf> {
    std::env::var_os(APP_EFFECTS_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(std::path::PathBuf::from)
}

/// Hands the renderers and the CSS registry the app's effects (from its payload). Call it before
/// the first window; false when [`APP_EFFECTS_DIR_ENV`] is set, which wins, or when the effects were
/// already read.
pub fn set_app_effects(effects: AppEffects) -> bool {
    if app_effects_dir().is_some() {
        return false;
    }
    let mut installed = INSTALLED.lock();
    if installed.read {
        return false;
    }
    installed.read = true;
    installed.effects = Some(Arc::new(effects));
    true
}

/// Replaces the app's effects in a running app (a dev rebuild). Every renderer rebuilds the changed
/// pipelines from its next frame on, on a background thread, and the CSS registry renumbers on its
/// next read.
pub fn reload_app_effects(effects: AppEffects) {
    let mut installed = INSTALLED.lock();
    installed.read = true;
    installed.effects = Some(Arc::new(effects));
    GENERATION.fetch_add(1, Ordering::Release);
}

/// Moves on every [`reload_app_effects`]; a renderer compares it once per frame.
pub fn app_effects_generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// The app's effects: the last reload, else `$SK_EFFECTS_DIR` when set, else what the host
/// installed, else none.
pub fn app_effects() -> Option<Arc<AppEffects>> {
    let mut installed = INSTALLED.lock();
    if !installed.read {
        installed.read = true;
        installed.effects = app_effects_dir().and_then(|dir| {
            AppEffects::from_dir(&dir)
                .map_err(|error| {
                    let message = format!(
                        "{APP_EFFECTS_DIR_ENV} is set to `{}` but {error} — the app's CSS effects and finalColor are unavailable",
                        dir.display()
                    );
                    log::warn!("{message}");
                    eprintln!("skathi: {message}");
                })
                .ok()
                .map(Arc::new)
        });
    }
    installed.effects.clone()
}

/// Which app effects the renderers build ahead of the frame that first draws them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AppEffectsPrewarm {
    /// Each is built in the first frame that draws it.
    #[default]
    Off,
    /// Build every app effect pipeline in advance.
    All,
    /// These, by name; the rest as with [`Self::Off`].
    Only(Vec<String>),
}

impl AppEffectsPrewarm {
    fn includes(&self, name: &str) -> bool {
        match self {
            AppEffectsPrewarm::Off => false,
            AppEffectsPrewarm::All => true,
            AppEffectsPrewarm::Only(names) => names.iter().any(|n| n == name),
        }
    }
}

static PREWARM: Mutex<AppEffectsPrewarm> = Mutex::new(AppEffectsPrewarm::Off);

/// Sets which app effects are built off the frame path; call it before the first window.
pub fn set_app_effects_prewarm(prewarm: AppEffectsPrewarm) {
    *PREWARM.lock() = match prewarm {
        AppEffectsPrewarm::Only(names) if names.is_empty() => AppEffectsPrewarm::Off,
        prewarm => prewarm,
    };
}

/// Whether any effect is built off the frame path. A renderer whose built-in effects are compiled
/// on first use builds them ahead too when this is set.
pub fn app_effects_prewarm_enabled() -> bool {
    *PREWARM.lock() != AppEffectsPrewarm::Off
}

/// Whether app effect `name` is built off the frame path.
pub fn app_effect_prewarmed(name: &str) -> bool {
    PREWARM.lock().includes(name)
}

/// [`app_effects`], without settling them before the host had its chance to [`set_app_effects`].
fn app_effects_if_settled() -> Option<Arc<AppEffects>> {
    let settled = INSTALLED.lock().read || app_effects_dir().is_some();
    settled.then(app_effects).flatten()
}

/// A renderer's pipelines for the app's effects, `effect_id::COUNT + index`. [`Self::sync`]
/// rebuilds changed effects, keeping a fallback only for the same colour-list binding.
pub struct AppEffectPipelines<P> {
    generation: Option<u64>,
    slots: Vec<AppEffectSlot<P>>,
    pending: usize,
}

struct AppEffectSlot<P> {
    effect: AppEffect,
    pipeline: Option<P>,
    needs_build: bool,
}

impl<P> Default for AppEffectPipelines<P> {
    fn default() -> Self {
        Self {
            generation: None,
            slots: Vec::new(),
            pending: 0,
        }
    }
}

impl<P> AppEffectPipelines<P> {
    fn refresh(&mut self) -> bool {
        let generation = app_effects_generation();
        if self.generation == Some(generation) {
            return false;
        }
        self.generation = Some(generation);
        let app = app_effects();
        let effects = app.as_deref().map(AppEffects::effects).unwrap_or_default();
        let mut previous = std::mem::take(&mut self.slots);
        self.pending = 0;
        for effect in effects {
            let old = previous
                .iter()
                .position(|slot| slot.effect.name == effect.name)
                .map(|index| previous.swap_remove(index));
            let slot = match old {
                Some(old) if old.effect == *effect => old,
                old => AppEffectSlot {
                    effect: effect.clone(),
                    pipeline: old
                        .filter(|old| old.effect.colors == effect.colors)
                        .and_then(|old| old.pipeline),
                    needs_build: true,
                },
            };
            self.pending += usize::from(slot.needs_build);
            self.slots.push(slot);
        }
        true
    }

    fn build_at(
        &mut self,
        index: usize,
        build: impl FnOnce(&AppEffect) -> anyhow::Result<P>,
    ) -> bool {
        let Some(slot) = self.slots.get_mut(index) else {
            return false;
        };
        if !std::mem::take(&mut slot.needs_build) {
            return false;
        }
        self.pending -= 1;
        match build(&slot.effect) {
            Ok(pipeline) => slot.pipeline = Some(pipeline),
            Err(error) => {
                let name = &slot.effect.name;
                let message = if slot.pipeline.is_some() {
                    format!(
                        "`--shading: {name}(…)` keeps its previous shader — the new one is unusable: {error:#}"
                    )
                } else {
                    format!("`--shading: {name}(…)` is unavailable — {error:#}")
                };
                advisory(self.generation.unwrap(), message);
            }
        }
        true
    }

    /// Builds all pending effects, returning whether the manifest or its pipelines changed.
    pub fn sync(&mut self, mut build: impl FnMut(&AppEffect) -> anyhow::Result<P>) -> bool {
        let changed = self.refresh();
        if self.pending == 0 {
            return changed;
        }
        for index in 0..self.slots.len() {
            self.build_at(index, &mut build);
        }
        true
    }

    /// Resolves only the requested manifest slot, taking its warm pipeline when available.
    /// Returns whether the manifest or the slot changed.
    pub fn sync_warmed_at(
        &mut self,
        index: usize,
        warmup: &AppEffectWarmup<P>,
        build: impl FnOnce(&AppEffect) -> anyhow::Result<P>,
    ) -> bool {
        let changed = self.refresh();
        self.build_at(index, |effect| {
            warmup.take(effect).unwrap_or_else(|| build(effect))
        }) || changed
    }

    /// [`Self::sync`], taking what `warmup` built and building the rest here.
    pub fn sync_warmed(
        &mut self,
        warmup: &AppEffectWarmup<P>,
        mut build: impl FnMut(&AppEffect) -> anyhow::Result<P>,
    ) -> bool {
        self.sync(|effect| warmup.take(effect).unwrap_or_else(|| build(effect)))
    }

    /// The pipeline of app effect `index`; None for a hole or past the end.
    pub fn get(&self, index: usize) -> Option<&P> {
        self.slots.get(index)?.pipeline.as_ref()
    }

    /// [`Self::get`], mutably.
    pub fn get_mut(&mut self, index: usize) -> Option<&mut P> {
        self.slots.get_mut(index)?.pipeline.as_mut()
    }

    /// Every pipeline built, holes skipped.
    pub fn pipelines(&self) -> impl Iterator<Item = &P> {
        self.slots.iter().filter_map(|slot| slot.pipeline.as_ref())
    }
}

/// A renderer's app effects built on a background thread ahead of the frame that first draws
/// them; [`AppEffectPipelines::sync_warmed`] takes them. That frame builds an effect the thread
/// has not started yet itself, and waits for one the thread is building.
pub struct AppEffectWarmup<P> {
    shared: Arc<WarmShared<P>>,
    started: Option<u64>,
}

struct WarmShared<P> {
    state: Mutex<WarmState<P>>,
    finished: Condvar,
}

struct WarmState<P> {
    /// Moves on every start; a thread of an earlier one stops.
    job: u64,
    entries: Vec<WarmEntry<P>>,
}

struct WarmEntry<P> {
    effect: AppEffect,
    slot: WarmSlot<P>,
}

enum WarmSlot<P> {
    Queued,
    Building,
    Built(anyhow::Result<P>),
    Taken,
}

impl<P> Default for AppEffectWarmup<P> {
    fn default() -> Self {
        Self {
            shared: Arc::new(WarmShared {
                state: Mutex::new(WarmState {
                    job: 0,
                    entries: Vec::new(),
                }),
                finished: Condvar::new(),
            }),
            started: None,
        }
    }
}

impl<P: Send + 'static> AppEffectWarmup<P> {
    /// Builds the app's effects that `pipelines` has not synced yet, with `build` on a thread
    /// named `thread`. Once per reload: a later call before the next one does nothing.
    pub fn start(
        &mut self,
        thread: &str,
        pipelines: &AppEffectPipelines<P>,
        mut build: impl FnMut(&AppEffect) -> anyhow::Result<P> + Send + 'static,
    ) {
        let generation = app_effects_generation();
        if self.started == Some(generation) {
            return;
        }
        let prewarm = PREWARM.lock().clone();
        if prewarm == AppEffectsPrewarm::Off {
            return;
        }
        let Some(app) = app_effects_if_settled() else {
            return;
        };
        self.started = Some(generation);
        if let AppEffectsPrewarm::Only(names) = &prewarm {
            for name in names {
                let known = crate::effect_id::NAMES.contains(&name.as_str())
                    || app.effects().iter().any(|effect| effect.name == *name);
                if !known {
                    advisory(
                        generation,
                        format!(
                            "sk.config.json \"effects.prewarm\" names `{name}`, which is not one of \
                             the app's `--shading` effects — it is ignored; use the name its \
                             [SkEffect(\"…\")] declares"
                        ),
                    );
                }
            }
        }
        let job = {
            let mut state = self.shared.state.lock();
            let mut previous = std::mem::take(&mut state.entries);
            state.entries = app
                .effects()
                .iter()
                .filter(|effect| prewarm.includes(&effect.name))
                .filter(|effect| {
                    !pipelines
                        .slots
                        .iter()
                        .any(|slot| !slot.needs_build && slot.effect == **effect)
                })
                .map(|effect| {
                    previous
                        .iter()
                        .position(|entry| {
                            entry.effect == *effect && !matches!(entry.slot, WarmSlot::Taken)
                        })
                        .map(|i| previous.swap_remove(i))
                        .unwrap_or_else(|| WarmEntry {
                            effect: effect.clone(),
                            slot: WarmSlot::Queued,
                        })
                })
                .collect();
            state.job += 1;
            state.job
        };
        self.shared.finished.notify_all();
        if !self
            .shared
            .state
            .lock()
            .entries
            .iter()
            .any(|entry| matches!(entry.slot, WarmSlot::Queued))
        {
            return;
        }
        let shared = Arc::downgrade(&self.shared);
        let spawned = std::thread::Builder::new()
            .name(thread.into())
            .spawn(move || {
                // Ends with the renderer, or when a reload started another job.
                while let Some(shared) = shared.upgrade() {
                    let effect = {
                        let mut state = shared.state.lock();
                        if state.job != job {
                            return;
                        }
                        let Some(entry) = state
                            .entries
                            .iter_mut()
                            .find(|entry| matches!(entry.slot, WarmSlot::Queued))
                        else {
                            return;
                        };
                        entry.slot = WarmSlot::Building;
                        entry.effect.clone()
                    };
                    // A frame may be waiting for this one.
                    let built =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(&effect)))
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("building it panicked")));
                    let mut state = shared.state.lock();
                    if let Some(entry) = state.entries.iter_mut().find(|entry| {
                        entry.effect == effect && matches!(entry.slot, WarmSlot::Building)
                    }) {
                        entry.slot = WarmSlot::Built(built);
                    }
                    drop(state);
                    shared.finished.notify_all();
                }
            });
        if let Err(error) = spawned {
            log::debug!("app effects are built on their first frame: {error}");
            self.shared
                .state
                .lock()
                .entries
                .retain(|entry| !matches!(entry.slot, WarmSlot::Queued));
        }
    }
}

impl<P> AppEffectWarmup<P> {
    /// What the thread built for `effect`, waiting while it builds it; None when it has not
    /// started on it (and now will not) or has no such effect.
    fn take(&self, effect: &AppEffect) -> Option<anyhow::Result<P>> {
        let mut state = self.shared.state.lock();
        loop {
            let entry = state
                .entries
                .iter_mut()
                .find(|entry| entry.effect == *effect)?;
            match std::mem::replace(&mut entry.slot, WarmSlot::Taken) {
                WarmSlot::Building => {
                    entry.slot = WarmSlot::Building;
                    self.shared.finished.wait(&mut state);
                }
                WarmSlot::Built(built) => return Some(built),
                WarmSlot::Queued | WarmSlot::Taken => return None,
            }
        }
    }

    /// Whether the thread has nothing left to build.
    pub fn is_idle(&self) -> bool {
        self.shared
            .state
            .lock()
            .entries
            .iter()
            .all(|entry| !matches!(entry.slot, WarmSlot::Queued | WarmSlot::Building))
    }
}

/// Once per message per reload: every window's renderer meets the same failure.
fn advisory(generation: u64, message: String) {
    static SEEN: Mutex<(u64, Vec<String>)> = Mutex::new((0, Vec::new()));
    let mut seen = SEEN.lock();
    if seen.0 != generation {
        *seen = (generation, Vec::new());
    }
    if seen.1.contains(&message) {
        return;
    }
    log::warn!("{message}");
    eprintln!("skathi: {message}");
    seen.1.push(message);
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest as _, Sha256};
    use std::fmt::Write as _;
    Sha256::digest(data)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    static RELOAD: Mutex<()> = Mutex::new(());

    fn test_final_color_shaders() -> Arc<FinalColorShaders> {
        Arc::new(FinalColorShaders {
            wgsl: "".into(),
            dxil: None,
            dxbc: None,
            metallib: None,
        })
    }

    #[gpui::test]
    fn final_color_includes_focus_listener_updates_in_the_same_frame(
        cx: &mut crate::TestAppContext,
    ) {
        let _reload = RELOAD.lock();
        let previous = app_effects();
        reload_app_effects(AppEffects {
            origin: "test".into(),
            manifest: String::new(),
            effects: Vec::new(),
            final_color: Some(test_final_color_shaders()),
        });
        let params = cx.add_empty_window().update(|window, cx| {
            let (_subscription, activate) = window.new_focus_listener(Box::new(|_, window, _| {
                window.set_final_color_params([0.75; 16]);
                true
            }));
            activate();
            window.set_assume_active(true);
            window.draw(cx).clear(cx);
            window
                .rendered_frame
                .scene
                .final_color
                .as_ref()
                .unwrap()
                .params
        });
        INSTALLED.lock().effects = previous;
        GENERATION.fetch_add(1, Ordering::Release);
        assert_eq!(params, [0.75; 16]);
    }

    #[test]
    fn final_color_uniforms_match_the_reflected_shader_layout() {
        let hook = FinalColor {
            shaders: test_final_color_shaders(),
            scale_factor: 1.5,
            time: 12.25,
            params: std::array::from_fn(|i| i as f32 + 0.5),
        };
        let block = hook.uniforms(640, 480, true);
        assert_eq!(std::mem::size_of_val(&block), 96);
        assert_eq!(&block[..3], &[640., 480., 1.5]);
        assert_eq!(block[3].to_bits(), 1);
        assert_eq!(hook.uniforms(0, 0, false)[3].to_bits(), 0);
        assert_eq!(&block[4..8], &[12.25, 0., 0., 0.]);
        assert_eq!(block[8..], hook.params);
    }

    #[test]
    fn final_color_validates_the_target_stages_and_hashes_without_css_effects() {
        use crate::RenderShaderVariant::{Dxil, Storage};
        let wgsl = b"@vertex fn final_color_vertex() {} @fragment fn final_color_fragment() {}";
        let load = |variant, text: &[u8], bytes: &[u8], extra: bool| {
            let mut hashes = serde_json::json!({"render.wgsl":sha256_hex(text)});
            if extra {
                hashes["quad_fragment"] = "unused".into();
            }
            let manifest = serde_json::json!({
                "schema": APP_EFFECTS_SCHEMA, "effects": [], "target": "wgpu",
                "finalColor":{"generatedSha256":hashes}
            });
            AppEffects::load(
                "fixture".into(),
                manifest.to_string(),
                Some(variant),
                |name| {
                    assert_eq!(name, "render.wgsl");
                    Ok(Some(Arc::from(bytes)))
                },
            )
        };
        let app = load(Storage, wgsl, wgsl, false).unwrap();
        assert_eq!(app.final_color.unwrap().wgsl.as_bytes(), wgsl);
        for error in [
            load(Dxil, wgsl, wgsl, false),
            load(Storage, wgsl, b"stale", false),
            load(Storage, b"no stages", b"no stages", false),
            load(Storage, wgsl, wgsl, true),
        ] {
            assert!(error.unwrap_err().contains("sk build"));
        }
    }

    #[test]
    fn old_source_bundles_explain_how_to_rebuild() {
        assert!(AppEffects::from_payload(&[]).unwrap().is_none());
        for schema in 14..APP_EFFECTS_SCHEMA {
            let manifest = serde_json::json!({"schema": schema, "effects": [
                {"name":"fog", "backdrop":true, "hlsl":"fog.hlsl", "metal":"fog.metal", "wgsl":"fog.wgsl"}
            ]}).to_string();
            let error =
                AppEffects::from_payload(&[("effects.json", manifest.as_bytes())]).unwrap_err();
            assert!(
                error.contains("sk build") && error.contains("precompiled"),
                "{error}"
            );
        }
        let error = AppEffects::from_payload(&[("effects.json", &[0xff])]).unwrap_err();
        assert!(error.contains("UTF-8") && error.contains("sk build"));
    }

    #[test]
    fn development_and_payload_load_the_same_fragment_bytes_and_reject_stale_files() {
        use crate::{RenderShaderSet, RenderShaderVariant::*};
        let set = RenderShaderSet::parse(sk_render_shaders::D3D12).unwrap();
        let metal = RenderShaderSet::parse(sk_render_shaders::MACOS).unwrap();
        let target = match crate::RenderShaderVariant::native() {
            Dxil | Dxbc => "windows",
            Macos => "macos",
            Ios => "ios",
            Simulator => "simulator",
            Storage => "wgpu",
        };
        let files = [
            (
                "dxil",
                "fog.dxil",
                set.module(Dxil, "noise_fragment").unwrap(),
            ),
            (
                "dxbc",
                "fog.dxbc",
                set.module(Dxbc, "noise_fragment").unwrap(),
            ),
            (
                "metallib",
                "fog.metallib",
                metal.module(Macos, "noise_fragment").unwrap(),
            ),
            (
                "wgsl",
                "fog.wgsl",
                b"@fragment fn effect_fragment() {}".as_slice(),
            ),
        ];
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&dir).unwrap();
        let mut effect = serde_json::json!({"name":"fog","backdrop":true,"generatedSha256":{}});
        let mut payload = vec![];
        for (format, file, bytes) in files {
            effect[format] = file.into();
            effect["generatedSha256"][format] = sha256_hex(bytes).into();
            payload.push((file, bytes));
            std::fs::write(dir.join(file), bytes).unwrap();
        }
        let manifest =
            serde_json::json!({"schema":APP_EFFECTS_SCHEMA,"target":target,"effects":[effect]})
                .to_string();
        payload.push(("effects.json", manifest.as_bytes()));
        std::fs::write(dir.join("effects.json"), &manifest).unwrap();
        let app = AppEffects::from_payload(&payload).unwrap().unwrap();
        let dev = AppEffects::from_dir(&dir).unwrap();
        assert_eq!(dev.effects(), app.effects());
        let fog = &app.effects()[0];
        assert_eq!(fog.dxil.get("DXIL").unwrap().1.as_ref(), files[0].2);
        assert_eq!(fog.dxbc.get("DXBC").unwrap().1.as_ref(), files[1].2);
        assert_eq!(fog.metallib.get("metallib").unwrap().1.as_ref(), files[2].2);
        assert!(fog.validate(Dxil).is_ok() && fog.validate(Macos).is_ok());
        let mut swapped = fog.clone();
        std::mem::swap(&mut swapped.dxil, &mut swapped.dxbc);
        assert!(swapped.validate(Dxil).is_err());
        std::fs::write(dir.join("fog.wgsl"), b"stale").unwrap();
        assert!(AppEffects::from_dir(&dir).unwrap_err().contains("fog.wgsl"));
        std::fs::remove_dir_all(dir).unwrap();
        payload[0].1 = b"stale";
        assert!(
            AppEffects::from_payload(&payload)
                .unwrap_err()
                .contains("fog.dxil")
        );
        assert!(
            AppEffects::from_payload(&payload[4..])
                .unwrap_err()
                .contains("WGSL")
        );
    }

    #[test]
    fn default_color_lists_set_counts_and_reserve_each_capacity() {
        let app = AppEffects::new(
            "test",
            r#"{"schema":18,"effects":[{"name":"gradient","backdrop":false,"params":[
                {"kind":"colors","slot":2,"capacity":3,"stops":[[1,0,0,1]]},
                {"kind":"colors","slot":5,"capacity":2,"stops":[[0,1,0,1],[0,0,1,1]]}
            ]}]}"#,
            [],
        )
        .unwrap();
        let mut scene = crate::Scene::default();
        let mut quad = crate::EffectQuad::default();
        app.set_default_colors(0, &mut scene, &mut quad).unwrap();
        assert!(quad.has_colors());
        assert_eq!((quad.params[2], quad.params[5]), (1., 2.));
        assert_eq!(
            scene.effect_colors,
            [
                [1., 0., 0., 1.],
                [0.; 4],
                [0.; 4],
                [0., 1., 0., 1.],
                [0., 0., 1., 1.]
            ]
        );
    }

    #[test]
    fn failed_reload_keeps_only_a_matching_color_binding() {
        let _reload = RELOAD.lock();
        let install = |colors: bool, source: &str| {
            let mut effect = serde_json::json!({
                "name": "gradient", "backdrop": false, "wgsl": "gradient.wgsl"
            });
            if colors {
                effect["params"] = serde_json::json!([{"kind": "colors"}]);
            }
            let app = AppEffects::new(
                "test",
                serde_json::json!({"schema": 18, "effects": [effect]}).to_string(),
                [("gradient.wgsl".into(), source.into())],
            )
            .unwrap();
            reload_app_effects(app);
        };
        let mut pipelines = AppEffectPipelines::default();
        for colors in [false, true] {
            install(colors, "valid");
            pipelines.sync(|effect| Ok(effect.colors));
            install(colors, "invalid");
            pipelines.sync(|_| bail!("invalid shader"));
            assert_eq!(pipelines.get(0), Some(&colors));
            install(!colors, "invalid");
            pipelines.sync(|_| bail!("invalid shader"));
            assert_eq!(pipelines.get(0), None);
        }
    }

    #[test]
    fn the_manifest_resolves_each_effect_to_its_shader_per_target() -> Result<(), String> {
        let app = AppEffects::new(
            "test",
            r#"{"schema": 18, "kind": "user", "effects": [
                {"name": "ripple", "backdrop": true, "dxil": "ripple.dxil", "wgsl": "ripple.wgsl"},
                {"name": "plain", "backdrop": false, "dxbc": "plain.dxbc"}
            ]}"#,
            [("ripple.wgsl".to_string(), b"// ripple".to_vec())],
        )?;
        let [ripple, plain] = app.effects() else {
            return Err(format!("{:?}", app.effects()));
        };
        assert!(ripple.needs_backdrop && !plain.needs_backdrop);
        assert_eq!(
            ripple.wgsl,
            AppEffectSource::Present {
                file: "ripple.wgsl".into(),
                data: "// ripple".into()
            }
        );
        assert_eq!(ripple.dxil, AppEffectBlob::Missing("ripple.dxil".into()));
        assert_eq!(plain.wgsl, AppEffectSource::Unlisted);
        Ok(())
    }

    #[test]
    fn prewarm_builds_off_the_frame_what_it_selects_and_a_reload_only_what_changed()
    -> Result<(), String> {
        let _reload = RELOAD.lock();
        let install = |ripple: &str, plain: &str| -> Result<(), String> {
            reload_app_effects(AppEffects::new(
                "test",
                r#"{"schema": 18, "effects": [
                    {"name": "ripple", "backdrop": true, "wgsl": "ripple.wgsl"},
                    {"name": "plain", "backdrop": false, "wgsl": "plain.wgsl"}
                ]}"#,
                [
                    ("ripple.wgsl".to_string(), ripple.as_bytes().to_vec()),
                    ("plain.wgsl".to_string(), plain.as_bytes().to_vec()),
                ],
            )?);
            Ok(())
        };
        let source = |effect: &AppEffect| Ok(effect.wgsl.get("WGSL")?.1.to_string());
        let mut pipelines = AppEffectPipelines::<String>::default();
        let mut warmup = AppEffectWarmup::default();
        let only_plain = AppEffectsPrewarm::Only(vec!["plain".into()]);
        for (prewarm, ripple, plain, warmed, on_frame) in [
            (
                AppEffectsPrewarm::Off,
                "// one",
                "// one",
                vec![],
                vec!["plain", "ripple"],
            ),
            (
                AppEffectsPrewarm::All,
                "// two",
                "// one",
                vec!["ripple"],
                vec![],
            ),
            (
                only_plain,
                "// three",
                "// three",
                vec!["plain"],
                vec!["ripple"],
            ),
        ] {
            set_app_effects_prewarm(prewarm);
            install(ripple, plain)?;
            let built = Arc::new(Mutex::new(Vec::new()));
            let off_frame = built.clone();
            warmup.start("test-warmup", &pipelines, move |effect| {
                off_frame.lock().push(effect.name.clone());
                source(effect)
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !warmup.is_idle() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the warmup did not finish"
                );
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let mut built_on_frame = Vec::new();
            assert!(pipelines.sync_warmed_at(1, &warmup, |effect| {
                built_on_frame.push(effect.name.clone());
                source(effect)
            }));
            assert_eq!(
                built_on_frame.len(),
                usize::from(on_frame.contains(&"plain"))
            );
            assert!(!pipelines.sync_warmed_at(1, &warmup, |_| panic!("built twice")));
            pipelines.sync_warmed_at(0, &warmup, |effect| {
                built_on_frame.push(effect.name.clone());
                source(effect)
            });
            assert_eq!(*built.lock(), warmed);
            assert_eq!(built_on_frame, on_frame);
            assert_eq!(pipelines.get(0).map(String::as_str), Some(ripple));
            assert_eq!(pipelines.get(1).map(String::as_str), Some(plain));
        }
        set_app_effects_prewarm(AppEffectsPrewarm::Off);
        Ok(())
    }
}
