use sk_mini_runtime::aot::{entry::Instance, Image};
use std::fs;

fn main() -> Result<(), String> {
    let bytes = fs::read("entry.image").map_err(|e| e.to_string())?;
    let entry = fs::read_to_string("entry.image.entries")
        .map_err(|e| e.to_string())?
        .lines()
        .next()
        .and_then(|line| line.parse().ok())
        .ok_or("Missing AOT entry")?;
    let image = Image::parse(&bytes)?;
    let mut instance = Box::new(Instance::new(&image)?);
    // SAFETY: the test runner supplies a trusted SDK image and the owner stays pinned.
    unsafe {
        let context = instance.context();
        instance.evaluate(entry)?;
        instance.collect(true);
        redjs::web::checkpoint(context);
    }
    instance.after_wave();
    let value = instance
        .global("__sk_aot_probe")
        .ok_or("Missing mini probe")?;
    println!("{}", instance.text(&value)?);
    if std::env::args().nth(1).as_deref() == Some("--inspect") {
        println!("{}", instance.stats());
    }
    Ok(())
}
