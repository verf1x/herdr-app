//! What a font looks like: its name, sentences, alphabets, digits and signs,
//! drawn by the file itself whether or not the computer has that font.

use crate::Why;
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::fontdb::Database;
use resvg::usvg::{Options, Tree};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Dots of a point.
const SCALE: f32 = 2.;
const WIDE: usize = 720;

/// `ink`: the colour of the letters, `#rrggbb`. What is behind them shows through.
pub fn specimen(path: &Path, ink: &str, parts: &Path) -> Result<PathBuf, Why> {
    let to = parts.join(format!("specimen-{}.png", ink.trim_start_matches('#')));
    crate::preview::made(to, |part| draw(path, ink, part))
}

fn draw(path: &Path, ink: &str, to: &Path) -> Result<(), Why> {
    let mut fonts = Database::new();
    fonts.load_font_data(fs::read(path)?);
    let family = fonts.faces().next().and_then(|f| f.families.first());
    let family = family.ok_or(Why::NotSuch)?.0.clone();
    let name = family.replace('&', "&amp;").replace('<', "&lt;");
    let name = name.replace('\'', "&apos;");
    let lines = [
        (&*name, 44),
        ("Съешь же ещё этих мягких французских булок", 26),
        ("The quick brown fox jumps over the lazy dog", 26),
        ("АБВГДЕЁЖЗ абвгдеёжз ABCDEFG abcdefg", 26),
        ("0123456789 ₽ $ € % № «» – … { } [ ] =&gt;", 26),
    ];
    let (mut y, mut body) = (0, String::new());
    for (words, size) in lines {
        y += size + 22;
        body += &format!("<text x='4' y='{y}' font-size='{size}'>{words}</text>");
    }
    let drawing = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='{WIDE}' height='{}' \
         font-family='{name}' fill='{ink}'>{body}</svg>",
        y + 24
    );
    let options = Options {
        font_family: family,
        fontdb: Arc::new(fonts),
        ..Options::default()
    };
    let tree = Tree::from_str(&drawing, &options).map_err(|_| Why::Damaged)?;
    let size = tree.size();
    let (wide, high) = (size.width() * SCALE, size.height() * SCALE);
    let mut dots = Pixmap::new(wide as u32, high as u32).ok_or(Why::Damaged)?;
    let scale = Transform::from_scale(SCALE, SCALE);
    resvg::render(&tree, scale, &mut dots.as_mut());
    if dots.data().iter().all(|b| *b == 0) {
        return Err(Why::Empty);
    }
    fs::write(to, dots.encode_png().map_err(|_| Why::Damaged)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_font_shows_itself_in_the_colour_of_the_window() {
        let root = tempfile::tempdir().unwrap();
        let font = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../vendor/ghostty/src/font/res/JetBrainsMonoNoNF-Regular.ttf"
        );
        let path = specimen(Path::new(font), "#336699", root.path()).unwrap();
        let dots = Pixmap::load_png(&path).unwrap();
        assert_eq!(dots.width(), 1440);
        let solid = dots.pixels().iter().find(|p| p.alpha() == 255).unwrap();
        let colour = (solid.red(), solid.green(), solid.blue());
        assert_eq!(colour, (0x33, 0x66, 0x99));
        // Another look is another picture.
        let other = specimen(Path::new(font), "#ffffff", root.path()).unwrap();
        assert_ne!(path, other);
        let no = root.path().join("x.ttf");
        fs::write(&no, "no").unwrap();
        assert_eq!(
            specimen(&no, "#ffffff", &root.path().join("p")),
            Err(Why::NotSuch)
        );
    }
}
