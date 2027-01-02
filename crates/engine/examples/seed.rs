//! Build a disposable workload for the window and engine benches.
//! cargo build -p engine --examples --bins && target/debug/examples/seed NEW_DIRECTORY
use anyhow::{Context, Result, ensure};
use client::Home;
use engine::journal::Journal;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use talk::wire::Projects;
use talk::{Act, End, Event, Message, Settings, StepState, Talk};

const PROJECTS: usize = 20;
const CHATS: usize = 1000;
const LONG: &str = "shop-0000";
const ITEMS: usize = 4000;

fn answer(talk: &mut Talk, index: usize, title: &str, at: u64) {
    let user = format!("request-{index}");
    let step = format!("test-{index}");
    for event in [
        Event::Sent(Message {
            id: user.clone(),
            text: format!("{title}. Check the cart at step {index}."),
            ..Default::default()
        }),
        Event::Taken {
            id: user,
            turn: None,
        },
        Event::Grew {
            id: format!("thought-{index}"),
            thought: true,
            more: "Check the subtotal before tax and the discount after rounding.".into(),
        },
        Event::Step {
            id: step.clone(),
            act: Act::Run {
                command: format!("cargo test cart_{index}"),
                about: "Check the discount".into(),
            },
            edits: vec![],
        },
        Event::StepEnded {
            id: step,
            state: StepState::Done,
            out: format!("test cart_{index} ... ok\n1 passed, 0 failed"),
            edits: None,
            pictures: vec![],
            answers: vec![],
        },
        Event::Grew {
            id: format!("reply-{index}"),
            thought: false,
            more: format!(
                "The subtotal for **cart {index}** includes the discount. The regression test in `src/cart.rs` passed."
            ),
        },
        Event::Ended(End::Done),
        Event::Rests,
    ] {
        talk.hear(event, at);
    }
}

fn projects(root: &Path) -> Result<Projects> {
    let mut list = Projects::default();
    for index in 0..PROJECTS {
        let name = match index {
            0 => "shop".to_owned(),
            i => format!("site-{i:02}"),
        };
        let dir = root.join("work").join(&name);
        fs::create_dir_all(dir.join("src"))?;
        fs::write(
            dir.join("README.md"),
            format!("# {name}\n\nShopping cart discounts\n"),
        )?;
        if index == 0 {
            let code: String = (0..4000)
                .map(|i| format!("pub fn cart_{i}() -> u32 {{ {i} }}\n"))
                .collect();
            fs::write(dir.join("src/cart.rs"), &code)?;
            fs::write(
                dir.join("guide.html"),
                "<!doctype html><meta charset=utf-8><title>Shop</title><h1>Discounts</h1><pre>"
                    .to_owned()
                    + &code
                    + "</pre>",
            )?;
            let git = |args: &[&str]| -> Result<()> {
                let mut cmd = std::process::Command::new("git");
                cmd.current_dir(&dir)
                    .args(args)
                    .env_clear()
                    .env("HOME", root.join("home"))
                    .env("GIT_CONFIG_NOSYSTEM", "1")
                    .env("GIT_CONFIG_GLOBAL", root.join("home/.gitconfig"));
                for key in ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
                    if let Some(value) = std::env::var_os(key) {
                        cmd.env(key, value);
                    }
                }
                ensure!(
                    cmd.status()?.success(),
                    "could not prepare the test repository"
                );
                Ok(())
            };
            git(&["init", "--quiet"])?;
            git(&["add", "--", "src/cart.rs"])?;
            fs::write(dir.join("src/cart.rs"), code.replace("u32", "u64"))?;
        }
        list.added.push(client::place::wire(&dir));
    }
    Ok(list)
}

fn seed(root: &Path, binary: &Path) -> Result<Value> {
    ensure!(binary.is_file(), "build the stand-in example beside seed");
    let mut new = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        new.mode(0o700);
    }
    new.create(root)
        .context("use a new folder for the measured profile")?;
    let root = root.canonicalize()?;
    let state = Home::at(root.join("state"))?;
    let bin = root.join("home/.local/bin");
    fs::create_dir_all(&bin)?;
    fs::create_dir(root.join("agent"))?;
    fs::create_dir(root.join("profile"))?;
    for name in ["claude", "codex"] {
        #[cfg(unix)]
        std::os::unix::fs::symlink(binary, bin.join(name))?;
        #[cfg(windows)]
        fs::copy(binary, bin.join(name).with_extension("exe"))?;
    }
    let list = projects(&root)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    let mut journal = Journal::open(&state.journal())?;
    journal.learn("projects", &list)?;
    journal.save(|writer| {
        for n in 0..CHATS {
            let id = format!("shop-{n:04}");
            let agent = if n % 2 == 0 { "claude" } else { "codex" };
            let folder = &list.added[n % PROJECTS];
            let title = format!("Check discount {n:04}");
            let end = now - n as u64 * 60_000;
            let turns = if n == 0 { ITEMS / 4 } else { 1 };
            let created = end - turns as u64 * 1000;
            let mut talk = Talk::default();
            for index in 0..turns {
                answer(&mut talk, index, &title, created + index as u64 * 1000);
            }
            ensure!(
                talk.idle() && talk.items().len() == turns * 4,
                "unexpected seeded conversation length {}",
                talk.items().len()
            );
            let data = json!({
                "id":id, "folder":folder, "agent":agent, "settings":Settings::default(),
                "name":title, "created":created, "updated":end, "seen":end,
                "line":talk.line(), "ended":talk.ended(), "talk":talk
            });
            writer.chat(&id, &data)?;
            for (place, item) in talk.items().iter().enumerate() {
                writer.item(&id, place, item)?;
            }
        }
        Ok(())
    })?;
    fs::write(
        state.path().join("window.json"),
        serde_json::to_vec(&json!({"open":LONG}))?,
    )?;
    Ok(
        json!({"root":root,"project":list.added[0],"chat":LONG,"items":ITEMS,"sessions":CHATS,"projects":PROJECTS}),
    )
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(args.len() == 1, "usage: seed NEW_DIRECTORY");
    let binary = std::env::current_exe()?
        .with_file_name(format!("stand-in{}", std::env::consts::EXE_SUFFIX));
    println!("{}", seed(Path::new(&args[0]), &binary)?);
    Ok(())
}

#[test]
fn the_measured_home_is_new_and_reopens_with_all_its_rows() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("new home");
    let bin = std::env::current_exe()?;
    let summary = seed(&folder, &bin)?;
    assert_eq!(summary["projects"], PROJECTS);
    assert!(seed(&folder, &bin).is_err());
    let state = Home::at(folder.join("state"))?;
    let journal = Journal::open(&state.journal())?;
    let list: Projects = journal.fact("projects")?.unwrap();
    assert_eq!(list.added.len(), PROJECTS);
    let rows = journal.records::<Value>(false, |key, row| row["id"] == key)?;
    assert_eq!(rows.len(), CHATS);
    for project in list.added {
        assert_eq!(
            rows.iter().filter(|r| r["folder"] == project).count(),
            CHATS / PROJECTS
        );
    }
    let items = journal.items(LONG)?.unwrap();
    assert_eq!(items.len(), ITEMS);
    let mut talk: Talk =
        serde_json::from_value(rows.iter().find(|r| r["id"] == LONG).unwrap()["talk"].clone())?;
    talk.load(items);
    assert_eq!(talk.turns(), 1000);
    assert!(talk.idle());
    Ok(())
}
