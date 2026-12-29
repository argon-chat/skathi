use proc_macro2::TokenStream;
use quote::quote;
use syn::{
    ext::IdentExt, parse::Parser, punctuated::Punctuated, Ident, ImplItem, ItemImpl, Meta, Token,
};

fn collect_cfg(meta: &Meta, conditions: &mut Vec<TokenStream>) -> syn::Result<()> {
    if meta.path().is_ident("cfg") {
        let predicate = &meta.require_list()?.tokens;
        conditions.push(quote!(all(#predicate)));
    } else if meta.path().is_ident("cfg_attr") {
        meta.require_list()?
            .parse_args_with(|input: syn::parse::ParseStream<'_>| {
                let predicate: syn::Expr = input.parse()?;
                input.parse::<Token![,]>()?;
                let mut nested = Vec::new();
                for attr in input.parse_terminated(|input| input.parse::<Meta>(), Token![,])? {
                    collect_cfg(&attr, &mut nested)?;
                }
                if !nested.is_empty() {
                    conditions.push(quote!(any(not(#predicate), all(#(#nested),*))));
                }
                Ok(())
            })?;
    }
    Ok(())
}

pub(super) fn expand(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let names = Punctuated::<Ident, Token![,]>::parse_terminated.parse2(attr)?;
    let mut implementation: ItemImpl = syn::parse2(item)?;
    let ty = &implementation.self_ty;
    if names.is_empty() || implementation.trait_.is_some() {
        return Err(syn::Error::new_spanned(
            ty,
            "expected an inherent impl with at least one AOT class",
        ));
    }
    let mut methods = Vec::new();
    let mut dispatch = None;
    let mut call = None;
    let mut construct = None;
    for member in &mut implementation.items {
        let ImplItem::Fn(function) = member else {
            continue;
        };
        let handler = &function.sig.ident;
        let handler_path = quote!(<#ty>::#handler);
        let mut conditions = Vec::new();
        for attr in &function.attrs {
            collect_cfg(&attr.meta, &mut conditions)?;
        }
        let gate = (!conditions.is_empty()).then(|| quote!(#[cfg(all(#(#conditions),*))]));
        let optional = |f: TokenStream| match &gate {
            None => quote!(Some(#f)),
            Some(gate) => quote!({
                #gate { Some(#f) }
                #[cfg(not(all(#(#conditions),*)))] { None }
            }),
        };
        let arity = function.sig.inputs.len();
        let mut keep = Vec::new();
        for attr in function.attrs.drain(..) {
            let path = attr.path();
            let prototype = path.is_ident("method") || path.is_ident("getter");
            let getter = path.is_ident("getter");
            if path.is_ident("dispatch") {
                attr.meta.require_path_only()?;
                if dispatch.replace(optional(handler_path.clone())).is_some() {
                    return Err(syn::Error::new_spanned(
                        attr,
                        "duplicate AOT class dispatcher",
                    ));
                }
                continue;
            }
            let mut keys = Vec::new();
            if path.is_ident("constructor") || path.is_ident("call") {
                attr.meta.require_path_only()?;
                let slot = if path.is_ident("call") {
                    &mut call
                } else {
                    &mut construct
                };
                let f = match arity {
                    2 => quote!(|c, _, _, args| #handler_path(c, args)),
                    4 => handler_path.clone(),
                    _ => {
                        return Err(syn::Error::new_spanned(
                            &function.sig,
                            "invalid AOT constructor signature",
                        ))
                    }
                };
                if slot.replace(optional(f)).is_some() {
                    return Err(syn::Error::new_spanned(attr, "duplicate AOT class entry"));
                }
                continue;
            } else if prototype || path.is_ident("static_method") {
                if matches!(attr.meta, Meta::Path(_)) {
                    let label = crate::module::camel_case(&handler.to_string());
                    keys.push(quote!(SPEC.member(#label, #prototype, #getter)));
                } else {
                    let names = attr.parse_args_with(|input: syn::parse::ParseStream<'_>| {
                        input.parse_terminated(Ident::parse_any, Token![,])
                    })?;
                    if names.is_empty() {
                        return Err(syn::Error::new_spanned(
                            attr,
                            "expected at least one AOT method name",
                        ));
                    }
                    for name in names {
                        let label = name.unraw().to_string();
                        keys.push(quote!(SPEC.member(#label, #prototype, #getter)));
                    }
                }
            } else {
                keep.push(attr);
                continue;
            }
            let call = match (prototype, arity) {
                (_, 4) => handler_path.clone(),
                (true, 3) => quote!(|c, _, receiver, args| #handler_path(c, receiver, args)),
                (false, 2) => quote!(|c, _, _, args| #handler_path(c, args)),
                _ => {
                    return Err(syn::Error::new_spanned(
                        &function.sig,
                        "invalid AOT handler signature",
                    ))
                }
            };
            for key in keys {
                methods.push(quote!(#gate (#key, #call)));
            }
        }
        function.attrs = keep;
    }
    let fallback = dispatch.unwrap_or_else(|| quote!(None));
    let call = call.unwrap_or_else(|| quote!(None));
    let construct = construct.unwrap_or_else(|| quote!(None));
    let registrations = names.iter().map(|name| {
        quote! {
            const _: () = {
                const SPEC: &crate::aot::entry::builtin::Class = &crate::aot::abi::builtin::#name;
                ::inventory::submit! {
                    crate::aot::entry::builtin::Registration {
                        spec: SPEC,
                        call: #call,
                        construct: #construct,
                        methods: &[#(#methods),*],
                        fallback: #fallback,
                    }.checked()
                }
            };
        }
    });
    Ok(quote! { #implementation #(#registrations)* })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_names_and_duplicate_dispatchers() {
        let empty = quote!(impl C { #[method()] fn f(c: C, this: u64, args: &[u64]) {} });
        assert!(expand(quote!(Object), empty).is_err());
        let twice = quote!(impl C { #[dispatch] fn f() {} #[dispatch] fn g() {} });
        assert!(expand(quote!(Object), twice).is_err());
    }

    #[test]
    fn infers_js_method_and_getter_names() {
        let item = quote!(impl C {
            #[method] fn to_string(c:C, this:u64, args:&[u64]) {}
            #[getter] fn byte_length(c:C, this:u64, args:&[u64]) {}
            #[static_method] fn is_array(c:C, args:&[u64]) {}
        });
        let result = expand(quote!(C), item).unwrap().to_string();
        for name in ["toString", "byteLength", "isArray"] {
            assert!(result.contains(&format!("{name:?}")));
        }
    }

    #[test]
    fn accepts_js_keywords_and_multiple_classes() {
        let item = quote!(impl C { #[static_method(for, try)] fn f(c:C, id:u32, this:u64, args:&[u64]) {} });
        let result = expand(quote!(First, Second), item).unwrap();
        let tree: syn::File = syn::parse2(result).unwrap();
        assert_eq!(tree.items.len(), 3);
    }
}
