//! Where a control transfer may go: only to what a claimed interface owns, as WebUSB has it, so a
//! rule for one interface does not reach the others of the device.

use crate::{Code, Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestType {
    Standard,
    Class,
    Vendor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recipient {
    Device,
    Interface,
    Endpoint,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    pub request_type: RequestType,
    pub recipient: Recipient,
    pub request: u8,
    pub value: u16,
    pub index: u16,
}

/// A claimed interface and the endpoint addresses of its alternate setting.
pub(crate) struct Held {
    pub number: u8,
    pub endpoints: Vec<u8>,
}

/// The claimed interface the transfer goes through.
pub(crate) fn route(setup: &Setup, claimed: &[Held]) -> Result<u8> {
    let Some(first) = claimed.first() else {
        return Err(Error::new(
            Code::Invalid,
            "claim an interface before a control transfer",
        ));
    };
    if setup.request_type == RequestType::Standard {
        let method = match setup.request {
            0x03 => Some("SET_FEATURE"),
            0x05 => Some("SET_ADDRESS"),
            0x07 => Some("SET_DESCRIPTOR"),
            0x09 => Some("SET_CONFIGURATION; the device keeps the configuration it has"),
            0x0b => Some("SET_INTERFACE; use selectAlternateInterface()"),
            _ => None,
        };
        if let Some(m) = method {
            return Err(Error::new(
                Code::Forbidden,
                format!("the standard request {m} is not sent as a control transfer"),
            ));
        }
    }
    let low = setup.index as u8;
    match setup.recipient {
        Recipient::Interface => claimed
            .iter()
            .find(|h| h.number == low)
            .map(|h| h.number)
            .ok_or_else(|| {
                Error::new(
                    Code::Invalid,
                    format!("interface {low} is not claimed; claim it before a request to it"),
                )
            }),
        Recipient::Endpoint => claimed
            .iter()
            .find(|h| h.endpoints.contains(&low))
            .map(|h| h.number)
            .ok_or_else(|| {
                Error::new(
                    Code::Invalid,
                    format!("endpoint {low:#04x} is not on a claimed interface"),
                )
            }),
        Recipient::Device | Recipient::Other => Ok(first.number),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(request_type: RequestType, recipient: Recipient, request: u8, index: u16) -> Setup {
        Setup {
            request_type,
            recipient,
            request,
            value: 0,
            index,
        }
    }

    #[test]
    fn a_control_transfer_reaches_only_what_a_claimed_interface_owns() {
        use Recipient::*;
        use RequestType::*;
        let vendor = [Held {
            number: 3,
            endpoints: vec![0x03, 0x83],
        }];
        let code = |r: Result<u8>| r.unwrap_err().code;
        assert_eq!(
            code(route(&setup(Vendor, Interface, 1, 3), &[])),
            Code::Invalid
        );
        assert_eq!(route(&setup(Vendor, Interface, 1, 3), &vendor), Ok(3));
        assert_eq!(
            route(&setup(Class, Interface, 0x09, 0x0102), &vendor).ok(),
            None
        );
        assert_eq!(
            code(route(&setup(Class, Interface, 0x09, 2), &vendor)),
            Code::Invalid
        );
        assert_eq!(route(&setup(Standard, Endpoint, 1, 0x83), &vendor), Ok(3));
        assert_eq!(
            code(route(&setup(Standard, Endpoint, 1, 0x82), &vendor)),
            Code::Invalid
        );
        assert_eq!(route(&setup(Vendor, Device, 0x20, 7), &vendor), Ok(3));
        assert_eq!(route(&setup(Standard, Device, 0x06, 0), &vendor), Ok(3));
        for request in [0x03, 0x05, 0x07, 0x09, 0x0b] {
            assert_eq!(
                code(route(&setup(Standard, Device, request, 0), &vendor)),
                Code::Forbidden
            );
        }
        assert_eq!(route(&setup(Vendor, Device, 0x09, 0), &vendor), Ok(3));
    }
}
