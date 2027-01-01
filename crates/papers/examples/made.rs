//! What files are made into, and how long it takes:
//! `cargo run --release -p papers --example made -- <file>…`

use papers::{Made, kind, look, make, parts};
use std::path::Path;
use std::time::Instant;

fn main() {
    let all = std::env::temp_dir().join("papers-made");
    for name in std::env::args().skip(1) {
        let path = Path::new(&name);
        let Some(kind) = kind(path).or(look(path)) else {
            println!("{name}: a text");
            continue;
        };
        let parts = parts(
            &all,
            path,
            papers::Stamp::from(&path.metadata().expect("a file")),
        )
        .expect("a folder");
        let start = Instant::now();
        let made = make(path, kind, None, &parts);
        let took = start.elapsed();
        let told = match made {
            Err(why) => format!("{why:?}"),
            Ok(Made::Page(text)) => format!("a page of {} letters: {text:.400}", text.len()),
            Ok(Made::Picture(path)) => format!("a picture {}", path.display()),
            Ok(Made::Film(film)) => format!("{film:?}"),
            Ok(Made::Sound(long)) => format!("a sound of {long:?} s"),
            Ok(Made::Tables(tables)) => {
                let table = |t: &papers::Table| {
                    let row = |r| (0..t.width(r).min(8)).map(move |c| t.cell(r, c));
                    let head = |r| row(r).collect::<Vec<_>>().join(" | ");
                    let rows: Vec<_> = (0..t.rows().min(4)).map(head).collect();
                    format!(
                        "\n  {:?}, {:?} rows\n    {}",
                        t.name,
                        t.total,
                        rows.join("\n    ")
                    )
                };
                tables.iter().map(table).collect()
            }
            Ok(Made::Pages(mut pages)) => {
                let (tell, told) = std::sync::mpsc::channel();
                let count = pages.sizes.len();
                pages.want((0..count.min(5)).map(|n| (n, 1600)).collect());
                pages.start(papers::Slots::default(), move |leaf| _ = tell.send(leaf));
                let drawn = (0..count.min(5)).map(|_| {
                    let start = Instant::now();
                    let leaf = told.recv().expect("a page");
                    format!("{:?} in {:?}", leaf.size, start.elapsed())
                });
                format!("{count} pages, {}", drawn.collect::<Vec<_>>().join(", "))
            }
        };
        println!("{name}: {took:?}, {told}");
    }
}
