//! The app and its workers share a kernel table in the module containing the main image.

use super::{container, field, Image, Json};
use sk_intrinsics::kernel::{image, Kernel, Lane};
use std::io::{self, Read, Write};
use std::sync::OnceLock;

static KERNELS: OnceLock<image::Image> = OnceLock::new();

pub(crate) fn answer_query() {
    if !std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--sk-compile-kernels")
        || crate::payload::embedded_present()
    {
        return;
    }
    if let Err(error) = compile(io::stdin().lock(), io::stdout().lock()) {
        eprintln!("Cannot compile SIMD kernels: {error}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn compile(input: impl Read, mut output: impl Write) -> io::Result<()> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let mut plans = String::new();
    if input.take(LIMIT + 1).read_to_string(&mut plans)? as u64 > LIMIT {
        return Err(io::Error::other("reduce the kernel plans to 4 MiB or less"));
    }
    let bytes = image::build(&plans).map_err(io::Error::other)?;
    output.write_all(&bytes)?;
    output.flush()
}

pub(super) fn prepare(manifest: &Json, image: &Image) -> Result<(), String> {
    let key = "kernelF32Sha256";
    if manifest.get(key).is_none() {
        return Ok(());
    }
    let expected = field(manifest, key)?;
    let (Image::Mapped(app) | Image::Module(app)) = image else {
        return Err("the SIMD kernel section requires a mapped app image".into());
    };
    let section = container::kernels(app).ok_or("missing or invalid SIMD kernel section")?;
    if sk_runtime::redjs::aot::digest_hex(section) != expected {
        return Err("the SIMD kernels differ from the ones built with the app".into());
    }
    // SAFETY: the same trusted manifest as the main image covers these bytes, in the same
    // permanently mapped module. The section must be executable and read-only.
    let kernels =
        unsafe { image::Image::from_mapped(section) }.ok_or("invalid SIMD kernel image")?;
    KERNELS
        .set(kernels)
        .map_err(|_| "the app already loaded its SIMD kernels".into())
}

pub(crate) fn lookup(source: &str) -> Option<Kernel> {
    let kernel = KERNELS.get()?.lookup(source)?;
    if crate::perf::enabled() {
        let name = match (kernel.lane(), kernel.fold()) {
            (Lane::F32, None) => "kernelF32",
            (Lane::F64, None) => "kernelF64",
            (Lane::I32, None) => "kernelI32",
            (Lane::F32, Some(_)) => "reductionF32",
            (Lane::F64, Some(_)) => "reductionF64",
            (Lane::I32, Some(_)) => "reductionI32",
        };
        let suffix = if kernel.has_buffer_entry() {
            ""
        } else {
            " scalar variants"
        };
        eprintln!(
            "[native-aot] bound {} {name}{suffix} from the app image",
            image::ISA.name().to_ascii_uppercase()
        );
    }
    Some(kernel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_query_compiles_only_valid_plans_and_never_returns_partial_output() {
        let mut output = Vec::new();
        compile(&b"3b0\n"[..], &mut output).unwrap();
        assert!(output.is_empty());
        assert!(compile(&b"4b0d31\n4q4\n"[..], &mut output).is_err());
        assert!(output.is_empty());
        compile(&b"4b0d31\n"[..], &mut output).unwrap();
        assert_eq!(output, image::build("4b0d31").unwrap());
    }
}
