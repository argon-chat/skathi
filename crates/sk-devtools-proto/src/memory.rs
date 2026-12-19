use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacReport {
    pub breakdown: MacBreakdown,
    pub process: Option<MacProcess>,
    pub address_space: MacAddress,
    pub heaps: MacHeaps,
    pub rust_heap: RustHeap,
    pub mimalloc: Option<Mimalloc>,
    pub jsc: Jsc,
    pub gpu: Vec<MacGpu>,
    pub renderer: Renderer,
    pub images: Images,
    pub tree: Tree,
    pub side: BTreeMap<String, u64>,
    pub stickers: Option<Stickers>,
    pub http_cache: Option<crate::network::Cache>,
    pub stylesheet_compiles: Stylesheets,
    pub explained: MacExplained,
    pub collect_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc: Option<MacGc>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacAddress {
    #[serde(rename = "virtualMB")]
    pub virtual_mb: f64,
    #[serde(rename = "residentMB")]
    pub resident_mb: f64,
    pub regions: f64,
    pub modules: f64,
    pub threads: f64,
    pub image_modules: Vec<MacModule>,
    pub stacks: Vec<MacStack>,
    #[serde(rename = "footprintByCategoryMB")]
    pub footprint_by_category_mb: Footprint,
    pub by_tag: Vec<Tag>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub largest_unattributed: Option<Vec<Region>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacProcess {
    #[serde(rename = "footprintMB")]
    pub footprint_mb: f64,
    #[serde(rename = "footprintPeakMB")]
    pub footprint_peak_mb: Option<f64>,
    #[serde(rename = "residentMB")]
    pub resident_mb: f64,
    #[serde(rename = "residentPeakMB")]
    pub resident_peak_mb: f64,
    #[serde(rename = "virtualMB")]
    pub virtual_mb: f64,
    #[serde(rename = "internalMB")]
    pub internal_mb: f64,
    #[serde(rename = "externalMB")]
    pub external_mb: f64,
    #[serde(rename = "compressedMB")]
    pub compressed_mb: f64,
    #[serde(rename = "reusableMB")]
    pub reusable_mb: f64,
    #[serde(rename = "purgeableVolatileMB")]
    pub purgeable_volatile_mb: f64,
    #[serde(rename = "graphicsFootprintMB")]
    pub graphics_footprint_mb: f64,
    #[serde(rename = "graphicsNoFootprintMB")]
    pub graphics_no_footprint_mb: f64,
    pub page_size: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacHeaps {
    pub malloc_zones: Zones,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Zones {
    #[serde(rename = "inUseMB")]
    pub in_use_mb: f64,
    #[serde(rename = "allocatedMB")]
    pub allocated_mb: f64,
    #[serde(rename = "maxInUseMB")]
    pub max_in_use_mb: f64,
    pub blocks: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacModule {
    pub module: String,
    #[serde(rename = "footprintMB")]
    pub footprint_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacStack {
    pub threads: String,
    pub committed_bytes: f64,
    pub reserved_bytes: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Footprint {
    pub images: f64,
    pub mapped: f64,
    pub jsc: f64,
    pub rust: f64,
    pub graphics: f64,
    pub other: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub tag: f64,
    pub name: String,
    #[serde(rename = "footprintMB")]
    pub footprint_mb: f64,
    #[serde(rename = "residentMB")]
    pub resident_mb: f64,
    #[serde(rename = "virtualMB")]
    pub virtual_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacGpu {
    pub adapter: String,
    #[serde(rename = "graphicsFootprintMB")]
    pub graphics_footprint_mb: f64,
    #[serde(rename = "mappedMB")]
    pub mapped_mb: f64,
    pub mimalloc_tag: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacExplained {
    #[serde(rename = "footprintMB")]
    pub footprint_mb: f64,
    #[serde(rename = "mallocZonesMB")]
    pub malloc_zones_mb: f64,
    #[serde(rename = "mimallocMB")]
    pub mimalloc_mb: f64,
    #[serde(rename = "jscRegionsMB")]
    pub jsc_regions_mb: f64,
    #[serde(rename = "graphicsMB")]
    pub graphics_mb: f64,
    #[serde(rename = "sumMB")]
    pub sum_mb: f64,
    #[serde(rename = "unexplainedMB")]
    pub unexplained_mb: f64,
    #[serde(rename = "gpuProcessMB")]
    pub gpu_process_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacGc {
    pub ms: f64,
    pub before: MacBefore,
    pub freed_private_bytes: f64,
    pub freed_jsc_heap_bytes: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacBefore {
    pub process: Option<MacProcess>,
    pub jsc: Jsc,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsReport {
    pub breakdown: Breakdown,
    pub process: Option<WindowsProcess>,
    pub address_space: WindowsAddress,
    pub heaps: WindowsHeaps,
    pub rust_heap: RustHeap,
    pub mimalloc: Option<Mimalloc>,
    pub jsc: Jsc,
    pub gpu: Vec<WindowsGpu>,
    pub renderer: Renderer,
    pub images: Images,
    pub tree: Tree,
    pub side: BTreeMap<String, u64>,
    pub stickers: Option<Stickers>,
    pub http_cache: Option<crate::network::Cache>,
    pub stylesheet_compiles: Stylesheets,
    pub explained: WindowsExplained,
    pub collect_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc: Option<WindowsGc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webgpu_native: Option<WebGpuNative>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webgpu_presentation: Option<Presentation>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsAddress {
    #[serde(rename = "privateCommittedMB")]
    pub private_committed_mb: f64,
    #[serde(rename = "privateExecutableMB")]
    pub private_executable_mb: f64,
    #[serde(rename = "mappedCommittedMB")]
    pub mapped_committed_mb: f64,
    #[serde(rename = "imageCommittedMB")]
    pub image_committed_mb: f64,
    #[serde(rename = "reservedMB")]
    pub reserved_mb: f64,
    pub regions: f64,
    pub modules: f64,
    pub threads: f64,
    pub image_modules: Vec<WindowsModule>,
    pub stacks: Vec<WindowsStack>,
    #[serde(rename = "privateByOwnerMB")]
    pub private_by_owner_mb: Owner,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heap_walk: Option<HeapWalk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub largest_unattributed: Option<Vec<Region>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsProcess {
    #[serde(rename = "workingSetMB")]
    pub working_set_mb: f64,
    #[serde(rename = "privateWorkingSetMB")]
    pub private_working_set_mb: f64,
    #[serde(rename = "sharedWorkingSetMB")]
    pub shared_working_set_mb: f64,
    #[serde(rename = "privateBytesMB")]
    pub private_bytes_mb: f64,
    #[serde(rename = "peakWorkingSetMB")]
    pub peak_working_set_mb: f64,
    #[serde(rename = "peakPrivateBytesMB")]
    pub peak_private_bytes_mb: f64,
    pub page_faults: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsModule {
    pub module: String,
    #[serde(rename = "committedMB")]
    pub committed_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsStack {
    pub threads: String,
    pub count: f64,
    pub committed_bytes: f64,
    pub reserved_bytes: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Owner {
    pub stacks: f64,
    pub mimalloc: f64,
    pub heap: f64,
    pub jit: f64,
    pub unattributed: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeapWalk {
    pub entries: f64,
    pub ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    pub base: String,
    pub committed_bytes: f64,
    pub reserved_bytes: f64,
    pub executable: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heap {
    #[serde(rename = "allocatedMB")]
    pub allocated_mb: f64,
    #[serde(rename = "committedMB")]
    pub committed_mb: f64,
    #[serde(rename = "reservedMB")]
    pub reserved_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsHeaps {
    pub process_heap: Option<Heap>,
    pub other_heaps: f64,
    #[serde(rename = "otherHeapsAllocatedMB")]
    pub other_heaps_allocated_mb: f64,
    #[serde(rename = "otherHeapsCommittedMB")]
    pub other_heaps_committed_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsGpu {
    pub adapter: String,
    pub luid: String,
    #[serde(rename = "dedicatedMB")]
    pub dedicated_mb: f64,
    #[serde(rename = "sharedMB")]
    pub shared_mb: f64,
    #[serde(rename = "dedicatedBudgetMB")]
    pub dedicated_budget_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Breakdown {
    pub basis: String,
    pub total_bytes: f64,
    pub private_bytes: f64,
    pub working_set_bytes: f64,
    pub private_working_set_bytes: f64,
    pub rust_counting: bool,
    pub categories: Vec<Category>,
    pub gpu: GpuBreakdown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuBreakdown {
    pub dedicated_bytes: f64,
    pub shared_bytes: f64,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsExplained {
    #[serde(rename = "privateBytesMB")]
    pub private_bytes_mb: f64,
    #[serde(rename = "processHeapMB")]
    pub process_heap_mb: f64,
    #[serde(rename = "mimallocMB")]
    pub mimalloc_mb: f64,
    #[serde(rename = "jitExecutableMB")]
    pub jit_executable_mb: f64,
    #[serde(rename = "sumMB")]
    pub sum_mb: f64,
    #[serde(rename = "unexplainedMB")]
    pub unexplained_mb: f64,
    #[serde(rename = "gpuProcessMB")]
    pub gpu_process_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsGc {
    pub ms: f64,
    pub before: WindowsBefore,
    pub freed_private_bytes: f64,
    pub freed_jsc_heap_bytes: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsBefore {
    pub process: Option<WindowsProcess>,
    pub jsc: Jsc,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebGpuNative {
    pub renderer_generation: f64,
    pub live_contexts: f64,
    pub live_converters: f64,
    pub live_frames: f64,
    pub video_bridge_active: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Presentation {
    pub atlas_gpu_copies: f64,
    pub atlas_cpu_fallbacks: f64,
    pub native_display_frames: f64,
    pub readback_display_frames: f64,
    pub explicit_snapshots: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacBreakdown {
    pub basis: String,
    pub total_label: String,
    pub total_bytes: f64,
    pub private_bytes: f64,
    pub working_set_bytes: f64,
    pub private_working_set_bytes: f64,
    pub rust_counting: bool,
    pub categories: Vec<Category>,
    pub gpu: MacGpuBreakdown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacGpuBreakdown {
    pub dedicated_bytes: f64,
    pub shared_bytes: f64,
    pub in_bar: bool,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub label: String,
    pub bytes: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub info: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub key: String,
    pub label: String,
    pub bytes: f64,
    pub note: String,
    pub items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resident_bytes: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resident_private_bytes: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mimalloc {
    #[serde(rename = "committedMB")]
    pub committed_mb: f64,
    #[serde(rename = "reservedMB")]
    pub reserved_mb: f64,
    #[serde(rename = "mallocNormalMB")]
    pub malloc_normal_mb: f64,
    #[serde(rename = "mallocHugeMB")]
    pub malloc_huge_mb: f64,
    pub pages: f64,
    pub threads: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdleWork {
    pub run_loop_ms: f64,
    pub run_loop_max_ms: f64,
    pub sweeps: f64,
    pub sweep_ms: f64,
    pub sweep_max_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Jsc {
    #[serde(rename = "heapSizeMB")]
    pub heap_size_mb: f64,
    #[serde(rename = "heapCapacityMB")]
    pub heap_capacity_mb: f64,
    #[serde(rename = "extraMemoryMB")]
    pub extra_memory_mb: f64,
    pub objects: f64,
    pub protected: f64,
    pub globals: f64,
    pub idle_work: IdleWork,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AtlasKind {
    pub pages: f64,
    #[serde(rename = "MB")]
    pub mb: f64,
    pub tiles: f64,
    #[serde(rename = "usedMB")]
    pub used_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Renderer {
    pub device_pixels: Vec<f64>,
    #[serde(rename = "renderTargetsMB")]
    pub render_targets_mb: f64,
    pub atlas: Option<Atlas>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    pub natural: Vec<f64>,
    pub drawn: Vec<f64>,
    #[serde(rename = "MB")]
    pub mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Images {
    pub gpui_asset_cache: AssetCache,
    pub painted: Painted,
    pub resample_copies: Copies,
    pub residency: Residency,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetCache {
    pub entries: f64,
    pub image_entries: f64,
    pub decoded: f64,
    #[serde(rename = "decodedMB")]
    pub decoded_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PaintedStats {
    pub live: f64,
    #[serde(rename = "liveMB")]
    pub live_mb: f64,
    #[serde(rename = "liveAtDrawnSizeMB")]
    pub live_at_drawn_size_mb: f64,
    pub oversized4x: f64,
    #[serde(rename = "oversized4xMB")]
    pub oversized4x_mb: f64,
    pub full_size_in_atlas: f64,
    #[serde(rename = "fullSizeInAtlasMB")]
    pub full_size_in_atlas_mb: f64,
    pub gone: f64,
    pub largest: Vec<Image>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Copies {
    pub copies: f64,
    #[serde(rename = "MB")]
    pub mb: f64,
    pub in_flight: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Residency {
    pub known: f64,
    pub reduced: f64,
    #[serde(rename = "reducedFreedMB")]
    pub reduced_freed_mb: f64,
    pub restored: f64,
    pub evicted: f64,
    #[serde(rename = "evictedFreedMB")]
    pub evicted_freed_mb: f64,
    pub kept_full: KeptFull,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptFull {
    pub not_still: f64,
    pub undrawn: f64,
    pub young: f64,
    pub drawn_large: f64,
    pub no_copy: f64,
    pub small_saving: f64,
    pub canvas_read: f64,
    pub full_res_window: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tree {
    pub nodes: f64,
    pub elements: f64,
    pub texts: f64,
    pub anchors: f64,
    pub slots: f64,
    pub computed: f64,
    #[serde(rename = "estimateMB")]
    pub estimate_mb: f64,
    pub bytes_per_node: Option<f64>,
    pub parts: TreeParts,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeParts {
    #[serde(rename = "slabMB")]
    pub slab_mb: f64,
    #[serde(rename = "ownedMB")]
    pub owned_mb: f64,
    #[serde(rename = "computedStructsMB")]
    pub computed_structs_mb: f64,
    pub refinements: f64,
    #[serde(rename = "refinementsMB")]
    pub refinements_mb: f64,
    pub vars_maps: f64,
    pub var_entries: f64,
    #[serde(rename = "varsMB")]
    pub vars_mb: f64,
    pub inline_styles: f64,
    #[serde(rename = "inlineMB")]
    pub inline_mb: f64,
    pub names: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stickers {
    pub sources: f64,
    pub file_bytes: f64,
    pub engines: f64,
    pub engine_bytes: f64,
    pub targets: f64,
    pub visible_targets: f64,
    pub frame_bytes: f64,
    pub loops: f64,
    pub loops_complete: f64,
    pub cache_bytes: f64,
    pub cache_budget_bytes: f64,
    pub drawn: f64,
    pub from_cache: f64,
    pub loads: f64,
    pub failures: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stylesheets {
    pub compiles: f64,
    pub ms: f64,
    pub source_bytes: f64,
    pub net_growth_bytes: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeClass {
    pub up_to: Option<f64>,
    pub bytes: f64,
    pub blocks: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RustStats {
    #[serde(rename = "liveMB")]
    pub live_mb: f64,
    pub blocks: f64,
    #[serde(rename = "peakMB")]
    pub peak_mb: f64,
    pub allocations: f64,
    pub size_classes: Vec<SizeClass>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Atlas {
    #[serde(flatten)]
    pub kinds: BTreeMap<String, AtlasKind>,
    #[serde(rename = "totalMB")]
    pub total_mb: f64,
    pub keys: f64,
    pub image_tiles: f64,
    #[serde(rename = "imageTilesMB")]
    pub image_tiles_mb: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unsupported {
    pub supported: bool,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShaderSets {
    pub blob_pipelines: f64,
    pub wgsl_pipelines: f64,
    pub fallbacks: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PipelineCache {
    pub supported: f64,
    pub devices: f64,
    pub loaded_bytes: f64,
    pub saved_bytes: f64,
    pub rejected: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    #[serde(flatten)]
    pub report: Report,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webgpu_shader_sets: Option<ShaderSets>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webgpu_pipeline_cache: Option<PipelineCache>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Report {
    Windows(Box<WindowsReport>),
    Mac(Box<MacReport>),
    Unsupported(Unsupported),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Painted {
    Stats(PaintedStats),
    Off(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum RustHeap {
    Stats(RustStats),
    Off(String),
}

impl Memory {
    pub fn new(report: impl Into<Report>) -> Self {
        Self {
            report: report.into(),
            webgpu_shader_sets: None,
            webgpu_pipeline_cache: None,
        }
    }
}
impl From<WindowsReport> for Report {
    fn from(v: WindowsReport) -> Self {
        Self::Windows(Box::new(v))
    }
}
impl From<MacReport> for Report {
    fn from(v: MacReport) -> Self {
        Self::Mac(Box::new(v))
    }
}
impl From<Unsupported> for Report {
    fn from(v: Unsupported) -> Self {
        Self::Unsupported(v)
    }
}
