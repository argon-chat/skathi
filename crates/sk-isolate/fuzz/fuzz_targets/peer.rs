#![no_main]

use libfuzzer_sys::fuzz_target;
use sk_isolate::{peer::Peer, Answer, Frame, Packet};
use std::collections::{BTreeMap, BTreeSet};

fn packet(handle: Option<u64>) -> Packet<()> {
    Packet {
        clone: (),
        handles: handle.into_iter().map(|id| (0, id)).collect(),
    }
}

fuzz_target!(|input: &[u8]| {
    let mut peer = Peer::default();
    let grants = BTreeMap::new();
    peer.receive(&Frame::<()>::Ready, &grants, false).unwrap();
    let mut pending = BTreeSet::new();
    let mut leases = [0usize; 16];
    for (index, op) in input.chunks_exact(2).take(512).enumerate() {
        let h = usize::from(op[1] & 15);
        let handle = h as u64 + 1;
        let request = u64::from(op[1] >> 4) + 1;
        let (actual, expected) = match op[0] % 4 {
            0 => {
                if !pending.insert(request) {
                    continue;
                }
                leases[h] += 1;
                (
                    peer.sent(&Frame::Call(
                        request,
                        "m".into(),
                        "f".into(),
                        packet(Some(handle)),
                    )),
                    true,
                )
            }
            1 => {
                let accepted = leases[h] > 0;
                if accepted {
                    leases[h] -= 1;
                }
                (
                    peer.receive(&Frame::<()>::Release(handle, 1), &grants, false),
                    accepted,
                )
            }
            2 => {
                let id = index as u64 + 1;
                let result = peer.receive(&Frame::Invoke(id, handle, packet(None)), &grants, false);
                if result.is_ok() {
                    peer.sent(&Frame::Settled(id, Answer::Value(packet(None))))
                        .unwrap();
                }
                (result, leases[h] > 0)
            }
            _ => (
                peer.receive(
                    &Frame::Settled(request, Answer::Value(packet(None))),
                    &grants,
                    false,
                ),
                pending.remove(&request),
            ),
        };
        assert_eq!(actual.is_ok(), expected);
        if actual.is_err() {
            break;
        }
    }
});
