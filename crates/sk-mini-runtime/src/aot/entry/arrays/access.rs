use super::super::{keyed, objects, proxy};
use super::{enc_i32, position, Calls, NativeCell, UNDEF};
use crate::aot::abi::js;
#[cfg(test)]
use crate::aot::abi::op;

pub(in crate::aot::entry) fn length(c: &mut Calls<'_>, base: u64) -> Result<usize, String> {
    if let Some(view) = super::super::typed::view(c, base)
        && !c.vm.native_cells.members.contains_key(&base)
    {
        return c
            .vm
            .typed_len(view)
            .ok_or_else(|| "Missing typed array storage.".into());
    }
    if let Some(len) = keyed::read_length(c, base) {
        return Ok(len as u32 as usize);
    }
    let key = c.layout.intern(&c.image, "length")?;
    let value = objects::get(c, base, key)?.unwrap_or(UNDEF);
    let len = position(c, value)?.max(0) as usize;
    if len > 1_000_000 {
        return Err("Array-like receiver exceeds the mini array budget.".into());
    }
    Ok(len)
}

// Avoid interning a name for every hole. Accessors and Object.prototype
// properties already have a key, but Array.prototype can have raw elements.
pub(super) fn plain_hole(c: &mut Calls<'_>, base: u64, index: usize) -> bool {
    let array = c.bindings.intrinsics[&js::ARRAY_PROTOTYPE].bits;
    let object = c.bindings.intrinsics[&js::OBJECT_PROTOTYPE].bits;
    objects::parent(c, base) == array
        && matches!(c.vm.native_cell(array), Some(NativeCell::Array(a)) if index >= a.len())
        && objects::parent(c, array) == object
        && objects::parent(c, object) == super::NULL
        && c.layout.lookup(&c.image, &index.to_string()).is_none()
}

// Missing elements stay holes for HasProperty-based methods. Methods using
// Get must instead run the get trap even when the property does not exist.
pub(in crate::aot::entry) fn element(
    c: &mut Calls<'_>,
    base: u64,
    index: usize,
    check: bool,
) -> Result<u64, String> {
    if let Some(view) = super::super::typed::view(c, base) {
        return Ok(
            super::super::typed::read(c, view, index)?.unwrap_or(if check { 0 } else { UNDEF }),
        );
    }
    match c.vm.native_cell(base) {
        Some(NativeCell::Array(a)) => {
            let value = a.elements().nth(index).unwrap_or(0);
            if value != 0 {
                return Ok(value);
            }
            if plain_hole(c, base, index) {
                return Ok(if check { 0 } else { UNDEF });
            }
        }
        Some(NativeCell::String(_)) => return keyed::read(c, base, enc_i32(index as i32)),
        _ => {}
    }
    let key = c.layout.intern(&c.image, &index.to_string())?;
    if check && !objects::has(c, base, key)? {
        return Ok(0);
    }
    Ok(objects::get(c, base, key)?.unwrap_or(UNDEF))
}

pub(super) fn is_array(c: &Calls<'_>, source: u64) -> bool {
    matches!(
        c.vm.native_cell(proxy::target(c, source)),
        Some(NativeCell::Array(_))
    )
}

pub(super) fn spreadable(c: &mut Calls<'_>, source: u64) -> Result<bool, String> {
    if matches!(
        c.vm.native_cell(source),
        None | Some(NativeCell::String(_) | NativeCell::Symbol(_))
    ) {
        return Ok(false);
    }
    let symbol = c.bindings.intrinsics[&js::SYMBOL_IS_CONCAT_SPREADABLE].bits;
    let flag = keyed::read(c, source, symbol)?;
    Ok(if flag == UNDEF {
        is_array(c, source)
    } else {
        c.truthy(flag)
    })
}

pub(super) fn species(c: &mut Calls<'_>, base: u64, len: usize) -> Result<Option<u64>, String> {
    if is_array(c, base) {
        let key = c.layout.intern(&c.image, "constructor")?;
        if let Some(ctor) = objects::get(c, base, key)?
            && ctor != UNDEF
        {
            if !super::super::numbers::is_object(c, ctor) {
                return Err("The array constructor must be an object.".into());
            }
            let symbol = c.bindings.intrinsics[&js::SYMBOL_SPECIES].bits;
            let species = keyed::read(c, ctor, symbol)?;
            if !matches!(species, UNDEF | super::NULL)
                && species != c.bindings.intrinsics[&js::ARRAY].bits
            {
                return super::super::classes::construct(
                    c,
                    species,
                    species,
                    &[enc_i32(len as i32)],
                )
                .map(Some);
            }
        }
    }
    Ok(None)
}

pub(super) fn define(
    c: &mut Calls<'_>,
    target: u64,
    index: usize,
    value: u64,
) -> Result<(), String> {
    let key = c.layout.intern(&c.image, &index.to_string())?;
    super::super::descriptors::define_field(c, target, key, value)
}

pub(super) fn finish(c: &mut Calls<'_>, target: u64, len: usize) -> Result<u64, String> {
    let key = c.layout.intern(&c.image, "length")?;
    objects::put(c, target, key, enc_i32(len as i32))?;
    Ok(target)
}

pub(super) fn at(c: &mut Calls<'_>, base: u64, index: u64) -> Result<u64, String> {
    let len = length(c, base)? as i64;
    let mut i = position(c, index)?;
    if i < 0 {
        i += len;
    }
    if !(0..len).contains(&i) {
        return Ok(UNDEF);
    }
    element(c, base, i as usize, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aot::{
        entry::{arrays::tests::elements, tests::fixture},
        Value,
    };

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_concat_keeps_holes_distinct_from_undefined() {
        fixture(
            "(a:unknown[], b:unknown[], n:number) { return a.slice(0,n).concat(b ?? []); }",
            |m, f| {
                assert!(m.image.uses(op::ARRAY_CONCAT_GENERIC));
                let a = super::super::Array::new(&[enc_i32(1), 0, UNDEF]).unwrap();
                let b = super::super::Array::new(&[enc_i32(2), 0]).unwrap();
                let a = m.vm.alloc_native(NativeCell::Array(a)).unwrap();
                let b = m.vm.alloc_native(NativeCell::Array(b)).unwrap();
                // SAFETY: the two sparse arrays remain rooted throughout the slice and concatenation.
                let result =
                    unsafe { m.call(f, &[a.clone(), b.clone(), Value::number(3.)]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_i32(1), 0, UNDEF, enc_i32(2), 0]);
                assert_eq!(elements(m, &a), [enc_i32(1), 0, UNDEF]);
                assert_eq!(elements(m, &b), [enc_i32(2), 0]);
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_concat_honours_spreadable_overrides() {
        fixture(
            r#"(a:unknown[], k:string, b:unknown[] & { [Symbol.isConcatSpreadable]?: boolean }) {
                const part = {0:7, 2:9, length:4, [Symbol.isConcatSpreadable]:true};
                b[Symbol.isConcatSpreadable] = false;
                return a[k](b,part,undefined,"abc");
              }"#,
            |m, f| {
                let a = m.array(&[]).unwrap();
                let b = m.array(&[Value::number(4.)]).unwrap();
                let identity = b.bits;
                let key = m.string("concat").unwrap();
                // SAFETY: the two spreadable flags are own properties on rooted objects.
                let result = unsafe { m.call(f, &[a, key, b]) }.unwrap();
                m.collect(true);
                let values = elements(m, &result);
                assert_eq!(values.len(), 7);
                assert_eq!(
                    &values[..6],
                    &[identity, enc_i32(7), 0, enc_i32(9), 0, UNDEF]
                );
                assert!(matches!(
                    m.vm.native_cell(identity),
                    Some(NativeCell::Array(_))
                ));
                assert!(
                    matches!(m.vm.native_cell(values[6]), Some(NativeCell::String(s)) if s.try_text().as_deref()==Some("abc"))
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_array_concat_observes_proxy_membership() {
        fixture(
            r#"(a:number[], k:string) {
                const p = new Proxy(a, {
                  get(t,key,r) {
                      if (key === Symbol.isConcatSpreadable) return true;
                      if (key === "length") return 3;
                      if (key === "2") return 42;
                      return Reflect.get(t,key,r);
                  },
                  has(t,key) { return key === "2"; }
                });
                return [0][k](p);
              }"#,
            |m, f| {
                let a = m.array(&[Value::number(8.)]).unwrap();
                let key = m.string("concat").unwrap();
                // SAFETY: the read-only traps expose three positions and a single present value.
                let result = unsafe { m.call(f, &[a, key]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_i32(0), 0, 0, enc_i32(42)]);
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_proxy_array_map_observes_virtual_length_and_skips_holes() {
        fixture(
            r#"(a:number[], k:string) {
              const trace:string[] = [];
              const p = new Proxy(a, {
                  get(t,key,r) {
                      if (typeof key === "string") trace.push("g" + key);
                      if (key === "length") return 3;
                      if (key === "2") return 7;
                      return Reflect.get(t,key,r);
                  },
                  has(t,key) {
                      if (typeof key === "string") trace.push("h" + key);
                      return key !== "1";
                  }
              });
              const output = p[k]((v:number,i:number,src:number[]) => src === p ? v+i : -1);
              return [output,trace];
          }"#,
            |m, f| {
                let a = m.array(&[Value::number(1.), Value::number(2.)]).unwrap();
                let key = m.string("map").unwrap();
                // SAFETY: the proxy traps only observe reads and append to a local trace array.
                let result = unsafe { m.call(f, &[a, key]) }.unwrap();
                m.collect(true);
                let pair = elements(m, &result);
                let Some(NativeCell::Array(output)) = m.vm.native_cell(pair[0]) else {
                    panic!("Expected a mapped array")
                };
                assert_eq!(
                    output.elements().collect::<Vec<_>>(),
                    [enc_i32(1), 0, enc_i32(9)]
                );
                let Some(NativeCell::Array(trace)) = m.vm.native_cell(pair[1]) else {
                    panic!("Expected a trap trace")
                };
                let names = trace
                    .elements()
                    .map(|v| match m.vm.native_cell(v) {
                        Some(NativeCell::String(s)) => s.to_string_lossy(),
                        _ => panic!("Expected a trap key"),
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    names,
                    [
                        "gmap",
                        "glength",
                        "gconstructor",
                        "h0",
                        "g0",
                        "h1",
                        "h2",
                        "g2"
                    ]
                );
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_proxy_array_search_distinguishes_get_and_has() {
        fixture(
            r#"(a:number[], k:string) {
              const p = new Proxy(a, {
                  get(t,key,r) {
                      if (key === "0") return 7;
                      return Reflect.get(t,key,r);
                  },
                  has() {return false;}
              });
              return p[k](7);
          }"#,
            |m, f| {
                let a = m.array(&[Value::number(1.)]).unwrap();
                for (name, expected) in [
                    ("includes", redjs::webapi::util::TRUE),
                    ("indexOf", enc_i32(-1)),
                    ("lastIndexOf", enc_i32(-1)),
                ] {
                    let key = m.string(name).unwrap();
                    // SAFETY: each search uses the same boxed source and two read-only traps.
                    let result = unsafe { m.call(f, &[a.clone(), key]) }.unwrap();
                    assert_eq!(result.bits, expected);
                }
            },
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_proxy_array_spread_and_forwarded_slice() {
        fixture(
            r#"(a:number[]) {
              const p = new Proxy(a, {
                  get(t,key,r) {
                      if (key === "length") return 2;
                      if (key === "1") return 5;
                      return Reflect.get(t,key,r);
                  }
              });
              return [...p];
          }"#,
            |m, f| {
                let a = m.array(&[Value::number(1.)]).unwrap();
                // SAFETY: the iterator reads two boxed integers through a proxy.
                let result = unsafe { m.call(f, &[a]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_i32(1), enc_i32(5)]);
            },
        );
        fixture(
            r#"(a:number[], k:string) {
              const p = new Proxy(a,{});
              return p[k](0);
          }"#,
            |m, f| {
                let a = m.array(&[Value::number(1.), Value::number(2.)]).unwrap();
                let key = m.string("slice").unwrap();
                // SAFETY: an empty handler forwards all operations to the rooted array.
                let result = unsafe { m.call(f, &[a, key]) }.unwrap();
                assert_eq!(elements(m, &result), [enc_i32(1), enc_i32(2)]);
            },
        );
    }
}
