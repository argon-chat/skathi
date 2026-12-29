extern crate self as inventory;

use skathi_macros::aot_class;

#[macro_export]
macro_rules! submit {
    ($entry:expr) => {
        const _: $crate::Registration = $entry;
    };
}

mod aot {
    pub(super) use crate as abi;
    pub(super) use crate as entry;
}

use crate as builtin;

struct Class {
    enabled: bool,
}

impl Class {
    const fn member(&self, _: &str, _: bool, _: bool) -> u32 {
        1
    }
}

const ENABLED: Class = Class { enabled: true };
const DISABLED: Class = Class { enabled: false };

type Handler = fn((), u32, u64, &[u64]);

struct Registration {
    spec: &'static Class,
    call: Option<Handler>,
    construct: Option<Handler>,
    methods: &'static [(u32, Handler)],
    fallback: Option<Handler>,
}

impl Registration {
    const fn checked(self) -> Self {
        let enabled = self.spec.enabled;
        assert!(self.call.is_some() == enabled);
        assert!(self.construct.is_some() == enabled);
        assert!(self.fallback.is_some() == enabled);
        assert!(self.methods.len() == enabled as usize);
        self
    }
}

#[test]
fn registers_only_enabled_handlers_on_concrete_types() {
    struct C<T>(T);

    #[aot_class(ENABLED)]
    impl C<u32> {
        #[cfg(test)]
        #[call]
        #[constructor]
        fn create(_: (), _: &[u64]) {}

        #[method]
        #[cfg(test)]
        fn run(_: (), _: u64, _: &[u64]) {}

        #[cfg(not(test))]
        #[static_method]
        fn skipped(_: (), _: &[u64]) {}

        #[cfg(test)]
        #[dispatch]
        fn fallback(_: (), _: u32, _: u64, _: &[u64]) {}
    }

    #[aot_class(DISABLED)]
    impl C<u64> {
        #[cfg(test)]
        #[method(first, second)]
        #[constructor]
        #[call]
        #[dispatch]
        #[cfg_attr(test, inline, cfg(not(test)))]
        fn disabled(_: (), _: u32, _: u64, _: &[u64]) {}
    }
}
