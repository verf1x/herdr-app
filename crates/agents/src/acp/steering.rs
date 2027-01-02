//! ACP's optional steering extension. Protocol and receipt cases follow
//! KirillSachkov/herdr-kit src/acp.rs at 5c824a7a03bafb54c3c951a084a7e5d4695fcb77
//! (MIT, see THIRD-PARTY-NOTICES). A receipt never ends the main prompt.
use super::*;

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Steering {
    pub(super) supported: bool,
    serial: u64,
    outstanding: Option<Receipt>,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    request: String,
    message: String,
    due: Time,
}

impl Steering {
    pub(super) fn learn(&mut self, hello: &Value) {
        self.supported = hello["_meta"]["steering"]["supported"] == true
            || hello["agentCapabilities"]["_meta"]["steering"]["supported"] == true;
    }

    pub(super) fn free(&self) -> bool {
        self.outstanding.is_none()
    }

    pub(super) fn due(&self) -> Option<Time> {
        Some(self.outstanding.as_ref()?.due)
    }

    pub(super) fn matches(&self, id: &str) -> bool {
        self.outstanding.as_ref().is_some_and(|r| r.request == id)
    }

    pub(super) fn return_unread(&mut self, out: &mut Heard) {
        if let Some(r) = self.outstanding.take() {
            out.tell(Event::Unsent { id: r.message });
        }
    }
}

impl Acp {
    pub(super) fn blocks(&self, want: &Want, words: String, before: Option<&str>) -> Vec<Value> {
        let mut blocks = Vec::new();
        if let Some(before) = before {
            blocks.push(json!({"type":"text","text":attach::before(before)}));
        }
        blocks.push(json!({"type":"text","text":words}));
        if self.capabilities["promptCapabilities"]["image"] == true {
            blocks.extend(
                want.pictures
                    .iter()
                    .map(|p| json!({"type":"image","data":p.data,"mimeType":p.media})),
            );
        }
        blocks
    }

    pub(super) fn steer(&self, want: &Want) -> Option<Value> {
        let message = want.message?;
        if !self.steering.supported
            || !want.mid
            || want.stop
            || self.cancelled
            || message.text.trim_start().starts_with('/')
        {
            return None;
        }
        let words = attach::join(&message.text, &message.files);
        let blocks = self.blocks(want, words, None);
        let id = format!("steer:{}:{}", self.steering.serial, message.id);
        Some(request(
            &id,
            "_session/steering",
            json!({
                "sessionId": self.session.as_ref()?, "prompt": blocks
            }),
        ))
    }

    pub(super) fn steered(&mut self, line: &Value, at: Time, out: &mut Heard) {
        let request = text(line, "id");
        let Some(("steer", rest)) = request.split_once(':') else {
            return;
        };
        let Some((_, id)) = rest.split_once(':') else {
            return;
        };
        let (words, files) = attach::split(text(&line["params"]["prompt"][0], "text"));
        // The sequence changes only on a recorded write. An old reply to a
        // message retried by hand cannot confirm the later delivery.
        self.steering.serial += 1;
        if self.active.is_none() && self.finished.is_none() {
            // Cancellation or failure was recorded first. The message is
            // still in the held queue and a late reply cannot remove it.
            return;
        }
        self.steering.outstanding = Some(Receipt {
            message: id.into(),
            request: request.into(),
            due: at.saturating_add(20_000),
        });
        self.thought = None;
        self.message_id.clear();
        out.tell(Event::Steered(Message {
            id: id.into(),
            text: words,
            files,
            now: true,
        }));
    }

    pub(super) fn received(&mut self, line: &Value, out: &mut Heard) {
        let Some(r) = self.steering.outstanding.take() else {
            return;
        };
        let id = r.message;
        out.tell(match line["result"]["outcome"].as_str() {
            Some("injected") if line["error"].is_null() => Event::Taken { id, turn: None },
            Some("promptRequired") => Event::Unsent { id },
            _ if !line["error"].is_null() => Event::Unsent { id },
            _ => Event::Unconfirmed { id },
        });
        if self.finished.is_some() {
            out.tell(Event::Rests);
        }
    }

    pub(super) fn unconfirmed(&mut self, out: &mut Heard) {
        if let Some(r) = self.steering.outstanding.take() {
            out.tell(Event::Unconfirmed { id: r.message });
            if self.finished.is_some() {
                out.tell(Event::Rests);
            }
        }
    }
}
