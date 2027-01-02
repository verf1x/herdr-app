//! One user-initiated read. Neither the results nor a periodic task live
//! in the engine. A response is private to the client that requested it.
use super::*;
use crate::memory::ports;
use talk::wire::PortList;

pub(super) struct Reading {
    client: u64,
    chat: String,
    turn: u64,
    tag: u64,
    host: String,
    snapshot: Option<ports::Snapshot>,
}

fn local(chat: &Chat, turn: u64) -> bool {
    chat.visible() && chat.list_turn() == turn && chat.row().offers_ports()
}

impl Engine {
    pub(super) fn read_ports(&mut self, client: u64, chat: &str, turn: u64, tag: u64) {
        if !self.reading_ports
            && self.clients.get(client).is_some_and(|c| c.known)
            && let Some(current) = self.chats.get(chat).filter(|c| local(c, turn))
            && let Some(run) = &current.kept.run
            && let Some(stream) = current.monitor()
        {
            let tx = self.to_me.clone();
            let id = chat.to_owned();
            let host = run.host.clone();
            if thread::Builder::new()
                .name("local-listeners".into())
                .spawn(move || {
                    let snapshot = ports::read(&stream);
                    let reading = Reading {
                        client,
                        chat: id,
                        turn,
                        tag,
                        host,
                        snapshot,
                    };
                    let _ = tx.send(In::Ports(Box::new(reading)));
                })
                .is_ok()
            {
                self.reading_ports = true;
                return;
            }
        }
        self.tell_ports(client, chat.to_owned(), tag, None);
    }

    pub(super) fn ports_ready(&mut self, reading: Reading) {
        self.reading_ports = false;
        let Reading {
            client,
            chat,
            turn,
            tag,
            host,
            snapshot,
        } = reading;
        if !self.clients.get(client).is_some_and(|c| c.known) {
            return;
        }
        let ports = self
            .chats
            .get(&chat)
            .filter(|c| local(c, turn) && c.kept.run.as_ref().is_some_and(|run| run.host == host))
            .and_then(Chat::monitor)
            .and_then(|stream| snapshot?.finish(&stream));
        self.tell_ports(client, chat, tag, ports);
    }

    fn tell_ports(&self, client: u64, chat: String, tag: u64, read: Option<(Vec<u16>, bool)>) {
        let partial = read.as_ref().is_some_and(|(_, partial)| *partial);
        self.clients.tell(
            client,
            &News::Ports(PortList {
                chat,
                tag,
                listeners: read.map(|(ports, _)| ports),
                partial,
            }),
        );
    }
}
