//! The attributes behind `#[skathi::module]` and `#[skathi::data]`; use them through the `skathi` crate.

use proc_macro::TokenStream;

mod aot;
mod data;
mod direct;
mod module;

/// Selects the calling convention of a compiled Mini operation on the target.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn aot_fn(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let mut function = syn::parse_macro_input!(item as syn::ItemFn);
    function.sig.abi = Some(syn::parse_quote!(extern "sysv64"));
    let x64 = quote::quote!(#[cfg(target_arch = "x86_64")] #function);
    function.sig.abi = Some(syn::parse_quote!(extern "C"));
    quote::quote! {
        #x64
        #[cfg(target_arch = "aarch64")]
        #function
    }
    .into()
}

/// Links a mini runtime class and its Rust methods to the pinned AOT table.
#[doc(hidden)]
#[proc_macro_attribute]
pub fn aot_class(attr: TokenStream, item: TokenStream) -> TokenStream {
    aot::expand(attr.into(), item.into())
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Makes an `impl` block a native module: `skathi::Builder::new().module("notes", Notes { … })`.
///
/// Every `pub fn` taking `&self` is exported under its camelCase name, with its parameter names;
/// `#[task]` runs one on a worker and returns a `Promise`. Private methods and associated functions
/// stay Rust-only. `events(progress = SyncProgress)` declares what `Handle::emit_to` may send.
/// Write `caller: skathi::Caller` in full. The macro treats a bare `Caller` as a data argument.
#[proc_macro_attribute]
pub fn module(attr: TokenStream, item: TokenStream) -> TokenStream {
    module::expand(attr.into(), item.into()).into()
}

/// Derives what a native module's argument, result or event type needs: serde's `Serialize` and
/// `Deserialize` and, with skathi's `types` feature, `skathi::Type`, all through `skathi`'s paths.
#[proc_macro_attribute]
pub fn data(attr: TokenStream, item: TokenStream) -> TokenStream {
    data::expand(attr.into(), item.into()).into()
}

fn crate_path(path: Option<syn::Path>) -> proc_macro2::TokenStream {
    match path {
        Some(path) => quote::quote!(#path),
        None => quote::quote!(::skathi),
    }
}
