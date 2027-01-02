//! GPUI can keep the sidebar's scene while the feed and composer change.
//! Grouping is also reusable when a hover, a scroll or a timer needs paint.
use super::{Engine, Ink, Look, Model, Page, Row, Size, badges, motion::Frame, of};
use crate::list::{Drawn, Keep, Passing};
use feed::now;
use std::collections::BTreeMap;
use std::rc::Rc;
use talk::{Plan, Time, wire::Projects};

pub(super) struct Prepared {
    layout: u64,
    inbox: bool,
    projects: Projects,
    consoles: Vec<Row>,
    keep: Keep,
    passing: Passing,
    page: Page,
    folder: String,
    digits: bool,
    at: Time,
    pub upper: Rc<Frame>,
    pub lower: Option<Rc<Frame>>,
}

impl Prepared {
    pub fn fits(&self, model: &Model, look: Look) -> bool {
        let desk = &model.desk;
        self.layout == desk.list_layout()
            && self.inbox == desk.inbox
            && self.page == desk.page
            && self.keep == desk.kept.list
            && self.passing == desk.passing
            && self.digits == model.digits
            && self.folder == desk.kept.folder
            && self.projects == desk.projects
            && self.consoles == desk.consoles
            && self.upper.ink.look == look
            && now().saturating_sub(self.at) < 60_000
    }

    pub fn of(model: &Model, look: Look) -> Self {
        let desk = &model.desk;
        let told = &desk.projects;
        let own: Vec<String> = told.pinned.iter().chain(&told.added).cloned().collect();
        let used = told.used.iter().map(|u| u.0.as_str());
        let rows = desk.rows().iter().chain(&desk.consoles);
        let mut rest: Vec<&str> = used.chain(rows.map(of)).collect();
        rest.sort_unstable();
        rest.dedup();
        let mut shape = desk.kept.list.shape.sound();
        shape.words |= desk.inbox;
        let list = desk.list();
        let digits = match model.digits {
            true => list.order().into_iter().take(9).collect(),
            false => vec![],
        };
        let Drawn {
            projects,
            upper,
            lower,
        } = list;
        let ink = Ink {
            look,
            shape,
            size: Size::of(&shape),
            badges: Rc::new(badges(&own, rest.into_iter())),
            projects: Rc::new(projects),
            digits: Rc::new(digits),
        };
        let frame = |lines| Rc::new(Frame::new(lines, &ink, desk));
        Self {
            layout: desk.list_layout(),
            inbox: desk.inbox,
            projects: told.clone(),
            consoles: desk.consoles.clone(),
            keep: desk.kept.list.clone(),
            passing: desk.passing.clone(),
            page: desk.page.clone(),
            folder: desk.kept.folder.clone(),
            digits: model.digits,
            at: now(),
            upper: frame(upper),
            lower: lower.map(frame),
        }
    }
}

/// A change to one of these repaints without regrouping. The selection,
/// dates, marks and structure of the rows are covered by Prepared.
#[derive(PartialEq)]
pub(super) struct Detail {
    paint: u64,
    menu: Option<crate::menu::Face>,
    engine: Engine,
    width: f32,
    terminal: bool,
    console_names: BTreeMap<String, String>,
    can_pin: Vec<bool>,
    find_open: bool,
    look_open: bool,
    limits_open: bool,
    updates: bool,
    asking: bool,
    memory_warning: Option<(String, u64)>,
    continuations: usize,
    plans: Vec<(String, String, Option<Plan>)>,
}

impl Detail {
    pub fn of(model: &Model) -> Self {
        let desk = &model.desk;
        let plans = desk
            .agents
            .iter()
            .filter(|a| a.installed && a.acp.is_none())
            .map(|a| {
                (
                    a.agent.clone(),
                    a.name.clone(),
                    model.plan(&a.agent).cloned(),
                )
            })
            .collect();
        let open = |name| model.over.as_ref().is_some_and(|o| o.of == name);
        Self {
            paint: desk.list_paint(),
            menu: model
                .menu
                .as_ref()
                .filter(|m| matches!(m.of.as_ref(), "row" | "terminal-folders"))
                .map(|m| m.face()),
            engine: desk.engine.clone(),
            width: super::width(model),
            terminal: model.terminal,
            console_names: desk.kept.console_names.clone(),
            can_pin: desk
                .consoles
                .iter()
                .map(|r| model.console_past(&r.chat).is_some())
                .collect(),
            find_open: open("find"),
            look_open: open("look"),
            limits_open: open("limits"),
            updates: model.updates.visible(),
            asking: model.asks_plans,
            memory_warning: model.work.warning.as_ref().map(|w| (w.name.clone(), w.mib)),
            continuations: model.work.resumes.len(),
            plans,
        }
    }
}
