use sk_storage::partition::Local;
use std::time::Instant;

#[test]
#[ignore]
fn full_area_io() {
    const LIMIT: usize = 16 << 20;
    for (name, ch) in [("ascii", "x"), ("cjk", "漢")] {
        let folder = std::env::temp_dir().join(format!("sk-storage-{}-{name}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let initial = Local::open(folder.clone(), Some(false)).unwrap();
        initial
            .area
            .set("k", ch.repeat(LIMIT / 2 - 3), LIMIT)
            .unwrap();
        initial.area.set("m", "0".into(), LIMIT).unwrap();
        initial.flush().unwrap();
        drop(initial);
        for i in 0..11 {
            let start = Instant::now();
            let local = Local::open(folder.clone(), Some(false)).unwrap();
            let open = start.elapsed();
            assert_eq!(local.area.keys().len(), 2);
            local
                .area
                .set("m", ((i + 1) % 2).to_string(), LIMIT)
                .unwrap();
            let start = Instant::now();
            local.flush().unwrap();
            let flush = start.elapsed();
            eprintln!("{name} open {open:?} flush {flush:?}");
        }
        std::fs::remove_file(folder.join("localStorage.json")).unwrap();
        std::fs::remove_dir(folder).unwrap();
    }
}
