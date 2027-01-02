//! Places left in conversations that no longer have live views. A place
//! belongs to one window and is consumed by the next watch of that chat.
use super::*;

const LIMIT: usize = 128;

#[derive(Default)]
pub(super) struct Positions(VecDeque<Position>);

struct Position {
    chat: String,
    agent: String,
    session: Option<String>,
    opened: Time,
    mark: feed::ReadingMark,
}

impl Positions {
    pub fn forget(&mut self, chat: &str) {
        self.0.retain(|p| p.chat != chat);
    }

    pub fn remove(&mut self, gone: &[String]) {
        self.0.retain(|p| !gone.contains(&p.chat));
    }

    pub fn save(&mut self, row: &Row, mark: feed::ReadingMark) {
        self.forget(&row.chat);
        if row.chat.len() + row.agent.len() + row.session.as_ref().map_or(0, String::len) > 4096 {
            return;
        }
        if self.0.len() == LIMIT {
            self.0.pop_front();
        }
        self.0.push_back(Position {
            chat: row.chat.clone(),
            agent: row.agent.clone(),
            session: row.session.clone(),
            opened: row.opened,
            mark,
        });
    }

    pub fn take(&mut self, row: Option<&Row>) -> Option<feed::ReadingMark> {
        let row = row?;
        let i = self.0.iter().position(|p| p.chat == row.chat)?;
        let p = self.0.remove(i)?;
        (p.agent == row.agent && p.session == row.session && p.opened == row.opened)
            .then_some(p.mark)
    }
}
