use super::{embed, input, Builder, Report, Slice};
use std::ffi::c_void;
use std::panic::catch_unwind;

const INSTANCE_ID: u32 = 1;
const DESKTOP_ID: u32 = 2;
const BACKDROP: u32 = 3;
const TEXT_RENDERING: u32 = 4;
const EXACT_FEEDBACK: u32 = 5;
const APP_MENU: u32 = 6;
const METAL_SOURCE: u32 = 7;
const REQUIRE_FEATURE: u32 = 8;
const ALLOW_READ: u32 = 9;
const ALLOW_WRITE: u32 = 10;
const ALLOW_TCP: u32 = 11;
const ALLOW_SERIAL: u32 = 12;
const ALLOW_FFI: u32 = 13;
const ALLOW_FFI_ADDRESS: u32 = 14;
const ALLOW_PROCESS: u32 = 15;
const ALLOW_MEDIA: u32 = 16;
const ALLOW_SERIAL_USB: u32 = 17;
const ALLOW_HID: u32 = 18;
const ALLOW_USB: u32 = 19;
const MANAGED_MODULES: u32 = 20;
const DEBUGGER: u32 = 21;

#[repr(C)]
pub(super) struct Setting {
    kind: u32,
    flags: u32,
    name: Slice,
    value: Slice,
    extra: *const c_void,
    count: usize,
}

#[repr(C)]
struct ProcessArg {
    value: Slice,
    pattern: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Debugger {
    pause: Option<unsafe extern "C" fn(*mut c_void, Slice) -> i32>,
    resume: Option<unsafe extern "C" fn(*mut c_void, Slice)>,
    user: *mut c_void,
}

// SAFETY: the header requires callbacks and a user that work on every thread.
unsafe impl Send for Debugger {}
// SAFETY: as above.
unsafe impl Sync for Debugger {}

impl Debugger {
    fn may_pause(&self, context: &str) -> bool {
        self.pause.is_some_and(|pause| {
            // SAFETY: the callback and its user outlive the app, the text is borrowed for the call.
            unsafe { pause(self.user, Slice::borrowed(context.as_bytes())) == 0 }
        })
    }

    fn resumed(&self, context: &str) {
        if let Some(resume) = self.resume {
            // SAFETY: as in `may_pause`.
            unsafe { resume(self.user, Slice::borrowed(context.as_bytes())) }
        }
    }
}

#[repr(C)]
struct Device {
    vendor_id: u16,
    product_id: u16,
    usage_page: u16,
    usage: u16,
    flags: u32,
    interface: u32,
    protected: u32,
    serial: Slice,
    interfaces: Slice,
}

const HAS_DEBUGGER: bool = cfg!(all(
    feature = "c_api_dev",
    any(windows, target_os = "macos")
));

fn available(name: &str) -> bool {
    embed::FEATURES.contains(&(name, true)) || (name == "debugger" && HAS_DEBUGGER)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn skathi_has_feature(name: Slice) -> i32 {
    catch_unwind(|| {
        // SAFETY: the name is borrowed for this call.
        i32::from(unsafe { name.utf8() }.is_ok_and(available))
    })
    .unwrap_or(0)
}

fn require(name: &str) -> Result<(), Report> {
    if available(name) {
        Ok(())
    } else {
        Err(Report::invalid(&format!(
            "the engine lacks '{name}', use a Skathi engine with this feature enabled"
        )))
    }
}

impl Setting {
    unsafe fn device(&self, builder: Builder) -> Result<Builder, Report> {
        if self.count != 1 {
            return Err(Report::invalid("supply one USB device rule"));
        }
        // SAFETY: the device and nested buffers are borrowed from the options.
        let device = unsafe { &input(self.extra.cast::<Device>(), 1)?[0] };
        let product = (device.flags & 1 != 0).then_some(device.product_id);
        let interface = if device.flags & 2 != 0 {
            Some(
                u8::try_from(device.interface)
                    .map_err(|_| "use an interface number from 0 to 255")?,
            )
        } else {
            None
        };
        // SAFETY: the caller keeps the serial number alive until startup returns.
        let serial = unsafe { device.serial.text()? };
        let serial = (!serial.is_empty()).then(|| serial.to_owned());
        let id = device.vendor_id;
        match self.kind {
            ALLOW_SERIAL_USB if device.flags & !3 == 0 && device.protected == 0 => {
                require("serial")?;
                let mut rule = embed::SerialUsb::new(id);
                rule.product_id = product;
                rule.serial_number = serial;
                rule.interface = interface;
                Ok(builder.allow_serial_usb(rule))
            }
            ALLOW_HID
                if device.flags & !15 == 0 && device.flags & 12 != 8 && device.protected == 0 =>
            {
                require("hid")?;
                let mut rule = embed::HidRule::new(id);
                rule.product_id = product;
                rule.serial_number = serial;
                rule.interface = interface;
                rule.usage_page = (device.flags & 4 != 0).then_some(device.usage_page);
                rule.usage = (device.flags & 8 != 0).then_some(device.usage);
                Ok(builder.allow_hid(rule))
            }
            ALLOW_USB
                if device.flags & !17 == 0
                    && device.protected < (1 << embed::UsbClass::ALL.len()) =>
            {
                require("usb")?;
                let mut rule = embed::UsbRule::new(id);
                rule.product_id = product;
                rule.serial_number = serial;
                if device.flags & 16 != 0 {
                    // SAFETY: the interface numbers are borrowed during configuration.
                    rule = rule.interfaces(unsafe { device.interfaces.bytes()? }.iter().copied());
                }
                for (i, class) in embed::UsbClass::ALL.into_iter().enumerate() {
                    if device.protected & (1 << i) != 0 {
                        rule = rule.protected_interface(class);
                    }
                }
                Ok(builder.allow_usb(rule))
            }
            _ => Err(Report::invalid(
                "use only supported filters for the device type",
            )),
        }
    }

    unsafe fn debugger(&self, builder: Builder) -> Result<Builder, Report> {
        if self.count != 1 {
            return Err(Report::invalid("supply one skathi_debugger in extra"));
        }
        // SAFETY: the descriptor is borrowed until startup returns and copied here.
        let hooks = unsafe { input(self.extra.cast::<Debugger>(), 1)?[0] };
        if hooks.pause.is_none() {
            return Err(Report::invalid("supply the pause callback of the debugger"));
        }
        Ok(builder.allow_debugger(
            move |context| hooks.may_pause(context),
            move |context| hooks.resumed(context),
        ))
    }

    unsafe fn process(&self) -> Result<embed::ProcessArgs, Report> {
        if self.flags == 1 && self.count == 0 {
            return Ok(embed::ProcessArgs::Any);
        }
        if self.flags != 0 {
            return Err(Report::invalid(
                "use either unrestricted arguments or argument rules",
            ));
        }
        if self.count == 0 {
            return Ok(embed::ProcessArgs::None);
        }
        // SAFETY: argument descriptors are borrowed through startup.
        let rules = unsafe { input(self.extra.cast::<ProcessArg>(), self.count)? };
        let mut args = Vec::with_capacity(rules.len());
        for rule in rules {
            // SAFETY: the same lifetime applies to each argument.
            let value = unsafe { rule.value.text()? }.to_owned();
            args.push(match rule.pattern {
                0 => embed::ProcessArg::Is(value),
                1 => embed::ProcessArg::Matches(value),
                _ => return Err(Report::invalid("use a literal or regex argument rule")),
            });
        }
        Ok(embed::ProcessArgs::Only(args))
    }
}

pub(super) unsafe fn apply(
    mut builder: Builder,
    settings: *const Setting,
    count: usize,
) -> Result<Builder, Report> {
    // SAFETY: startup borrows each setting and copies its data into the Rust builder.
    for setting in unsafe { input(settings, count)? } {
        // SAFETY: setting text is valid until startup returns.
        let (name, value) = unsafe { (setting.name.text()?, setting.value.text()?) };
        if setting.flags != 0
            && !matches!(
                setting.kind,
                EXACT_FEEDBACK | APP_MENU | METAL_SOURCE | ALLOW_FFI_ADDRESS | ALLOW_PROCESS
            )
            || setting.flags > 1 && setting.kind != METAL_SOURCE
        {
            return Err(Report::invalid("use known setting flags"));
        }
        if matches!(setting.kind, INSTANCE_ID..=TEXT_RENDERING | REQUIRE_FEATURE..=ALLOW_FFI | ALLOW_PROCESS | ALLOW_MEDIA)
            && value.is_empty()
            || matches!(setting.kind, ALLOW_FFI | ALLOW_PROCESS) && name.is_empty()
        {
            return Err(Report::invalid(
                "supply a nonempty setting value and a name for FFI and process rules",
            ));
        }
        builder = match setting.kind {
            INSTANCE_ID => builder.override_instance_id(value),
            DESKTOP_ID => builder.desktop_id(value),
            BACKDROP => builder.backdrop(value),
            TEXT_RENDERING => builder.text_rendering(match value {
                "optimized" => embed::TextRendering::Optimized,
                "skathi-mode" => embed::TextRendering::SkathiMode,
                _ => {
                    return Err(Report::invalid(
                        "use optimized or skathi-mode for text rendering",
                    ))
                }
            }),
            EXACT_FEEDBACK => builder.exact_frame_feedback(setting.flags != 0),
            APP_MENU => builder.app_menu(setting.flags != 0),
            METAL_SOURCE => builder.metal_frame_source(match setting.flags {
                0 => embed::MetalFrameSource::Auto,
                1 => embed::MetalFrameSource::DisplayLink,
                2 => embed::MetalFrameSource::NextDrawable,
                _ => return Err(Report::invalid("use a supported Metal frame source")),
            }),
            REQUIRE_FEATURE => {
                require(value)?;
                builder
            }
            ALLOW_READ => {
                require("fs")?;
                builder.allow_fs_read(value)
            }
            ALLOW_WRITE => {
                require("fs")?;
                builder.allow_fs_write(value)
            }
            ALLOW_TCP => {
                require("sockets")?;
                builder.allow_network(embed::NetworkRule::Tcp(value.into()))
            }
            ALLOW_SERIAL => {
                require("serial")?;
                builder.allow_serial(value)
            }
            ALLOW_FFI => {
                require("ffi")?;
                builder.allow_ffi(name, value)
            }
            ALLOW_FFI_ADDRESS => {
                require("ffi")?;
                builder.allow_ffi_address(setting.flags != 0)
            }
            ALLOW_PROCESS => {
                require("process")?;
                // SAFETY: the nested argument list is borrowed through startup.
                builder.allow_process(name, value, unsafe { setting.process()? })
            }
            ALLOW_MEDIA if matches!(value, "camera" | "microphone") => builder.allow_media(value),
            // SAFETY: the device descriptor is borrowed through startup.
            ALLOW_SERIAL_USB | ALLOW_HID | ALLOW_USB => unsafe { setting.device(builder)? },
            MANAGED_MODULES => builder.page_loader(super::js::loader)?,
            // SAFETY: the descriptor is borrowed through startup.
            DEBUGGER => unsafe { setting.debugger(builder)? },
            _ => {
                return Err(Report::invalid(
                    "use a known Skathi setting and a valid permission rule",
                ))
            }
        }
    }
    Ok(builder)
}
