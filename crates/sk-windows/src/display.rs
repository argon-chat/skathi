use crate::raw::{
    DisplayConfigGetDeviceInfo, DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, ERROR_SUCCESS, LUID,
};

// The SDK's DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2 extends the first packet with activeColorMode.
#[derive(Default)]
#[repr(C)]
struct ColorInfo2 {
    info: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    active_color_mode: i32,
}

const GET_ADVANCED_COLOR_INFO_2: i32 = 15;
const COLOR_MODE_HDR: i32 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Hdr {
    pub capable: bool,
    pub active: bool,
}

/// HDR support and current mode of a DisplayConfig target, given its adapter LUID and target ID.
pub fn hdr(adapter_low: u32, adapter_high: i32, id: u32) -> Option<Hdr> {
    let adapter = LUID {
        LowPart: adapter_low,
        HighPart: adapter_high,
    };
    query(adapter, id, |packet| {
        // SAFETY: both packet versions start with the header and fit in ColorInfo2.
        unsafe { DisplayConfigGetDeviceInfo(std::ptr::from_mut(packet).cast()) }
    })
}

fn query(adapter: LUID, id: u32, mut get: impl FnMut(&mut ColorInfo2) -> i32) -> Option<Hdr> {
    let mut packet = ColorInfo2::default();
    packet.info.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: GET_ADVANCED_COLOR_INFO_2,
        size: size_of::<ColorInfo2>() as u32,
        adapterId: adapter,
        id,
    };
    match get(&mut packet) as u32 {
        ERROR_SUCCESS => {
            // SAFETY: the flags union's value is a u32. Bit 4 excludes SDR displays with auto colour management.
            let flags = unsafe { packet.info.Anonymous.value };
            Some(Hdr {
                capable: flags & (1 << 4) != 0,
                active: packet.active_color_mode == COLOR_MODE_HDR,
            })
        }
        ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED => {
            packet.info.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
            packet.info.header.size = size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32;
            if get(&mut packet) as u32 != ERROR_SUCCESS {
                return None;
            }
            // SAFETY: the older packet exposes advancedColorSupported and advancedColorEnabled in bits 0 and 1.
            let flags = unsafe { packet.info.Anonymous.value };
            // SDR displays with automatic colour management also report advanced colour support.
            let wide_color_enforced = flags & (1 << 2) != 0;
            Some(Hdr {
                capable: flags & 1 != 0 && !wide_color_enforced,
                active: flags & 2 != 0,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_is_independent_of_wide_colour_and_the_active_mode() {
        let read = |flags, mode| {
            query(LUID::default(), 7, |p| {
                assert_eq!(
                    (p.info.header.r#type, p.info.header.size, p.info.header.id),
                    (15, 36, 7)
                );
                p.info.Anonymous.value = flags;
                p.active_color_mode = mode;
                0
            })
            .unwrap()
        };
        assert_eq!(
            read(0x43, 1),
            Hdr {
                capable: false,
                active: false
            }
        );
        assert_eq!(
            read(0x11, 0),
            Hdr {
                capable: true,
                active: false
            }
        );
        assert_eq!(
            read(0x33, 2),
            Hdr {
                capable: true,
                active: true
            }
        );
    }

    #[test]
    fn older_targets_report_support_separately_and_a_failed_query_is_unknown() {
        let read = |flags| {
            query(LUID::default(), 0, |p| {
                if p.info.header.r#type == 15 {
                    return ERROR_INVALID_PARAMETER as i32;
                }
                assert_eq!((p.info.header.r#type, p.info.header.size), (9, 32));
                p.info.Anonymous.value = flags;
                0
            })
            .unwrap()
        };
        assert_eq!(
            read(1),
            Hdr {
                capable: true,
                active: false
            }
        );
        assert!(read(0b011).capable);
        assert!(!read(0).capable);
        assert!(!read(0b101).capable);
        assert!(!read(0b111).capable);
        assert_eq!(
            query(LUID::default(), 0, |_| ERROR_NOT_SUPPORTED as i32),
            None
        );
    }
}
