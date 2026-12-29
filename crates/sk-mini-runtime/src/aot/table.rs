use super::{Image, ENTRY_COUNT};
use crate::aot::abi::{class, op};

const INFO_START: usize = op::ERROR_CONSTRUCTOR_CLASS_INFO;
const INFO_END: usize = op::WEB_ASSEMBLY_FUNCTION_CLASS_INFO + 1;
// Image checks compare identities and follow ClassInfo::parent. The mini classes are roots.
static CLASS_INFO: [[u64; 3]; INFO_END - INFO_START] = [[0; 3]; INFO_END - INFO_START];

pub(super) fn class_info(slot: usize) -> u64 {
    CLASS_INFO[slot - INFO_START].as_ptr() as u64
}

pub(super) fn host_info(id: u32) -> Option<u64> {
    match id {
        class::GENERATOR => Some(class_info(op::GENERATOR_CLASS_INFO)),
        class::ASYNC_GENERATOR => Some(class_info(op::ASYNC_GENERATOR_CLASS_INFO)),
        _ => None,
    }
}

pub(super) const CONSTRUCTORS: &[(&str, usize)] = &[
    ("Error", op::ERROR_CONSTRUCTOR_CLASS_INFO),
    ("Array", op::ARRAY_CONSTRUCTOR_CLASS_INFO),
    ("Object", op::OBJECT_CONSTRUCTOR_CLASS_INFO),
    ("Boolean", op::BOOLEAN_CONSTRUCTOR_CLASS_INFO),
    ("Proxy", op::PROXY_CONSTRUCTOR_CLASS_INFO),
    ("Number", op::NUMBER_CONSTRUCTOR_CLASS_INFO),
    ("String", op::STRING_CONSTRUCTOR_CLASS_INFO),
];

pub(super) fn entry_label(id: usize) -> String {
    let name = super::abi::OPERATIONS.get(id).copied().unwrap_or("Unknown");
    format!("{name} ({id})")
}

/// Entries follow the pinned AOTRuntimeTable. A missing slot is never callable.
#[repr(C)]
pub struct RuntimeTable {
    pub(super) slots: [*const (); ENTRY_COUNT],
    pub(super) return_stack: *mut (),
    pub(super) missing_slot: usize,
    pub(super) failure_pc: usize,
    pub(super) handlers: [*const (); ENTRY_COUNT],
    pub(super) context: *mut (),
}

macro_rules! unary {
    ($slots:ident, $($index:expr => $method:ident),+ $(,)?) => {
        $(
            extern "sysv64" fn $method(x: f64) -> f64 { x.$method() }
            $slots[$index] = $method as *const ();
        )+
    };
}

extern "sysv64" fn fmod(x: f64, y: f64) -> f64 {
    x % y
}

pub(super) extern "sysv64" fn pow(x: f64, y: f64) -> f64 {
    if y.is_nan() || x.abs() == 1. && y.is_infinite() {
        f64::NAN
    } else {
        x.powf(y)
    }
}

extern "sysv64" fn atan2(y: f64, x: f64) -> f64 {
    y.atan2(x)
}

extern "sysv64" fn hypot(x: f64, y: f64) -> f64 {
    x.hypot(y)
}

extern "sysv64" fn hypot3(x: f64, y: f64, z: f64) -> f64 {
    x.hypot(y).hypot(z)
}

impl Default for RuntimeTable {
    fn default() -> Self {
        let mut slots = [std::ptr::null(); ENTRY_COUNT];
        slots[op::FMOD] = fmod as *const ();
        slots[op::POW] = pow as *const ();
        unary!(slots,
            op::MATH_SIN => sin, op::MATH_SINH => sinh, op::MATH_COS => cos, op::MATH_COSH => cosh, op::MATH_TAN => tan, op::MATH_TANH => tanh,
            op::MATH_A_SIN => asin, op::MATH_A_SINH => asinh, op::MATH_A_COS => acos, op::MATH_A_COSH => acosh, op::MATH_A_TAN => atan, op::MATH_A_TANH => atanh,
            op::MATH_LOG => ln, op::MATH_LOG10 => log10, op::MATH_LOG2 => log2, op::MATH_CBRT => cbrt, op::MATH_EXP => exp, op::MATH_EXPM1 => exp_m1, op::MATH_LOG1P => ln_1p,
        );
        slots[op::MATH_A_TAN2] = atan2 as *const ();
        slots[op::MATH_HYPOT] = hypot as *const ();
        slots[op::MATH_HYPOT3] = hypot3 as *const ();
        super::string::install(&mut slots);
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        super::entry::install(&mut slots);
        for &(raw, operation) in super::abi::RAW_ENTRIES {
            slots[raw] = slots[operation];
        }
        for slot in CONSTRUCTORS.iter().map(|&(_, slot)| slot).chain([
            op::CUSTOM_GETTER_CLASS_INFO,
            op::ASYNC_GENERATOR_CLASS_INFO,
            op::GENERATOR_CLASS_INFO,
            op::WEB_ASSEMBLY_FUNCTION_CLASS_INFO,
        ]) {
            slots[slot] = CLASS_INFO[slot - INFO_START].as_ptr().cast();
        }
        Self {
            slots,
            handlers: slots,
            return_stack: std::ptr::null_mut(),
            missing_slot: ENTRY_COUNT,
            failure_pc: 0,
            context: std::ptr::null_mut(),
        }
    }
}

impl RuntimeTable {
    pub fn as_ptr(&self) -> *const *const () {
        self.slots.as_ptr()
    }

    pub fn registered_entries(&self) -> usize {
        self.handlers.iter().filter(|p| !p.is_null()).count()
    }

    pub fn missing(&self, image: &Image<'_>) -> Vec<usize> {
        image
            .required_entries()
            .filter(|&i| self.handlers[i].is_null())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    fn pinned_table_has_no_unbound_entries() {
        let table = RuntimeTable::default();
        let missing: Vec<_> = table
            .handlers
            .iter()
            .enumerate()
            .filter(|(_, p)| p.is_null())
            .map(|(i, _)| entry_label(i))
            .collect();
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(table.registered_entries(), ENTRY_COUNT);
        for &(raw, operation) in super::super::abi::RAW_ENTRIES {
            assert_eq!(table.handlers[raw], table.handlers[operation]);
        }
        let identities = CONSTRUCTORS
            .iter()
            .map(|&(_, slot)| table.handlers[slot])
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(identities.len(), CONSTRUCTORS.len());
    }

    #[test]
    fn numeric_helpers_follow_javascript_special_cases() {
        assert!(pow(1., f64::NAN).is_nan());
        assert!(pow(-1., f64::INFINITY).is_nan());
        assert_eq!(pow(f64::NAN, 0.), 1.);
        assert!(fmod(-4., 2.).is_sign_negative());
        assert_eq!(hypot3(3., 4., 12.), 13.);
        assert_eq!(atan2(-0., -0.), -std::f64::consts::PI);
    }
}
