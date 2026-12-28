//! Which adapter the renderer's device is made on.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use gpui::gpu_adapter::{
    ActiveGpuAdapter, GpuAdapter, GpuAdapterKind, GpuChoice, GpuPreference, gpu_choice,
};
use parking_lot::Mutex;
use windows::{
    Win32::{
        Foundation::LUID,
        Graphics::{
            DXCore::{IDXCoreAdapter, IDXCoreAdapterFactory, IsIntegrated},
            Direct3D::D3D_FEATURE_LEVEL_11_0,
            Direct3D12::*,
            Dxgi::*,
        },
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    },
    core::{GUID, HRESULT, Interface, PCSTR, s, w},
};

/// How long a lost adapter the program asked for may take to come back before another is used.
const KEEP_WAITING: Duration = Duration::from_secs(5);

/// The card itself. Unlike its LUID, it stays the same when its driver restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Card {
    vendor: u32,
    device: u32,
    subsystem: u32,
    revision: u32,
}

pub(super) struct Candidate<A> {
    pub adapter: A,
    /// Its kind is `Discrete` for every GPU until [`classify`].
    info: GpuAdapter,
    card: Card,
    /// The primary WARP adapter has outputs and no software flag. wgpu skips it.
    display_warp: bool,
}

impl<A> Candidate<A> {
    pub fn software(&self) -> bool {
        self.info.kind == GpuAdapterKind::Software
    }
}

/// What earlier devices of this process were made on.
#[derive(Default)]
struct History {
    had_hardware: bool,
    /// The adapter that was asked for and used.
    kept: Option<(u64, Card)>,
    missing_since: Option<Instant>,
}

static HISTORY: Mutex<History> = Mutex::new(History {
    had_hardware: false,
    kept: None,
    missing_since: None,
});

fn describe<A>(adapter: A, index: u32, desc: &DXGI_ADAPTER_DESC1) -> Candidate<A> {
    let end = desc.Description.iter().position(|c| *c == 0);
    let name = String::from_utf16_lossy(&desc.Description[..end.unwrap_or(desc.Description.len())]);
    let flagged = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
    let display_warp = !flagged
        && desc.VendorId == 0x1414
        && (desc.DeviceId == 0x8c || name.contains("Microsoft Basic Render Driver"));
    Candidate {
        adapter,
        info: GpuAdapter {
            index,
            name,
            kind: if flagged || display_warp {
                GpuAdapterKind::Software
            } else {
                GpuAdapterKind::Discrete
            },
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            luid: pack(desc.AdapterLuid),
            dedicated_memory: desc.DedicatedVideoMemory as u64,
            shared_memory: desc.SharedSystemMemory as u64,
        },
        card: Card {
            vendor: desc.VendorId,
            device: desc.DeviceId,
            subsystem: desc.SubSysId,
            revision: desc.Revision,
        },
        display_warp,
    }
}

fn pack(luid: LUID) -> u64 {
    u64::from(luid.HighPart as u32) << 32 | u64::from(luid.LowPart)
}

fn unpack(luid: u64) -> LUID {
    LUID {
        LowPart: luid as u32,
        HighPart: (luid >> 32) as i32,
    }
}

fn enumerate(factory: &IDXGIFactory4) -> Result<Vec<Candidate<IDXGIAdapter1>>> {
    let mut found = Vec::new();
    for index in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error).context("Enumerating D3D12 adapters"),
        };
        let desc = unsafe { adapter.GetDesc1()? };
        found.push(describe(adapter, index, &desc));
    }
    Ok(found)
}

/// The adapters' LUIDs, best first, when `choice` is about power.
fn power_order(factory: &IDXGIFactory4, choice: &GpuChoice) -> Vec<u64> {
    let preference = match choice {
        GpuChoice::Preference(GpuPreference::LowPower) => DXGI_GPU_PREFERENCE_MINIMUM_POWER,
        GpuChoice::Preference(GpuPreference::HighPerformance) => {
            DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE
        }
        _ => return Vec::new(),
    };
    // Windows 10 has it since version 1803.
    let Ok(factory) = factory.cast::<IDXGIFactory6>() else {
        return Vec::new();
    };
    (0..)
        .map_while(|index| unsafe {
            factory
                .EnumAdapterByGpuPreference::<IDXGIAdapter1>(index, preference)
                .and_then(|adapter| adapter.GetDesc1())
                .ok()
        })
        .map(|desc| pack(desc.AdapterLuid))
        .collect()
}

fn asked_for(choice: &GpuChoice) -> String {
    match choice {
        GpuChoice::Preference(GpuPreference::Adapter(luid)) => {
            format!("the adapter with LUID {luid:#x}")
        }
        GpuChoice::Preference(preference) => format!("the {preference:?} adapter"),
        GpuChoice::Index(index) => format!("adapter {index}"),
        GpuChoice::Name(name) => format!("an adapter named {name:?}"),
    }
}

/// Makes a device on the best adapter for `choice`: the ones asked for first, then the rest in
/// DXGI's order. The last value says why the choice was not met.
fn select<A, D>(
    mut candidates: Vec<Candidate<A>>,
    choice: &GpuChoice,
    power_order: &[u64],
    history: &mut History,
    now: Instant,
    mut create: impl FnMut(&A) -> Result<D>,
) -> Result<(Candidate<A>, D, Option<String>)> {
    // A driver update can leave only WARP visible. Recovery must wait for the GPU.
    if history.had_hardware {
        candidates.retain(|candidate| !candidate.software());
    }
    let place = |candidate: &Candidate<A>| {
        power_order
            .iter()
            .position(|luid| *luid == candidate.info.luid)
            .unwrap_or(usize::MAX)
    };
    candidates.sort_by_key(|candidate| {
        (
            candidate.software(),
            candidate.display_warp,
            place(candidate),
        )
    });

    let automatic = matches!(choice, GpuChoice::Preference(GpuPreference::Default));
    let best = candidates
        .first()
        .filter(|best| !best.software())
        .map(|best| best.info.luid);
    let kept = history.kept.filter(|(luid, card)| {
        let present = |c: &Candidate<A>| c.info.luid == *luid || c.card == *card;
        let waited = history
            .missing_since
            .map_or(Duration::ZERO, |since| now.saturating_duration_since(since));
        candidates.iter().any(present) || waited < KEEP_WAITING
    });
    let kept_luid = kept.filter(|(luid, _)| candidates.iter().any(|c| c.info.luid == *luid));
    let wanted = |candidate: &Candidate<A>| match (kept, choice) {
        (Some((_, card)), _) => match kept_luid {
            Some((luid, _)) => candidate.info.luid == luid,
            None => candidate.card == card,
        },
        (None, GpuChoice::Preference(GpuPreference::Adapter(luid))) => candidate.info.luid == *luid,
        (None, GpuChoice::Preference(GpuPreference::Default)) => true,
        (None, GpuChoice::Preference(_)) => Some(candidate.info.luid) == best,
        (None, GpuChoice::Index(index)) => candidate.info.index == *index,
        (None, GpuChoice::Name(name)) if name == "warp" => candidate.software(),
        (None, GpuChoice::Name(name)) => candidate.info.name.to_lowercase().contains(name),
    };
    candidates.sort_by_key(|candidate| !wanted(candidate));

    let waiting = kept.is_some()
        && now.saturating_duration_since(*history.missing_since.get_or_insert(now)) < KEEP_WAITING;
    let mut unmet = (!automatic && !candidates.iter().any(wanted))
        .then(|| format!("{} is not there", asked_for(choice)));
    let mut last_error = None;
    for candidate in candidates {
        let satisfies = wanted(&candidate);
        if waiting && !satisfies {
            break;
        }
        match create(&candidate.adapter) {
            Ok(device) => {
                history.had_hardware |= !candidate.software();
                history.missing_since = None;
                history.kept =
                    (satisfies && !automatic).then_some((candidate.info.luid, candidate.card));
                let fallback = if satisfies { None } else { unmet };
                if let Some(reason) = &fallback {
                    log::warn!("Drawing on {} instead: {reason}", candidate.info.name);
                }
                if candidate.software() && !(satisfies && !automatic) {
                    log::warn!(
                        "No graphics adapter supports Direct3D 12. Running on the software renderer (WARP)."
                    );
                }
                return Ok((candidate, device, fallback));
            }
            Err(error) => {
                log::debug!(
                    "D3D12 adapter {} unavailable: {error:#}",
                    candidate.info.name
                );
                if satisfies && !automatic {
                    unmet.get_or_insert_with(|| {
                        format!(
                            "{} could not make a Direct3D 12 device ({error:#})",
                            candidate.info.name
                        )
                    });
                }
                last_error = Some(error);
            }
        }
    }
    if waiting {
        return Err(last_error.unwrap_or_else(|| anyhow::anyhow!("the adapter is not listed")))
            .context("Waiting for the adapter the program asked for");
    }
    if let Some(error) = last_error {
        return Err(error).context("No adapter supports native Direct3D 12");
    }
    bail!("No DXGI adapters were available for native Direct3D 12")
}

/// A new device on the adapter [`gpu_choice`] asks for, or else on another one.
pub(super) fn create_device(
    factory: &IDXGIFactory4,
) -> Result<(Candidate<IDXGIAdapter1>, ID3D12Device, ActiveGpuAdapter)> {
    let choice = gpu_choice();
    let candidates = enumerate(factory)?;
    for Candidate { info, .. } in &candidates {
        log::info!(
            "D3D12 adapter {}: {}, {} MB{}",
            info.index,
            info.name,
            info.dedicated_memory >> 20,
            if info.kind == GpuAdapterKind::Software {
                ", software"
            } else {
                ""
            }
        );
    }
    let (candidate, device, fallback) = select(
        candidates,
        &choice,
        &power_order(factory, &choice),
        &mut HISTORY.lock(),
        Instant::now(),
        |adapter| {
            let mut device = None;
            unsafe { D3D12CreateDevice(adapter, D3D_FEATURE_LEVEL_11_0, &mut device)? };
            device.context("D3D12CreateDevice returned no device")
        },
    )?;
    log::info!("Using native D3D12 adapter: {}", candidate.info.name);
    report_messages(&device);
    let active = ActiveGpuAdapter {
        adapter: candidate.info.clone(),
        fallback,
    };
    Ok((candidate, device, active))
}

/// Logs what the debug layer says about this device, wgpu's devices on it included, as `d3d12`. The
/// interface is there only with the layer on, from Windows 11.
fn report_messages(device: &ID3D12Device) {
    let Ok(queue) = device.cast::<ID3D12InfoQueue1>() else {
        return;
    };
    let mut cookie = 0;
    // SAFETY: the callback is a function of this program and takes no context.
    let registered = unsafe {
        queue.RegisterMessageCallback(
            Some(on_message),
            D3D12_MESSAGE_CALLBACK_FLAG_NONE,
            std::ptr::null_mut(),
            &mut cookie,
        )
    };
    if let Err(error) = registered {
        log::warn!("The debug layer's messages are not reported: {error}");
    }
}

unsafe extern "system" fn on_message(
    _: D3D12_MESSAGE_CATEGORY,
    severity: D3D12_MESSAGE_SEVERITY,
    id: D3D12_MESSAGE_ID,
    text: PCSTR,
    _: *mut std::ffi::c_void,
) {
    if text.is_null() {
        return;
    }
    // SAFETY: the layer passes a null-terminated string that lives through the call.
    let text = String::from_utf8_lossy(unsafe { text.as_bytes() });
    let level = match severity {
        D3D12_MESSAGE_SEVERITY_CORRUPTION | D3D12_MESSAGE_SEVERITY_ERROR => log::Level::Error,
        // Advice about speed and about newer calls, for code that is right.
        D3D12_MESSAGE_SEVERITY_WARNING
            if text.contains("is superseded by")
                || matches!(
                    id,
                    D3D12_MESSAGE_ID_CLEARRENDERTARGETVIEW_MISMATCHINGCLEARVALUE
                        | D3D12_MESSAGE_ID_CLEARDEPTHSTENCILVIEW_MISMATCHINGCLEARVALUE
                ) =>
        {
            log::Level::Debug
        }
        D3D12_MESSAGE_SEVERITY_WARNING => log::Level::Warn,
        _ => log::Level::Debug,
    };
    // A panic must not cross into the layer.
    let _ = std::panic::catch_unwind(|| log::log!(target: "d3d12", level, "{text} (#{})", id.0));
}

/// Tells integrated GPUs from discrete ones.
pub(super) fn classify(adapters: &mut [GpuAdapter]) {
    let dxcore = dxcore();
    for info in adapters
        .iter_mut()
        .filter(|info| info.kind != GpuAdapterKind::Software)
    {
        let integrated = dxcore
            .as_ref()
            .and_then(|dxcore| is_integrated(dxcore, info.luid))
            .unwrap_or(info.dedicated_memory < 512 << 20);
        info.kind = if integrated {
            GpuAdapterKind::Integrated
        } else {
            GpuAdapterKind::Discrete
        };
    }
}

// Loaded at run time: Windows 10 has dxcore.dll only since version 2004.
fn dxcore() -> Option<IDXCoreAdapterFactory> {
    type Create = unsafe extern "system" fn(*const GUID, *mut *mut std::ffi::c_void) -> HRESULT;
    // SAFETY: the export has this signature, and it gives a reference the caller owns.
    unsafe {
        let library = LoadLibraryExW(w!("dxcore.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let create = GetProcAddress(library, s!("DXCoreCreateAdapterFactory"))?;
        let create = std::mem::transmute::<unsafe extern "system" fn() -> isize, Create>(create);
        let mut factory = std::ptr::null_mut();
        create(&IDXCoreAdapterFactory::IID, &mut factory)
            .ok()
            .ok()?;
        (!factory.is_null()).then(|| IDXCoreAdapterFactory::from_raw(factory))
    }
}

fn is_integrated(dxcore: &IDXCoreAdapterFactory, luid: u64) -> Option<bool> {
    let mut integrated = 0u8;
    // SAFETY: the property is one byte.
    unsafe {
        let adapter: IDXCoreAdapter = dxcore.GetAdapterByLuid(&unpack(luid)).ok()?;
        adapter
            .GetProperty(IsIntegrated, 1, (&raw mut integrated).cast())
            .ok()?;
    }
    Some(integrated != 0)
}

/// The adapters of this machine, in the order the renderer tries them by default. It makes no device.
pub fn gpu_adapters() -> Result<Vec<GpuAdapter>> {
    let factory: IDXGIFactory4 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))? };
    let mut adapters: Vec<_> = enumerate(&factory)?.into_iter().map(|c| c.info).collect();
    classify(&mut adapters);
    Ok(adapters)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::ensure;

    const BASIC: &str = "Microsoft Basic Render Driver";

    /// `(name, whether it can make a device)`; an adapter's LUID is its place plus 100.
    fn candidates(adapters: &[(&str, bool)]) -> Vec<Candidate<bool>> {
        adapters
            .iter()
            .enumerate()
            .map(|(index, &(name, works))| {
                let mut desc = DXGI_ADAPTER_DESC1 {
                    VendorId: if name == BASIC { 0x1414 } else { 0x10de },
                    DeviceId: name.bytes().map(u32::from).sum::<u32>() + 0x1000,
                    AdapterLuid: unpack(100 + index as u64),
                    ..Default::default()
                };
                for (to, from) in desc.Description.iter_mut().zip(name.encode_utf16()) {
                    *to = from;
                }
                if name == "WARP" {
                    desc.Flags = DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32;
                }
                describe(works, index as u32, &desc)
            })
            .collect()
    }

    fn run(
        adapters: &[(&str, bool)],
        choice: &GpuChoice,
        order: &[u64],
        history: &mut History,
        now: Instant,
    ) -> Result<(String, bool)> {
        let (selected, (), fallback) = select(
            candidates(adapters),
            choice,
            order,
            history,
            now,
            |&works| {
                ensure!(works, "device creation failed");
                Ok(())
            },
        )?;
        Ok((selected.info.name, fallback.is_some()))
    }

    fn choose(adapters: &[(&str, bool)], wanted: &str, had_hardware: bool) -> Result<String> {
        let choice =
            GpuChoice::parse(wanted).unwrap_or(GpuChoice::Preference(GpuPreference::Default));
        let mut history = History {
            had_hardware,
            ..Default::default()
        };
        Ok(run(adapters, &choice, &[], &mut history, Instant::now())?.0)
    }

    #[test]
    fn adapter_selection_prefers_render_only_warp_over_display_warp() -> Result<()> {
        let mut desc = DXGI_ADAPTER_DESC1 {
            VendorId: 0x1414,
            DeviceId: 0x8c,
            ..Default::default()
        };
        assert!(describe((), 0, &desc).display_warp);
        desc.Flags = DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32;
        let flagged = describe((), 0, &desc);
        assert!(flagged.software() && !flagged.display_warp);

        let adapters = [(BASIC, true), ("WARP", true), ("GPU", true)];
        assert_eq!(choose(&adapters, "", false)?, "GPU");
        assert_eq!(choose(&adapters[..2], "", false)?, "WARP");
        assert_eq!(choose(&adapters, "warp", false)?, "WARP");
        assert_eq!(choose(&[(BASIC, true), ("WARP", false)], "", false)?, BASIC);
        assert!(choose(&adapters[..2], "", true).is_err());
        Ok(())
    }

    #[test]
    fn adapter_selection_falls_back_to_warp_at_startup() -> Result<()> {
        let adapters = [("Legacy GPU", false), ("WARP", true)];
        assert_eq!(choose(&adapters, "", false)?, "WARP");
        assert_eq!(choose(&adapters[1..], "", false)?, "WARP");
        Ok(())
    }

    #[test]
    fn adapter_selection_preserves_hardware_order_and_overrides() -> Result<()> {
        let adapters = [
            ("WARP", true),
            ("Legacy GPU", false),
            ("Integrated", true),
            ("Discrete 3070", true),
        ];
        assert_eq!(choose(&adapters, "", false)?, "Integrated");
        for wanted in ["discrete", "3", "3070"] {
            assert_eq!(choose(&adapters, wanted, false)?, "Discrete 3070");
        }
        assert_eq!(choose(&adapters, "warp", false)?, "WARP");
        assert_eq!(choose(&adapters, "missing", false)?, "Integrated");
        Ok(())
    }

    #[test]
    fn adapter_selection_keeps_waiting_for_lost_hardware() {
        let adapters = [("GPU", false), ("WARP", true)];
        assert!(choose(&adapters, "", true).is_err());
        assert!(choose(&adapters[1..], "", true).is_err());
    }

    #[test]
    fn an_unavailable_choice_falls_back_and_says_so() -> Result<()> {
        use GpuPreference::*;
        let pick = |adapters: &[(&str, bool)], preference, order: &[u64]| {
            run(
                adapters,
                &GpuChoice::Preference(preference),
                order,
                &mut History::default(),
                Instant::now(),
            )
        };
        let both = [("Integrated", true), ("Discrete", true), ("WARP", true)];
        let fast = [101, 100, 102];
        assert_eq!(
            pick(&both, HighPerformance, &fast)?,
            ("Discrete".into(), false)
        );
        assert_eq!(
            pick(&both, LowPower, &[100, 101, 102])?,
            ("Integrated".into(), false)
        );
        assert_eq!(pick(&both, Adapter(101), &[])?, ("Discrete".into(), false));
        assert_eq!(pick(&both, Adapter(7), &[])?, ("Integrated".into(), true));
        let broken = [("Integrated", true), ("Discrete", false)];
        assert_eq!(
            pick(&broken, HighPerformance, &fast)?,
            ("Integrated".into(), true)
        );
        assert_eq!(
            pick(&broken, Adapter(101), &[])?,
            ("Integrated".into(), true)
        );
        Ok(())
    }

    #[test]
    fn a_lost_choice_comes_back_to_its_card_or_gives_up_on_it() -> Result<()> {
        let choice = GpuChoice::Preference(GpuPreference::Adapter(101));
        let mut history = History::default();
        let start = Instant::now();
        let mut at = |adapters: &[(&str, bool)], seconds| {
            let now = start + Duration::from_secs(seconds);
            run(adapters, &choice, &[], &mut history, now)
        };
        let both = [("Integrated", true), ("Discrete", true)];
        assert_eq!(at(&both, 0)?, ("Discrete".into(), false));
        assert!(at(&both[..1], 1).is_err());
        assert!(at(&[("Integrated", true), ("Discrete", false)], 2).is_err());
        // The driver restarted: the card has a new LUID and its old one names nothing.
        let moved = [("Integrated", true), ("WARP", true), ("Discrete", true)];
        assert_eq!(at(&moved, 3)?, ("Discrete".into(), false));
        assert!(at(&both[..1], 10).is_err());
        assert_eq!(at(&both[..1], 16)?, ("Integrated".into(), true));
        Ok(())
    }

    #[test]
    fn adapter_selection_reports_no_device() {
        assert!(choose(&[("GPU", false), ("WARP", false)], "", false).is_err());
        assert!(choose(&[], "", false).is_err());
    }
}
