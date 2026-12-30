//! Read-only, offline inventory. Run with "cargo run -p verity-core --example inspect".
use verity_core::{
    linux::{Platform, discover, known_index},
    state::{Paths, Settings, load},
};
fn main() -> anyhow::Result<()> {
    let p = Paths::current()?;
    let settings = Settings::read(&p)?;
    let index = known_index(&load(&p.receipt_file(), 4 * 1024 * 1024)?);
    let host = Platform::current();
    println!("{}", host.description());
    for item in discover(&p, &settings, &index, true) {
        println!(
            "{} · {} · {} · {} · {}",
            item.app.name(),
            item.method.label(),
            item.local_version(),
            item.architecture,
            item.confidence
        );
    }
    Ok(())
}
