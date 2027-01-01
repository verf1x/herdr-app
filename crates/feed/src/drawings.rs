//! Mermaid diagrams, drawn here without a browser: each becomes an SVG on the
//! disk, and from there on it is a picture like any other.
//! After herdr-kit, `src/diagram.rs` at a473c25 (MIT).

use crate::lang::book as tr;
use crate::look::Look;
use gpui::{App, Entity, Global, Hsla, Rgba, Task, prelude::*};
use mermaid_rs_renderer::{RenderOptions, Theme, render_strict};
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io};

/// The time of one grows much faster than the number of its arrows.
const LETTERS: usize = 20_000;
const LINES: usize = 300;
/// Drawn at once: each takes a core for as long as it lasts.
const AT_ONCE: usize = 2;
const LONG: Duration = Duration::from_secs(8);
/// One that was not looked at for so long is drawn anew.
const OLD: Duration = Duration::from_secs(7 * 86_400);

/// Whether a block of code with this word after its fence is one.
pub(crate) fn is_diagram(language: &str) -> bool {
    let first = language.split([' ', '{', ',']).next();
    first.is_some_and(|w| w.eq_ignore_ascii_case("mermaid"))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Drawing {
    /// The picture is in this file.
    Here(String),
    Coming,
    /// Why it can't be drawn.
    None(String),
}

/// The colours of a diagram: it knows no transparent ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Inks {
    text: u32,
    line: u32,
    fill: u32,
    border: u32,
    soft: u32,
    note: u32,
    hues: [u32; 8],
}

impl Inks {
    fn of(look: Look) -> Self {
        let back = Rgba::from(look.back);
        let solid = |color: Hsla| {
            let color = Rgba::from(color);
            let part = |over: f32, under: f32| {
                let mixed = over * color.a + under * (1. - color.a);
                (mixed * 255.).round() as u32
            };
            part(color.r, back.r) << 16 | part(color.g, back.g) << 8 | part(color.b, back.b)
        };
        Self {
            text: solid(look.text),
            line: solid(look.muted),
            fill: solid(look.raised),
            border: solid(look.focus),
            soft: solid(look.back),
            note: solid(look.selected),
            hues: look.hues().map(solid),
        }
    }

    fn theme(self) -> Theme {
        let c = |c: u32| format!("#{c:06x}");
        let mut t = Theme::mermaid_default();
        t.font_family =
            "Helvetica, Arial, DejaVu Sans, Liberation Sans, Noto Sans, sans-serif".into();
        t.font_size = 14.;
        t.background = "none".into();
        for text in [
            &mut t.primary_text_color,
            &mut t.text_color,
            &mut t.pie_title_text_color,
            &mut t.pie_legend_text_color,
            &mut t.git_commit_label_color,
            &mut t.git_tag_label_color,
        ] {
            *text = c(self.text);
        }
        for fill in [
            &mut t.primary_color,
            &mut t.sequence_actor_fill,
            &mut t.secondary_color,
            &mut t.tertiary_color,
            &mut t.sequence_activation_fill,
            &mut t.git_tag_label_background,
        ] {
            *fill = c(self.fill);
        }
        for border in [
            &mut t.primary_border_color,
            &mut t.sequence_actor_border,
            &mut t.cluster_border,
            &mut t.sequence_note_border,
            &mut t.sequence_activation_border,
            &mut t.git_tag_label_border,
        ] {
            *border = c(self.border);
        }
        for line in [&mut t.line_color, &mut t.sequence_actor_line] {
            *line = c(self.line);
        }
        for soft in [
            &mut t.edge_label_background,
            &mut t.cluster_background,
            &mut t.git_commit_label_background,
            &mut t.pie_stroke_color,
            &mut t.pie_outer_stroke_color,
        ] {
            *soft = c(self.soft);
        }
        t.sequence_note_fill = c(self.note);
        let hues = self.hues.iter().cycle();
        for (to, hue) in t.pie_colors.iter_mut().zip(hues.clone()) {
            *to = c(*hue);
        }
        for (to, hue) in t.git_colors.iter_mut().zip(hues) {
            *to = c(*hue);
        }
        t.git_branch_label_colors.fill(c(self.soft));
        t.pie_section_text_color = c(self.soft);
        t.pie_opacity = 1.;
        t
    }
}

/// Every diagram of the application.
pub struct Drawings {
    folder: PathBuf,
    all: HashMap<u64, Drawing>,
    works: usize,
    waits: VecDeque<(u64, String, Inks)>,
    deadlines: HashMap<u64, Task<()>>,
}

struct Here(Entity<Drawings>);

impl Global for Here {}

impl Drawings {
    /// Tells whoever watches it that one more is drawn.
    pub fn of(cx: &mut App) -> Entity<Self> {
        if let Some(here) = cx.try_global::<Here>() {
            return here.0.clone();
        }
        let drawings = cx.new(|_| Self {
            folder: std::env::temp_dir().join("herdr-native-drawings"),
            all: HashMap::new(),
            works: 0,
            waits: VecDeque::new(),
            deadlines: HashMap::new(),
        });
        cx.set_global(Here(drawings.clone()));
        drawings
    }

    /// Where they lie.
    pub fn keep_in(folder: PathBuf, cx: &mut App) {
        Self::of(cx).update(cx, |drawings, _| drawings.folder = folder);
    }

    fn key(source: &str, inks: Inks, version: &str) -> u64 {
        let mut hash = DefaultHasher::new();
        (source, inks, version, 2u8).hash(&mut hash);
        hash.finish()
    }

    pub fn see(source: &str, look: Look, cx: &mut App) -> Drawing {
        let inks = Inks::of(look);
        let id = Self::key(source, inks, env!("CARGO_PKG_VERSION"));
        let drawings = Self::of(cx);
        if let Some(drawing) = drawings.read(cx).all.get(&id) {
            return drawing.clone();
        }
        drawings.update(cx, |drawings, cx| {
            if is_too_big(source) {
                let error = Drawing::None(too_big().to_owned());
                drawings.all.insert(id, error.clone());
                return error;
            }
            drawings.queue(id, source, inks, cx);
            drawings.next(cx);
            Drawing::Coming
        })
    }

    fn queue(&mut self, id: u64, source: &str, inks: Inks, cx: &mut Context<Self>) {
        self.all.insert(id, Drawing::Coming);
        self.waits.push_back((id, source.to_owned(), inks));
        // Time in the queue is part of the wait. Expiry hides a slow
        // result, but cannot give its worker to another drawing yet.
        let timer = cx.background_executor().timer(LONG);
        let late = cx.spawn(async move |drawings, cx| {
            timer.await;
            let words = tr::DIAGRAM_TAKES_TOO_LONG_TO_DRAW.get();
            let _ = drawings.update(cx, |drawings, cx| {
                drawings.put(id, Drawing::None(words.to_owned()), cx);
            });
        });
        self.deadlines.insert(id, late);
    }

    fn take(&mut self) -> Option<(u64, String, Inks)> {
        if self.works >= AT_ONCE {
            return None;
        }
        while let Some(job) = self.waits.pop_front() {
            if self.deadlines.contains_key(&job.0) {
                self.works += 1;
                return Some(job);
            }
        }
        None
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        while let Some((id, source, inks)) = self.take() {
            let path = self.folder.join(format!("{id:016x}.svg"));
            let draw: Task<_> = cx.background_spawn(async move { draw(&source, inks, path) });
            cx.spawn(async move |drawings, cx| {
                let drawn = draw.await;
                let _ = drawings.update(cx, |drawings, cx| {
                    drawings.works -= 1;
                    let drawn = match drawn {
                        Ok(path) => Drawing::Here(path.to_string_lossy().into_owned()),
                        Err(why) => Drawing::None(why),
                    };
                    drawings.put(id, drawn, cx);
                    drawings.next(cx);
                });
            })
            .detach();
        }
    }

    fn put(&mut self, id: u64, drawing: Drawing, cx: &mut Context<Self>) {
        if self.deadlines.remove(&id).is_some() {
            self.all.insert(id, drawing);
            cx.notify();
        }
    }
}

pub(crate) fn is_too_big(source: &str) -> bool {
    let lines = source.lines().filter(|l| !l.trim().is_empty());
    source.len() > LETTERS || lines.count() > LINES
}

pub(crate) fn too_big() -> &'static str {
    tr::DIAGRAM_IS_TOO_BIG.get()
}

/// Draws it, if it is not on the disk yet. The error is for the person.
fn draw(source: &str, inks: Inks, to: PathBuf) -> Result<PathBuf, String> {
    let words = tr::DIAGRAM_COULD_NOT_BE_DRAWN.get();
    let failed = |why: &dyn std::fmt::Display| format!("{words}: {why}");
    if to.exists() {
        return Ok(to);
    }
    let how = RenderOptions {
        theme: inks.theme(),
        ..RenderOptions::default()
    };
    // What a strange text does to it must not end the window.
    let drawn = std::panic::catch_unwind(|| render_strict(source, how));
    let drawn = drawn.map_err(|_| words.to_owned())?;
    let drawn = drawn.map_err(|e| failed(&e))?;
    // It may name pictures of the disk and of the network: none is read.
    let drawn = drawn.replace("<image", "<g").replace("</image", "</g");
    keep(&to, &drawn).map_err(|e| failed(&e))?;
    Ok(to)
}

fn keep(to: &Path, drawn: &str) -> io::Result<()> {
    let folder = to.parent().unwrap_or(to);
    fs::create_dir_all(folder)?;
    for entry in fs::read_dir(folder)?.flatten() {
        let made = entry.metadata().and_then(|m| m.modified()).ok();
        if made.and_then(|m| m.elapsed().ok()).is_some_and(|t| t > OLD) {
            let _ = fs::remove_file(entry.path());
        }
    }
    let part = to.with_extension("part");
    fs::write(&part, drawn)?;
    fs::rename(&part, to)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    const SHOP: &str = "flowchart LR\n A[Чай] --> B{Есть?}\n B -->|да| C[Shop]\n";

    fn made(source: &str, folder: &Path) -> Result<String, String> {
        let path = draw(source, Inks::of(Look::dark()), folder.join("a.svg"))?;
        Ok(fs::read_to_string(path).unwrap())
    }

    #[test]
    fn visual_missing_primary_font_still_paints_words() {
        let renderer = gpui::SvgRenderer::new(std::sync::Arc::new(()));
        let fonts = Inks::of(Look::light()).theme().font_family;
        let fallback = fonts.split_once("Arial, ").unwrap().1;
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="48"><text x="2" y="33" font-family="Missing Shop Font, {fallback}" font-size="24">Shop</text></svg>"#
        );
        let image = renderer.render_single_frame(svg.as_bytes(), 1.).unwrap();
        assert!(
            image
                .as_bytes(0)
                .unwrap()
                .chunks_exact(4)
                .filter(|pixel| pixel[3] > 0)
                .count()
                > 60
        );
    }

    #[test]
    fn a_diagram_is_drawn_in_the_colours_of_the_window() {
        let folder = tempfile::tempdir().unwrap();
        let drawn = made(SHOP, folder.path()).unwrap();
        assert!(drawn.contains("Чай") && drawn.contains("#e9e9ec"));
        // None of the colours it would have by itself.
        assert!(!drawn.to_lowercase().contains("#ececff"));
        // Once more it is taken from the disk.
        fs::write(folder.path().join("a.svg"), "kept").unwrap();
        assert_eq!(made(SHOP, folder.path()).unwrap(), "kept");
    }

    #[test]
    fn a_diagram_reads_no_picture() {
        let folder = tempfile::tempdir().unwrap();
        let source =
            "flowchart LR\n A@{ img: \"/etc/shop.png\", label: \"Tea\", w: 60, h: 60 } --> B\n";
        let drawn = made(source, folder.path()).unwrap();
        assert!(!drawn.contains("<image"), "{drawn}");
    }

    #[gpui::test]
    fn what_is_no_diagram_or_too_big_says_why(cx: &mut TestAppContext) {
        let folder = tempfile::tempdir().unwrap();
        cx.update(|cx| Drawings::keep_in(folder.path().to_owned(), cx));
        let see = |source: &str| {
            let look = Look::dark();
            cx.update(|cx| Drawings::see(source, look, cx));
            cx.run_until_parked();
            cx.update(|cx| Drawings::see(source, look, cx))
        };
        let path = match see(SHOP) {
            Drawing::Here(path) => path,
            other => panic!("{other:?}"),
        };
        assert!(Path::new(&path).starts_with(folder.path()));
        assert!(matches!(see("no diagram at all"), Drawing::None(why) if why.contains(": ")));
        let long = format!("flowchart LR\n{}", "A --> B\n".repeat(LINES));
        assert_eq!(see(&long), Drawing::None("The diagram is too big".into()));
    }

    #[test]
    fn a_diagram_is_known_by_the_word_after_the_fence() {
        assert!(is_diagram("mermaid") && is_diagram("Mermaid title=\"Shop\""));
        assert!(!is_diagram("mermaids") && !is_diagram(""));
    }

    #[gpui::test]
    fn two_diagrams_run_at_once_and_the_deadline_includes_the_queue(cx: &mut TestAppContext) {
        let entity = cx.update(Drawings::of);
        let inks = Inks::of(Look::dark());
        cx.update(|cx| {
            entity.update(cx, |d, cx| {
                for id in 1..=3 {
                    d.queue(id, SHOP, inks, cx);
                }
                assert_eq!(d.take().unwrap().0, 1);
                assert_eq!(d.take().unwrap().0, 2);
                assert!(d.take().is_none());
                assert_eq!(d.works, 2);
            })
        });
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_millis(7999));
        assert!(entity.read_with(cx, |d, _| d.all.values().all(|v| *v == Drawing::Coming)));
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        cx.update(|cx| {
            entity.update(cx, |d, cx| {
                let late = Drawing::None("The diagram takes too long to draw".into());
                assert!(d.all.values().all(|v| *v == late));
                d.queue(4, SHOP, inks, cx);
                assert!(d.take().is_none());
                d.works -= 1;
                d.put(1, Drawing::Here("late.svg".into()), cx);
                assert_eq!(d.all[&1], late);
                assert_eq!(d.take().unwrap().0, 4);
                d.put(4, Drawing::Here("shop.svg".into()), cx);
                assert!(d.deadlines.is_empty());
            })
        });
        cx.executor().advance_clock(LONG);
        assert!(entity.read_with(cx, |d, _| matches!(d.all[&4], Drawing::Here(_))));
    }

    #[test]
    fn the_source_palette_and_version_identify_a_saved_diagram() {
        let inks = Inks::of(Look::dark());
        let key = Drawings::key(SHOP, inks, "1");
        assert_eq!(key, Drawings::key(SHOP, inks, "1"));
        assert_ne!(key, Drawings::key(SHOP, inks, "2"));
        assert_ne!(key, Drawings::key(SHOP, Inks::of(Look::light()), "1"));
        assert_ne!(key, Drawings::key("graph TD", inks, "1"));
        assert!(!is_too_big(&"a".repeat(20_000)));
        assert!(is_too_big(&"a".repeat(20_001)));
        assert!(!is_too_big(&"a\n\n".repeat(300)));
        assert!(is_too_big(&"a\n".repeat(301)));
    }
}
