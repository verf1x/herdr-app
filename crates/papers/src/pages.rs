//! A PDF: the sizes of its pages at once, and each page as a picture when it is
//! near the screen. One thread for a document draws them: what it learned of the
//! fonts and pictures of one page serves the next.

use crate::Why;
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{LoadPdfError, Pdf};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

const PAGES: usize = 3_000;
/// Of one page: 96 MB of memory.
const DOTS: f32 = 24_000_000.;
/// A graphics card takes no larger picture.
const SIDE: f32 = 16_000.;
/// After so many pages what was learned of them is forgotten: it only grows.
const ROUND: usize = 40;

/// A page that was drawn.
pub struct Leaf {
    pub page: usize,
    /// As it was asked for.
    pub wide: u32,
    /// Of the picture, in its own dots.
    pub size: (u32, u32),
    /// Blue, green, red and opacity of each dot, as the window takes them.
    /// None: the page could not be drawn.
    pub dots: Option<Vec<u8>>,
}

#[derive(Default)]
struct Asked {
    /// What is wanted now, the first is the most.
    wants: Vec<(usize, u32)>,
    /// What is being drawn.
    busy: Option<(usize, u32)>,
    over: bool,
}

pub struct Pages {
    /// Width and height of each, in points.
    pub sizes: Vec<(f32, f32)>,
    pdf: Option<Pdf>,
    parts: PathBuf,
    asked: Arc<(Mutex<Asked>, Condvar)>,
}

impl Pages {
    pub fn open(path: &Path, parts: &Path) -> Result<Self, Why> {
        let pdf = Pdf::new(std::fs::read(path)?).map_err(|e| match e {
            LoadPdfError::Decryption(_) => Why::Password,
            _ => Why::Damaged,
        })?;
        let pages = pdf.pages().iter().take(PAGES);
        let sizes: Vec<_> = pages.map(|p| p.render_dimensions()).collect();
        if sizes.is_empty() {
            return Err(Why::Empty);
        }
        Ok(Self {
            sizes,
            pdf: Some(pdf),
            parts: parts.to_owned(),
            asked: Arc::default(),
        })
    }

    /// Whoever is told of the pages from now on.
    pub fn start(&mut self, slots: crate::Slots, tell: impl Fn(Leaf) + Send + 'static) {
        let Some(pdf) = self.pdf.take() else {
            return;
        };
        let asked = self.asked.clone();
        let parts = self.parts.clone();
        std::thread::spawn(move || {
            loop {
                let cache = RenderCache::new();
                for _ in 0..ROUND {
                    let Some((page, wide)) = next(&asked) else {
                        return;
                    };
                    let leaf = {
                        let _slot = slots.raster();
                        if asked.0.lock().unwrap().over {
                            return;
                        }
                        picture(&parts, page, wide, || leaf(&pdf, &cache, page, wide))
                    };
                    tell(leaf);
                }
            }
        });
    }

    /// These pages, each so many dots wide, in this order. What was asked for
    /// before and is not drawn yet is not wanted any more.
    pub fn want(&self, mut pages: Vec<(usize, u32)>) {
        let mut asked = self.asked.0.lock().expect("the pages");
        pages.retain(|page| asked.busy != Some(*page));
        asked.wants = pages;
        drop(asked);
        self.asked.1.notify_one();
    }
}

impl Drop for Pages {
    fn drop(&mut self) {
        self.asked.0.lock().expect("the pages").over = true;
        self.asked.1.notify_one();
    }
}

fn next(asked: &(Mutex<Asked>, Condvar)) -> Option<(usize, u32)> {
    let mut now = asked.0.lock().expect("the pages");
    now.busy = None;
    loop {
        if now.over {
            return None;
        }
        if !now.wants.is_empty() {
            now.busy = Some(now.wants.remove(0));
            return now.busy;
        }
        now = asked.1.wait(now).expect("the pages");
    }
}

/// Keep exactly the window's pixel layout, including its channel order.
fn picture(parts: &Path, page: usize, wide: u32, draw: impl FnOnce() -> Leaf) -> Leaf {
    let path = parts.join(format!("page-{page}-{wide}.bgra.z"));
    crate::preview::producing(&path, || {
        if let Some(ready) = read(&path, page, wide) {
            return ready;
        }
        let leaf = draw();
        if let Some(dots) = &leaf.dots {
            // A full or unwritable disk must not hide a page we have drawn.
            let _ = crate::preview::publish(&path, |part| {
                let mut file = flate2::write::ZlibEncoder::new(
                    File::create(part)?,
                    flate2::Compression::fast(),
                );
                file.write_all(&leaf.size.0.to_le_bytes())?;
                file.write_all(&leaf.size.1.to_le_bytes())?;
                file.write_all(dots)?;
                file.finish()?;
                Ok(())
            });
        }
        leaf
    })
}

fn read(path: &Path, page: usize, wide: u32) -> Option<Leaf> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut file = flate2::read::ZlibDecoder::new(File::open(path).ok()?);
    let mut dimension = || {
        let mut bytes = [0; 4];
        file.read_exact(&mut bytes).ok()?;
        Some(u32::from_le_bytes(bytes))
    };
    let (w, h) = (dimension()?, dimension()?);
    let area = w.checked_mul(h)?;
    if area == 0 || w.max(h) > SIDE as u32 || area > DOTS as u32 {
        return None;
    }
    let mut dots = vec![0; area as usize * 4];
    file.read_exact(&mut dots).ok()?;
    if file.read(&mut [0]).ok()? != 0 {
        return None;
    }
    Some(Leaf {
        page,
        wide,
        size: (w, h),
        dots: Some(dots),
    })
}

fn scale((w, h): (f32, f32), wide: u32) -> Option<f32> {
    if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. || wide == 0 {
        return None;
    }
    let factor = (wide as f32 / w)
        .min((DOTS / (w * h)).sqrt())
        .min(SIDE / w.max(h));
    (factor.is_finite() && factor > 0.).then_some(factor)
}

fn leaf<'a>(pdf: &'a Pdf, cache: &RenderCache<'a>, number: usize, wide: u32) -> Leaf {
    let mut leaf = Leaf {
        page: number,
        wide,
        size: (0, 0),
        dots: None,
    };
    let Some(page) = pdf.pages().get(number) else {
        return leaf;
    };
    let Some(scale) = scale(page.render_dimensions(), wide) else {
        return leaf;
    };
    // One damaged page is not the end of the others.
    let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let settings = PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        };
        let look = InterpreterSettings::default();
        hayro::render(page, cache, &look, &RenderSettings::default(), &settings)
    }));
    if let Ok(drawn) = drawn {
        leaf.size = (drawn.width() as u32, drawn.height() as u32);
        let mut dots = drawn.data_as_u8_slice().to_vec();
        for dot in dots.chunks_exact_mut(4) {
            dot.swap(0, 2);
        }
        leaf.dots = Some(dots).filter(|d| !d.is_empty());
    }
    leaf
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn a_pdf_tells_its_pages_and_draws_one_as_wide_as_asked() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.pdf");
        std::fs::write(&path, crate::tests::paper()).unwrap();
        let mut pages = Pages::open(&path, root.path()).unwrap();
        assert_eq!(pages.sizes, [(200., 300.), (300., 200.)]);
        let (tell, told) = channel();
        // What was wanted before is not drawn: nobody has begun it.
        pages.want(vec![(1, 100)]);
        pages.want(vec![(0, 800), (7, 100)]);
        pages.start(crate::Slots::default(), move |leaf| _ = tell.send(leaf));
        let hear = || told.recv_timeout(Duration::from_secs(20)).unwrap();
        let leaf = hear();
        assert_eq!((leaf.page, leaf.size), (0, (800, 1200)));
        let dots = leaf.dots.unwrap();
        assert_eq!(dots.len(), 800 * 1200 * 4);
        // Red, with blue in the first place.
        assert_eq!(dots[..4], [0, 0, 255, 255]);
        let leaf = hear();
        assert_eq!((leaf.page, leaf.dots), (7, None));
        // Its thread ends with it.
        drop(pages);
        assert!(told.recv_timeout(Duration::from_secs(20)).is_err());
    }

    #[test]
    fn a_second_window_reuses_a_page_and_a_broken_copy_is_replaced() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("shop.pdf");
        std::fs::write(&path, crate::tests::paper()).unwrap();
        let preview = |wide| {
            let crate::Made::Pages(mut pages) =
                crate::make(&path, crate::Kind::Pdf, None, root.path()).unwrap()
            else {
                panic!("a book")
            };
            let (tell, told) = channel();
            pages.want(vec![(0, wide)]);
            pages.start(crate::Slots::default(), move |leaf| _ = tell.send(leaf));
            let leaf = told.recv_timeout(Duration::from_secs(20)).unwrap();
            drop(pages);
            assert!(told.recv_timeout(Duration::from_secs(20)).is_err());
            leaf.dots.unwrap()
        };
        let red = preview(200);
        let cached = root.path().join("page-0-200.bgra.z");
        assert!(cached.is_file());
        let mark = std::time::UNIX_EPOCH + Duration::from_secs(100);
        std::fs::File::options()
            .write(true)
            .open(&cached)
            .unwrap()
            .set_modified(mark)
            .unwrap();
        assert_eq!(preview(200), red);
        assert_eq!(cached.metadata().unwrap().modified().unwrap(), mark);
        assert_eq!(preview(400).len(), 4 * red.len());
        std::fs::write(&cached, "broken").unwrap();
        assert_eq!(preview(200), red);
        assert_ne!(std::fs::read(cached).unwrap(), b"broken");
    }

    #[test]
    fn a_cache_failure_does_not_hide_a_page_and_huge_cached_sizes_are_ignored() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("taken");
        let mut stream = flate2::write::ZlibEncoder::new(
            File::create(&file).unwrap(),
            flate2::Compression::fast(),
        );
        stream.write_all(&u32::MAX.to_le_bytes()).unwrap();
        stream.write_all(&32u32.to_le_bytes()).unwrap();
        stream.finish().unwrap();
        assert!(read(&file, 0, 100).is_none());
        let shown = picture(&file, 0, 100, || Leaf {
            page: 0,
            wide: 100,
            size: (1, 1),
            dots: Some(vec![255; 4]),
        });
        assert_eq!(shown.dots, Some(vec![255; 4]));
    }

    #[test]
    fn a_page_fits_both_the_pixel_budget_and_the_gpu() {
        assert_eq!(scale((100., 150.), 1200), Some(12.));
        for (w, h) in [(25., 400.), (100., 150.), (250., 1.), (1., 10000.)] {
            let ratio = scale((w, h), 100_000).unwrap();
            let (width, height) = ((w * ratio) as u64, (h * ratio) as u64);
            assert!(width * height <= 24_000_000);
            assert!(width.max(height) <= 16_000);
        }
        for bad in [0., f32::NAN, f32::INFINITY, -1.] {
            assert_eq!(scale((bad, 150.), 1200), None);
            assert_eq!(scale((100., bad), 1200), None);
        }
    }

    #[test]
    fn what_can_not_be_opened_says_why() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("a.pdf");
        std::fs::write(&path, "no").unwrap();
        assert_eq!(Pages::open(&path, root.path()).err(), Some(Why::Damaged));
        assert_eq!(
            Pages::open(&root.path().join("b.pdf"), root.path()).err(),
            Some(Why::Gone)
        );
        let locked = String::from_utf8(crate::tests::paper()).unwrap();
        let locked = locked.replace(
            "/Root 1 0 R",
            "/Root 1 0 R/ID[<00><00>]/Encrypt<</Filter/Standard/V 1/R 2/P -4\
             /O<0000000000000000000000000000000000000000000000000000000000000000>\
             /U<0000000000000000000000000000000000000000000000000000000000000000>>>",
        );
        std::fs::write(&path, locked).unwrap();
        assert_eq!(Pages::open(&path, root.path()).err(), Some(Why::Password));
    }
}
