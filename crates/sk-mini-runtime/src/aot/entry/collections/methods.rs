use super::super::{
    arrays::{self, ProtocolIterator},
    descriptors, keyed, numbers, objects,
};
use super::{
    build, create, entries, hash, iterator_call, normalize, same, size, step, storage, Calls, UNDEF,
};
use crate::aot::abi::js;
use redjs::webapi::util::{dec_f64, enc_bool, enc_f64, enc_i32, NULL};
use std::collections::HashMap;

#[derive(Default)]
struct OrderedKeys {
    keys: Vec<u64>,
    buckets: HashMap<u32, Vec<usize>>,
}

impl OrderedKeys {
    fn insert(&mut self, c: &Calls<'_>, key: u64) -> usize {
        let key = canonical_key(key);
        let bucket = self.buckets.entry(hash(c, key)).or_default();
        if let Some(&i) = bucket
            .iter()
            .find(|&&i| self.keys[i] != 0 && same(c, self.keys[i], key))
        {
            return i;
        }
        let i = self.keys.len();
        self.keys.push(key);
        bucket.push(i);
        i
    }

    fn remove(&mut self, c: &Calls<'_>, key: u64) {
        let key = canonical_key(key);
        if let Some(bucket) = self.buckets.get(&hash(c, key))
            && let Some(&i) = bucket
                .iter()
                .find(|&&i| self.keys[i] != 0 && same(c, self.keys[i], key))
        {
            self.keys[i] = 0;
        }
    }

    fn copy_set(&mut self, c: &Calls<'_>, receiver: u64) -> Result<(), String> {
        for (key, _) in entries(c, receiver)?.1 {
            self.insert(c, key);
        }
        Ok(())
    }

    fn into_set(self, c: &mut Calls<'_>) -> Result<u64, String> {
        let result = create(c, false)?;
        let pairs = self
            .keys
            .into_iter()
            .filter(|&key| key != 0)
            .map(|key| (key, key))
            .collect::<Vec<_>>();
        build(c, result, false, &pairs)?;
        Ok(result)
    }
}

fn canonical_key(key: u64) -> u64 {
    if dec_f64(key).is_some_and(f64::is_nan) {
        enc_f64(f64::NAN)
    } else {
        normalize(key)
    }
}

fn object_key(c: &mut Calls<'_>, value: u64) -> Result<u64, String> {
    let key = descriptors::property_key(c, value)?;
    Ok(enc_i32(key as i32))
}

pub(in crate::aot::entry) fn group_by(
    c: &mut Calls<'_>,
    id: u32,
    args: &[u64],
) -> Result<u64, String> {
    let input = args.first().copied().unwrap_or(UNDEF);
    let callback = args.get(1).copied().unwrap_or(UNDEF);
    if !c.callable(callback) {
        return Err("groupBy requires a callable key selector.".into());
    }
    let symbol = c.bindings.intrinsics[&js::SYMBOL_ITERATOR].bits;
    let method = keyed::read(c, input, symbol)?;
    if !c.callable(method) {
        return Err("groupBy requires an iterable.".into());
    }
    let source = c.host_call(method, input, &[])?;
    let iter = ProtocolIterator::direct(c, source)?;
    let map = id == js::MAP_GROUP_BY;
    let mut keys = OrderedKeys::default();
    let mut groups = Vec::<Vec<u64>>::new();
    let mut index = 0u64;
    while let Some(value) = iter.step(c)? {
        let selected = c
            .host_call(callback, UNDEF, &[value, enc_f64(index as f64)])
            .and_then(|key| if map { Ok(key) } else { object_key(c, key) });
        let key = match selected {
            Ok(key) => key,
            Err(error) => {
                let _ = iter.close(c);
                return Err(error);
            }
        };
        let group = keys.insert(c, key);
        if group == groups.len() {
            groups.push(Vec::new());
        }
        groups[group].push(value);
        index += 1;
        if index == 9_007_199_254_740_991 {
            let _ = iter.close(c);
            return Err("groupBy input exceeds the maximum safe integer length.".into());
        }
    }
    let output = if map {
        create(c, true)?
    } else {
        c.new_object(NULL)?
    };
    let mut pairs = Vec::new();
    for (key, group) in keys.keys.into_iter().zip(groups) {
        let array = arrays::of(c, &group)?;
        if map {
            pairs.push((key, array));
        } else {
            objects::store(c, output, key as u32, array)?;
        }
    }
    if map {
        build(c, output, true, &pairs)?;
    }
    Ok(output)
}

struct SetRecord {
    object: u64,
    size: f64,
    has: u64,
    keys: u64,
}

impl SetRecord {
    fn read(c: &mut Calls<'_>, object: u64) -> Result<Self, String> {
        if !numbers::is_object(c, object) {
            return Err("A Set operation requires a set-like object.".into());
        }
        let key = c.layout.intern(&c.image, "size")?;
        let size = objects::get(c, object, key)?.unwrap_or(UNDEF);
        let size = numbers::coerce(c, size)?.trunc();
        if size.is_nan() || size < 0. {
            return Err("A set-like object requires a nonnegative size.".into());
        }
        let mut method = |name: &str| {
            let key = c.layout.intern(&c.image, name)?;
            objects::get(c, object, key)?
                .filter(|&value| c.callable(value))
                .ok_or_else(|| format!("A set-like object requires a callable {name} method."))
        };
        Ok(Self {
            object,
            size,
            has: method("has")?,
            keys: method("keys")?,
        })
    }

    fn has(&self, c: &mut Calls<'_>, key: u64) -> Result<bool, String> {
        let result = c.host_call(self.has, self.object, &[key])?;
        Ok(c.truthy(result))
    }

    fn keys(&self, c: &mut Calls<'_>) -> Result<ProtocolIterator, String> {
        let iterator = c.host_call(self.keys, self.object, &[])?;
        ProtocolIterator::direct(c, iterator)
    }
}

pub(in crate::aot::entry) fn set_operation(
    c: &mut Calls<'_>,
    id: u32,
    receiver: u64,
    other: u64,
) -> Result<u64, String> {
    if storage(c, receiver)?.0 {
        return Err("Set method requires a Set receiver.".into());
    }
    let other = SetRecord::read(c, other)?;
    let len = dec_f64(size(c, receiver)?).unwrap();
    let mut result = OrderedKeys::default();
    match id {
        js::SET_PROTO_IS_SUBSET_OF if len > other.size => return Ok(enc_bool(false)),
        js::SET_PROTO_IS_SUPERSET_OF if len < other.size => return Ok(enc_bool(false)),
        js::SET_PROTO_DIFFERENCE => {
            result.copy_set(c, receiver)?;
            if len <= other.size {
                for key in &mut result.keys {
                    if other.has(c, *key)? {
                        *key = 0;
                    }
                }
            } else {
                let iter = other.keys(c)?;
                while let Some(key) = iter.step(c)? {
                    result.remove(c, key);
                }
            }
            return result.into_set(c);
        }
        js::SET_PROTO_IS_SUBSET_OF
        | js::SET_PROTO_IS_DISJOINT_FROM
        | js::SET_PROTO_INTERSECTION
            if len <= other.size =>
        {
            let iter = iterator_call(c, js::SET_PROTO_VALUES, receiver)?;
            while let Some(key) = step(c, iter)? {
                let found = other.has(c, key)?;
                if id == js::SET_PROTO_INTERSECTION {
                    if found {
                        result.insert(c, key);
                    }
                } else if found != (id == js::SET_PROTO_IS_SUBSET_OF) {
                    return Ok(enc_bool(false));
                }
            }
            if id != js::SET_PROTO_INTERSECTION {
                return Ok(enc_bool(true));
            }
            return result.into_set(c);
        }
        _ => {}
    }
    let iter = other.keys(c)?;
    if matches!(id, js::SET_PROTO_UNION | js::SET_PROTO_SYMMETRIC_DIFFERENCE) {
        result.copy_set(c, receiver)?;
    }
    while let Some(key) = iter.step(c)? {
        if id == js::SET_PROTO_UNION {
            result.insert(c, key);
            continue;
        }
        let found = entries(c, receiver)?.1.any(|(k, _)| same(c, k, key));
        match id {
            js::SET_PROTO_SYMMETRIC_DIFFERENCE => {
                if found {
                    result.remove(c, key);
                } else {
                    result.insert(c, key);
                }
            }
            js::SET_PROTO_INTERSECTION => {
                if found {
                    result.insert(c, key);
                }
            }
            js::SET_PROTO_IS_SUPERSET_OF | js::SET_PROTO_IS_DISJOINT_FROM => {
                if found != (id == js::SET_PROTO_IS_SUPERSET_OF) {
                    iter.close(c)?;
                    return Ok(enc_bool(false));
                }
            }
            _ => return Err("Unknown Set operation.".into()),
        }
    }
    if matches!(
        id,
        js::SET_PROTO_IS_SUPERSET_OF | js::SET_PROTO_IS_DISJOINT_FROM
    ) {
        return Ok(enc_bool(true));
    }
    result.into_set(c)
}

#[cfg(test)]
mod tests {
    use crate::aot::entry::tests::fixture;

    fn assert_text(source: &str, want: &str) {
        fixture(source, |m, f| {
            // SAFETY: the fixture is a closed zero-argument function returning text.
            let value = unsafe { m.call(f, &[]) }.unwrap_or_else(|e| panic!("{source}: {e}"));
            assert_eq!(m.text(&value).unwrap(), want, "{source}");
        });
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_group_by_keeps_order_and_key_identity() {
        assert_text(
            r#"() {
            const tag=Symbol("group");
            const input=[1,2,3];
            const out=Object.groupBy(input,(n,i)=>{ if(!i)input.push(4); return n%2 ? tag : "__proto__"; });
            return [Object.getPrototypeOf(out)===null,out[tag]?.join(),out["__proto__"]?.join()].join("/");
        }"#,
            "true/1,3/2,4",
        );
        assert_text(
            r#"() {
            const token={};
            const out=Map.groupBy([1,2,3,4,5],(n,i)=> i<2 ? token : i===2 ? -0 : NaN);
            return [out.size,out.get(token)?.join(),out.get(0)?.join(),out.get(NaN)?.join()].join("/");
        }"#,
            "3/1,2/3/4,5",
        );
        assert_text(
            r#"() {
            const out=Object.groupBy("a🦀b",(s,i)=>i%2);
            return [out[0]?.join(),out[1]?.join()].join("/");
        }"#,
            "a,b/🦀",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_set_algebra_handles_set_like_keys_and_order() {
        assert_text(
            r#"() {
            const a=new Set([1,2,3,4]);
            const b=new Map([[3,8],[1,9],[5,7]]);
            return [Array.from(a.union(b)), Array.from(a.intersection(b)), Array.from(a.difference(b)), Array.from(a.symmetricDifference(b)), Array.from(a)].map(x=>x.join()).join("/");
        }"#,
            "1,2,3,4,5/3,1/2,4/2,4,5/1,2,3,4",
        );
        assert_text(
            r#"() {
            const a=new Set([3,1,NaN]);
            const b=new Set([1,NaN,3,2]);
            return [a.isSubsetOf(b),b.isSupersetOf(a),a.isSupersetOf(b),b.isSubsetOf(a),a.isDisjointFrom(b),b.isDisjointFrom(new Set([99])),Array.from(a.intersection(b)).join(),a.difference(b).size].join("/");
        }"#,
            "true/true/false/false/false/true/3,1,NaN/0",
        );
        assert_text(
            r#"() {
            const a=new Set([1,2,3,4]);
            const b={size:2,has:()=>false,keys:()=>[2,2,5,5].values()};
            return Array.from(a.symmetricDifference(b)).join();
        }"#,
            "1,3,4,5",
        );
    }

    #[test]
    #[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
    fn native_set_methods_observe_mutations_and_close_on_short_circuit() {
        assert_text(
            r#"() {
            const a=new Set([1,2]);
            const b={size:4,has:(key:number)=>{if(key===1){a.delete(2);a.add(3)} return true;},keys:()=>[].values()};
            return Array.from(a.intersection(b)).join();
        }"#,
            "1,3",
        );
        assert_text(
            r#"() {
            const a=new Set([1,2]);
            let closed=0;
            const b={size:1,has:()=>false,keys:()=>({
                next:()=>({done:false as const,value:3}),
                return:()=>{closed++;return {done:true as const,value:0};}
            })};
            return [a.isSupersetOf(b),closed].join();
        }"#,
            "false,1",
        );
    }
}
