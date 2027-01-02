//! Herdr with the native desk. Only installed panel mods run in the script host.
mod appearance;
mod control;
mod fonts;
mod panel;
mod picker;
mod project_panels;
mod terminals;
#[cfg(all(test, any(windows, target_os = "linux")))]
mod windows_shortcuts;
pub(crate) use terminals::agent_draft;

use crate::{layout, mods, settings};
use desk::{Guest, Shell, Visit, over};
use feed::look::Look;
use gpui::prelude::*;
use gpui::{App, AssetSource, Context, Entity, KeyBinding, SharedString, Window, WindowAppearance};
use herdr_shell::{AppAssets, ShellRoot, ShellRuntime, Watcher};
use serde_json::{Value, json};
use std::{borrow::Cow, cell::RefCell, path::Path, rc::Rc};

/// Cargo may separate build artifacts from the binaries in target/<profile>.
#[cfg(test)]
fn test_programs(exe: &Path) -> &Path {
    let dir = exe.parent().expect("test binary directory");
    if dir.ends_with("out") {
        let build = dir.ancestors().nth(3).unwrap();
        assert!(build.ends_with("build"));
        return build.parent().unwrap();
    }
    assert!(dir.ends_with("deps"));
    dir.parent().unwrap()
}

#[test]
fn cargo_test_binary_layouts() {
    for exe in [
        "target/debug/deps/app-hash",
        "target/debug/build/herdr-app/hash/out/app-hash",
    ] {
        assert_eq!(test_programs(Path::new(exe)), Path::new("target/debug"));
    }
}

fn attention_sound(sound: &str) {
    if !cfg!(test)
        && std::env::var_os("HERDR_NATIVE_PREVIEW").is_none()
        && settings::get().sounds.enabled
    {
        crate::sound::play(sound);
    }
}

struct Assets(AppAssets);
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match feed::icons::Icons.load(path)? {
            Some(data) => Ok(Some(data)),
            None => self.0.load(path),
        }
    }
    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut files = self.0.list(path)?;
        if path.is_empty() {
            files.extend(feed::icons::Icons.list(path)?);
        }
        Ok(files)
    }
}

fn read(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn run() -> anyhow::Result<()> {
    // Only the explicit migration and staging tools require a scratch profile.
    if std::env::args_os().len() > 2 {
        return maintenance();
    }
    let dir = mods::app_dir();
    std::fs::create_dir_all(&dir)?;
    desk::prepare_profile(&dir, None)?;
    mods::init_kit_shared(&dir);
    mods::write_workspace()?;
    appearance::install_themes();
    #[cfg(target_os = "macos")]
    crate::core_bin::fill_path();
    let choices = settings::load_connection_choices().unwrap_or_default();
    crate::wsl::init(choices.wsl);
    let core_available = match crate::core_bin::find(choices.core.as_deref()) {
        Ok(Some(bin)) => {
            crate::core_bin::use_core(bin);
            true
        }
        Ok(None) => false,
        Err(error) => {
            eprintln!("herdr-app: {error}");
            false
        }
    };
    let layout = read(&dir.join("layouts/kit.json"));
    let host = Panels {
        core_available,
        layout,
        requests: RefCell::default(),
    };
    desk::launch(Assets(AppAssets::new(dir).following_links()), host)
}

fn maintenance() -> anyhow::Result<()> {
    anyhow::ensure!(
        std::env::var_os("HERDR_APP_HOME").is_some_and(|s| !s.is_empty()),
        "set HERDR_APP_HOME to an isolated profile"
    );
    let dir = mods::app_dir();
    std::fs::create_dir_all(&dir)?;
    let dir = dir.canonicalize()?;
    let standard = std::env::home_dir().map(|home| home.join(".config"));
    let configured = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(std::path::PathBuf::from);
    for config in [standard, configured].into_iter().flatten() {
        anyhow::ensure!(
            config.join("herdr-app").canonicalize().ok().as_ref() != Some(&dir),
            "the ordinary profile is in use"
        );
    }
    let args: Vec<_> = std::env::args_os().skip(2).collect();
    if let [op, version] = args.as_slice()
        && op == "--check"
        && version.to_str().and_then(|v| v.parse::<u32>().ok()) == Some(desk::WIRE)
    {
        return desk::prepare_profile(&dir, None);
    }
    if let [op, src] = args.as_slice()
        && op == "--import"
    {
        return desk::prepare_profile(&dir, Some(Path::new(src)));
    }
    if let [op, src] = args.as_slice()
        && op == "--import-projects"
    {
        let home = std::env::var_os("HERDR_NATIVE_HOME")
            .filter(|p| Path::new(p).is_absolute())
            .ok_or_else(|| anyhow::anyhow!("set HERDR_NATIVE_HOME to a fresh absolute path"))?;
        return desk::prepare_with_projects(&dir, Path::new(src), Path::new(&home));
    }
    anyhow::bail!("expected --native --check <wire> or --native --import[-projects] <profile>")
}

struct Panels {
    core_available: bool,
    layout: Value,
    requests: RefCell<Option<async_channel::Receiver<mods::Request>>>,
}

struct CopyView {
    id: u64,
    name: String,
    root: Entity<ShellRoot>,
    _watch: Option<Watcher>,
}

#[derive(Default)]
struct Loaded {
    project: Option<gpui::WeakEntity<project_panels::Panel>>,
    runtime: Option<Rc<ShellRuntime>>,
    view: Option<CopyView>,
    dialog: Option<(String, CopyView)>,
    picker: Option<(String, Value)>,
}

struct Dialog {
    width: f32,
    height: f32,
    view: Entity<ShellRoot>,
}
impl gpui::Render for Dialog {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        let size = window.viewport_size();
        let dim = |n: f32, room: gpui::Pixels| {
            let room = f32::from(room);
            gpui::px(
                (if n <= 1. {
                    n * room
                } else {
                    n * settings::zoom()
                })
                .clamp(1., (room - 16.).max(1.)),
            )
        };
        gpui::div()
            .w(dim(self.width, size.width))
            .h(dim(self.height, size.height))
            .child(self.view.clone())
    }
}
impl Loaded {
    fn load(
        &mut self,
        name: &str,
        props: Value,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<CopyView> {
        let dir = mods::mods_dir().join(name);
        anyhow::ensure!(
            dir.join("main.js").is_file(),
            "{name} is no longer installed"
        );
        if self.runtime.is_none() {
            self.runtime = Some(ShellRuntime::new(cx)?)
        }
        let runtime = self.runtime.as_ref().unwrap();
        let id = mods::prepare_load(&mods::Instance {
            name: name.into(),
            props,
        }, None); // Installed panels are profile mods, never project code.
        let root = runtime.try_load(&dir, window, cx)?;
        let watch = runtime.watch(&root, window, cx).ok();
        Ok(CopyView {
            id,
            name: name.into(),
            root,
            _watch: watch,
        })
    }

    fn copies(&self) -> impl Iterator<Item = &CopyView> {
        self.view
            .iter()
            .chain(self.dialog.iter().map(|(_, view)| view))
    }

    fn shown(&self) {
        mods::set_shown_copies(self.copies().map(|c| c.id).collect());
    }

    fn open(
        &mut self,
        guest: &Guest,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<gpui::AnyView> {
        self.view = None;
        self.shown();
        panel::current(Some(&guest.id));
        let next = self
            .load(&guest.name, guest.props.clone(), window, cx)
            .inspect_err(|_| panel::current(None))?;
        let root = cx
            .new(|cx| panel::Panel::new(next.id, next.name.clone(), next.root.clone(), window, cx));
        self.view = Some(next);
        self.shown();
        Ok(root.into())
    }

    fn dialog(
        &mut self,
        id: String,
        spec: Value,
        shell: &Shell,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        let Some(name) = spec["mod"].as_str() else {
            return Ok(());
        };
        // A tab can open another view of itself, never a path supplied in a message.
        if self.view.as_ref().is_none_or(|v| v.name != name) {
            return Ok(());
        }
        let mut props = spec["props"].clone();
        if !props.is_object() {
            props = json!({});
        }
        props["overlay"] = json!(id);
        let next = self.load(name, props, window, cx)?;
        let view = next.root.clone();
        self.picker = None;
        self.dialog = Some((id, next));
        self.shown();
        over::open(
            &shell.model,
            "guest-dialog",
            over::Place::Center,
            window,
            cx,
            |_, _| Dialog {
                width: spec["width"].as_f64().unwrap_or(0.9) as f32,
                height: spec["height"].as_f64().unwrap_or(0.9) as f32,
                view,
            },
        );
        Ok(())
    }

    fn refresh(&self, all: bool, cx: &mut App) {
        if let Some(rt) = &self.runtime {
            for view in self.copies() {
                if all || mods::snapshot_changed(view.id) {
                    let _ = rt.refresh(&view.root, cx);
                }
            }
        }
    }
}

impl desk::Host for Panels {
    fn init(&self, cx: &mut App) {
        cx.set_app_identity("dev.herdr.app", "Herdr");
        fonts::load(cx);
        cx.on_app_quit(|_| {
            mods::finish_shared();
            async {}
        })
        .detach();
        #[cfg(not(test))]
        if let Err(error) = crate::keys::load(cx) {
            eprintln!("herdr-app: {error}");
        }
        self.requests.replace(Some(mods::install_policy()));
        mods::init(cx);
    }

    fn initial(&self) -> desk::Kept {
        desk::preferences(&read(&mods::app_dir().join("shared.json")))
    }
    fn keyboard(&self) -> Option<std::path::PathBuf> {
        Some(mods::app_dir().join("keys.json"))
    }
    fn theme(&self, appearance: WindowAppearance) -> Look {
        appearance::resolve(&self.layout, appearance)
    }

    fn bind_panels(&self, guests: &[Guest], keys: &Value, cx: &mut App) -> desk::PanelKeys {
        let mut result = desk::PanelKeys::default();
        terminals::bind(keys, &mut result.commands, cx);
        for guest in guests {
            if guest.id != "terminal" {
                panel::bind(keys, &guest.name, &mut result.commands, cx);
            }
        }
        for (key, value) in keys["layout:kit"].as_object().into_iter().flatten() {
            if let Some(id) = value.as_str().and_then(|s| s.strip_prefix("kit.tab-"))
                && guests.iter().any(|g| g.id == id)
                && desk::tab_key(key, id)
                && let Ok(binding) =
                    KeyBinding::load(key, Box::new(Visit(id.into())), None, false, None, cx)
            {
                result.tabs.push((id.to_owned(), key.clone()));
                cx.bind_keys([binding]);
            }
        }
        result
    }

    fn mount(&self, shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
        control::listen(window, cx);
        if !self.core_available {
            shell.model.update(cx, |m, cx| {
                m.warn(
                    feed::lang::book::TERMINALS_UNAVAILABLE.get(),
                    feed::lang::book::TERMINALS_UNAVAILABLE_SETUP.get().into(),
                    cx,
                )
            });
        }
        shell.model.update(cx, |m, _| {
            m.set_classic_interface(settings::load_interface() == settings::Interface::Classic);
        });
        #[cfg(not(test))]
        appearance::live::watch(window, cx);
        let delivery = settings::load_person()
            .map(|person| {
                window.set_content_zoom(person.zoom, cx);
                person.notifications
            })
            .unwrap_or_default();
        let mut guests = self.installed();
        guests.insert(0, terminals::tab());
        guests.push(project_panels::tab());
        let terminals = cx.new(|cx| terminals::Terminals::new(&shell.model, cx));
        terminals::alerts::listen(&terminals, delivery, window, cx);
        let destinations = terminals.downgrade();
        let source = shell.model.clone();
        source.update(cx, |m, cx| {
            m.font_options = Some(fonts::options(cx));
            if !window.is_window_active() {
                m.in_front(false, cx);
            }
        });
        let center =
            cx.new(|cx| terminals::center::Center::new(terminals.clone(), source.clone(), cx));
        shell.console = Some(center.into());
        let search = terminals.clone();
        shell.split_search = Some(Box::new(move |cx| {
            terminals::Terminals::search_splits(&search, cx)
        }));
        let keys = terminals.downgrade();
        shell.console_key = Some(Box::new(move |page, command, window, cx| {
            keys.update(cx, |p, cx| p.shortcut(page, command, window, cx))
                .unwrap_or(false)
        }));
        shell.begin_frame = Some(crate::terminal::next_frame);
        let repaint = terminals.clone();
        cx.observe_global::<Look>(move |_, cx| {
            repaint.read(cx).refresh_theme(cx);
            mods::request(mods::Request::Refresh);
        })
        .detach();
        cx.observe(&terminals, |shell, panel, cx| {
            if shell.guest_visible("terminal", cx) {
                let current = panel.read(cx).current(cx);
                shell
                    .model
                    .update(cx, |m, _| m.terminal_directory = current);
            }
        })
        .detach();
        let follow = terminals.clone();
        cx.observe(&source, move |_, model, cx| {
            let project = model.read(cx).panel_project();
            if follow.read(cx).project != project {
                let project = project.to_owned();
                follow.update(cx, |p, cx| p.follow(project, cx));
            }
        })
        .detach();
        let launch = terminals.clone();
        let style = self.layout.clone();
        cx.subscribe_in(&source, window, move |shell, model, event, window, cx| {
            if let desk::Happened::FocusTerminal = event {
                launch.update(cx, |p, cx| p.refocus(window, cx));
            }
            if let desk::Happened::Fonts = event {
                fonts::open(model, window, cx);
            }
            if let desk::Happened::Themes = event {
                appearance::open(model, style.clone(), window, cx);
            }
            if let desk::Happened::ClassicInterface(on) = event {
                let choice = if *on { settings::Interface::Classic } else { settings::Interface::Kit };
                if let Err(error) = settings::remember_interface(choice) {
                    model.update(cx, |m, cx| {
                        m.set_classic_interface(!*on);
                        m.failure(error.to_string(), cx);
                        cx.notify();
                    });
                }
            }
            if let desk::Happened::Zoom(level) = event
                && let Err(error) = settings::remember_native_zoom(*level)
            {
                model.update(cx, |m, cx| m.failure(error.to_string(), cx));
            }
            if let desk::Happened::Given(row) = event {
                let mut value = row.clone();
                let previous = mods::shared("kit.given")
                    .and_then(|v| v["at"].as_u64())
                    .unwrap_or_default();
                value["at"] = json!(feed::now().max(previous.saturating_add(1)));
                mods::set_shared("kit.given".into(), value);
            }
            if let desk::Happened::Vacated(folder) = event {
                let visible = shell.guest_visible("terminal", cx);
                if !model
                    .read(cx)
                    .desk
                    .rows()
                    .iter()
                    .any(|r| &r.folder == folder)
                {
                    launch.update(cx, |p, cx| p.vacated(folder, visible, cx));
                }
            }
            if let desk::Happened::PasteAgent {
                lease,
                words,
                notes,
            } = event
            {
                let desk = &model.read(cx).desk;
                let current = desk.shown_row().and_then(|row| row.terminal.as_ref());
                let page = desk.page.terminal().map(str::to_owned);
                if current == Some(lease)
                    && launch.update(cx, |p, cx| match &page {
                        Some(key) => p.paste_main(key, lease, words, window, cx),
                        None => p.paste_draft(lease, words, cx),
                    })
                {
                    if !notes.is_empty() {
                        model.update(cx, |m, cx| m.notes_sent(notes, cx));
                    }
                    if page.is_none() {
                        if !shell.guest_visible("terminal", cx) {
                            shell.visit("terminal", window, cx);
                        }
                        launch.update(cx, |p, cx| p.refocus(window, cx));
                    }
                } else {
                    model.update(cx, |m, cx| m.copy_for_terminal(words.clone(), cx));
                }
            }
            if let desk::Happened::ReturnTerminal(lease) = event {
                terminals::finish(lease.clone(), model.clone(), cx);
            }
            if matches!(event, desk::Happened::Machines) {
                launch.update(cx, |p, cx| p.list_machines(model.clone(), cx));
            }
            if let desk::Happened::Terminal(command) = event {
                if matches!(
                    command,
                    desk::Launch::Agent(_)
                        | desk::Launch::In(_)
                        | desk::Launch::Remote { .. }
                        | desk::Launch::Shell
                        | desk::Launch::Worktree { .. }
                        | desk::Launch::Command { .. }
                ) {
                    return launch.update(cx, |p, cx| p.main_shell(command, window, cx));
                }
                let visible = shell.guest_visible("terminal", cx);
                launch.update(cx, |p, cx| {
                    p.follow(
                        model.read(cx).on_screen()["cwd"]
                            .as_str()
                            .unwrap_or_default()
                            .into(),
                        cx,
                    );
                    p.launch(command, window, cx)
                });
                if !visible {
                    shell.visit("terminal", window, cx);
                }
            }
        })
        .detach();
        cx.subscribe_in(
            &terminals,
            window,
            |shell, _, _: &terminals::Empty, window, cx| {
                if shell.guest_visible("terminal", cx) {
                    shell.visit("terminal", window, cx);
                }
            },
        )
        .detach();
        cx.subscribe(&terminals, |shell, _, event: &terminals::Open, cx| {
            use feed::places::Leads;
            match &event.0 {
                Leads::Page(url) | Leads::Out(url) => cx.open_url(url),
                Leads::File(place) => shell.model.update(cx, |model, cx| {
                    model.open_place(place.clone(), Some(desk::Tab::Guest), cx)
                }),
            }
        })
        .detach();
        let loaded = Rc::new(RefCell::new(Loaded::default()));
        picker::install(&shell.model, &loaded, cx);
        let panels = loaded.clone();
        let project_model = shell.model.clone();
        shell.install_guests(
            guests,
            Box::new(move |g, w, cx| {
                panels.borrow_mut().project = None;
                if g.id == "terminal" {
                    let mut loaded = panels.borrow_mut();
                    loaded.view = None;
                    loaded.shown();
                    panel::current(None);
                    terminals.update(cx, |p, cx| p.open(&source, w, cx));
                    return Ok(terminals.clone().into());
                }
                if g.id == project_panels::ID {
                    let mut loaded = panels.borrow_mut();
                    loaded.view = None;
                    loaded.shown();
                    panel::current(None);
                    let model = project_model.clone();
                    let project = cx.new(|cx| {
                        project_panels::Panel::new(model, mods::app_dir(), w, cx)
                    });
                    loaded.project = Some(project.downgrade());
                    return Ok(project.into());
                }
                panels
                    .borrow_mut()
                    .open(g, w, cx)
                    .map_err(|e| format!("{e:#}"))
            }),
            cx,
        );
        let Some(rx) = self.requests.take() else {
            return;
        };
        panel::activity(window);
        cx.observe_window_activation(window, |_, w, _| {
            if w.is_window_active() {
                crate::control::activated(settings::Interface::Kit);
            }
            panel::activity(w);
        })
            .detach();
        let model = shell.model.clone();
        mods::set_shared(
            "kit.takes".into(),
            json!(["thread", "file", "words", "agent"]),
        );
        let language = || feed::lang::book::LANGUAGE_CODE.get();
        let mut spoken = language();
        mods::set_shared("kit.language".into(), json!(spoken));
        let mut here = model.read(cx).on_screen();
        mods::set_shared("kit.here".into(), here.clone());
        let visible = loaded.clone();
        cx.observe(&model, move |_, model, cx| {
            let mut active = visible.borrow_mut();
            if active.dialog.is_some()
                && model
                    .read(cx)
                    .over
                    .as_ref()
                    .is_none_or(|o| o.of != "guest-dialog")
            {
                active.dialog = None;
                active.picker = None;
                active.shown();
            }
            if active.view.is_some() && model.read(cx).desk.kept.panel.tab != Some(desk::Tab::Guest)
            {
                active.view = None;
                active.shown();
                panel::current(None);
            }
            if spoken != language() {
                spoken = language();
                mods::set_shared("kit.language".into(), json!(spoken));
                mods::request(mods::Request::Refresh);
            }
            let next = model.read(cx).on_screen();
            if next != here {
                here = next;
                mods::set_shared("kit.here".into(), here.clone());
            }
        })
        .detach();
        let mut last = mods::shared("kit.do")
            .and_then(|v| v["at"].as_u64())
            .filter(|&at| at.saturating_sub(feed::now()) <= 5_000)
            .unwrap_or(0);
        // Project verification touches Git and disk. Keep its ordering independent
        // of the profile's notification, command and refresh queue.
        let (checks, jobs) = async_channel::unbounded::<project_panels::Pending>();
        let panels = loaded.clone();
        cx.spawn_in(window, async move |shell, cx| {
            while let Ok(pending) = jobs.recv().await {
                let (pending, valid) = cx.background_executor().spawn(async move {
                    let valid = pending.valid();
                    (pending, valid)
                }).await;
                if shell.update_in(cx, |s, window, cx| {
                    let active = panels.borrow().project.as_ref().and_then(|p| p.upgrade());
                    if s.guest_visible(project_panels::ID, cx) && let Some(panel) = active {
                        panel.update(cx, |p, cx| p.deliver(pending, valid, window, cx));
                    }
                }).is_err() {
                    break;
                }
            }
        }).detach();
        cx.spawn_in(window, async move |shell, cx| {
            while let Ok(request) = rx.recv().await {
                let Some(request) = request.at_delivery() else { continue };
                let project = loaded.borrow().project.clone();
                if let Some(project) = project.and_then(|p| p.upgrade())
                    && let Ok(Some(pending)) = shell.update_in(cx, |s, _, cx| {
                        s.guest_visible(project_panels::ID, cx)
                            .then(|| project.read(cx).pending(&request, cx))
                            .flatten()
                    })
                {
                    let _ = checks.try_send(pending);
                }
                if shell
                    .update_in(cx, |s, window, cx| match request {
                        mods::Request::SystemNotify(note) => cx.show_system_notification(note),
                        mods::Request::WithdrawSystemNotification(tag) => {
                            cx.dismiss_system_notification(&tag).detach();
                        }
                        mods::Request::Run { name, args } if name == "agent.focus" => {
                            if let Some(address) = args["terminal"].as_str() {
                                let _ = destinations
                                    .update(cx, |p, cx| p.focus_address(address, window, cx));
                            }
                        }
                        mods::Request::OpenOverlay { spec, .. } if spec["kind"] == "toast" => {
                            let note = &spec["notification"];
                            let title = note["title"].as_str().unwrap_or_default();
                            let body = note["body"].as_str().unwrap_or_default();
                            if note["action"]["name"] == "agent.focus"
                                && let Some(address) = note["action"]["args"]["terminal"].as_str()
                                && destinations
                                    .update(cx, |p, cx| p.notice_for(address, title, body, cx))
                                    .unwrap_or(false)
                            {
                                return;
                            }
                            s.model.update(cx, |m, cx| {
                                if matches!(note["level"].as_str(), Some("warning" | "error")) {
                                    m.warn(title, body.into(), cx);
                                } else {
                                    let words = if body.is_empty() {
                                        title.to_owned()
                                    } else {
                                        format!("{title} – {body}")
                                    };
                                    m.say(words, cx);
                                }
                            });
                        }
                        mods::Request::OpenOverlay { id, spec } => {
                            if let Err(e) = loaded.borrow_mut().dialog(id, spec, s, window, cx) {
                                s.model.update(cx, |m, cx| m.failure(e.to_string(), cx));
                            }
                        }
                        mods::Request::CloseOverlay { id } => {
                            if loaded
                                .borrow()
                                .dialog
                                .as_ref()
                                .is_some_and(|(key, _)| key == &id)
                            {
                                over::close(&s.model, window, cx);
                            }
                        }

                        mods::Request::Run { name, args }
                            if name == "layout.hide" && args["id"] == "panel" =>
                        {
                            if loaded.borrow().view.is_some()
                                && s.model.read(cx).desk.kept.panel.tab == Some(desk::Tab::Guest)
                            {
                                s.turn_guest_off(window, cx);
                            }
                        }
                        mods::Request::Run { name, args }
                            if name == "kit.do" && args.get("picker").is_some() =>
                        {
                            let patch = picker::choice(&loaded.borrow(), &args);
                            if let Some(patch) = patch {
                                s.model.update(cx, |m, cx| m.apply_model_choice(&patch, cx));
                            }
                        }
                        mods::Request::Run { name, .. } if name == "kit.do" => {
                            if let Some(value) = mods::shared("kit.do") {
                                s.model
                                    .update(cx, |m, cx| m.from_guest(value, &mut last, cx));
                            }
                        }
                        mods::Request::Changed => loaded.borrow().refresh(false, cx),
                        mods::Request::Refresh => loaded.borrow().refresh(true, cx),
                        _ => {}
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
}

impl Panels {
    fn installed(&self) -> Vec<Guest> {
        desk::guests(&self.layout)
            .into_iter()
            .filter(|g| {
                let path = mods::mods_dir().join(&g.name);
                path.join("mod.json").is_file() && path.join("main.js").is_file()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod desktop;
    #[cfg(unix)]
    mod terminal_pair;

    use super::*;
    use desk::{Host, Model, Tab};
    use gpui::{AppContext, MouseButton, TestAppContext, VisualTestContext};
    use std::{fs, process::Command};

    /// Optional local check of the actual installers, in a scratch app home.
    #[gpui::test]
    #[ignore]
    fn installed_panels_load_in_check_mode(cx: &mut TestAppContext) {
        let home = mods::app_dir();
        assert!(
            home.canonicalize()
                .unwrap()
                .starts_with(std::env::temp_dir().canonicalize().unwrap())
                || home.canonicalize().unwrap().starts_with("/private/tmp")
                || home.canonicalize().unwrap().starts_with("/tmp")
        );
        let layout = read(&home.join("layouts/kit.json"));
        let host = Panels {
            core_available: true,
            layout,
            requests: RefCell::default(),
        };
        let guests = host.installed();
        assert!(!guests.is_empty());
        if let Some(root) = std::env::var_os("NATIVE_DESKTOP_ROOT") {
            assert_eq!(std::env::home_dir().unwrap(), Path::new(&root).join("home"));
            assert_eq!(home, Path::new(&root).join("profile"));
            assert!(guests.iter().any(|guest| guest.id == "notes"));
        }
        mods::install_check_policy();
        cx.update(|cx| {
            host.init(cx);
            desk::keys(None, cx);
            host.theme(WindowAppearance::Dark).install(cx);
        });
        let mut loaded = Loaded::default();
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, _| m.desk.kept.folder = "/w/shop".into());
        let window = cx.add_window(|w, cx| {
            let mut shell = Shell::new(model.clone(), w, cx);
            shell.install_guests(
                guests.clone(),
                Box::new(move |guest, w, cx| loaded.open(guest, w, cx).map_err(|e| e.to_string())),
                cx,
            );
            shell
        });
        let shell = window.root(cx).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        cx.simulate_input("draft");
        cx.run_until_parked();
        for appearance in [WindowAppearance::Light, WindowAppearance::Dark] {
            cx.update(|w, cx| {
                host.theme(appearance).install(cx);
                w.refresh();
            });
            cx.run_until_parked();
            for guest in &guests {
                let selector = match guest.id.as_str() {
                    "task-kit" => Some("guest-task-kit"),
                    "skill-library" => Some("guest-skill-library"),
                    "wiki-kit" => Some("guest-wiki-kit"),
                    _ => None,
                };
                for shown in [true, false] {
                    if let Some(selector) = selector {
                        let at = cx.debug_bounds(selector).expect(selector).center();
                        cx.simulate_click(at, Default::default());
                    } else {
                        cx.update(|w, cx| shell.update(cx, |s, cx| s.visit(&guest.id, w, cx)));
                    }
                    cx.run_until_parked();
                    assert_eq!(
                        shell.read_with(&cx, |s, cx| s.guest_visible(&guest.id, cx)),
                        shown
                    );
                    assert_eq!(
                        cx.debug_bounds("installed-panel").is_some(),
                        shown,
                        "{}",
                        guest.name
                    );
                    assert!(cx.debug_bounds("panel-fails").is_none());
                    assert_eq!(
                        shell.read_with(&cx, |s, cx| s.composer.read(cx).draft(cx).text),
                        "draft"
                    );
                }
                assert!(cx.update(|w, cx| shell.read(cx).composer.read(cx).has_focus(w, cx)));
                eprintln!("opened and closed {} in {appearance:?}", guest.name);
            }
        }
    }

    #[gpui::test]
    fn herdr_hosts_an_installed_panel(cx: &mut TestAppContext) {
        // Herdr's module store is process-wide. The child has a private profile.
        if std::env::var_os("NATIVE_PANEL_TEST_CHILD").is_none() {
            for mode in ["light", "dark"] {
                let base =
                    crate::test_tmp().join(format!("desk-panels-{}-{mode}", std::process::id()));
                fs::create_dir(&base).unwrap();
                let result = Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "native::tests::herdr_hosts_an_installed_panel",
                        "--nocapture",
                    ])
                    .env("HERDR_APP_HOME", base.join("app"))
                    .env("HERDR_NATIVE_HOME", base.join("native"))
                    .env("HC_SESSION", format!("desk-{}-{mode}", std::process::id()))
                    .env("NATIVE_PANEL_TEST_CHILD", mode)
                    .status()
                    .unwrap();
                fs::remove_dir_all(&base).unwrap();
                assert!(result.success(), "{mode}: {result:?}");
            }
            return;
        }
        let dir = mods::mods_dir().join("notes");
        let guest = json!({"id":"notes","type":"block","content":{"mod":"notes","props":{"tab":{"title":{"en":"Notes"}}}}});
        let host = Panels {
            core_available: true,
            layout: json!({"id":"panel-body","children":[guest]}),
            requests: RefCell::default(),
        };
        assert!(host.installed().is_empty());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mod.json"), r#"{"place":"none","title":"Notes"}"#).unwrap();
        fs::write(
            dir.join("main.js"),
            r#"
            import {View, div} from 'gpui-kit';
            import {shared,setShared,run,props,openOverlay,nextCommand,layout} from 'herdr';
            export default class Notes extends View {
              init(_props,cx) {
                if (props()?.role) {
                  setShared("overlay-test",props().overlay);
                  return;
                }
                setShared("visible-tab",layout()?.children?.[0]?.active ?? "absent");
                cx.spawn(async () => {
                  for (;;) {
                    const command = await nextCommand();
                    setShared("last-command", command);
                    if (command === "close") run("layout.hide",{id:"panel"});
                  }
                });
                setShared("kit.do",{what:"words",row:{text:shared("kit.here").cwd},at:Date.now()});
                run("kit.do");
                openOverlay({mod:"notes",kind:"dialog",width:0.9,height:0.9,props:{role:"board"}});
              }
              render() { return div().child("Notes"); }
            }
        "#,
        )
        .unwrap();
        assert_eq!(host.installed().len(), 1);
        fs::write(mods::app_dir().join("keys.json"),json!({
            "layout:kit":{"ctrl-shift-y":"kit.tab-notes"},
            "mod:notes":{"ctrl-shift-u":"notes.find","ctrl-shift-w":"notes.close","ctrl-shift-p":"other.close"}
        }).to_string()).unwrap();
        let mode = std::env::var("NATIVE_PANEL_TEST_CHILD").unwrap();
        mods::set_shared(
            "kit.font".into(),
            json!({"ui":"Inter","code":"IBM Plex Mono","keep":1}),
        );
        let zoom = if mode == "dark" { 1.5_f32 } else { 1.0_f32 };
        fs::write(
            settings::path(),
            json!({"zoom":zoom,"keep":"shop","font_size":16}).to_string(),
        )
        .unwrap();
        cx.update(|cx| {
            host.init(cx);
            let appearance = if mode == "dark" {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            };
            host.theme(appearance).install(cx);
            assert_eq!(Look::of(cx).dark, mode == "dark");
        });
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, _| m.desk.kept.folder = "/w/shop".into());
        let host = Rc::new(host);
        let window = cx.add_window(|w, cx| {
            let mut s = Shell::new(model.clone(), w, cx);
            host.mount(&mut s, w, cx);
            s.watch_keys(mods::app_dir().join("native-keys.json"), host.clone(), cx);
            s
        });
        let shell = window.root(cx).unwrap();
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        assert_eq!(settings::zoom(), 1.0);
        let handle = cx.update(|w, _| w.window_handle());
        assert!(cx.test_window(handle).simulate_accessibility(true));
        let show_keys = if cfg!(target_os = "macos") {
            "cmd-/"
        } else {
            "ctrl-?"
        };
        let panel_key = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let tree: Value =
                    serde_json::from_str(&window.debug_a11y_tree_json().unwrap()).unwrap();
                tree["nodes"]
                    .as_object()
                    .unwrap()
                    .values()
                    .find(|v| v["aria"]["role"] == "ListItem" && v["aria"]["label"] == "Notes")
                    .expect("installed tab in the key list")["aria"]["keyboard_shortcut"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
        };
        cx.simulate_keystrokes(show_keys);
        cx.run_until_parked();
        assert_eq!(
            panel_key(cx),
            if cfg!(target_os = "macos") {
                "⌃⇧Y"
            } else {
                "Ctrl+Shift+Y"
            }
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.test_window(handle).simulate_accessibility(false));
        let original = cx.update(|w, _| {
            assert_eq!(w.content_zoom(), zoom);
            (w.viewport_size(), w.scale_factor())
        });
        let click = |cx: &mut VisualTestContext| {
            let at = cx
                .debug_bounds("guest-notes")
                .unwrap()
                .center()
                .map(|p| p * zoom);
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            cx.run_until_parked();
        };
        click(cx);
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.kept.panel.tab),
            Some(Tab::Guest)
        );
        assert_eq!(
            shell.read_with(cx, |s, cx| s.composer.read(cx).draft(cx).text),
            "/w/shop"
        );
        assert!(cx.debug_bounds("guest-dialog").is_some());
        let id = mods::shared("overlay-test")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        mods::request(mods::Request::CloseOverlay { id });
        cx.run_until_parked();
        assert!(cx.debug_bounds("guest-dialog").is_none());
        assert_eq!(mods::shared("visible-tab"), Some(json!("notes")));
        // The panel just sent words to the composer, which now has focus.
        let at = cx
            .debug_bounds("installed-panel")
            .unwrap()
            .center()
            .map(|p| p * zoom);
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-shift-u");
        cx.run_until_parked();
        assert_eq!(mods::shared("last-command"), Some(json!("find")));
        assert_eq!(
            mods::shared("kit.takes").unwrap(),
            json!(["thread", "file", "words", "agent"])
        );
        model.update(cx, |m, _| {
            m.desk.agents = vec![
                serde_json::from_value(json!({
                    "agent":"codex","name":"Codex","installed":true,
                    "can":{"mark":"/","steer":true,"pictures":true,"stop_job":false,
                           "go_back":true,"compact":false,"hear_why":true,"speed_costs":false},
                    "models":[{"id":"small","name":"Small","efforts":[],"speeds":[],"about":""}]
                }))
                .unwrap(),
            ];
        });
        let posted = feed::now();
        let ask = |at: u64, tree: bool| {
            mods::set_shared(
                "kit.do".into(),
                json!({"what":"agent","row":{"ask":at,"tree":tree},"at":posted + at}),
            );
            mods::request(mods::Request::Run {
                name: "kit.do".into(),
                args: Value::Null,
            });
        };
        ask(6, false);
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(mods::shared("kit.given").is_none());
        ask(7, false);
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let first = mods::shared("kit.given").unwrap();
        assert_eq!(
            first,
            json!({"agent":"codex","model":null,"effort":null,"ask":7,"worktree":false,"at":first["at"]})
        );
        ask(8, true);
        cx.run_until_parked();
        for id in ["line-2", "line-4", "line-5"] {
            let at = cx.debug_bounds(id).expect(id).center().map(|p| p * zoom);
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            cx.run_until_parked();
        }
        let answer = mods::shared("kit.given").unwrap();
        assert_eq!(
            answer,
            json!({"agent":"codex","model":"small","effort":null,"ask":8,"worktree":true,"at":answer["at"]})
        );
        assert!(answer["at"].as_u64().unwrap() > first["at"].as_u64().unwrap());
        cx.simulate_keystrokes("ctrl-shift-w");
        cx.run_until_parked();
        assert_eq!(mods::shared("last-command"), Some(json!("close")));
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);
        cx.simulate_keystrokes("ctrl-shift-y");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |s, cx| s.guest_visible("notes", cx)));
        mods::request(mods::Request::CloseOverlay {
            id: mods::shared("overlay-test")
                .unwrap()
                .as_str()
                .unwrap()
                .into(),
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-shift-y");
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);
        // A partial edit must not bring back disabled commands. Once complete,
        // both sources take effect with the keyboard still in the field.
        let profile = mods::app_dir().join("keys.json");
        let native = mods::app_dir().join("native-keys.json");
        let old_keys = fs::read(&profile).unwrap();
        let count = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.key_bindings().borrow().bindings().len())
        };
        let tick = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(1100));
            cx.run_until_parked();
        };
        let before = count(cx);
        fs::write(&profile, "{").unwrap();
        tick(cx);
        assert_eq!(count(cx), before);
        fs::write(
            &profile,
            r#"{"layout:kit":{"ctrl-shift-y":"kit.sidebar","ctrl-shift-h":"kit.tab-notes"}}"#,
        )
        .unwrap();
        let (chord, stroke) = if cfg!(target_os = "macos") {
            ("ALT-secondary-Down", "cmd-alt-down")
        } else {
            ("ALT-Down", "alt-down")
        };
        fs::write(
            &native,
            json!({"ctrl-shift-y":null,"f8":"settings",(chord):"settings"}).to_string(),
        )
        .unwrap();
        tick(cx);
        assert!(cx.test_window(handle).simulate_accessibility(true));
        cx.simulate_keystrokes(show_keys);
        cx.run_until_parked();
        assert_eq!(
            panel_key(cx),
            if cfg!(target_os = "macos") {
                "⌃⇧H"
            } else {
                "Ctrl+Shift+H"
            }
        );
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.test_window(handle).simulate_accessibility(false));
        cx.simulate_keystrokes("ctrl-shift-y");
        cx.run_until_parked();
        assert!(!shell.read_with(cx, |s, cx| s.guest_visible("notes", cx)));
        assert!(cx.debug_bounds("preferences").is_some());
        cx.simulate_keystrokes("f8");
        cx.run_until_parked();
        assert!(cx.debug_bounds("settings-all").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-l"
        } else {
            "ctrl-l"
        });
        cx.run_until_parked();
        assert!(cx.update(|w, cx| shell.read(cx).composer.read(cx).has_focus(w, cx)));
        cx.simulate_keystrokes(stroke);
        cx.run_until_parked();
        assert!(cx.debug_bounds("settings-all").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-shift-h");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |s, cx| s.guest_visible("notes", cx)));
        cx.simulate_keystrokes("ctrl-shift-h");
        cx.run_until_parked();
        fs::write(&profile, old_keys).unwrap();
        fs::remove_file(native).unwrap();
        tick(cx);
        assert_eq!(count(cx), before);
        cx.simulate_keystrokes("f8");
        cx.run_until_parked();
        assert!(cx.debug_bounds("settings-all").is_none());
        let modifier = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        for (key, next) in [("=", zoom + 0.1), ("-", zoom), ("0", 1.0)] {
            cx.simulate_keystrokes(&format!("{modifier}-{key}"));
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.bounds_changed(cx);
                assert_eq!(w.content_zoom(), next);
                let ratio = next / zoom;
                assert!((w.scale_factor() - original.1 * ratio).abs() < 0.001);
                assert!(
                    (f32::from(w.viewport_size().width) * ratio - f32::from(original.0.width))
                        .abs()
                        < 0.01
                );
            });
            assert_eq!(settings::load_person().unwrap().zoom, next);
            assert_eq!(read(&settings::path())["keep"], "shop");
        }
        // Each child process has its own language and panel runtime.
        let terminal = terminals::tab();
        for (code, russian) in [("ru", true), ("en", false)] {
            if code == "ru" {
                let at = cx
                    .debug_bounds("preferences")
                    .expect("application settings")
                    .center();
                cx.simulate_click(at, Default::default());
                cx.run_until_parked();
            }
            let at = cx
                .debug_bounds(if russian {
                    "language-ru"
                } else {
                    "language-en"
                })
                .expect("language option")
                .center();
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
            assert_eq!(feed::lang::is_russian(), russian);
            assert_eq!(mods::shared("kit.language"), Some(json!(code)));
            assert_eq!(
                terminal.label(),
                if russian {
                    "Терминал"
                } else {
                    "Terminal"
                }
            );
            assert_eq!(
                model
                    .read_with(cx, |m, _| m.desk.kept.language.clone())
                    .as_deref(),
                Some(code)
            );
        }
        let choose = |cx: &mut VisualTestContext, id: &'static str| {
            let at = cx.debug_bounds(id).expect(id).center();
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        };
        let option = |cx: &mut VisualTestContext, name: &str, selected: bool| {
            cx.update(|w, cx| {
                w.draw(cx).clear(cx);
                let tree: Value = serde_json::from_str(&w.debug_a11y_tree_json().unwrap()).unwrap();
                let node = tree["nodes"]
                    .as_object()
                    .unwrap()
                    .values()
                    .find(|v| v["aria"]["role"] == "RadioButton" && v["aria"]["label"] == name)
                    .unwrap_or_else(|| panic!("no radio button for {name}"));
                assert_eq!(
                    node["aria"]["toggled"],
                    if selected { "True" } else { "False" }
                );
                assert!(
                    node["aria"]["on_action"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|a| a == "Click")
                );
                node["accesskit_id"].as_str().unwrap().parse().unwrap()
            })
        };
        let tab = |cx: &mut VisualTestContext, label: &str| {
            cx.simulate_keystrokes("tab");
            cx.run_until_parked();
            cx.update(|w, cx| {
                w.draw(cx).clear(cx);
                let tree: Value = serde_json::from_str(&w.debug_a11y_tree_json().unwrap()).unwrap();
                let focus = tree["gpui_focus"].as_str().unwrap();
                assert_eq!(tree["nodes"][focus]["aria"]["label"], label);
            });
        };
        assert!(cx.test_window(handle).simulate_accessibility(true));
        choose(cx, "settings-all");
        let user_keys = fs::read(&profile).unwrap();
        for choice in [settings::Interface::Classic, settings::Interface::Kit] {
            choose(cx, "settings-interface");
            assert_eq!(settings::load_interface(), choice);
            assert_eq!(fs::read(&profile).unwrap(), user_keys);
            assert_eq!(read(&settings::path())["keep"], "shop");
        }
        choose(cx, "settings-tree");
        choose(cx, "settings-preview");
        model.read_with(cx, |m, _| {
            let p = &m.desk.kept.panel;
            assert!(p.tree && p.row && p.source);
        });
        assert_eq!(feed::look::sans().as_ref(), "Inter");
        assert_eq!(feed::look::mono().as_ref(), "IBM Plex Mono");
        assert_eq!(feed::look::code_size(), 14.);
        let before = feed::look::font_revision();
        choose(cx, "window-fonts");
        tab(cx, "Done");
        tab(cx, "Geist");
        option(cx, "Inter", true);
        let geist = option(cx, "Geist", false);
        cx.test_window(handle).simulate_accessible_click(geist);
        cx.run_until_parked();
        assert_eq!(feed::look::sans().as_ref(), "Geist");
        option(cx, "Geist", true);
        choose(cx, "font-ui-3");
        choose(cx, "font-code-2");
        option(cx, "Geist Mono", true);
        assert_eq!(feed::look::sans().as_ref(), "IBM Plex Sans");
        assert_eq!(feed::look::mono().as_ref(), "Geist Mono");
        assert!(feed::look::font_revision() > before);
        assert_eq!(
            mods::shared("kit.font"),
            Some(json!({"ui":"IBM Plex Sans","code":"Geist Mono","keep":1}))
        );
        choose(cx, "font-code-0");
        assert_eq!(feed::look::mono().as_ref(), settings::terminal_font());
        assert!(mods::shared("kit.font").unwrap()["code"].is_null());
        choose(cx, "font-ui-0");
        choose(cx, "close-fonts");
        choose(cx, "look-of-list");
        choose(cx, "look-fonts");
        choose(cx, "font-ui-3");
        assert_eq!(feed::look::sans().as_ref(), "IBM Plex Sans");
        choose(cx, "look-language");
        assert!(cx.debug_bounds("language-en").is_some());
        assert!(cx.debug_bounds("font-ui-3").is_none());
        choose(cx, "look-fonts");
        choose(cx, "font-ui-0");
        choose(cx, "look-list");
        assert!(cx.debug_bounds("look-dense").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        choose(cx, "preferences");
        choose(cx, "window-themes");
        tab(cx, "System");
        tab(cx, "Light");
        tab(cx, "Dark");
        for (button, dark, name) in [
            ("theme-ink", true, "ink"),
            ("theme-paper", false, "paper"),
            ("appearance-dark", true, "ink"),
            ("appearance-light", false, "paper"),
        ] {
            choose(cx, button);
            option(cx, name, true);
            option(cx, if dark { "Dark" } else { "Light" }, true);
            cx.update(|_, cx| {
                assert_eq!(Look::of(cx).dark, dark);
                assert_eq!(settings::get().theme, name);
                let side = if dark { "background" } else { "chrome" };
                assert_eq!(Look::of(cx).side, settings::color(side));
            });
        }
        let system = option(cx, "System", false);
        cx.test_window(handle).simulate_accessible_click(system);
        cx.run_until_parked();
        option(cx, "System", true);
        assert!(cx.test_window(handle).simulate_accessibility(false));
        let p = settings::load_person().unwrap();
        assert_eq!(p.appearance, settings::Appearance::System);
        assert_eq!(
            p.theme,
            Some(layout::ThemeChoice::Pair {
                light: "paper".into(),
                dark: "ink".into()
            })
        );
        assert_eq!(read(&settings::path())["keep"], "shop");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        cx.simulate_keystrokes(&format!("{modifier}-shift-p"));
        cx.run_until_parked();
        cx.simulate_input("notes");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(shell.read_with(cx, |s, cx| s.guest_visible("notes", cx)));
        fs::remove_file(dir.join("main.js")).unwrap();
        assert!(host.installed().is_empty());
        mods::finish_shared();
    }
    /// Restore a stand-in CLI. The other half accepts input, but must never
    /// receive comments or text from a panel, even with bracketed paste on.
    #[gpui::test]
    #[ignore = "scripts/test-native-terminal provides a private Core"]
    fn restored_main_agent_receives_only_its_own_draft(cx: &mut TestAppContext) {
        draft_in_split(cx, false);
    }

    #[gpui::test]
    #[ignore]
    fn fresh_main_agent_receives_only_its_own_draft(cx: &mut TestAppContext) {
        draft_in_split(cx, true);
    }

    fn draft_in_split(cx: &mut TestAppContext, fresh: bool) {
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(
            home.starts_with("/private/tmp")
                || home.starts_with("/tmp")
                || home.starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        assert_eq!(std::env::var("SHELL").unwrap(), "/bin/sh");
        cx.executor().allow_parking();
        let project = home.join(if fresh { "site" } else { "basket" });
        fs::create_dir(&project).unwrap();
        let core = crate::hc::Core::connect().unwrap();
        let labels = if fresh {
            json!({"native":"main","native_project":project,"native_agent":"codex","native_direct":"1"})
        } else {
            json!({"native":"main","native_project":project,"native_agent":"codex","native_session":"shop-session","native_lease":"basket-cli"})
        };
        let first = core
            .run(
                vec![
                    "/bin/sh".into(),
                    "-c".into(),
                    "stty raw -echo; printf '\\033[?2004h'; exec cat > draft".into(),
                ],
                Some(project.to_string_lossy().into_owned()),
                labels,
                None,
                None,
                json!({}),
            )
            .unwrap();
        let host = Rc::new(Panels {
            core_available: true,
            layout: Value::Null,
            requests: RefCell::default(),
        });
        cx.update(|cx| {
            host.init(cx);
            host.theme(if std::env::var_os("NATIVE_DARK").is_some() {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            })
            .install(cx);
        });
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, _| {
            m.desk.kept.folder = project.to_string_lossy().into_owned();
            m.desk.kept.consoles.insert(first.clone(), None);
            m.desk.kept.visible_console = Some(first.clone());
        });
        let window = cx.add_window(|w, cx| {
            let mut view = Shell::new(model.clone(), w, cx);
            host.mount(&mut view, w, cx);
            view.watch_keys(mods::app_dir().join("native-keys.json"), host.clone(), cx);
            view
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        let wait = |cx: &mut VisualTestContext| {
            let step = std::time::Duration::from_millis(25);
            std::thread::sleep(step);
            cx.executor().advance_clock(step);
            cx.run_until_parked();
        };
        let click = |cx: &mut VisualTestContext, id: &'static str| {
            let at = cx.debug_bounds(id).expect(id).center();
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            cx.run_until_parked();
        };
        for _ in 0..120 {
            wait(cx);
            if cx
                .debug_bounds(if fresh { "console-row" } else { "return-chat" })
                .is_some()
            {
                break;
            }
        }
        click(cx, "console-row");
        model.read_with(cx, |m, _| {
            let row = m.desk.console().unwrap();
            if fresh {
                assert!(row.session.is_none());
                assert_eq!(row.terminal, Some(format!("direct/{first}")));
            } else {
                assert_eq!(row.session.as_deref(), Some("shop-session"));
                assert_eq!(row.terminal.as_deref(), Some("basket-cli"));
            }
            assert_eq!(
                m.on_screen(),
                json!({"cwd":project,"agent":"codex","chat":false,"pane":first})
            );
            assert_eq!(row.agent, "codex");
        });
        cx.simulate_keystrokes("f2");
        cx.run_until_parked();
        assert!(cx.debug_bounds("rename").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("rename").is_none());
        click(cx, "console-row");
        let mac = cfg!(target_os = "macos");
        cx.simulate_keystrokes(if mac { "cmd-d" } else { "ctrl-shift-d" });
        for _ in 0..120 {
            wait(cx);
            if model.read_with(cx, |m, _| m.desk.kept.console_layouts.contains_key(&first)) {
                break;
            }
        }
        model.read_with(cx, |m, _| {
            assert!(m.desk.kept.console_layouts.contains_key(&first));
            assert_eq!(m.desk.kept.consoles.len(), 1);
            assert_eq!(m.desk.console().unwrap().agent, "codex");
            assert_eq!(
                m.on_screen(),
                json!({"cwd":project,"agent":null,"chat":false,"pane":null})
            );
        });
        cx.simulate_input("stty raw -echo; printf '\\033[?2004h'; cat > other");
        cx.simulate_keystrokes("enter");
        for _ in 0..120 {
            wait(cx);
            if project.join("other").exists() {
                break;
            }
        }
        let paste = |cx: &mut VisualTestContext, text: &str| {
            cx.update(|_, cx| {
                model.update(cx, |m, cx| {
                    m.from_guest(
                        json!({"what":"words","at":feed::now(),"row":{"text":text}}),
                        &mut 0,
                        cx,
                    )
                })
            });
            cx.run_until_parked();
        };
        paste(cx, "wrong split");
        for _ in 0..4 {
            wait(cx)
        }
        let copied =
            |cx: &mut VisualTestContext, expected: &str| {
                assert!(
                    cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
                        .is_some_and(|text| text == expected)
                );
                assert!(model.read_with(cx, |m, _| m.notice().is_some_and(
                    |n| n.body == feed::lang::book::NO_AGENT_READY_FOR_PASTE_TEXT.get()
                )));
            };
        copied(cx, "wrong split");
        assert_eq!(fs::read(project.join("other")).unwrap(), b"");
        assert_eq!(fs::read(project.join("draft")).unwrap(), b"");
        cx.simulate_keystrokes(if mac { "cmd-shift-w" } else { "ctrl-shift-x" });
        for _ in 0..120 {
            wait(cx);
            if !model.read_with(cx, |m, _| m.desk.kept.console_layouts.contains_key(&first)) {
                break;
            }
        }
        // Even a ready CLI must not see the end of bracketed paste inside
        // a draft. The GPUI test clipboard is private to this window.
        let invalid = "cart\x1b[201~\rreview";
        paste(cx, invalid);
        for _ in 0..4 {
            wait(cx)
        }
        copied(cx, invalid);
        assert!(fs::read(project.join("draft")).unwrap().is_empty());
        paste(cx, "cart\r\nreview\tshop");
        for _ in 0..120 {
            wait(cx);
            if fs::read(project.join("draft")).is_ok_and(|v| !v.is_empty()) {
                break;
            }
        }
        assert!(
            fs::read(project.join("draft")).unwrap() == b"\x1b[200~cart\nreview\tshop\x1b[201~"
        );
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);
        // A saved line comment in Changes follows the same route as a panel
        // draft. Only a successful paste marks it sent.
        fs::write(project.join("cart.rs"), "let count = 1;\n").unwrap();
        cx.update(|_, cx| {
            model.update(cx, |m, cx| {
                let note = desk::Note {
                    id: "comment".into(),
                    root: m.root().unwrap(),
                    path: "cart.rs".into(),
                    from: 1,
                    to: 1,
                    text: "Count the baskets".into(),
                    quote: "let count = 1;".into(),
                    ..Default::default()
                };
                m.desk.kept.notes.put(note, feed::now());
                m.show_panel(desk::Tab::Changes, cx);
            })
        });
        for _ in 0..15 {
            wait(cx);
            if cx.debug_bounds("send-notes").is_some() {
                break;
            }
        }
        click(cx, "send-notes");
        for _ in 0..120 {
            wait(cx);
            if fs::read_to_string(project.join("draft"))
                .is_ok_and(|words| words.contains("Count the baskets"))
            {
                break;
            }
        }
        let words = fs::read_to_string(project.join("draft")).unwrap();
        assert_eq!(words.matches("Count the baskets").count(), 1);
        assert!(words.contains("cart.rs") && words.contains("let count = 1;"));
        assert!(words.ends_with("\x1b[201~"));
        assert_eq!(words.matches("\x1b[200~").count(), 2);
        model.read_with(cx, |m, _| {
            assert_eq!(m.desk.kept.panel.tab, Some(desk::Tab::Changes));
            assert!(m.notes_here().is_empty());
        });
        if fresh {
            let at = cx.debug_bounds("console-row").unwrap().center();
            cx.simulate_mouse_move(at, None, Default::default());
            cx.run_until_parked();
            click(cx, "close-console");
        } else {
            click(cx, "return-chat");
        }
        for _ in 0..120 {
            wait(cx);
            if model.read_with(cx, |m, _| m.desk.kept.consoles.is_empty()) {
                break;
            }
        }
        assert!(model.read_with(cx, |m, _| m.desk.kept.consoles.is_empty()));
        assert!(cx.debug_bounds("main-terminal").is_none());
    }

    #[cfg(unix)]
    #[gpui::test]
    #[ignore = "scripts/test-native-terminal provides a private Core"]
    fn agent_update_confirms_a_fake_installer_in_a_private_terminal(cx: &mut TestAppContext) {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(home.starts_with("/private/tmp") || home.starts_with("/tmp"));
        let session = std::env::var("HC_SESSION").unwrap();
        assert!(session.starts_with("test-"));
        assert_eq!(
            home.file_name().unwrap().to_str().unwrap(),
            format!("hn-shell.{}", &session[5..])
        );
        let project = home.join("update-shop");
        let receipt = home.join("shop-receipt");
        let link = home.join(".local/bin/claude");
        let agent = home.join(".local/share/claude/versions/2.0.1");
        fs::create_dir(&project).unwrap();
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        fs::create_dir_all(agent.parent().unwrap()).unwrap();
        fs::write(
            &agent,
            "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$@\" > \"$HOME/shop-receipt\"\n",
        )
        .unwrap();
        fs::set_permissions(&agent, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&agent, &link).unwrap();
        cx.executor().allow_parking();
        let core = crate::hc::Core::connect().unwrap();
        let host = Panels {
            core_available: true,
            layout: Value::Null,
            requests: RefCell::default(),
        };
        cx.update(|cx| {
            host.init(cx);
            host.theme(if std::env::var_os("NATIVE_DARK").is_some() {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            })
            .install(cx);
        });
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, _| {
            m.desk.kept.folder = project.display().to_string()
        });
        let window = cx.add_window(|w, cx| {
            let mut s = Shell::new(model.clone(), w, cx);
            host.mount(&mut s, w, cx);
            s
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.update(|w, cx| {
            w.activate_window();
            model.update(cx, |m, cx| {
                m.run(
                    desk::menu::Do::Launch(desk::Launch::Upgrade("claude".into())),
                    w,
                    cx,
                )
            });
        });
        let tick = |cx: &mut VisualTestContext| {
            let step = std::time::Duration::from_millis(25);
            std::thread::sleep(step);
            cx.executor().advance_clock(step);
            cx.run_until_parked();
        };
        let mut prompt = String::new();
        for _ in 0..120 {
            tick(cx);
            let rows = core.call("terminal.list", json!({})).unwrap();
            let line = rows["terminals"].as_array().unwrap().iter().find(|row| {
                row["labels"]["native"] == "terminal"
                    && row["labels"]["native_project"] == json!(project)
            });
            if let Some(row) = line {
                let read = core
                    .call(
                        "terminal.read",
                        json!({"terminal":row["address"],"lines":32}),
                    )
                    .unwrap();
                prompt = read["text"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect();
                if prompt.contains("'update'") && cx.debug_bounds("end-terminal").is_some() {
                    break;
                }
            }
        }
        // Never type an approval into a terminal that did not display this
        // private executable and its exact command.
        assert!(
            prompt.contains(&format!("'{}''update'", agent.display())),
            "{prompt}"
        );
        assert!(!receipt.exists());
        cx.simulate_keystrokes("y enter");
        for _ in 0..120 {
            tick(cx);
            if fs::read_to_string(&receipt).is_ok_and(|s| s.ends_with("update\n")) {
                break;
            }
        }
        let text = fs::read_to_string(&receipt).unwrap();
        let (dir, args) = text.split_once('\n').unwrap();
        assert_eq!(args, "update\n");
        assert!(Path::new(dir).starts_with(home.join("native")));
        assert!(!project.join("shop-receipt").exists());
        cx.simulate_keystrokes("enter");
        for _ in 0..120 {
            tick(cx);
            if !Path::new(dir).exists() {
                break;
            }
        }
        assert!(!Path::new(dir).exists());
        fs::remove_file(link).unwrap();
        fs::remove_file(agent).unwrap();
    }

    #[gpui::test]
    #[ignore = "scripts/test-native-terminal provides a private Core"]
    fn project_action_runs_only_in_its_reviewed_checkout(cx: &mut TestAppContext) {
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(home.starts_with("/private/tmp") || home.starts_with("/tmp"));
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        assert_eq!(std::env::var("SHELL").unwrap(), "/bin/sh");
        cx.executor().allow_parking();
        let core = crate::hc::Core::connect().unwrap();
        let root = home.join("actions");
        let project = root.join("shop");
        let checkout = root.join("cart 'and' site");
        fs::create_dir_all(&project).unwrap();
        let git = |args: &[&str]| {
            let mut cmd = Command::new("git");
            for (name, _) in std::env::vars_os() {
                if name.to_string_lossy().starts_with("GIT_") {
                    cmd.env_remove(name);
                }
            }
            let out = cmd
                .current_dir(&project)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .args([
                    "-c",
                    "user.name=Shop",
                    "-c",
                    "user.email=shop@example.test",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["commit", "--allow-empty", "-m", "Shop"]);
        git(&["worktree", "add", "-b", "cart", "--", "../cart 'and' site"]);
        fs::write(project.join(".site file"), b"local\n").unwrap();
        fs::write(project.join(".orca.yaml"), "setup: echo wrong > ran").unwrap();
        let host = Panels {
            core_available: true,
            layout: Value::Null,
            requests: RefCell::default(),
        };
        cx.update(|cx| {
            host.init(cx);
            host.theme(if std::env::var_os("NATIVE_DARK").is_some() {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            })
            .install(cx);
        });
        let recipe = r#"printf '%s\n' 'shop & cart' >> result && pwd -P >> result && cat '.site file' >> result"#;
        let model = cx.new(|cx| Model::new(|_| 1, Some(root.join("profile/window.json")), cx));
        let main = project.display().to_string();
        model.update(cx, |m, _| {
            m.desk.kept.folder = main.clone();
            m.desk
                .projects_came(serde_json::from_value(json!({"pinned":[main]})).unwrap());
            m.desk.kept.project_actions.insert(
                main.clone(),
                serde_json::from_value(json!([{
                    "name":"Check cart","command":recipe,"files":[".site file"]
                }]))
                .unwrap(),
            );
        });
        let window = cx.add_window(|w, cx| {
            let mut shell = Shell::new(model.clone(), w, cx);
            host.mount(&mut shell, w, cx);
            shell
        });
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.update(|w, cx| {
            w.activate_window();
            model.update(cx, |m, cx| {
                m.run(desk::menu::Do::ProjectActions(main.clone()), w, cx)
            });
        });
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, id: &'static str| {
            let at = cx.debug_bounds(id).expect(id).center();
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        };
        click(cx, "project-tree-1");
        click(cx, "project-review-0");
        assert!(cx.debug_bounds("project-literal").is_some());
        assert!(!checkout.join(".site file").exists());
        assert!(!checkout.join("result").exists());
        click(cx, "project-confirm");
        let expected = format!("shop & cart\n{}\nlocal\n", checkout.display());
        let result = checkout.join("result");
        for _ in 0..120 {
            let step = std::time::Duration::from_millis(25);
            std::thread::sleep(step);
            cx.executor().advance_clock(step);
            cx.run_until_parked();
            if fs::read_to_string(&result).as_deref().ok() == Some(expected.as_str())
                && cx.debug_bounds("main-terminal").is_some()
            {
                break;
            }
        }
        assert_eq!(fs::read_to_string(&result).unwrap(), expected);
        assert!(
            !project.join("result").exists()
                && !project.join("ran").exists()
                && !checkout.join("ran").exists()
        );
        assert!(cx.debug_bounds("main-terminal").is_some());
        let rows = core.call("terminal.list", json!({})).unwrap();
        let live = rows["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| {
                r["state"] == "live"
                    && r["labels"]["native"] == "main"
                    && r["labels"]["native_project"] == json!(checkout)
            })
            .collect::<Vec<_>>();
        assert_eq!(live.len(), 1);
        assert!(!live[0]["labels"].to_string().contains(recipe));
        core.call("terminal.kill", json!({"terminal":live[0]["address"]}))
            .unwrap();
    }

    /// Run in a new process with a disposable HOME and an empty core session.
    #[gpui::test]
    #[ignore]
    fn native_terminal_takes_keys_in_the_chat_folder(cx: &mut TestAppContext) {
        let home = std::env::home_dir().unwrap().canonicalize().unwrap();
        assert!(
            home.starts_with("/private/tmp")
                || home.starts_with("/tmp")
                || home.starts_with(std::env::temp_dir().canonicalize().unwrap())
        );
        assert!(std::env::var("HC_SESSION").unwrap().starts_with("test-"));
        assert_eq!(std::env::var("SHELL").unwrap(), "/bin/sh");
        // The real core has its own reader thread.
        cx.executor().allow_parking();
        let project = home.join("shop");
        fs::create_dir(&project).unwrap();
        // On the light run the shell predates the window. A variable in
        // that very shell distinguishes a reattachment from a replacement.
        let restored = std::env::var_os("NATIVE_DARK").is_none();
        let mut previous = Vec::new();
        if restored {
            let core = crate::hc::Core::connect().unwrap();
            let first = core
                .run(
                    vec![
                        "/bin/sh".into(),
                        "-c".into(),
                        "export SHOP_RESTORED=ok; exec /bin/sh -i".into(),
                    ],
                    Some(project.to_string_lossy().into_owned()),
                    json!({"native":"terminal","native_project":project}),
                    None,
                    None,
                    json!({}),
                )
                .unwrap();
            let second = core
                .run(
                    vec!["/bin/sh".into(), "-i".into()],
                    Some(project.to_string_lossy().into_owned()),
                    json!({"native":"terminal","native_project":project}),
                    None,
                    None,
                    json!({}),
                )
                .unwrap();
            previous.extend([first, second]);
        }
        let host = Panels {
            core_available: true,
            layout: Value::Null,
            requests: RefCell::default(),
        };
        cx.update(|cx| {
            host.init(cx);
            let mode = if std::env::var_os("NATIVE_DARK").is_some() {
                WindowAppearance::Dark
            } else {
                WindowAppearance::Light
            };
            host.theme(mode).install(cx);
        });
        let model = cx.new(|cx| Model::new(|_| 1, None, cx));
        model.update(cx, |m, _| {
            m.desk.kept.folder = project.to_string_lossy().into_owned();
            if restored {
                m.desk
                    .kept
                    .terminals
                    .push((m.desk.kept.folder.clone(), previous[0].clone()));
            }
        });
        let host = Rc::new(host);
        let window = cx.add_window(|w, cx| {
            let mut s = Shell::new(model.clone(), w, cx);
            host.mount(&mut s, w, cx);
            s.watch_keys(mods::app_dir().join("native-keys.json"), host.clone(), cx);
            s
        });
        let shell = window.root(cx).unwrap();
        let cx = &mut VisualTestContext::from_window(window.into(), cx);
        cx.run_until_parked();
        let click = |cx: &mut VisualTestContext, id: &'static str| {
            let at = cx.debug_bounds(id).expect(id).center();
            cx.simulate_mouse_down(at, MouseButton::Left, Default::default());
            cx.simulate_mouse_up(at, MouseButton::Left, Default::default());
            cx.run_until_parked();
        };
        let wait = |cx: &mut VisualTestContext| {
            std::thread::sleep(std::time::Duration::from_millis(25));
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(25));
            cx.run_until_parked();
        };
        click(cx, "guest-terminal");
        for _ in 0..120 {
            wait(cx);
            if cx.debug_bounds("end-terminal").is_some() {
                break;
            }
        }
        assert!(
            cx.debug_bounds("end-terminal").is_some(),
            "terminal failed to open"
        );
        for _ in 0..8 {
            wait(cx);
        }
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-f"
        } else {
            "ctrl-shift-f"
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("find-up").is_some());
        cx.simulate_input("never sent to shell");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("find-up").is_none());
        if restored {
            cx.simulate_input("echo $SHOP_RESTORED > which.txt");
            cx.simulate_keystrokes("enter");
        }
        cx.simulate_input("pwd > cwd.txt");
        cx.simulate_keystrokes("enter");
        for _ in 0..80 {
            if fs::read_to_string(project.join("cwd.txt")).is_ok_and(|s| s.ends_with('\n')) {
                break;
            }
            wait(cx);
        }
        let cwd = fs::read_to_string(project.join("cwd.txt")).unwrap();
        assert_eq!(Path::new(cwd.trim()).canonicalize().unwrap(), project);
        if restored {
            assert_eq!(
                fs::read_to_string(project.join("which.txt"))
                    .unwrap()
                    .trim(),
                "ok"
            );
        }
        cx.simulate_input("sleep 2");
        cx.simulate_keystrokes("enter");
        for busy in [true, false] {
            let id = if busy {
                "terminal-running-0-true"
            } else {
                "terminal-running-0-false"
            };
            for _ in 0..160 {
                wait(cx);
                if cx.debug_bounds(id).is_some() {
                    break;
                }
            }
            assert!(
                cx.debug_bounds(id).is_some(),
                "foreground transition to busy={busy}"
            );
        }
        let side = if cfg!(target_os = "macos") {
            "cmd-j"
        } else {
            "ctrl-shift-j"
        };
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-l"
        } else {
            "ctrl-shift-i"
        });
        cx.run_until_parked();
        assert!(cx.update(|w, cx| shell.read(cx).composer.read(cx).has_focus(w, cx)));
        cx.simulate_keystrokes(side);
        cx.run_until_parked();
        assert_eq!(
            model.read_with(cx, |m, _| m.desk.kept.panel.tab),
            Some(Tab::Guest)
        );
        cx.simulate_keystrokes(side);
        cx.run_until_parked();
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);
        click(cx, "guest-terminal");
        assert!(cx.debug_bounds("end-terminal").is_some());
        if restored {
            cx.simulate_keystrokes(if cfg!(target_os = "macos") {
                "cmd-w"
            } else {
                "ctrl-shift-w"
            });
            for _ in 0..100 {
                wait(cx);
                if cx.debug_bounds("terminal-1").is_none() {
                    break;
                }
            }
            assert!(cx.debug_bounds("terminal-0").is_some());
            assert!(cx.debug_bounds("terminal-1").is_none());
            assert_eq!(
                model.read_with(cx, |m, _| m.desk.kept.terminals[0].1.clone()),
                previous[1]
            );
        }
        cx.simulate_input("exit");
        cx.simulate_keystrokes("enter");
        for _ in 0..80 {
            if model.read_with(cx, |m, _| m.desk.kept.panel.tab).is_none() {
                break;
            }
            wait(cx);
        }
        assert_eq!(model.read_with(cx, |m, _| m.desk.kept.panel.tab), None);

        // A path selected in the system dialog is data, never shell input.
        let elsewhere = home.join("site $(false)");
        fs::create_dir(&elsewhere).unwrap();
        fs::create_dir(elsewhere.join(".git")).unwrap();
        fs::write(elsewhere.join(".git/HEAD"), "ref: refs/heads/cart\n").unwrap();
        fs::create_dir(elsewhere.join("src")).unwrap();
        click(cx, "terminal-folders");
        click(cx, "line-3");
        cx.simulate_path_prompt_response(|_| Some(vec![elsewhere.clone()]));
        for _ in 0..120 {
            wait(cx);
            if cx.debug_bounds("main-terminal").is_some() {
                break;
            }
        }
        assert!(cx.debug_bounds("main-terminal").is_some());
        cx.simulate_input("pwd > cwd.txt");
        cx.simulate_keystrokes("enter");
        for _ in 0..80 {
            if fs::read_to_string(elsewhere.join("cwd.txt")).is_ok_and(|s| s.ends_with('\n')) {
                break;
            }
            wait(cx);
        }
        let cwd = fs::read_to_string(elsewhere.join("cwd.txt")).unwrap();
        assert_eq!(Path::new(cwd.trim()).canonicalize().unwrap(), elsewhere);
        let first = model.read_with(cx, |m, _| {
            assert_eq!(m.desk.kept.panel.tab, None);
            assert_eq!(
                m.desk.console().unwrap().folder,
                elsewhere.to_str().unwrap()
            );
            assert!(m.desk.rows().is_empty());
            m.desk.page.clone()
        });
        cx.simulate_input("cd src");
        cx.simulate_keystrokes("enter");
        for _ in 0..160 {
            wait(cx);
            if model.read_with(cx, |m, _| m.desk.console().unwrap().line.ends_with("/src")) {
                break;
            }
        }
        model.read_with(cx, |m, _| {
            assert_eq!(
                Path::new(&m.desk.console().unwrap().line),
                elsewhere.join("src")
            )
        });
        let mac = cfg!(target_os = "macos");
        let probe = |cx: &mut VisualTestContext, cmd: &str, name: &str| {
            cx.simulate_input(cmd);
            cx.simulate_keystrokes("enter");
            let path = elsewhere.join("src").join(name);
            for _ in 0..100 {
                wait(cx);
                if fs::read_to_string(&path).is_ok_and(|s| s.ends_with('\n')) {
                    break;
                }
            }
            fs::read_to_string(path)
                .unwrap_or_else(|e| panic!("{cmd}: {e}"))
                .trim()
                .to_owned()
        };
        let pid = probe(cx, "echo $$ > first.txt", "first.txt");
        let key = first.terminal().unwrap();
        let leaves = |cx: &VisualTestContext| {
            model.read_with(cx, |m, _| {
                m.desk
                    .kept
                    .console_layouts
                    .get(key)
                    .map(|v| {
                        serde_json::from_value::<crate::layout::Node>(v["tree"].clone())
                            .unwrap()
                            .terminals()
                            .len()
                    })
                    .unwrap_or(1)
            })
        };
        let split = |cx: &mut VisualTestContext, key: &str, count: usize| {
            cx.simulate_keystrokes(key);
            for _ in 0..100 {
                wait(cx);
                if leaves(cx) == count {
                    break;
                }
            }
            assert_eq!(leaves(cx), count, "{key}");
            assert_eq!(model.read_with(cx, |m, _| m.desk.kept.consoles.len()), 1);
            wait(cx);
        };
        split(cx, if mac { "cmd-d" } else { "ctrl-shift-d" }, 2);
        let right = probe(cx, "echo $$ > right.txt", "right.txt");
        assert_ne!(pid, right);
        // A shell may move to another checkout. A click chooses the pane
        // whose directory belongs beside the terminal, even before typing.
        let nested = elsewhere.join("src/site");
        fs::create_dir_all(nested.join(".git")).unwrap();
        fs::write(nested.join(".git/HEAD"), "ref: refs/heads/site\n").unwrap();
        fs::write(nested.join("stock.txt"), "tea\n").unwrap();
        let beside = |cx: &mut VisualTestContext, path: &Path| {
            let there = path.to_str().unwrap();
            for _ in 0..160 {
                wait(cx);
                if model.read_with(cx, |m, _| m.root().as_deref() == Some(there)) {
                    return;
                }
            }
            assert_eq!(model.read_with(cx, |m, _| m.root()).as_deref(), Some(there));
        };
        let pane = |cx: &mut VisualTestContext, fraction: f32| {
            let area = cx.debug_bounds("main-terminal").unwrap();
            let at = gpui::point(area.left() + area.size.width * fraction, area.center().y);
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        };
        cx.simulate_input("cd site");
        cx.simulate_keystrokes("enter");
        beside(cx, &nested);
        pane(cx, 0.25);
        beside(cx, &elsewhere);
        pane(cx, 0.75);
        beside(cx, &nested);
        cx.simulate_input("cd ..");
        cx.simulate_keystrokes("enter");
        beside(cx, &elsewhere);
        let down = if mac { "cmd-shift-d" } else { "alt-shift-d" };
        if restored {
            let path = mods::app_dir().join("native-keys.json");
            assert!(!path.exists());
            fs::write(&path, json!({(down):null, "f8":"split-down"}).to_string()).unwrap();
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(1100));
            cx.run_until_parked();
            cx.simulate_keystrokes(down);
            for _ in 0..5 {
                wait(cx);
            }
            assert_eq!(leaves(cx), 2);
            split(cx, "f8", 3);
            fs::remove_file(path).unwrap();
        } else {
            split(cx, down, 3);
        }
        let lower = probe(cx, "echo $$ > lower.txt", "lower.txt");
        assert_ne!(lower, right);
        cx.simulate_keystrokes(if mac { "cmd-alt-up" } else { "alt-up" });
        wait(cx);
        assert_eq!(probe(cx, "echo $$ > up.txt", "up.txt"), right);
        cx.simulate_keystrokes(if mac { "cmd-alt-down" } else { "alt-down" });
        wait(cx);
        assert_eq!(probe(cx, "echo $$ > down.txt", "down.txt"), lower);
        let close = if mac { "cmd-shift-w" } else { "ctrl-shift-x" };
        split(cx, close, 2);
        // Release the shortcut. Its first auto-repeat must not also kill
        // the program in the newly exposed pane.
        cx.simulate_keystrokes(close);
        wait(cx);
        assert_eq!(leaves(cx), 2);
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(250));
        split(cx, close, 1);
        assert_eq!(probe(cx, "echo $$ > after.txt", "after.txt"), pid);
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(250));
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-t"
        } else {
            "ctrl-shift-t"
        });
        for _ in 0..120 {
            wait(cx);
            if model.read_with(cx, |m, _| m.desk.kept.consoles.len() == 2) {
                break;
            }
        }
        model.read_with(cx, |m, _| {
            assert_ne!(m.desk.page, first);
            assert_eq!(
                Path::new(&m.desk.console().unwrap().folder),
                elsewhere.join("src")
            );
            assert_eq!(m.desk.console().unwrap().branch.as_deref(), Some("cart"));
            assert_eq!(m.desk.kept.consoles.len(), 2);
            assert_eq!(
                m.desk
                    .list()
                    .projects
                    .iter()
                    .find(|p| p.path == elsewhere.to_str().unwrap())
                    .unwrap()
                    .threads,
                2
            );
        });
        cx.simulate_keystrokes(if cfg!(target_os = "macos") {
            "cmd-w"
        } else {
            "ctrl-shift-w"
        });
        for _ in 0..80 {
            wait(cx);
            if model.read_with(cx, |m, _| m.desk.page == first) {
                break;
            }
        }
        assert_eq!(model.read_with(cx, |m, _| m.desk.page.clone()), first);
        cx.simulate_input("exit");
        cx.simulate_keystrokes("enter");
        for _ in 0..80 {
            wait(cx);
            if model.read_with(cx, |m, _| m.desk.kept.consoles.is_empty()) {
                break;
            }
        }
        model.read_with(cx, |m, _| {
            assert_eq!(m.desk.page, desk::Page::New);
            assert!(m.desk.kept.closed.is_empty());
            assert!(m.desk.kept.consoles.is_empty());
            assert_eq!(m.desk.kept.panel.tab, None);
        });
    }
}
