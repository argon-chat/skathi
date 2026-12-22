//! The connection an emulated setting is held for: the last that asked for it.

use std::sync::Weak;

#[derive(Default)]
pub(super) struct Hold(Option<Weak<()>>);

impl Hold {
    pub const NONE: Self = Self(None);

    pub fn of(connection: &Weak<()>) -> Self {
        Self(Some(connection.clone()))
    }

    /// Whether the connection is gone, and with it the reason for the setting.
    pub fn ended(&self) -> bool {
        self.0.as_ref().is_some_and(|c| c.strong_count() == 0)
    }
}
