use super::*;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fresh(limits: Limits) -> (Store, Dir) {
    let dir = std::env::temp_dir().join(format!("sk-outbox-{}", uuid::Uuid::new_v4().simple()));
    (Store::new(dir.clone(), limits), Dir(dir))
}

fn entry(category: &str, body: &[u8]) -> Entry {
    Entry {
        url: "https://example.test/api/1/envelope/".into(),
        headers: vec![(
            "content-type".into(),
            "application/x-sentry-envelope".into(),
        )],
        body: body.to_vec(),
        category: category.into(),
        rewrite_sent_at: true,
    }
}

const DAY: u64 = 86_400_000;

#[test]
fn entries_come_back_oldest_first_and_whole() {
    let (store, _dir) = fresh(LIMITS);
    let body = b"{\"sent_at\":\"x\"}\n\x00\xff binary\n".to_vec();
    store.write(&entry("session", b"second"), 2_000).unwrap();
    store.write(&entry("error", &body), 1_000).unwrap();
    let pending = store.pending(3_000);
    assert_eq!(
        pending
            .iter()
            .map(|p| (p.created, p.category.as_str()))
            .collect::<Vec<_>>(),
        vec![(1_000, "error"), (2_000, "session")]
    );
    let claimed = store.claim(&pending[0].name, 3_000).unwrap();
    assert_eq!(claimed.read("error").unwrap(), entry("error", &body));
}

#[test]
fn a_claimed_entry_is_nobody_elses_until_released_or_finished() {
    let (store, dir) = fresh(LIMITS);
    store.write(&entry("error", b"a"), 1_000).unwrap();
    let name = store.pending(1_000)[0].name.clone();
    let claimed = store.claim(&name, 1_000).unwrap();
    assert!(store.claim(&name, 1_000).is_none());
    assert!(store.pending(1_000).is_empty());
    claimed.release();
    assert_eq!(store.pending(1_000).len(), 1);
    store.claim(&name, 1_000).unwrap().finish();
    assert!(store.pending(1_000).is_empty());
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
}

#[test]
fn a_claim_left_by_a_dead_process_goes_back_in_the_queue() {
    let (store, _dir) = fresh(LIMITS);
    store.write(&entry("error", b"a"), 1_000).unwrap();
    let name = store.pending(1_000)[0].name.clone();
    let _lost = store.claim(&name, 1_000).unwrap();
    assert!(store.pending(1_000 + 60_000).is_empty());
    let back = store.pending(1_000 + STALE_CLAIM.as_millis() as u64 + 1);
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].name, name);
}

#[test]
fn the_oldest_go_first_past_the_count_and_size_limits() {
    let (store, _dir) = fresh(Limits {
        entries: 3,
        ..LIMITS
    });
    for t in 1..=5 {
        store.write(&entry("error", b"x"), t * 1_000).unwrap();
    }
    let kept: Vec<u64> = store.pending(10_000).iter().map(|p| p.created).collect();
    assert_eq!(kept, vec![3_000, 4_000, 5_000]);

    let (store, _dir) = fresh(Limits {
        bytes: 2_500,
        ..LIMITS
    });
    for t in 1..=4 {
        store
            .write(&entry("error", &[b'x'; 1_000]), t * 1_000)
            .unwrap();
    }
    let kept: Vec<u64> = store.pending(10_000).iter().map(|p| p.created).collect();
    assert_eq!(kept, vec![3_000, 4_000]);
}

#[test]
fn an_entry_past_the_age_limit_is_dropped() {
    let (store, _dir) = fresh(LIMITS);
    store.write(&entry("error", b"old"), DAY).unwrap();
    store.write(&entry("error", b"new"), 20 * DAY).unwrap();
    let kept: Vec<u64> = store.pending(32 * DAY).iter().map(|p| p.created).collect();
    assert_eq!(kept, vec![20 * DAY]);
}

#[test]
fn clear_drops_everything_queued() {
    let (store, _dir) = fresh(LIMITS);
    store.write(&entry("error", b"a"), 1_000).unwrap();
    store.write(&entry("session", b"b"), 2_000).unwrap();
    store.clear();
    assert!(store.pending(3_000).is_empty());
}

#[test]
fn sent_at_is_set_in_the_first_line_only() {
    let body = b"{\"event_id\":\"e1\",\"sent_at\":\"2020-01-01T00:00:00.000Z\"}\n{\"type\":\"event\",\"sent_at\":\"keep\"}\n{}";
    let out = rewrite_sent_at(body, "2026-12-03T10:00:00.000Z").unwrap();
    let text = String::from_utf8(out).unwrap();
    let (head, rest) = text.split_once('\n').unwrap();
    let head: serde_json::Value = serde_json::from_str(head).unwrap();
    assert_eq!(head["sent_at"], "2026-12-03T10:00:00.000Z");
    assert_eq!(head["event_id"], "e1");
    assert_eq!(rest, "{\"type\":\"event\",\"sent_at\":\"keep\"}\n{}");

    assert!(rewrite_sent_at(b"{\"event_id\":\"e1\"}\n{}", "now").is_none());
    assert!(rewrite_sent_at(b"not json\n{\"sent_at\":1}", "now").is_none());
    assert_eq!(
        rewrite_sent_at(b"{\"sent_at\":null}", "now").unwrap(),
        b"{\"sent_at\":\"now\"}"
    );
}

#[test]
fn the_server_decides_what_is_tried_again_and_when() {
    let now = imf_fixdate("Thu, 03 Dec 2026 10:00:00 GMT").unwrap();
    assert_eq!(outcome(200, None, now), Outcome::Done);
    assert_eq!(outcome(400, Some("60"), now), Outcome::Done);
    assert_eq!(outcome(413, None, now), Outcome::Done);
    assert_eq!(outcome(0, None, now), Outcome::Retry(None));
    assert_eq!(outcome(503, None, now), Outcome::Retry(None));
    assert_eq!(
        outcome(429, Some(" 120 "), now),
        Outcome::Retry(Some(Duration::from_secs(120)))
    );
    assert_eq!(
        outcome(503, Some("Thu, 03 Dec 2026 10:01:30 GMT"), now),
        Outcome::Retry(Some(Duration::from_secs(90)))
    );
    assert_eq!(
        outcome(429, Some("Thu, 03 Dec 2026 09:00:00 GMT"), now),
        Outcome::Retry(Some(Duration::ZERO))
    );
    assert_eq!(outcome(429, Some("soon"), now), Outcome::Retry(None));
    assert_eq!(
        outcome(429, Some("18446744073709551615"), now),
        Outcome::Retry(Some(Duration::from_secs(3600)))
    );
}

#[test]
fn backoff_doubles_from_one_second_to_five_minutes() {
    let steps: Vec<u64> = (1..=11).map(|n| backoff(n).as_secs()).collect();
    assert_eq!(steps, vec![1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
}

#[test]
fn times_are_rfc_3339_utc() {
    let ms = imf_fixdate("Thu, 03 Dec 2026 10:01:30 GMT").unwrap() + 42;
    assert_eq!(rfc3339(ms), "2026-12-03T10:01:30.042Z");
}
