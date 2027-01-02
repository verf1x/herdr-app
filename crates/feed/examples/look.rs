//! Pictures of a made-up conversation with every kind of row, to look at.
//!
//! `cargo run -p feed --example look -- <folder> [--dark] [--ru] [--narrow]`

use feed::icons::Icons;
use feed::look::Look;
use feed::{Feed, Rows};
use gpui::{AppContext, HeadlessAppContext, ListOffset, px, size};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use talk::*;

const ANSWER: &str = r#"# The cart keeps its goods

The goods were lost because `cart.js:4` read the **old key**. Now there is one key, and the total is *counted on the server*: $15 instead of $4,577. See `docs/keys.md`, `https://shop.example/cart` and [the page of the cart](www.shop.example/cart).

- the key is `cart:v2`, the old one is moved over
- a parcel to the island is ~~free~~ 300
  - by sea only

1. Open the cart
2. Reload it

> What was in the cart stays there for 30 days.

```js
// The old key is moved over once.
export async function restore(user) {
	const goods = await store.get(`cart:${user.id}`) ?? [];
	if (goods.length > 0 && /^cart/.test(user.key)) return goods.map((g) => ({ ...g, count: 1 }));
	throw new Error("nothing in the cart"); /* told to the person */
}
```

```rust
/// What a cart costs.
pub fn total(goods: &[Good]) -> Result<Price, Error> {
    let sum: u64 = goods.iter().map(|g| g.price * g.count as u64).sum();
    Ok(Price::new(sum, 'R'))
}
```

```diff
-const KEY = "cart";
+const KEY = "cart:v2";
 export { KEY };
```

```sh
# Both sides at once
npm test -- --run cart && curl -s "$HOST/cart" | jq '.goods | length'
```

| Page | Before | After | What is there |
| --- | ---: | ---: | :--- |
| `cart.js` | 1.2 s | **0.3 s** | the goods, their number and the total of the whole order |
| delivery | 840 ms | 210 ms | ![small](small.png) |

<b>Raw HTML</b> stays text.

![the cart](cart.png)

![one](one.png) ![two](two.png) ![three](three.png)

And one that is not there: ![gone](gone.png)"#;

fn item(id: &str, body: Body) -> Item {
    Item {
        id: id.into(),
        at: 1_798_000_000_000,
        end: Some(1_798_000_065_000),
        over: false,
        body,
    }
}

fn step(id: &str, act: Act, change: impl FnOnce(&mut Step)) -> Item {
    let mut step = Step::new(act);
    step.state = StepState::Done;
    change(&mut step);
    item(id, Body::Step(step))
}

fn picture(folder: &Path, name: &str, width: u32, height: u32, color: [u8; 3]) {
    let picture = image::RgbaImage::from_fn(width, height, |x, y| {
        let light = (x * 60 / width + y * 40 / height) as u8;
        let [r, g, b] = color.map(|c| c.saturating_add(light));
        image::Rgba([r, g, b, 255])
    });
    picture.save(folder.join(name)).expect("a picture");
}

fn talk(folder: &Path) -> Vec<Item> {
    let said = |id: &str, text: &str, files: Vec<String>| {
        let said = Said {
            transition: None,
            text: text.into(),
            files,
            mid: false,
            reached: Reached::Taken,
            turn: Some("t".into()),
        };
        item(id, Body::User(said))
    };
    let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
    let run = |command: &str| Act::Run {
        command: command.into(),
        about: String::new(),
    };
    let edit = Edit::of(
        "cart.js",
        "const KEY = \"cart\";\nexport function read() {\n  return get(KEY);\n}\n",
        "const KEY = \"cart:v2\";\nexport function read() {\n  move();\n  return get(KEY);\n}\n",
    );
    let mut first = item(
        "a1",
        Body::Text {
            text: ANSWER.into(),
        },
    );
    first.over = true;
    let pictures = vec![path("one.png"), path("notes.pdf")];
    vec![
        said(
            "u1",
            "Why does the cart lose its goods?\nLook at `cart.js` too.",
            pictures,
        ),
        item(
            "t1",
            Body::Thought {
                text: "The key may be another one after the update.".into(),
            },
        ),
        step(
            "s1",
            Act::Read {
                path: path("cart.js"),
            },
            |_| {},
        ),
        first,
        said("u2", "And now check it", vec![]),
        step("s2", run("npm test"), |s| s.out = "12 passed".into()),
        step(
            "s3",
            Act::Edit {
                path: path("cart.js"),
            },
            |s| s.edits = vec![edit],
        ),
        step("s4", run("npm run build"), |s| s.state = StepState::Failed),
        item(
            "a2",
            Body::Text {
                text: "The build does not go on: `docs/keys.md` is in the way.".into(),
            },
        ),
        item(
            "n1",
            Body::Note(Note::Compacted {
                from: Some(182_000),
                to: Some(21_000),
            }),
        ),
    ]
}

fn main() {
    let folder = std::env::args().nth(1).expect("a folder for the pictures");
    let is = |flag: &str| std::env::args().any(|a| a == flag);
    if is("--ru") {
        feed::lang::speak("ru");
    }
    let work = std::env::temp_dir().join(format!("herdr-native-look-{}", std::process::id()));
    std::fs::create_dir_all(work.join("docs")).expect("a folder");
    for name in ["cart.js", "docs/keys.md", "notes.pdf"] {
        std::fs::write(work.join(name), "x").expect("a file");
    }
    picture(&work, "cart.png", 1800, 900, [90, 120, 170]);
    picture(&work, "small.png", 240, 90, [170, 120, 60]);
    picture(&work, "one.png", 800, 600, [60, 130, 90]);
    picture(&work, "two.png", 500, 700, [150, 70, 90]);
    picture(&work, "three.png", 900, 500, [80, 80, 150]);

    let text = gpui_platform::current_platform(true).text_system();
    let mut cx = HeadlessAppContext::with_platform(
        text,
        Arc::new(Icons),
        gpui_platform::current_headless_renderer,
    );
    let items = talk(&work);
    let there = work.to_string_lossy().into_owned();
    let wide = if is("--narrow") { 430. } else { 860. };
    let window = cx.open_window(size(px(wide), px(1000.)), |_, cx| {
        gpui_base::init(cx);
        feed::look::fonts(cx);
        let look = if is("--dark") {
            Look::dark()
        } else {
            Look::light()
        };
        look.install(cx);
        cx.new(|cx| {
            let head = Head::default();
            Feed::new(Rows::new(0, items, &head), head, &there, "Claude Code", cx).goes_back(true)
        })
    });
    let window = window.expect("a window without a screen");
    let mut frame = |change: &dyn Fn(&mut Feed, &mut gpui::Context<Feed>)| {
        for n in 0..12 {
            cx.update_window(window.into(), |root, window, cx| {
                let feed = root.downcast::<Feed>().expect("the feed");
                if n == 0 {
                    feed.update(cx, change);
                }
                window.draw(cx).clear(cx);
            })
            .expect("the window");
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(15));
        }
        window
            .render_current_to_image(&mut cx)
            .expect("a picture of the window")
    };
    let turns = |feed: &mut Feed, cx: &mut gpui::Context<Feed>| {
        // What is folded is to be seen too.
        for _ in 0..2 {
            for index in (0..feed.rows().len()).rev() {
                if matches!(
                    feed.rows().get(index).part,
                    feed::Part::Step { open: false } | feed::Part::Worked { open: false }
                ) {
                    feed.flip(index, cx);
                }
            }
        }
        feed.list().scroll_to(ListOffset::default());
    };
    let first = frame(&turns);
    first
        .save(format!("{folder}/feed-1.png"))
        .expect("the folder");
    for page in 2..=5 {
        let next = frame(&|feed, _| feed.list().scroll_by(px(880.)));
        next.save(format!("{folder}/feed-{page}.png"))
            .expect("the folder");
    }
    std::fs::remove_dir_all(&work).expect("the folder made here");
}
