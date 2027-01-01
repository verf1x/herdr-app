//! Pictures of the disk: read, made as small as they are drawn and kept while
//! they are in sight, all in the background. A picture that was overwritten
//! stands as it was until the newer one is read.

use gpui::{App, AsyncApp, Entity, Global, RenderImage, SvgRenderer, prelude::*};
use image::{AnimationDecoder, Frame, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use std::collections::HashMap;
use std::io::{Cursor, Read as _};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use talk::Time;

/// Memory for pictures that are out of sight.
const KEPT: usize = 96 << 20;
/// A file larger than this is not a picture for a chat.
const HEAVY: u64 = 64 << 20;
/// All frames of a moving picture together; a longer one stands still.
const MOVING: usize = 48 << 20;
/// A drawing has no more dots than this.
const DOTS: f32 = 24e6;
/// A picture that is not there is looked for again.
const AGAIN: Duration = Duration::from_secs(5);
/// Do not keep a window waiting on a slow volume or decoder.
const TIMEOUT: Duration = Duration::from_secs(8);
const TRIES: u8 = 3;
/// Missing paths should not grow the cache without bound.
const SHELVES: usize = 600;
/// A picture drawn so lately is in sight.
const SEEN: Duration = Duration::from_secs(3);

/// How large it is drawn. In points, for a screen of two pixels to one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Room {
    /// In a row of the feed.
    Row,
    /// In a cell of a table.
    Cell,
    /// Over the window.
    Whole,
}

impl Room {
    fn most(self) -> (u32, u32) {
        match self {
            Room::Row => (1520, 840),
            Room::Cell => (760, 440),
            Room::Whole => (3200, 2400),
        }
    }
}

/// A picture ready to be drawn.
#[derive(Clone)]
pub struct Print {
    pub image: Arc<RenderImage>,
    /// Of the file, in points: its pixels.
    pub width: f32,
    pub height: f32,
    /// Made of lines, not of pixels.
    pub draws: bool,
}

#[derive(Clone)]
pub enum Seen {
    Here(Print),
    /// It is being read, and nothing older stands in for it.
    Coming,
    /// There is no such file, or it is no picture.
    None,
}

/// What tells one content of a file from another without reading it.
type Stamp = (Option<SystemTime>, u64);

struct Read {
    stamp: Stamp,
    print: Print,
}

/// One file at one size.
#[derive(Default)]
struct Shelf {
    /// By the time of the place that asked: a step shows the picture it made,
    /// also after another one took its name.
    prints: Vec<(Time, Stamp, Print)>,
    reads: Vec<Time>,
    failed: HashMap<Time, Failure>,
    drawn: Option<Instant>,
}

struct Failure {
    since: Instant,
    slow: u8,
}

impl Failure {
    fn due(&self, now: Instant) -> bool {
        self.slow < TRIES && now.saturating_duration_since(self.since) >= AGAIN
    }
}

/// All the pictures of the application.
#[derive(Default)]
pub struct Prints {
    all: HashMap<Key, Shelf>,
}

type Key = (String, Room);

struct Here(Entity<Prints>);

impl Global for Here {}

impl Prints {
    /// Tells whoever watches it that one more is read.
    pub fn of(cx: &mut App) -> Entity<Self> {
        if let Some(here) = cx.try_global::<Here>() {
            return here.0.clone();
        }
        let prints = cx.new(|_| Self::default());
        cx.set_global(Here(prints.clone()));
        prints
    }

    /// The picture of a file as it was when something of the time `at` was drawn.
    pub fn see(path: &str, at: Time, room: Room, cx: &mut App) -> Seen {
        let prints = Self::of(cx);
        let key = (path.to_owned(), room);
        let now = cx.background_executor().now();
        let (seen, reads) = prints.update(cx, |prints, _| {
            let shelf = prints.all.entry(key.clone()).or_default();
            let (seen, reads) = shelf.see(at, now);
            if room == Room::Whole
                && !shelf.prints.iter().any(|p| p.0 == at)
                && let Some(original) = prints.original(&key.0, at)
            {
                return (Seen::Here(original.print), reads);
            }
            (seen, reads)
        });
        if reads {
            let svg = cx.svg_renderer();
            cx.spawn(async move |cx: &mut AsyncApp| look(prints, key, at, svg, cx).await)
                .detach();
        }
        seen
    }

    /// A step can outlive the file it showed. Enlarging that step must
    /// never substitute a later version just because the name is the same.
    fn original(&self, path: &str, at: Time) -> Option<Read> {
        let shelf = self.all.get(&(path.to_owned(), Room::Row))?;
        let (_, stamp, print) = shelf.prints.iter().find(|p| p.0 == at)?;
        Some(Read {
            stamp: *stamp,
            print: print.clone(),
        })
    }

    fn keep(&mut self, key: &Key, at: Time, read: Option<Read>, slow: bool, now: Instant) -> bool {
        let read = if key.1 == Room::Whole
            && let Some(original) = self.original(&key.0, at)
            && read.as_ref().is_none_or(|r| r.stamp != original.stamp)
        {
            Some(original)
        } else {
            read
        };
        let shelf = self.all.entry(key.clone()).or_default();
        shelf.came(at, read, slow, now)
    }

    /// Forgets what is out of sight and over the measure.
    fn tidy(&mut self, now: Instant) -> Vec<Arc<RenderImage>> {
        let mut held: usize = self.all.values().map(Shelf::weight).sum();
        let mut out: Vec<_> = self
            .all
            .iter()
            .filter(|(_, s)| s.reads.is_empty() && s.drawn.is_none_or(|d| now - d > SEEN))
            .map(|(key, s)| (s.drawn, key.clone()))
            .collect();
        out.sort_by_key(|(drawn, _)| *drawn);
        let mut old = vec![];
        for (_, key) in out {
            if held <= KEPT && self.all.len() <= SHELVES {
                break;
            }
            if let Some(shelf) = self.all.remove(&key) {
                held -= shelf.weight();
                old.extend(shelf.images());
            }
        }
        old
    }
}

/// Race a background read against the window clock. A late reply cannot
/// overwrite the result of a later attempt.
async fn within<T>(read: impl Future<Output = T>, timer: impl Future<Output = ()>) -> Option<T> {
    use std::task::Poll;
    let mut read = std::pin::pin!(read);
    let mut timer = std::pin::pin!(timer);
    std::future::poll_fn(|cx| match read.as_mut().poll(cx) {
        Poll::Ready(value) => Poll::Ready(Some(value)),
        Poll::Pending => timer.as_mut().poll(cx).map(|()| None),
    })
    .await
}

/// A failed load schedules a redraw, not another disk read. Only a picture
/// still being drawn then gets another attempt.
async fn look(prints: Entity<Prints>, key: Key, at: Time, svg: SvgRenderer, cx: &mut AsyncApp) {
    let deadline = cx.background_executor().timer(TIMEOUT);
    let load = async {
        let mut tries = 0;
        loop {
            let (path, room, svg) = (key.0.clone(), key.1, svg.clone());
            let task = cx.background_spawn(async move { read(&path, room, &svg) });
            match task.await {
                // A short write may still be in progress.
                Err(true) if tries < TRIES => {
                    tries += 1;
                    cx.background_executor()
                        .timer(Duration::from_millis(300 * u64::from(tries)))
                        .await;
                }
                read => break read,
            }
        }
    };
    let result = within(load, deadline).await;
    let slow = result.is_none();
    let now = cx.background_executor().now();
    let retry = prints.update(cx, |prints, cx| {
        let retry = prints.keep(&key, at, result.and_then(Result::ok), slow, now);
        for image in prints.tidy(now) {
            cx.drop_image(image, None);
        }
        cx.notify();
        retry
    });
    if retry {
        cx.background_executor().timer(AGAIN).await;
        prints.update(cx, |prints, cx| {
            if prints
                .all
                .get(&key)
                .is_some_and(|s| s.failed.contains_key(&at))
            {
                cx.notify();
            }
        });
    }
}

impl Shelf {
    /// What there is to draw, and whether to read the file.
    fn see(&mut self, at: Time, now: Instant) -> (Seen, bool) {
        self.drawn = Some(now);
        if let Some((.., print)) = self.prints.iter().find(|p| p.0 == at) {
            return (Seen::Here(print.clone()), false);
        }
        let failure = self.failed.get(&at);
        let reads = failure.is_none_or(|f| f.due(now)) && !self.reads.contains(&at);
        if reads {
            self.reads.push(at);
        }
        let seen = match self.prints.last() {
            Some((.., print)) => Seen::Here(print.clone()),
            None if failure.is_some() => Seen::None,
            None => Seen::Coming,
        };
        (seen, reads)
    }

    /// Whether a redraw is due later.
    fn came(&mut self, at: Time, read: Option<Read>, slow: bool, now: Instant) -> bool {
        self.reads.retain(|r| *r != at);
        let prior = self.failed.remove(&at);
        let Some(Read { stamp, print }) = read else {
            let slow = if slow {
                prior.map_or(1, |f| f.slow.saturating_add(1))
            } else {
                0
            };
            self.failed.insert(at, Failure { since: now, slow });
            return slow < TRIES;
        };
        let same = self.prints.iter().find(|p| p.1 == stamp);
        let print = same.map_or(print, |p| p.2.clone());
        self.prints.push((at, stamp, print));
        false
    }

    /// One image may stand in many places.
    fn images(&self) -> Vec<Arc<RenderImage>> {
        let mut all: Vec<_> = self.prints.iter().map(|p| p.2.image.clone()).collect();
        all.sort_by_key(|i| i.id);
        all.dedup_by_key(|i| i.id);
        all
    }

    fn weight(&self) -> usize {
        self.images().iter().map(|i| weight(i)).sum()
    }
}

fn weight(image: &RenderImage) -> usize {
    let frames = (0..image.frame_count()).filter_map(|n| image.as_bytes(n));
    frames.map(<[u8]>::len).sum()
}

/// The error: whether to try once more.
fn read(path: &str, room: Room, svg: &SvgRenderer) -> Result<Read, bool> {
    let about = std::fs::metadata(path).map_err(|_| false)?;
    if !about.is_file() || about.len() > HEAVY {
        return Err(false);
    }
    let file = std::fs::File::open(path).map_err(|_| false)?;
    let about = file.metadata().map_err(|_| false)?;
    if !about.is_file() || about.len() > HEAVY {
        return Err(false);
    }
    let stamp = (about.modified().ok(), about.len());
    let mut bytes = Vec::new();
    (&file)
        .take(HEAVY + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| true)?;
    if bytes.len() as u64 != stamp.1
        || file.metadata().ok().and_then(|m| m.modified().ok()) != stamp.0
    {
        return Err(true);
    }
    let print = print(path, bytes, room, svg).ok_or(true)?;
    Ok(Read { stamp, print })
}

fn print(path: &str, bytes: Vec<u8>, room: Room, svg: &SvgRenderer) -> Option<Print> {
    let end = Path::new(path).extension().unwrap_or_default();
    if end.eq_ignore_ascii_case("svg") {
        let mut image = svg.render_single_frame(&bytes, 1.0).ok()?;
        let size = image.size(0);
        // Drawn at two pixels to a point already.
        let (width, height) = (i32::from(size.width), i32::from(size.height));
        let share = DOTS / (width as f32 * height as f32);
        if share < 1. {
            image = svg.render_single_frame(&bytes, share.sqrt()).ok()?;
        }
        return Some(Print {
            image,
            width: width as f32 / 2.,
            height: height as f32 / 2.,
            draws: true,
        });
    }
    if image::guess_format(&bytes).ok()? == ImageFormat::Gif
        && let Some(print) = moving(&bytes, room)
    {
        return Some(print);
    }
    let image = pixels(&bytes)?;
    let (width, height) = (image.width(), image.height());
    let (w, h, scale) = fit(width, height, room);
    let small = if (w, h) == (width, height) {
        image.into_rgba8()
    } else {
        image.thumbnail_exact(w, h).into_rgba8()
    };
    let image = RenderImage::new([Frame::new(blue_first(small))]).with_scale_factor(scale);
    Some(Print {
        image: Arc::new(image),
        width: width as f32,
        height: height as f32,
        draws: false,
    })
}

/// Decode at the original size before making a thumbnail or clipboard image.
pub fn pixels(bytes: &[u8]) -> Option<image::DynamicImage> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let icon = reader.format() == Some(ImageFormat::Ico);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 64_000_000 {
        return None;
    }
    // The ICO writer can embed a PNG without alpha. The ordinary ICO reader
    // accepts RGBA only, even when it recognises that PNG and its dimensions.
    if icon && decoder.color_type() != image::ColorType::Rgba8 {
        return embedded_png(bytes, w, h);
    }
    let turn = decoder.orientation().ok();
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turn) = turn {
        image.apply_orientation(turn);
    }
    Some(image)
}

fn embedded_png(bytes: &[u8], w: u32, h: u32) -> Option<image::DynamicImage> {
    let count = u16::from_le_bytes(bytes.get(4..6)?.try_into().ok()?) as usize;
    let entries = bytes.get(6..6 + 16 * count)?;
    for item in entries.chunks_exact(16) {
        let side = |n: u8| if n == 0 { 256 } else { u32::from(n) };
        if (side(item[0]), side(item[1])) != (w, h) {
            continue;
        }
        let size = u32::from_le_bytes(item[8..12].try_into().ok()?) as usize;
        let offset = u32::from_le_bytes(item[12..16].try_into().ok()?) as usize;
        let data = bytes.get(offset..offset.checked_add(size)?)?;
        if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            let decoder = image::codecs::png::PngDecoder::new(Cursor::new(data)).ok()?;
            if decoder.dimensions() == (w, h) {
                return image::DynamicImage::from_decoder(decoder).ok();
            }
        }
    }
    None
}

/// A GIF of more than one frame. None: it stands still, or is too long to move.
fn moving(bytes: &[u8], room: Room) -> Option<Print> {
    let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > 64_000_000 {
        return None;
    }
    let (w, h, scale) = fit(width, height, room);
    let (mut frames, mut held) = (vec![], 0);
    for frame in decoder.into_frames() {
        let Ok(frame) = frame else { break };
        held += (w * h * 4) as usize;
        if held > MOVING {
            return None;
        }
        let delay = frame.delay();
        let mut buffer = frame.into_buffer();
        if (w, h) != (width, height) {
            buffer = image::imageops::thumbnail(&buffer, w, h);
        }
        frames.push(Frame::from_parts(blue_first(buffer), 0, 0, delay));
    }
    (frames.len() > 1).then(|| Print {
        image: Arc::new(RenderImage::new(frames).with_scale_factor(scale)),
        width: width as f32,
        height: height as f32,
        draws: false,
    })
}

/// As many pixels as are drawn, and how many of them go to a point.
fn fit(width: u32, height: u32, room: Room) -> (u32, u32, f32) {
    let (most_w, most_h) = room.most();
    let share = (most_w as f32 / width as f32)
        .min(most_h as f32 / height as f32)
        .min(1.);
    let part = |n: u32| ((n as f32 * share).round() as u32).max(1);
    // In a cell it is as large as its pixels say, up to the height of a cell.
    let points = (220. / height as f32).min(380. / width as f32).min(1.);
    let scale = match room {
        Room::Cell => share / points,
        _ => 1.,
    };
    (part(width), part(height), scale)
}

/// A picture that somebody else has drawn: its dots, blue first.
pub fn bare(size: (u32, u32), dots: Vec<u8>) -> Arc<RenderImage> {
    let image = RgbaImage::from_raw(size.0, size.1, dots).unwrap_or_else(|| RgbaImage::new(1, 1));
    Arc::new(RenderImage::new([Frame::new(image)]))
}

/// The order of colours that GPUI draws.
fn blue_first(mut image: RgbaImage) -> RgbaImage {
    for pixel in image.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg() -> SvgRenderer {
        SvgRenderer::new(Arc::new(()))
    }

    fn picture(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_pixel(width, height, image::Rgba([200, 100, 0, 255]))
    }

    #[test]
    fn an_icon_can_store_a_png_without_alpha() {
        let mut bytes = Cursor::new(vec![]);
        image::RgbImage::from_pixel(32, 24, image::Rgb([73, 82, 91]))
            .write_to(&mut bytes, ImageFormat::Ico)
            .unwrap();
        let data = bytes.get_mut();
        let icon = pixels(data).unwrap().to_rgba8();
        assert_eq!(icon.dimensions(), (32, 24));
        assert_eq!(icon.get_pixel(4, 3).0, [73, 82, 91, 255]);
        assert!(pixels(&data[..data.len() / 2]).is_none());
        assert!(embedded_png(data, 32, 32).is_none());
        data[18..22].fill(0xff);
        assert!(embedded_png(data, 32, 24).is_none());
    }

    #[test]
    fn a_large_picture_is_kept_as_small_as_it_is_drawn() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("shot.png");
        picture(4000, 1000).save(&path).unwrap();
        let path = path.to_str().unwrap();
        let of = |room| read(path, room, &svg()).ok().unwrap();
        let row = of(Room::Row);
        assert_eq!((row.print.width, row.print.height), (4000., 1000.));
        assert_eq!(weight(&row.print.image), 1520 * 380 * 4);
        assert_eq!(
            row.print.image.as_bytes(0).unwrap()[..4],
            [0, 100, 200, 255]
        );
        // In a cell the picture itself says how large it is: two pixels to a point.
        assert_eq!(fit(4000, 1000, Room::Cell), (760, 190, 2.));
    }

    #[test]
    fn a_picture_that_was_overwritten_stands_where_it_was_made() {
        let print = |n: u32| Read {
            stamp: (None, u64::from(n)),
            print: Print {
                image: Arc::new(RenderImage::new([Frame::new(picture(n, 1))])),
                width: n as f32,
                height: 1.,
                draws: false,
            },
        };
        let mut shelf = Shelf::default();
        assert!(matches!(shelf.see(1, Instant::now()), (Seen::Coming, true)));
        assert!(matches!(
            shelf.see(1, Instant::now()),
            (Seen::Coming, false)
        ));
        shelf.came(1, Some(print(10)), false, Instant::now());
        let mut wide = |at| match shelf.see(at, Instant::now()) {
            (Seen::Here(print), reads) => (print.width, reads),
            _ => panic!("no picture"),
        };
        // The last one stands until the newer is read.
        assert_eq!(
            (wide(1), wide(2), wide(2)),
            ((10., false), (10., true), (10., false))
        );
        shelf.came(2, Some(print(20)), false, Instant::now());
        shelf.came(3, Some(print(20)), false, Instant::now());
        let mut wide = |at| match shelf.see(at, Instant::now()) {
            (Seen::Here(print), reads) => (print.width, reads),
            _ => panic!("no picture"),
        };
        assert_eq!(
            (wide(1), wide(2), wide(3)),
            ((10., false), (20., false), (20., false))
        );
        // The same file is kept once.
        assert_eq!(shelf.weight(), 30 * 4);
    }

    #[test]
    fn a_deadline_releases_the_waiter_and_retries_only_the_slow_version() {
        use std::{
            future::{pending, ready},
            task::{Context, Poll, Waker},
        };
        let mut cx = Context::from_waker(Waker::noop());
        let mut slow = std::pin::pin!(within(pending::<u8>(), ready(())));
        assert_eq!(slow.as_mut().poll(&mut cx), Poll::Ready(None));
        let mut fast = std::pin::pin!(within(ready(7), ready(())));
        assert_eq!(fast.as_mut().poll(&mut cx), Poll::Ready(Some(7)));
        let mut shelf = Shelf::default();
        let mut now = Instant::now();
        for n in 1..=3 {
            assert!(shelf.see(1, now).1);
            assert!(!shelf.see(1, now).1);
            assert_eq!(shelf.came(1, None, true, now), n < 3);
            now += AGAIN;
            assert!(matches!(
                shelf.see(1, now - Duration::from_millis(1)),
                (Seen::None, false)
            ));
        }
        assert!(matches!(shelf.see(1, now), (Seen::None, false)));
        assert!(matches!(shelf.see(2, now), (Seen::Coming, true)));
        // A missing file can appear much later. There is no polling while
        // the person is in another chat.
        for _ in 0..15 {
            assert!(shelf.came(2, None, false, now));
            assert!(!shelf.see(2, now).1);
            now += AGAIN;
            assert!(shelf.see(2, now).1);
        }
    }

    #[test]
    fn what_is_no_picture_says_so() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(path("half.png"), b"\x89PNG").unwrap();
        let of = |name| read(&path(name), Room::Row, &svg()).err();
        // One may be written right now, the other is not there.
        assert_eq!((of("half.png"), of("none.png")), (Some(true), Some(false)));
    }

    #[test]
    fn a_drawing_and_a_moving_picture_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).to_str().unwrap().to_owned();
        std::fs::write(
            path("a.svg"),
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"/>"#,
        )
        .unwrap();
        let mut bytes = vec![];
        let mut gif = image::codecs::gif::GifEncoder::new(&mut bytes);
        gif.encode_frames((0..3).map(|_| Frame::new(picture(20, 10))))
            .unwrap();
        drop(gif);
        std::fs::write(path("b.gif"), bytes).unwrap();
        let of = |name| {
            let read = read(&path(name), Room::Row, &svg());
            read.ok().unwrap().print
        };
        let drawing = of("a.svg");
        assert_eq!((drawing.width, drawing.height), (40., 20.));
        let size = drawing.image.size(0);
        assert_eq!((u32::from(size.width), u32::from(size.height)), (80, 40));
        assert_eq!(of("b.gif").image.frame_count(), 3);
    }
}
