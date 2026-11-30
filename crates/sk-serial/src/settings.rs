use std::time::Duration;

use crate::{Code, Error};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parity {
    None,
    Even,
    Odd,
    Mark,
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    None,
    Hardware,
    Software,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub baud_rate: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
    pub flow: Flow,
}

/// The setting a value belongs to, as the app names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    BaudRate,
    DataBits,
    Parity,
    StopBits,
    FlowControl,
}

impl Field {
    pub const ALL: [Field; 5] = [
        Field::BaudRate,
        Field::DataBits,
        Field::Parity,
        Field::StopBits,
        Field::FlowControl,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Field::BaudRate => "baudRate",
            Field::DataBits => "dataBits",
            Field::Parity => "parity",
            Field::StopBits => "stopBits",
            Field::FlowControl => "flowControl",
        }
    }
}

impl Settings {
    pub fn new(baud_rate: u32) -> Settings {
        Settings {
            baud_rate,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
            flow: Flow::None,
        }
    }

    /// Refuses what no port can do; what a driver refuses is found when it is applied.
    pub fn check(&self) -> Result<(), Error> {
        let bad = |field: Field, why: &str| {
            Err(Error::new(Code::Invalid, format!("{} {why}", field.name())))
        };
        if self.baud_rate == 0 {
            return bad(Field::BaudRate, "must be at least 1");
        }
        if !(5..=8).contains(&self.data_bits) {
            return bad(Field::DataBits, "must be 5, 6, 7 or 8");
        }
        if !matches!(self.stop_bits, 1 | 2) {
            return bad(Field::StopBits, "must be 1 or 2");
        }
        if self.data_bits == 5 && self.stop_bits == 2 {
            return bad(
                Field::StopBits,
                "cannot be 2 with 5 data bits: a UART sends 1.5 there",
            );
        }
        Ok(())
    }

    /// `self` with `field` taken from `other`.
    pub fn with(mut self, field: Field, other: &Settings) -> Settings {
        match field {
            Field::BaudRate => self.baud_rate = other.baud_rate,
            Field::DataBits => self.data_bits = other.data_bits,
            Field::Parity => self.parity = other.parity,
            Field::StopBits => self.stop_bits = other.stop_bits,
            Field::FlowControl => self.flow = other.flow,
        }
        self
    }
}

/// RS-485 direction control by the UART's driver, which drives RTS around each transmission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rs485 {
    /// RTS high while sending; `false` drives it low while sending.
    pub rts_on_send: bool,
    /// Milliseconds from raising RTS to the first bit, at most [`Rs485::MAX_DELAY_MS`].
    pub delay_before_send: u32,
    /// Milliseconds from the last bit to dropping RTS, at most [`Rs485::MAX_DELAY_MS`].
    pub delay_after_send: u32,
    /// Hear our own transmission.
    pub receive_own: bool,
    /// Switch on the port's built-in bus terminator.
    pub termination: bool,
}

impl Default for Rs485 {
    fn default() -> Rs485 {
        Rs485 {
            rts_on_send: true,
            delay_before_send: 0,
            delay_after_send: 0,
            receive_own: false,
            termination: false,
        }
    }
}

impl Rs485 {
    /// The kernel's cap on either delay.
    pub const MAX_DELAY_MS: u32 = 100;

    /// Refuses delays past the cap, and RS-485 with hardware flow control: both drive RTS.
    pub fn check(&self, settings: &Settings) -> Result<(), Error> {
        for (name, ms) in [
            ("delayBeforeSend", self.delay_before_send),
            ("delayAfterSend", self.delay_after_send),
        ] {
            if ms > Rs485::MAX_DELAY_MS {
                return Err(Error::new(
                    Code::Invalid,
                    format!(
                        "rs485.{name} must be from 0 to {} milliseconds",
                        Rs485::MAX_DELAY_MS
                    ),
                ));
            }
        }
        if settings.flow == Flow::Hardware {
            return Err(Error::new(
                Code::Invalid,
                "rs485 does not go with flowControl \"hardware\": both drive RTS",
            ));
        }
        Ok(())
    }
}

/// The settings a `configure` changes; `None` keeps what the port has when the call runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SettingsPatch {
    pub baud_rate: Option<u32>,
    pub data_bits: Option<u8>,
    pub parity: Option<Parity>,
    pub stop_bits: Option<u8>,
    pub flow: Option<Flow>,
    /// `Some(None)` turns RS-485 off.
    pub rs485: Option<Option<Rs485>>,
}

impl SettingsPatch {
    pub fn apply_to(&self, s: &Settings) -> Settings {
        Settings {
            baud_rate: self.baud_rate.unwrap_or(s.baud_rate),
            data_bits: self.data_bits.unwrap_or(s.data_bits),
            parity: self.parity.unwrap_or(s.parity),
            stop_bits: self.stop_bits.unwrap_or(s.stop_bits),
            flow: self.flow.unwrap_or(s.flow),
        }
    }
}

impl From<Settings> for SettingsPatch {
    fn from(s: Settings) -> SettingsPatch {
        SettingsPatch {
            baud_rate: Some(s.baud_rate),
            data_bits: Some(s.data_bits),
            parity: Some(s.parity),
            stop_bits: Some(s.stop_bits),
            flow: Some(s.flow),
            rs485: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signals {
    pub clear_to_send: bool,
    pub data_set_ready: bool,
    pub data_carrier_detect: bool,
    pub ring_indicator: bool,
}

/// The lines the app sets; `None` leaves one as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lines {
    pub data_terminal_ready: Option<bool>,
    pub request_to_send: Option<bool>,
    pub brk: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadOptions {
    /// How long to wait for the first byte, or with `exact` for all of them; `None` waits on.
    pub timeout: Option<Duration>,
    /// A pause on the line after the first byte that ends the read.
    pub idle: Option<Duration>,
    /// Waits for every byte asked for.
    pub exact: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buffers {
    Input,
    Output,
    Both,
}
