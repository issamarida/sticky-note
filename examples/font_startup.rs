//! Measures the two ways to set up fonts: scanning every system font, or loading only
//! the bundled font. Run with `cargo run --release --example font_startup`.
use cosmic_text::{FontSystem, fontdb};
use std::time::Instant;

fn main() {
    let t = Instant::now();
    let mut db = fontdb::Database::new();
    db.load_font_data(include_bytes!("../assets/fonts/Inter-Regular.ttf").to_vec());
    let bundled = FontSystem::new_with_locale_and_db("en-US".into(), db);
    println!(
        "bundled font only: {:?} ({} faces)",
        t.elapsed(),
        bundled.db().len()
    );

    let t = Instant::now();
    let system = FontSystem::new();
    println!(
        "every system font: {:?} ({} faces)",
        t.elapsed(),
        system.db().len()
    );
}
