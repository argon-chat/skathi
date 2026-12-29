use super::{arguments, instanceof, Calls, NativeCell, UNDEF};
use redjs::webapi::util::enc_bool;

struct Function;
#[skathi_macros::aot_class(Function)]
impl Function {
    #[call]
    #[constructor]
    fn construct(_: &mut Calls<'_>, _: &[u64]) -> Result<u64, String> {
        Err("Dynamic function compilation is unavailable in mini. Compile the function with the application.".into())
    }

    #[method]
    fn bind(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        c.bind_method(receiver, args)
    }

    #[method]
    fn call(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        c.host_call(
            receiver,
            args.first().copied().unwrap_or(UNDEF),
            args.get(1..).unwrap_or_default(),
        )
    }

    #[method]
    fn apply(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        if !c.callable(receiver) {
            return Err("Function.apply requires a callable receiver.".into());
        }
        arguments::apply(
            c,
            receiver,
            args.first().copied().unwrap_or(UNDEF),
            args.get(1).copied().unwrap_or(UNDEF),
        )
    }

    #[method]
    fn has_instance(c: &mut Calls<'_>, receiver: u64, args: &[u64]) -> Result<u64, String> {
        instanceof::ordinary(c, receiver, args.first().copied().unwrap_or(UNDEF)).map(enc_bool)
    }

    #[method]
    fn to_string(c: &mut Calls<'_>, receiver: u64, _: &[u64]) -> Result<u64, String> {
        if !c.callable(receiver) {
            return Err("Function.toString requires a callable receiver.".into());
        }
        // AOT images omit the source text.
        Ok(c.vm
            .alloc_native(NativeCell::string("function () { [native code] }"))?
            .bits)
    }
}
