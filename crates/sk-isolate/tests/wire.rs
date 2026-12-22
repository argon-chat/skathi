use sk_isolate::{peer::Peer, wire, Answer, Exit, Frame, Packet, Source, Thrown};
use std::collections::BTreeMap;

struct Clone(Vec<u8>, Vec<Vec<u8>>);
impl wire::CloneData for Clone {
    fn bytes(&self) -> &[u8] {
        &self.0
    }
    fn buffer_count(&self) -> usize {
        self.1.len()
    }
    fn buffer(&self, i: usize) -> wire::Result<wire::Buffer<'_>> {
        Ok(wire::Buffer {
            bytes: &self.1[i],
            maximum: None,
        })
    }
}

fn packet(handle: bool) -> Packet<Clone> {
    Packet {
        clone: Clone(b"RJS\x01\x00\x12\x01\x0a\x00\x01\x0f".to_vec(), vec![]),
        handles: if handle { vec![(0, 9)] } else { vec![] },
    }
}

#[test]
fn frames_round_trip_through_a_length_prefixed_pipe() {
    let src = || Source {
        text: "export default 1".into(),
        url: "plugin:main".into(),
    };
    let err = || Thrown {
        name: "TypeError".into(),
        message: "invalid value".into(),
        stack: "frame".into(),
    };
    for frame in [
        Frame::Ready,
        Frame::Failed("error".into()),
        Frame::Define("main".into(), src()),
        Frame::Import(1, "main".into()),
        Frame::Evaluate(1, src()),
        Frame::Call(1, "main".into(), "f".into(), packet(true)),
        Frame::Get(1, "main".into(), "v".into()),
        Frame::HostCall(1, "host:x".into(), "f".into(), packet(false)),
        Frame::Resolve(1, "main".into(), "ref".into()),
        Frame::Resolved(1, Ok(src())),
        Frame::Resolved(1, Err("unknown".into())),
        Frame::Invoke(1, 2, packet(true)),
        Frame::Release(2, 3),
        Frame::Settled(1, Answer::Value(packet(true))),
        Frame::Settled(1, Answer::Module("m".into(), vec!["f".into()])),
        Frame::Settled(1, Answer::Memory(1, 2, 3)),
        Frame::Settled(1, Answer::Heap(7, vec![0x1f, 0x8b, 0])),
        Frame::Settled(1, Answer::Error(err())),
        Frame::Settled(1, Answer::ModuleError("unknown".into())),
        Frame::Message(packet(false)),
        Frame::Console(2, "text".into()),
        Frame::Uncaught(err()),
        Frame::Memory(1),
        Frame::Heap(1),
        Frame::ForgetHeap,
        Frame::Exit(Exit::Closed),
        Frame::SlotAcquire(0, 1),
        Frame::SlotReceive(u32::MAX, u64::MAX),
        Frame::SlotCancel(1, 2),
        Frame::SlotSend(0, 1023, 0, u32::MAX),
        Frame::SlotSend(2, 0, u64::MAX, 0),
        Frame::SlotRelease(0, 5),
        Frame::SlotDecline(1, 0),
        Frame::SlotLease(0, 3, 2, None),
        Frame::SlotLease(0, 4, 1, Some((4096, 7))),
        Frame::PoolClose(0),
    ] {
        let bytes = wire::encode(&frame, wire::encode_clone).unwrap();
        let mut out = Vec::new();
        wire::write_frame(&mut out, &bytes).unwrap();
        let mut input = out.as_slice();
        assert_eq!(wire::read_length(&mut input).unwrap(), input.len());
        let (round, _) = wire::decode(input, |p| {
            Clone(
                p.bytes.to_vec(),
                p.buffers.into_iter().map(|b| b.bytes.to_vec()).collect(),
            )
        })
        .unwrap();
        assert_eq!(wire::encode(&round, wire::encode_clone).unwrap(), bytes);
        for i in 0..bytes.len() {
            assert!(wire::decode(&bytes[..i], |_| ()).is_err());
        }
    }
}

#[test]
fn rejects_invalid_lengths_keys_views_references_depth_and_types() {
    let validate = |v: &[u8]| {
        let mut root = b"RJS\x01\x00\x12\x01\x0a\x00".to_vec();
        root.extend_from_slice(v);
        root.push(15);
        wire::validate_clone(&root, &[])
    };
    for v in [
        &[0x12, 0xff, 0xff, 0xff, 0xff, 15][..],
        &[0x21, 0, 1],
        &[0x15, 8, 0, 8, 0],
        &[0x39, 8, 0, 0],
        &[0x10, 50],
        &[0x10, 0],
        &[0x40, 0],
        &[0x12, 0, 10, 5, 1, 15],
        &[0x12, 0, 8, 6, 108, 101, 110, 103, 116, 104, 1, 15],
        &[0x22, 2, 0, 3, 0x20, 1, 0],
        &[0x22, 2, 0, 1, 0x10, 1],
        &[9, 100, 0],
        &[0x1c, 8, 0],
    ] {
        assert!(validate(v).is_err(), "{v:?}");
    }
    let mut deep = vec![0x17; 120];
    deep.extend(std::iter::repeat_n(15, 120));
    assert!(validate(&deep).is_err());
    assert!(validate(&[0x12, 1, 10, 0, 0x10, 1, 15]).is_ok());
    assert!(validate(&[0x22, 2, 0, 3, 0x20, 2, 1, 2]).is_ok());
    assert!(wire::read_length(&mut [0xffu8; 4].as_slice()).is_err());
    assert!(wire::decode(&[1, 1, 0, 0, 0, 0xff], |_| ()).is_err());
}

#[test]
fn clone_rejections_distinguish_limits_from_unsupported_values() {
    use wire::CloneError::*;
    let check = |value: &[u8]| {
        let mut bytes = b"RJS\x01\x00\x12\x01\x0a\x00".to_vec();
        bytes.extend_from_slice(value);
        bytes.push(15);
        wire::validate_clone_detailed(&bytes, &[])
    };
    for depth in [96, 97] {
        let mut nested = vec![0x17; depth];
        nested.extend(std::iter::repeat_n(15, depth));
        assert_eq!(check(&nested).err(), (depth > 96).then_some(Depth(96)));
    }
    for nodes in [16384, 16385] {
        let mut set = vec![0x17];
        set.extend([0x11, 15].repeat(nodes - 1));
        set.push(15);
        assert_eq!(check(&set).err(), (nodes > 16384).then_some(Nodes(16384)));
    }
    assert_eq!(check(&[0x21, 0, 1]), Err(ResizableBuffer));
    assert_eq!(check(&[0x15, 8, 0, 8, 0]), Err(RegExp));
    assert_eq!(check(&[0xff]), Err(Invalid));
}

#[test]
fn dispatch_checks_granted_leases_request_ids_and_directions() {
    let mut p = Peer::default();
    let grants = BTreeMap::new();
    p.receive(&Frame::<Clone>::Ready, &grants, false).unwrap();
    assert!(p
        .receive(&Frame::Invoke(1, 9, packet(false)), &grants, false)
        .is_err());
    p.sent(&Frame::Call(2, "m".into(), "f".into(), packet(true)))
        .unwrap();
    p.receive(&Frame::Invoke(1, 9, packet(false)), &grants, false)
        .unwrap();
    assert!(p
        .receive(&Frame::Invoke(1, 9, packet(false)), &grants, false)
        .is_err());
    p.sent(&Frame::Settled(1, Answer::Value(packet(false))))
        .unwrap();
    p.receive(&Frame::<Clone>::Release(9, 1), &grants, false)
        .unwrap();
    assert!(p
        .receive(&Frame::<Clone>::Release(9, 1), &grants, false)
        .is_err());
    assert!(p
        .receive(&Frame::Invoke(3, 9, packet(false)), &grants, false)
        .is_err());
    assert!(p
        .receive(
            &Frame::HostCall(4, "host:x".into(), "f".into(), packet(false)),
            &grants,
            false
        )
        .is_err());
    assert!(p
        .receive(
            &Frame::Settled(5, Answer::Value(packet(false))),
            &grants,
            false
        )
        .is_err());
    assert!(p
        .receive(&Frame::<Clone>::Memory(8), &grants, false)
        .is_err());
}

#[test]
fn array_property_keys_follow_ecmascript_index_bounds() {
    for (key, valid) in [
        ("4294967294", false),
        ("4294967295", true),
        ("4294967296", true),
        ("0123", true),
        ("0", false),
    ] {
        for wide in [false, true] {
            let mut clone = b"RJS\x01\x00\x12\x01\x0a\x00\x12\x00".to_vec();
            clone.extend([if wide { 9 } else { 8 }, key.len() as u8]);
            for byte in key.bytes() {
                clone.push(byte);
                if wide {
                    clone.push(0);
                }
            }
            clone.extend([1, 15, 15]);
            assert_eq!(wire::validate_clone(&clone, &[]).is_ok(), valid, "{key}");
        }
    }
}

#[test]
fn attachment_peak_is_admitted_before_materialization() {
    let mut packet = packet(false);
    packet.clone.1 = vec![Vec::new(); 1000];
    let bytes = wire::encode(&Frame::Message(packet), wire::encode_clone).unwrap();
    let available = bytes.len() + 1000 * (size_of::<wire::Buffer>() + 16);
    let mut reserved = bytes.len();
    let converted = std::cell::Cell::new(false);
    let result = wire::decode_from(
        &bytes,
        wire::Sender::Helper,
        128,
        &mut |n| {
            if n > available - reserved {
                return false;
            }
            reserved += n;
            true
        },
        |_| converted.set(true),
    );
    assert!(result.is_err());
    assert!(!converted.get());
    assert!(reserved <= available);
}
