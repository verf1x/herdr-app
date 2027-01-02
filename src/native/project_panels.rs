//! Explicit trust and opening of project views in the Kit panel host.

use crate::{mods, project_mods as project};
use desk::{Guest, Model};
use feed::lang::book as tr;
use feed::look::Look;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Entity, SharedString, Window, div, px};
use herdr_shell::{ShellRoot, ShellRuntime};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub(super) const ID: &str = "@project-mods";

pub(super) fn tab() -> Guest {
    Guest {
        id: ID.into(),
        name: String::new(),
        title: tr::PROJECT_MODS.en.into(),
        icon: None,
        width: 420.,
        props: json!({"tab":{"title":{"en":tr::PROJECT_MODS.en,"ru":tr::PROJECT_MODS.ru}}}),
    }
}

struct Overview {
    repo: String,
    offer: Option<Arc<project::Offer>>,
    approved: Option<String>,
    views: Vec<(String, String)>,
}

impl Overview {
    fn read(home: &Path, cwd: &str) -> anyhow::Result<Option<Self>> {
        let Some(repo) = project::main_checkout(cwd)? else {
            return Ok(None);
        };
        let records = project::records(home)?;
        let offer = project::offer(&repo, records.get(&repo).unwrap_or(&Default::default()))?;
        let views = project::views(home, &records)
            .into_iter()
            .filter(|(_, view)| view.repo == repo)
            .map(|(id, view)| (id, view.name))
            .collect();
        let approved = records
            .get(&repo)
            .and_then(|record| record.approved.clone());
        Ok(Some(Self {
            repo,
            offer: offer.map(Arc::new),
            approved,
            views,
        }))
    }
}

#[derive(Clone)]
enum Work {
    Scan,
    Decide(Arc<project::Offer>, bool),
    Open {
        repo: String,
        id: String,
        generation: String,
    },
}

enum Answer {
    Overview(Option<Overview>),
    Open {
        id: String,
        generation: String,
        view: project::View,
    },
}

impl Work {
    fn perform(self, home: &Path, cwd: &str) -> anyhow::Result<Answer> {
        match self {
            Self::Scan => Ok(Answer::Overview(Overview::read(home, cwd)?)),
            Self::Decide(offer, allow) => {
                offer.decide_current(home, cwd, allow)?;
                Ok(Answer::Overview(Overview::read(home, cwd)?))
            }
            Self::Open {
                repo,
                id,
                generation,
            } => {
                anyhow::ensure!(
                    project::main_checkout(cwd)?.as_deref() == Some(repo.as_str()),
                    "The current project changed"
                );
                let view = project::approved_view(home, &repo, &id, &generation)?;
                Ok(Answer::Open {
                    id,
                    generation,
                    view,
                })
            }
        }
    }
}

struct Mounted {
    last: u64,
    root: Entity<ShellRoot>,
    runtime: Rc<ShellRuntime>,
    owner: String,
    copy: u64,
    repo: String,
    id: String,
    generation: String,
}

pub(super) struct Pending {
    home: PathBuf,
    cwd: String,
    owner: String,
    work: Work,
    message: Option<(desk::Page, Value)>,
}

impl Pending {
    pub(super) fn valid(&self) -> bool {
        self.work.clone().perform(&self.home, &self.cwd).is_ok()
    }
}

pub(super) struct Panel {
    model: Entity<Model>,
    home: PathBuf,
    cwd: Option<String>,
    page: desk::Page,
    epoch: u64,
    busy: bool,
    overview: Option<Overview>,
    loaded: Option<Mounted>,
    error: Option<String>,
}

fn current(model: &Model) -> Option<String> {
    // on_screen omits cwd for remote conversations and terminal sessions.
    model.on_screen()["cwd"].as_str().map(str::to_owned)
}

impl Panel {
    pub(super) fn new(
        model: Entity<Model>,
        home: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_in(&model, window, |panel, model, window, cx| {
            if model.read(cx).desk.kept.panel.tab != Some(desk::Tab::Guest) {
                panel.epoch += 1;
                panel.busy = false;
                panel.loaded = None;
                panel.cwd = None;
                panel.overview = None;
                return;
            }
            panel.sync(window, cx);
        })
        .detach();
        let mut panel = Self {
            page: model.read(cx).desk.page.clone(),
            model,
            home,
            cwd: None,
            epoch: 0,
            busy: false,
            overview: None,
            loaded: None,
            error: None,
        };
        panel.sync(window, cx);
        panel
    }

    pub(super) fn pending(&self, request: &mods::Request, cx: &App) -> Option<Pending> {
        use mods::Request;
        let loaded = self.loaded.as_ref()?;
        let cwd = self.cwd.clone()?;
        if self.model.read(cx).desk.page != self.page
            || current(self.model.read(cx)).as_ref() != Some(&cwd)
        {
            return None;
        }
        let request = match request {
            Request::FromProject { owner, generation, request }
                if *owner == loaded.owner && *generation == loaded.generation => request.as_ref(),
            Request::Changed | Request::Refresh => request,
            _ => return None,
        };
        let message = match request {
            Request::Run { name, args } if name == "kit.do" && args.get("picker").is_none() => {
                Some((
                    self.model.read(cx).desk.page.clone(),
                    args.get(mods::PROJECT_KIT_MESSAGE)?.clone(),
                ))
            }
            Request::Changed if mods::snapshot_changed(loaded.copy) => None,
            Request::Refresh => None,
            _ => return None,
        };
        Some(Pending {
            home: self.home.clone(),
            cwd,
            owner: loaded.owner.clone(),
            work: Work::Open {
                repo: loaded.repo.clone(),
                id: loaded.id.clone(),
                generation: loaded.generation.clone(),
            },
            message,
        })
    }

    pub(super) fn deliver(
        &mut self,
        pending: Pending,
        valid: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(loaded) = &mut self.loaded else {
            return;
        };
        if pending.owner != loaded.owner
            || current(self.model.read(cx)).as_ref() != Some(&pending.cwd)
        {
            return;
        }
        if !valid {
            self.close(window, cx);
        } else if let Some((page, value)) = pending.message {
            // Different chats can share a checkout while Git is checking it.
            if self.model.read(cx).desk.page == page {
                self.model
                    .update(cx, |m, cx| m.from_guest(value, &mut loaded.last, cx));
            }
        } else {
            let _ = loaded.runtime.refresh(&loaded.root, cx);
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = current(self.model.read(cx));
        let page = &self.model.read(cx).desk.page;
        if self.cwd == cwd && self.page == *page {
            return;
        }
        self.page = page.clone();
        self.cwd = cwd;
        self.epoch += 1;
        self.busy = false;
        self.overview = None;
        self.loaded = None;
        self.error = None;
        self.request(self.epoch, Work::Scan, window, cx);
        cx.notify();
    }

    fn request(&mut self, epoch: u64, work: Work, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy
            || epoch != self.epoch
            || self.model.read(cx).desk.page != self.page
            || current(self.model.read(cx)) != self.cwd
        {
            return;
        }
        let Some(cwd) = self.cwd.clone() else {
            return;
        };
        self.epoch += 1;
        let epoch = self.epoch;
        self.busy = true;
        self.error = None;
        cx.notify();
        let home = self.home.clone();
        cx.spawn_in(window, async move |panel, cx| {
            let from = cwd.clone();
            let result = cx
                .background_executor()
                .spawn(async move { work.perform(&home, &from) })
                .await;
            let _ = panel.update_in(cx, |panel, window, cx| {
                if panel.epoch != epoch || current(panel.model.read(cx)).as_ref() != Some(&cwd) {
                    return;
                }
                panel.busy = false;
                match result {
                    Ok(Answer::Overview(overview)) => panel.overview = overview,
                    Ok(Answer::Open {
                        id,
                        generation,
                        view,
                    }) => {
                        let repo = view.repo.clone();
                        match mount(id, generation.clone(), view, &panel.home, window, cx) {
                            Ok(loaded) => {
                                panel.loaded = Some(loaded);
                                panel.watch_generation(repo, generation, window, cx);
                            }
                            Err(error) => panel.error = Some(error.to_string()),
                        }
                    }
                    Err(error) => panel.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn watch_generation(
        &self,
        repo: String,
        generation: String,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let home = self.home.clone();
        let epoch = self.epoch;
        cx.spawn_in(window, async move |panel, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let (home, repo, generation) = (home.clone(), repo.clone(), generation.clone());
                let unchanged = cx
                    .background_executor()
                    .spawn(async move { project::generation_current(&home, &repo, &generation) })
                    .await;
                let keep = panel.update_in(cx, |panel, window, cx| {
                    if panel.epoch != epoch || panel.loaded.is_none() {
                        return false;
                    }
                    if !unchanged {
                        panel.close(window, cx);
                        return false;
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.loaded = None;
        self.request(self.epoch, Work::Scan, window, cx);
    }
}

fn mount(
    id: String,
    generation: String,
    view: project::View,
    home: &Path,
    window: &mut Window,
    cx: &mut App,
) -> anyhow::Result<Mounted> {
    let runtime = ShellRuntime::new(cx)?;
    // Do not install a watcher on approved project bytes. Keep any requests
    // made by this view marked as project requests, not profile requests.
    // Reopening the same approved bytes must invalidate delayed requests.
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let owner = format!(
        "{}{id}:{}",
        mods::KIT_VIEW_OWNER,
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let approval = view.approval(home.to_path_buf());
    anyhow::ensure!(approval.current(), "Project mod approval changed");
    let copy = mods::prepare_load(
        &mods::Instance {
            name: id.clone(),
            props: Value::Null,
        },
        Some((owner.clone(), approval)),
    );
    let root = runtime.try_load(&view.dir, window, cx)?;
    Ok(Mounted {
        last: 0,
        root,
        runtime,
        owner,
        copy,
        repo: view.repo,
        id,
        generation,
    })
}

fn button(
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    look: Look,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.))
        .py(px(5.))
        .rounded(px(6.))
        .bg(look.raised)
        .hover(|style| style.bg(look.hover))
        .cursor_pointer()
        .child(text.into())
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::of(cx);
        let epoch = self.epoch;
        let body = if let Some(loaded) = &self.loaded {
            div()
                .debug_selector(|| "project-mod-loaded".into())
                .flex()
                .flex_col()
                .size_full()
                .child(
                    button("project-mod-back", tr::BACK.get(), look).on_click(cx.listener(
                        move |panel, _, window, cx| {
                            if panel.epoch == epoch {
                                panel.close(window, cx);
                            }
                        },
                    )),
                )
                .child(div().flex_1().min_h_0().child(loaded.root.clone()))
                .into_any_element()
        } else {
            self.overview.as_ref().map_or_else(
                || {
                    div()
                        .child(tr::PROJECT_MODS_LOCAL_REPO.get())
                        .into_any_element()
                },
                |overview| overview_body(overview, epoch, self.busy, look, cx),
            )
        };
        div()
            .id("project-mods-panel")
            .debug_selector(|| "project-mods-panel".into())
            .size_full()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .overflow_y_scroll()
            .child(div().child(tr::PROJECT_MODS.get()))
            .children(self.error.as_ref().map(|message| {
                div()
                    .debug_selector(|| "project-mod-error".into())
                    .text_color(look.bad)
                    .child(message.clone())
            }))
            .when(self.busy, |d| d.child(feed::icons::spinner(14., look.dim)))
            .when(
                !self.busy && self.loaded.is_none() && self.cwd.is_some(),
                |d| {
                    d.child(
                        button("project-mod-refresh", tr::TOOLS_REFRESH.get(), look).on_click(
                            cx.listener(move |panel, _, window, cx| {
                                panel.request(epoch, Work::Scan, window, cx)
                            }),
                        ),
                    )
                },
            )
            .child(body)
    }
}

fn overview_body(
    overview: &Overview,
    epoch: u64,
    busy: bool,
    look: Look,
    cx: &mut Context<Panel>,
) -> AnyElement {
    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().child(overview.repo.clone()));
    if let Some(offer) = &overview.offer {
        let decision = |allow, selector: &'static str, text| {
            let offer = offer.clone();
            button(selector, text, look)
                .debug_selector(move || selector.into())
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.request(epoch, Work::Decide(offer.clone(), allow), window, cx);
                }))
        };
        let prompt = if offer.names.is_empty() {
            tr::PROJECT_MODS_REMOVE.get().to_owned()
        } else {
            offer.names.join(", ")
        };
        body = body
            .child(div().child(prompt))
            .child(div().child(tr::PROJECT_MODS_RUN_PROGRAMS.get()))
            .when(!busy, |d| {
                d.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(decision(false, "project-mod-decline", tr::DECLINE.get()))
                        .child(decision(true, "project-mod-approve", tr::ALLOW.get())),
                )
            });
    }
    if let Some(generation) = &overview.approved {
        body = body.children(overview.views.iter().map(|(id, title)| {
            let repo = overview.repo.clone();
            let id = id.clone();
            let generation = generation.clone();
            let selector = format!("project-mod-open-{title}");
            div().child(
                button(
                    SharedString::from(format!("project-mod-open-{id}")),
                    title.clone(),
                    look,
                )
                .debug_selector(move || selector.clone())
                .on_click(cx.listener(move |panel, _, window, cx| {
                    panel.request(
                        epoch,
                        Work::Open {
                            repo: repo.clone(),
                            id: id.clone(),
                            generation: generation.clone(),
                        },
                        window,
                        cx,
                    );
                })),
            )
        }));
    }
    if overview.offer.is_none() && overview.views.is_empty() {
        body = body.child(div().child(tr::PROJECT_MODS_NONE.get()));
    }
    body.into_any_element()
}

#[cfg(test)]
mod tests;
