#![no_main]

use libfuzzer_sys::fuzz_target;
use sk_isolate::{wire, BYTE_LIMIT};
use std::cell::Cell;

fn decode(input: &[u8]) {
    let remaining = Cell::new(BYTE_LIMIT.saturating_sub(input.len()));
    let admitted = Cell::new(0);
    let result = wire::decode_from(
        input,
        wire::Sender::Helper,
        size_of::<Vec<u8>>(),
        &mut |bytes| {
            let Some(left) = remaining.get().checked_sub(bytes) else {
                return false;
            };
            remaining.set(left);
            admitted.set(admitted.get() + bytes);
            true
        },
        |parts| {
            let bytes = parts.bytes.to_vec();
            let buffers: Vec<Vec<u8>> = parts
                .buffers
                .into_iter()
                .map(|b| b.bytes.to_vec())
                .collect();
            let owned = bytes.capacity()
                + buffers.capacity() * size_of::<Vec<u8>>()
                + buffers.iter().map(Vec::capacity).sum::<usize>();
            assert!(owned <= admitted.get());
            (bytes, buffers)
        },
    );
    if let Ok((_, cost)) = result {
        assert_eq!(cost, admitted.get());
    }
}

fuzz_target!(|input: &[u8]| {
    let mut pipe = input;
    if let Ok(n) = wire::read_length(&mut pipe)
        && let Some(frame) = pipe.get(..n)
    {
        decode(frame);
    }
    decode(input);
});
