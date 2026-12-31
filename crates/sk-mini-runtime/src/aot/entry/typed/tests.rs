use super::{dec_f64, NativeCell};
use crate::aot::entry::tests::fixture;

fn numbers(source: &str, expected: &[f64]) {
    fixture(source, |m, f| {
        // SAFETY: the fixture creates its own local buffers and returns a plain numeric array.
        let result = unsafe { m.call(f, &[]) }.unwrap();
        m.collect(true);
        let Some(NativeCell::Array(a)) = m.vm.native_cell(result.bits) else {
            panic!("Expected an array result");
        };
        let actual: Vec<_> = a.elements().map(|x| dec_f64(x).unwrap()).collect();
        assert_eq!(actual, expected);
    });
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn bigint_views_share_words_and_convert_without_number_rounding() {
    numbers(
        r#"() {
        const signed = new BigInt64Array([-1n, 9007199254740993n, 0n]);
        const unsigned = new BigUint64Array(signed.buffer);
        unsigned[2] = 18446744073709551618n;
        const view = new DataView(signed.buffer);
        const copy = new BigUint64Array(signed);
        const sorted = signed.slice().sort();
        const mapped = unsigned.map(n => n + 1n);
        const out = [
            unsigned[0] === 18446744073709551615n,
            signed[2] === 2n,
            view.getBigInt64(8, true) === 9007199254740993n,
            copy[0] === unsigned[0],
            sorted[0] === -1n && sorted[1] === 2n,
            mapped[0] === 0n && mapped[1] === 9007199254740994n,
            Object.getOwnPropertyDescriptor(signed, "0")?.value === -1n
        ];
        let failed = false;
        try { new Uint32Array(3).set(signed as unknown as Uint32Array); }
        catch (e) { failed = e instanceof TypeError; }
        out.push(failed);
        return out.map(v => v ? 1 : 0);
    }"#,
        &[1.; 8],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn non_extensible_bigint_views_keep_existing_elements_writable() {
    numbers(
        r#"() {
        const signed = new BigInt64Array([1n]);
        const unsigned = new BigUint64Array([1n]);
        Object.preventExtensions(signed);
        Object.preventExtensions(unsigned);
        return [
            Reflect.set(signed, "0", -2n), signed[0] === -2n,
            Reflect.set(unsigned, "0", 2n), unsigned[0] === 2n,
            Reflect.set({}, "0", 3n, unsigned), unsigned[0] === 3n,
            !Reflect.set(signed, "tag", 1)
        ].map(v => v ? 1 : 0);
    }"#,
        &[1.; 7],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_writes_distinguish_target_and_receiver_bounds() {
    numbers(
        r#"() {
        const target = new BigInt64Array([1n]);
        const shorter = new BigUint64Array(0);
        const other = {};
        let calls = 0;
        const value = { valueOf() { ++calls; return 2n; } };
        Object.preventExtensions(target);
        return [
            !Reflect.set(target, "0", value, shorter),
            Reflect.set(target, "1", value, other),
            !Object.hasOwn(other, "1"), calls === 0,
            Reflect.set(target, "1", value), calls === 1,
            target[0] === 1n
        ].map(v => v ? 1 : 0);
    }"#,
        &[1.; 7],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn bigint_element_writes_skip_proxy_prototypes() {
    numbers(
        r#"() {
        const view = new BigInt64Array([1n]);
        let calls = 0;
        Object.setPrototypeOf(view, new Proxy({}, { set() { ++calls; return false; } }));
        return [Reflect.set(view, "0", 2n) ? 1 : 0, view[0] === 2n ? 1 : 0, calls];
    }"#,
        &[1., 1., 0.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_species_respects_constructor_getters_and_custom_views() {
    numbers(
        r#"() {
        const bytes = new Uint8Array([10, 20, 30]);
        let calls = 0;
        Object.defineProperty(bytes, "constructor", {
            get() { ++calls; return { [Symbol.species]: Uint16Array }; }
        });
        const sub = bytes.slice(1);
        const mapped = bytes.map(x => x + 256);
        const selected = bytes.filter(x => x !== 20);
        return [calls, sub.BYTES_PER_ELEMENT, sub[0], mapped[2], selected[1]];
    }"#,
        &[3., 2., 20., 286., 30.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_slice_keeps_the_requested_length_across_species_resizes() {
    numbers(
        r#"() {
        const buffer = new ArrayBuffer(4, {maxByteLength: 8});
        const source = new Uint8Array(buffer);
        source.set([2, 4, 6, 8]);
        Object.defineProperty(source, "constructor", {
            get() { buffer.resize(2); return undefined; }
        });
        const shrunk = source.slice(-3);
        const tracking = new Uint8Array(buffer);
        Object.defineProperty(tracking, "constructor", {
            get() { buffer.resize(8); return { [Symbol.species]: Uint8Array }; }
        });
        const grown = tracking.slice(1);
        return [shrunk.length, shrunk[0], shrunk[1] ?? -1, shrunk[2] ?? -1, grown.length, grown[0]];
    }"#,
        &[3., 4., 0., 0., 1., 4.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_slice_reads_overlapping_species_results_in_order() {
    numbers(
        r#"() {
        const bytes = new Uint8Array([1, 2, 3, 4]);
        Object.defineProperty(bytes, "constructor", { value: {
            [Symbol.species]: function(n: number) { return new Uint8Array(bytes.buffer, 1, n); }
        }});
        const a = bytes.slice(0, 3);
        const source = new Uint8Array([255, 2, 3, 4]);
        Object.defineProperty(source, "constructor", { value: {
            [Symbol.species]: function(n: number) { return new Int8Array(source.buffer, 1, n); }
        }});
        const b = source.slice(0, 3);
        const words = new BigInt64Array([-1n, 2n, 3n]);
        Object.defineProperty(words, "constructor", { value: {
            [Symbol.species]: function(n: number) { return new BigUint64Array(words.buffer, 8, n); }
        }});
        const c = words.slice(0, 2);
        return [a[0], a[1], a[2], b[0], b[1], b[2], c[1] === 18446744073709551615n ? 1 : 0];
    }"#,
        &[1., 1., 1., -1., -1., -1., 1.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn typed_subarray_keeps_the_original_offset_across_species_resizes() {
    numbers(
        r#"() {
        const buffer = new ArrayBuffer(12, {maxByteLength: 16});
        const source = new Uint16Array(buffer, 4, 4);
        Object.defineProperty(source, "constructor", {
            get() { buffer.resize(8); return { [Symbol.species]: Uint8Array }; }
        });
        const first = source.subarray(1, 3);
        const empty = source.subarray();
        return [first.byteOffset, first.length, source.byteOffset, empty.byteOffset, empty.length];
    }"#,
        &[6., 2., 0., 4., 0.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn large_buffer_views_share_the_last_page() {
    numbers(
        r#"() {
        const n = 16 * 1024 * 1024;
        const buffer = new ArrayBuffer(n);
        const bytes = new Uint8Array(buffer);
        const words = new Uint32Array(buffer);
        const last = words.length - 1;
        words[last] = 0x12345678;
        bytes[n - 1] = 0x40;
        return [bytes.length, words.length, bytes[n - 4], words[last], bytes[0]];
    }"#,
        &[16777216., 4194304., 120., 0x40345678 as f64, 0.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn large_word_array_counts_bytes_and_rejects_oversized_storage() {
    numbers(
        r#"() {
        const words = new Uint32Array(20 * 1024 * 1024);
        words[words.length - 1] = 42;
        const tail = words.subarray(-1);
        let length: number;
        try { length = new Uint32Array(32 * 1024 * 1024 + 1).byteLength; } catch { length = -1; }
        return [words.byteLength, tail.byteOffset, tail[0], length];
    }"#,
        &[83886080., 83886076., 42., -1.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_buffer_data_view_direct_access() {
    numbers(
        r#"() {
        const b = new ArrayBuffer(16);
        const t = new Uint8Array(b);
        const d = new DataView(b, 1, 13);
        d.setUint16(0,0x1234);
        d.setFloat64(2,-13.5,true);
        d.setInt8(10,-1);
        return [b.byteLength,d.byteLength,d.byteOffset,d.getUint16(0,true),
            t[1],t[2],d.getFloat64(2,true),d.getInt8(10),t[11],
            ArrayBuffer.isView(t)?1:0,ArrayBuffer.isView(d)?1:0,ArrayBuffer.isView(b)?1:0];
    }"#,
        &[
            16.,
            13.,
            1.,
            0x3412 as f64,
            18.,
            52.,
            -13.5,
            -1.,
            255.,
            1.,
            1.,
            0.,
        ],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn data_view_range_errors_respect_coercion_order() {
    numbers(
        r#"() {
        const buffer = new ArrayBuffer(8);
        const view = new DataView(buffer);
        const result = [];
        const value = { valueOf() { result.push(1); return 42; } } as unknown as number;
        for (const index of [-1, Infinity, 2 ** 53, 2 ** 32, 5]) {
            try { view.setUint32(index, value); }
            catch (e) { result.push(e instanceof RangeError ? 2 : 0); }
        }
        try { view.setUint32(-Infinity, 39); }
        catch (e) { result.push(e instanceof RangeError ? 2 : 0); }
        result.push(view.getUint32(0));
        try { view.getBigInt64(1); }
        catch (e) { result.push(e instanceof RangeError ? 3 : 0); }
        result.push(view.getUint32(4));
        buffer.transfer();
        try { view.getBigInt64(1); }
        catch (e) { result.push(e instanceof TypeError ? 4 : 0); }
        return result;
    }"#,
        &[2., 2., 2., 1., 2., 1., 2., 2., 0., 3., 0., 4.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_buffer_data_view_dynamic_access() {
    fixture(
        r#"(set:string, get:string, x:number) {
        const d = new DataView(new ArrayBuffer(12),1);
        d[set](1,x,true);
        return d[get](1,true);
    }"#,
        |m, f| {
            for (ty, x, expected) in [
                ("Int8", 255., -1.),
                ("Uint8", -1., 255.),
                ("Int16", -4., -4.),
                ("Uint16", -1., 65535.),
                ("Int32", 2_147_483_648., -2_147_483_648.),
                ("Uint32", -1., 4294967295.),
                ("Float16", 1.00048828125, 1.),
                ("Float32", 1.125, 1.125),
                ("Float64", 1.1, 1.1),
            ] {
                let set = m.string(&format!("set{ty}")).unwrap();
                let get = m.string(&format!("get{ty}")).unwrap();
                // SAFETY: all accesses are inside the eleven-byte view.
                let value =
                    unsafe { m.call(f, &[set, get, crate::aot::Value::number(x)]) }.unwrap();
                assert_eq!(value.as_number(), Some(expected), "{ty}");
                m.collect(true);
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_buffer_big_int_roundtrip() {
    fixture(
        r#"(write:string,read:string,x:string) {
        const d = new DataView(new ArrayBuffer(10),1);
        d[write](1,BigInt(x),true);
        return d[read](1,true).toString();
    }"#,
        |m, f| {
            for (write, read, x, expected) in [
                ("setBigInt64", "getBigUint64", "-1", "18446744073709551615"),
                (
                    "setBigUint64",
                    "getBigInt64",
                    "9223372036854775808",
                    "-9223372036854775808",
                ),
            ] {
                let args = [write, read, x].map(|s| m.string(s).unwrap());
                // SAFETY: the eight-byte range ends exactly at the end of the view.
                let value = unsafe { m.call(f, &args) }.unwrap();
                assert_eq!(m.text(&value).unwrap(), expected);
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn retained_bytes_plateau_after_collecting_transferred_views() {
    fixture(
        r#"() {
            const source = new ArrayBuffer(65536, {maxByteLength: 131072});
            const old = new Uint8Array(source);
            const moved = source.transferToFixedLength(65536);
            return [old, new Uint8Array(moved), new Uint32Array(moved, 16), new DataView(moved)];
        }"#,
        |m, f| {
            m.collect(true);
            let baseline = m.stats();
            let mut cached = None;
            for i in 0..64 {
                // SAFETY: the returned array roots every view until its handle is dropped.
                let result = unsafe { m.call(f, &[]) }.unwrap();
                for full in [false, true] {
                    m.collect(full);
                    let live = m.stats();
                    for field in ["typedBytes", "buffers", "localBufferBytes", "extraMemory"] {
                        assert_eq!(
                            live[field],
                            baseline[field].as_u64().unwrap() + 65536,
                            "{field}"
                        );
                    }
                }
                drop(result);
                m.collect(true);
                let released = m.stats();
                for field in ["typedBytes", "buffers", "extraMemory", "propertyCacheBytes"] {
                    assert_eq!(released[field], baseline[field], "{field}");
                }
                if i >= 8 {
                    let bytes = released["cageCachedBytes"].as_u64().unwrap();
                    assert_eq!(bytes, *cached.get_or_insert(bytes));
                }
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_buffer_resize_tracks_aliases_and_detach() {
    numbers(
        r#"() {
        const b = new ArrayBuffer(8,{maxByteLength:16});
        const a = new Uint8Array(b,1);
        const t = new Uint16Array(b,2,2);
        a[0]=42; a[4]=17;
        b.resize(3);
        const lengths = [a.length,t.length];
        b.resize(12);
        const n = [a.length,t.length,a[4],t.byteOffset,b.maxByteLength];
        const copy = b.slice(1,3);
        const moved = b.transfer(10);
        const fixed = moved.transferToFixedLength(4);
        return [lengths[0],lengths[1],n[0],n[1],n[2],n[3],n[4],b.detached?1:0,b.byteLength,a.length,t.length,
            moved.detached?1:0, fixed.resizable?1:0, fixed.byteLength,new Uint8Array(fixed)[1],new Uint8Array(copy)[0]];
    }"#,
        &[
            2., 0., 11., 2., 0., 2., 16., 1., 0., 0., 0., 1., 0., 4., 42., 42.,
        ],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn to_reversed_copies_bigint_words_without_boxing_each_element() {
    fixture(
        r#"() {
            const source = new BigInt64Array(4096);
            source[0] = -1n;
            source[4095] = 9007199254740993n;
            Object.defineProperty(source, "constructor", { get() { throw new Error("species"); } });
            const copy = source.toReversed();
            return copy[0] === 9007199254740993n && copy[4095] === -1n &&
                source[0] === -1n && source.buffer !== copy.buffer;
        }"#,
        |m, f| {
            let before = m.vm.stats()["peakSlots"].as_u64().unwrap();
            // SAFETY: the fixture only accesses its own typed arrays.
            let result = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(result.as_bool(), Some(true));
            let growth = m.vm.stats()["peakSlots"].as_u64().unwrap() - before;
            assert!(growth < 4096, "allocated {growth} additional slots");
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn to_reversed_preserves_nan_payload_and_negative_zero() {
    numbers(
        r#"() {
            const words = new Uint32Array([0x7fc01234, 0x80000000]);
            const floats = new Float32Array(words.buffer);
            const bits = new Uint32Array(floats.toReversed().buffer);
            return [bits[0], bits[1]];
        }"#,
        &[0x8000_0000u32 as f64, 0x7fc0_1234 as f64],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_typed_copy_sort_subarray_and_with() {
    numbers(
        r#"() {
        const a = new Uint8Array([30,2,1,7,5]);
        const b = a.subarray(0,3);
        a.set(b,1);
        const snapshot = a.slice();
        b.copyWithin(1,0,2);
        const changed = a.with(-1,260).toReversed().toSorted();
        const sorted = a.sort((x,y)=>y-x);
        return [snapshot[0],snapshot[1],snapshot[2],snapshot[3],snapshot[4],
            changed[0],changed[1],changed[2],changed[4],sorted[0],sorted[3],sorted[4],b[1]];
    }"#,
        &[30., 30., 2., 1., 5., 1., 4., 30., 30., 30., 5., 1., 30.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_typed_traversal_and_iterator() {
    numbers(
        r#"() {
        const a = new Uint8Array([2,4,6,8]);
        const b = a.map((v,i)=>v+i).filter(v=>v>4);
        const it = b.entries();
        const first = it.next().value!;
        return [b.length, b.at(-1), b.reduce((x,y)=>x+y,0),b.findLastIndex(x=>x<10),
            first[0], first[1], b.values().next().value, b.keys().next().value,
            b.indexOf(8), b.lastIndexOf(5),b.some(v=>v>10)?1:0,b.every(v=>v>4)?1:0];
    }"#,
        &[3., 11., 24., 1., 0., 5., 5., 0., 1., 0., 1., 1.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_typed_buffer_remains_alive_after_gc() {
    fixture(
        "() { return new Uint8Array([1,2,3,4]).subarray(1,3); }",
        |m, f| {
            // SAFETY: the result is a two-element view over a four-byte allocation.
            let view = unsafe { m.call(f, &[]) }.unwrap();
            let handle = m.vm.host_value(view.bits).unwrap();
            m.collect(true);
            assert_eq!(m.vm.aot_typed_get(handle, 0).and_then(dec_f64), Some(2.));
            assert_eq!(m.vm.aot_typed_get(handle, 1).and_then(dec_f64), Some(3.));
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_uint8_dynamic_codecs_roundtrip() {
    fixture(
        r#"(from:string, to:string, text:string) {
            const bytes = Uint8Array[from](text, {alphabet:"base64url"});
            return bytes[to]({alphabet:"base64url",omitPadding:true});
        }"#,
        |m, f| {
            for (from, to, input, expected) in [
                ("fromHex", "toBase64", "FBff", "-_8"),
                ("fromBase64", "toHex", "  - _8=\n", "fbff"),
                ("fromBase64", "toHex", "YQ", "61"),
                ("fromHex", "toBase64", "", ""),
            ] {
                let args = [from, to, input].map(|s| m.string(s).unwrap());
                // SAFETY: the fixture decodes into a fresh, bounded Uint8Array.
                let result = unsafe { m.call(f, &args) }.unwrap();
                m.collect(true);
                assert_eq!(m.text(&result).unwrap(), expected);
            }
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_uint8_set_from_partial_chunks_and_offset_view() {
    fixture(
        r#"() {
            const bytes = new Uint8Array(7);
            const part = bytes.subarray(1,6);
            const x = part.setFromHex("FFeeddccbbAA");
            const y = part.setFromBase64("Y WJjZA", {lastChunkHandling:"stop-before-partial"});
            const z = part.subarray(3).setFromBase64("YWJj");
            return [x.read,x.written,y.read,y.written,z.read,z.written,bytes.toHex(),part.toBase64()].join("|");
        }"#,
        |m, f| {
            // SAFETY: all writes are bounded by the view, which shares storage with the result source.
            let result = unsafe { m.call(f, &[]) }.unwrap();
            assert_eq!(
                m.text(&result).unwrap(),
                "10|5|5|3|0|0|00616263ccbb00|YWJjzLs="
            );
        },
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_typed_from_and_of() {
    numbers(
        r#"() {
            const a = Uint8Array.of(256, -1, 3.5);
            const b = Uint16Array.from(a, (value, i) => value * 2 + i);
            return [a[0], a[1], a[2], b[0], b[1], b[2]];
        }"#,
        &[0., 255., 3., 0., 511., 8.],
    );
}

#[test]
#[ignore = "requires the SDK's sk-aot in SK_AOT_COMPILER"]
fn native_view_arguments_follow_numeric_coercion() {
    numbers(
        r#"() {
            const box = (value:number) => ({valueOf: () => value}) as unknown as number;
            const one = box(1);
            const b = new ArrayBuffer(box(5));
            const bytes = new Uint8Array(b, one);
            const data = new DataView(b, one);
            const val = box(259);
            data.setUint16(one,val,true);
            const n = data.getUint16(one,true);
            bytes.fill(val,one,2);
            bytes.set([val],3);
            const copy = bytes.with(one, box(4));
            return [bytes.length, bytes.byteOffset, n, bytes[0],bytes[1],bytes[2],bytes[3],copy[1]];
        }"#,
        &[4., 1., 259., 0., 3., 1., 3., 4.],
    );
}
