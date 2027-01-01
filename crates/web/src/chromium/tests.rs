use super::*;
use crate::{
    View,
    frames::{Button, Gesture},
};
use std::fs;

// The tests wait for their own worker count to return to zero.
static BROWSER_TEST: Mutex<()> = Mutex::new(());
static WORKERS: AtomicU64 = AtomicU64::new(0);
pub(super) struct Worker;
impl Worker {
    pub fn enter() -> Self {
        WORKERS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::Relaxed);
    }
}

fn exited() {
    let end = Instant::now() + Duration::from_secs(8);
    while WORKERS.load(Ordering::Relaxed) > 0 {
        assert!(Instant::now() < end, "browser worker did not retire");
        thread::sleep(Duration::from_millis(10));
    }
}

struct Panel {
    view: Frames,
    seen: Vec<String>,
}

impl Panel {
    fn new(want: Want) -> Self {
        let page = open(want).unwrap();
        let View::Frames(view) = page.view() else {
            unreachable!()
        };
        view.input(Input::Resize {
            width: 480,
            height: 320,
            scale: 1.,
        });
        Self {
            view,
            seen: Vec::new(),
        }
    }

    fn wait(&mut self, what: &str, accept: impl Fn(&Update) -> bool) -> Update {
        let until = Instant::now() + Duration::from_secs(12);
        loop {
            assert!(
                Instant::now() < until,
                "missing {what}, saw {:?}",
                self.seen
            );
            match self.view.changes.try_recv() {
                Ok(read) => {
                    let event = read();
                    let line = match &event {
                        Update::Page(page) => format!("{page:?}"),
                        Update::Picture(image) => format!("{:?}", image.dimensions()),
                        Update::Cursor(name) => format!("cursor {name}"),
                        Update::Copy(s) => format!("copy {s}"),
                    };
                    if self.seen.len() < 80 {
                        self.seen.push(line);
                    }
                    if accept(&event) {
                        return event;
                    }
                    assert!(
                        !matches!(event, Update::Page(Event::Fails(_))),
                        "failed before {what}, saw {:?}",
                        self.seen
                    );
                }
                Err(async_channel::TryRecvError::Empty) => thread::sleep(Duration::from_millis(5)),
                Err(_) => panic!("closed before {what}, saw {:?}", self.seen),
            }
        }
    }

    fn title(&mut self, title: &str) {
        self.wait(
            title,
            |update| matches!(update,Update::Page(Event::Title(text)) if text==title),
        );
    }

    fn click(&self, y: f32) {
        for gesture in [Gesture::Move, Gesture::Press(1), Gesture::Release(1)] {
            self.view.input(Input::Mouse {
                at: [30., y],
                gesture,
                button: if gesture == Gesture::Move {
                    Button::None
                } else {
                    Button::Left
                },
                modifiers: 0,
            });
        }
    }

    fn key(&self, key: &str) {
        self.view.input(Input::Key {
            key: key.into(),
            typed: None,
            modifiers: 0,
            repeat: false,
        });
    }
}

fn page(dir: &std::path::Path, dark: bool) -> Want {
    Want {
        path: dir.join("чай #100%.html"),
        root: dir.into(),
        suffix: "?p=1#top".into(),
        downloads: dir.into(),
        dark,
        keeps: false,
        plays: false,
    }
}

#[test]
fn a_stalled_renderer_retires_only_its_tab_and_a_dialog_has_no_time_limit() {
    let dir = tempfile::tempdir().unwrap();
    let data = page(dir.path(), false);
    fs::write(&data.path, "shop").unwrap();
    let (sender, _inbox) = mpsc::sync_channel(4);
    let (out, events) = async_channel::bounded(4);
    let mut tabs = HashMap::new();
    for id in [1, 2] {
        tabs.insert(
            id,
            Tab::new(id, data.clone(), out.clone(), Weak::new(), &sender).unwrap(),
        );
    }
    let start = Instant::now();
    let late = start + Duration::from_secs(21);
    let waiting = HashMap::from([(1, (1, Wait::Input, start)), (2, (2, Wait::Script, late))]);
    tabs.get_mut(&1).unwrap().dialog = Some(1);
    assert_eq!(
        reply_timeout(&mut tabs, &waiting, late),
        Some(Duration::from_secs(20))
    );
    assert!(events.is_empty());
    tabs.get_mut(&1).unwrap().dialog = None;
    assert_eq!(
        reply_timeout(&mut tabs, &waiting, late),
        Some(Duration::ZERO)
    );
    assert!(tabs[&1].failed && !tabs[&2].failed);
    assert!(matches!(
        events.try_recv().unwrap()(),
        Update::Page(Event::Fails(Fail::Closed))
    ));
}

#[test]
#[ignore = "uses the installed browser with an isolated home"]
fn quitting_removes_profiles_of_open_and_retiring_pages() {
    // Give only this test process a private temporary directory. Other tests
    // may open a browser at the same time.
    const ROOT: &str = "HERDR_TEST_PREVIEW_QUIT";
    let Some(root) = std::env::var_os(ROOT) else {
        let dir = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", thread::current().name().unwrap()])
            .env(ROOT, dir.path())
            .env("TMPDIR", dir.path())
            .env("TEMP", dir.path())
            .env("TMP", dir.path())
            .status()
            .unwrap();
        assert!(status.success() && dir.path().join("shop").is_dir());
        return;
    };
    let profiles = || {
        fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name.to_string_lossy().starts_with("hn-page-"))
            .count()
    };
    let shop = std::path::Path::new(&root).join("shop");
    fs::create_dir(&shop).unwrap();
    let data = page(&shop, false);
    fs::write(
        &data.path,
        r#"<button style="width:160px;height:40px" onclick="confirm('Leave?')">Shop</button>"#,
    )
    .unwrap();
    let open_dialog = || {
        let mut panel = Panel::new(data.clone());
        panel.wait("ready", |e| matches!(e, Update::Page(Event::Shown)));
        panel.click(18.);
        let dialog = panel.wait("confirm", |e| matches!(e, Update::Page(Event::Asks(_))));
        assert_eq!(profiles(), 1);
        (panel, dialog)
    };

    let (panel, _dialog) = open_dialog();
    shutdown();
    assert_eq!(profiles(), 0, "private profile left behind at quit");
    drop(panel);

    // The last tab can be gone while its browser is still exiting. Another
    // preview can already be opening on a new worker by the time we quit.
    for reopen in [false, true] {
        let (panel, _dialog) = open_dialog();
        drop(panel);
        let _next = reopen.then(|| Panel::new(data.clone()));
        shutdown();
        assert_eq!(
            profiles(),
            0,
            "retiring profile left behind, reopen={reopen}"
        );
    }
}

#[test]
#[ignore = "uses the installed browser with an isolated home"]
fn htm_and_xhtml_are_interactive_in_their_own_document_format() {
    let _test = BROWSER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    for (ext, mime) in [
        ("HTM", "text/html"),
        ("xhtml", "application/xhtml+xml"),
        ("XHTM", "application/xhtml+xml"),
    ] {
        for dark in [false, true] {
            let mut data = page(dir.path(), dark);
            data.path.set_extension(ext);
            fs::write(&data.path, include_str!("../../tests/site.xhtml")).unwrap();
            let mut panel = Panel::new(data);
            panel.title("Shop");
            panel.click(20.);
            panel.title(mime);
        }
    }
    exited();
}

#[test]
#[ignore = "uses the installed browser with an isolated home"]
fn both_themes_input_and_a_second_preview_on_the_same_pipe() {
    let _test = BROWSER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let data = page(dir.path(), false);
    fs::write(
        dir.path().join("style.css"),
        "html {background:#123456} @media(prefers-color-scheme:dark) {html{background:#654321}}",
    )
    .unwrap();
    fs::write(&data.path,r#"<!doctype html><meta charset=utf-8><title>starting</title>
<link rel=stylesheet href="style.css"><style>
body {margin:0} input,button,a,select{box-sizing:border-box;display:block;width:200px;height:40px;margin:0;padding:0;border:0}
</style><button onclick="document.title=document.visibilityState==='visible'?'pressed':'hidden'" style="cursor:pointer">press</button>
<input oninput="document.title=this.value">
<button onclick="document.title=prompt('which?','shop')||'none'">prompt</button>
<a href="next%20page.html#two">go</a>
<select onchange="document.title=this.value"><option>shop</option><option disabled>skip</option><optgroup label="group"><option>site</option></optgroup><option>tea</option></select>
<div style="width:200px;height:40px;cursor:col-resize"></div>
<script>
document.title = typeof herdrPreviewEvent + location.search + location.hash;
document.onwheel=e=>document.title=e.deltaY>0?'wheel':'back';
</script>"#).unwrap();
    for dark in [false, true] {
        let mut a = Panel::new(page(dir.path(), dark));
        a.title("undefined?p=1#top");
        let Update::Picture(image) = a.wait(
            "loaded pixels",
            |e| matches!(e,Update::Picture(i) if i.dimensions()==(480,320)),
        ) else {
            unreachable!()
        };
        let color = image.get_pixel(400, 280);
        if dark {
            assert!(color[2] > color[0], "{color:?}");
        } else {
            assert!(color[2] < color[0], "{color:?}");
        }
        for (y, cursor) in [(20., "pointer"), (60., "text"), (220., "col-resize")] {
            a.view.input(Input::Mouse {
                at: [35., y],
                gesture: Gesture::Move,
                button: Button::None,
                modifiers: 0,
            });
            a.wait(
                cursor,
                |e| matches!(e, Update::Cursor(name) if name==cursor),
            );
        }
        a.view.input(Input::Mouse {
            at: [310., 180.],
            gesture: Gesture::Wheel([0., 40.]),
            button: Button::None,
            modifiers: 0,
        });
        a.title("wheel");
        a.click(20.);
        a.title("pressed");
        a.click(60.);
        a.key("ж");
        a.title("ж");
        a.view.input(Input::Paste("shop".into()));
        a.title("жshop");
        a.click(100.);
        let Update::Page(Event::Asks(question)) =
            a.wait("prompt", |e| matches!(e, Update::Page(Event::Asks(_))))
        else {
            unreachable!()
        };
        assert_eq!(question.kind, crate::Asked::Prompt("shop".into()));
        question.answer.give("tea".into());
        a.title("tea");
        a.click(140.);
        let Update::Page(Event::Link(link)) =
            a.wait("local link", |e| matches!(e, Update::Page(Event::Link(_))))
        else {
            unreachable!()
        };
        assert!(link.ends_with("/next%20page.html#two"), "{link}");
        a.click(180.);
        a.key("down");
        a.key("enter");
        a.title("site");
        a.click(180.);
        a.key("down");
        a.key("escape");
        a.click(180.);
        a.key("t");
        a.key("enter");
        a.title("tea");
        a.view.pause();
        let mut b = Panel::new(page(dir.path(), !dark));
        b.wait("second page", |e| matches!(e, Update::Page(Event::Shown)));
        b.click(20.);
        b.title("pressed");
        drop(b);
        a.view.input(Input::Resize {
            width: 480,
            height: 320,
            scale: 1.,
        });
        a.click(60.);
        a.key("end");
        a.key("a");
        a.title("жshopa");
        a.wait(
            "resumed pixels",
            |e| matches!(e,Update::Picture(i) if i.dimensions()==(480,320)),
        );
        a.view.reload();
        a.title("undefined?p=1#top");
        a.wait("reload", |e| matches!(e, Update::Page(Event::Shown)));
        // A delayed blur reply must not freeze the reselected page.
        for _ in 0..3 {
            a.view.pause();
            a.view.input(Input::Resize {
                width: 480,
                height: 320,
                scale: 1.,
            });
        }
        a.click(20.);
        a.title("pressed");
    }
    exited();
}

impl Panel {
    fn press_at(&self, x: f32, y: f32, button: Button) {
        for gesture in [Gesture::Press(1), Gesture::Release(1)] {
            self.view.input(Input::Mouse {
                at: [x, y],
                gesture,
                button,
                modifiers: 0,
            });
        }
    }

    fn media_time(&mut self, movie: &std::path::Path) -> Duration {
        self.press_at(220., 120., Button::Right);
        let Update::Page(Event::Menu(hit)) =
            self.wait("frame menu", |e| matches!(e, Update::Page(Event::Menu(_))))
        else {
            unreachable!()
        };
        let path = url::Url::parse(&hit.media).unwrap().to_file_path().unwrap();
        assert_eq!(path.canonicalize().unwrap(), movie.canonicalize().unwrap());
        hit.frame.expect("time of the frame on screen")
    }

    fn shortcut(&self, key: &str) {
        self.view.input(Input::Key {
            key: key.into(),
            typed: None,
            modifiers: if cfg!(target_os = "macos") {
                crate::frames::CMD
            } else {
                crate::frames::CTRL
            },
            repeat: false,
        });
    }
}

#[test]
#[ignore = "uses the installed browser in an isolated home"]
fn a_movie_reads_ranges_and_stays_paused_after_switching_tabs() {
    let _test = BROWSER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let movie = dir.path().join("товар #1.webm");
    let made = std::process::Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=480x320:rate=18:duration=6,noise=alls=14:allf=t",
            "-an",
            "-threads",
            "2",
            "-c:v",
            "libvpx",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-g",
            "18",
            "-b:v",
            "3M",
        ])
        .arg(&movie)
        .status();
    match made {
        Ok(status) => {
            assert!(status.success() && movie.metadata().unwrap().len() > 1024 * 1024);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Hosts without FFmpeg can still exercise playback. The silent
            // fixture is generated entirely from two colours with:
            // ffmpeg -f lavfi -i "color=c=darkblue:size=480x320:rate=18:duration=6,drawbox=x=6:y=20:w=460:h=30:c=yellow:t=fill:enable='lt(mod(n,6),3)'" \
            //   -an -threads 1 -c:v libvpx -deadline best -g 18 -flags:v +bitexact -fflags +bitexact bars.webm
            fs::write(&movie, include_bytes!("../../tests/bars.webm")).unwrap();
        }
        Err(e) => panic!("could not start FFmpeg: {e}"),
    }
    for dark in [false, true] {
        let mut data = page(dir.path(), dark);
        data.path = movie.clone();
        data.suffix.clear();
        data.plays = true;
        let mut p = Panel::new(data);
        p.wait("movie dimensions", |e| {
            matches!(e, Update::Page(Event::Movie(480, 320)))
        });
        p.wait("movie frame", |e| matches!(e, Update::Picture(_)));
        assert!(p.media_time(&movie).as_millis() < 100);
        p.press_at(220., 120., Button::Left);
        let end = Instant::now() + Duration::from_secs(8);
        let mut seconds = Duration::ZERO;
        while seconds < Duration::from_millis(450) {
            assert!(Instant::now() < end, "play did not advance: {:?}", p.seen);
            p.wait("playing", |e| matches!(e, Update::Picture(_)));
            seconds = p.media_time(&movie);
        }
        p.view.pause();
        thread::sleep(Duration::from_millis(180));
        p.view.input(Input::Resize {
            width: 480,
            height: 320,
            scale: 1.,
        });
        p.wait("resumed panel", |e| matches!(e, Update::Picture(_)));
        let paused = p.media_time(&movie);
        assert!(paused >= seconds);
        thread::sleep(Duration::from_millis(350));
        assert!(p.media_time(&movie).abs_diff(paused) < Duration::from_millis(90));
        p.click(295.);
        thread::sleep(Duration::from_millis(180));
        let end = Instant::now() + Duration::from_secs(6);
        while p.media_time(&movie) <= paused {
            assert!(Instant::now() < end);
            p.wait("playing again", |e| matches!(e, Update::Picture(_)));
        }
    }
    exited();
}

#[test]
#[ignore = "uses the installed browser with an isolated home"]
fn local_controls_copy_cut_paste_choose_and_download() {
    let _test = BROWSER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let data = page(dir.path(), false);
    fs::write(&data.path,r#"<!doctype html><meta charset="utf-8"><title>ready</title><style>
    body{margin:0} input,button,a{box-sizing:border-box;display:block;width:250px;height:40px;padding:0;border:0}
    </style>
    <input value="hello shop" oninput="document.title='value:'+this.value">
    <button onclick="navigator.clipboard.writeText('site')">copy</button>
    <input onpaste="event.preventDefault();document.title='pasted:'+event.clipboardData.getData('text/plain')">
    <a download="show.txt" href="order%20form.txt">download</a>
    <input type=file multiple onchange="document.title=this.files[0].name">
    <button onclick="window.open('https://example.com/shop')">open</button>
    "#).unwrap();
    let file = dir.path().join("order form.txt");
    fs::write(&file, "shop").unwrap();
    for dark in [true, false] {
        let mut p = Panel::new(page(dir.path(), dark));
        p.wait("paint", |e| matches!(e, Update::Page(Event::Shown)));
        p.click(20.);
        p.shortcut("a");
        p.shortcut("c");
        p.wait(
            "copy",
            |e| matches!(e,Update::Copy(text) if text=="hello shop"),
        );
        p.shortcut("x");
        p.wait(
            "cut",
            |e| matches!(e,Update::Copy(text) if text=="hello shop"),
        );
        p.title("value:");
        p.click(100.);
        p.view.input(Input::Paste("shop".into()));
        p.title("pasted:shop");
        p.click(140.);
        let Update::Page(Event::Download { path, suggested }) = p.wait("download", |e| {
            matches!(e, Update::Page(Event::Download { .. }))
        }) else {
            unreachable!()
        };
        assert_eq!(suggested, "show.txt");
        assert_eq!(file.canonicalize().unwrap(), path.canonicalize().unwrap());
        p.click(180.);
        let Update::Page(Event::Chooses {
            answer,
            many,
            folders,
        }) = p.wait("file request", |e| {
            matches!(e, Update::Page(Event::Chooses { .. }))
        })
        else {
            unreachable!()
        };
        assert!(many && !folders);
        answer.give(vec![file.clone()]);
        p.title("order form.txt");
        p.click(220.);
        p.wait(
            "new window",
            |e| matches!(e,Update::Page(Event::Link(link)) if link=="https://example.com/shop"),
        );
        p.click(60.);
        p.wait(
            "button copy",
            |e| matches!(e,Update::Copy(text) if text=="site"),
        );
    }
    exited();
}

#[test]
#[ignore = "uses the installed browser with an isolated home"]
fn a_page_cannot_copy_or_open_a_link_on_its_own_or_from_an_old_press() {
    let _test = BROWSER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let data = page(dir.path(), false);
    fs::write(&data.path,r#"<!doctype html><meta charset="utf-8">
    <button style="width:120px;height:50px" onclick="setTimeout(()=>attempt('late'),3200)">start</button>
    <a href="other.html">next</a>
    <script>
    function attempt(title) {
      document.querySelector('a').click();
      navigator.clipboard.writeText(title).catch(()=>{});
      document.title=title;
    }
    attempt('early');
    </script>"#).unwrap();
    let mut p = Panel::new(data);
    let forbidden =
        |e: &Update| assert!(!matches!(e, Update::Page(Event::Link(_)) | Update::Copy(_)));
    p.wait("ready", |e| {
        forbidden(e);
        matches!(e, Update::Page(Event::Shown))
    });
    p.click(20.);
    p.wait("expired", |e| {
        forbidden(e);
        matches!(e, Update::Page(Event::Title(title)) if title=="late")
    });
    drop(p);
    exited();
}
