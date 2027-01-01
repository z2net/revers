use gpui_kit::component::input::TextareaState;
use gpui_kit::{Entity, SharedString};
use revers_agents::{Connection, PermissionOption, Profile, SessionState, TerminalOffer};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;

pub struct Thread {
    pub profile: Profile,
    pub root: PathBuf,
    pub connection: Option<Connection>,
    pub session_id: Option<String>,
    pub load_supported: bool,
    pub state: SessionState,
    pub draft: Entity<TextareaState>,
    pub history: History,
    pub replay: Option<History>,
    pub settings: Value,
    pub auth: Vec<Value>,
    pub decisions: BTreeMap<u64, Decision>,
    pub sending: bool,
}

pub enum Decision {
    Tool { tool: Value, options: Vec<PermissionOption> },
    Bash(TerminalOffer),
}

pub struct History {
    pub rows: VecDeque<Row>,
    pub truncated: bool,
    bytes: usize,
    limit: usize,
}

pub struct Row {
    key: Option<String>,
    pub label: SharedString,
    text: SharedString,
    stream: Option<VecDeque<u8>>,
    details: Option<Value>,
}

impl Row {
    fn bytes(&self) -> usize {
        self.label.len() + self.stream.as_ref().map_or(self.text.len(), VecDeque::len)
            + self.key.as_ref().map_or(0, String::len)
            + self.details.as_ref().map_or(0, |details| details.to_string().len())
    }

    pub fn display_text(&self) -> SharedString {
        self.stream.as_ref().map_or_else(|| self.text.clone(), |stream| {
            String::from_utf8(stream.iter().copied().collect()).expect("Transcript is valid UTF-8").into()
        })
    }
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self { rows: VecDeque::new(), truncated: false, bytes: 0, limit }
    }

    pub fn text(&mut self, label: &'static str, text: impl Into<SharedString>) {
        self.push(Row { key: None, label: label.into(), text: text.into(), stream: None, details: None });
    }

    pub fn update(&mut self, update: Value) {
        let kind = update["sessionUpdate"].as_str().unwrap_or("session_update");
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" | "user_message_chunk" => {
                let label = match kind {
                    "agent_message_chunk" => "Agent",
                    "agent_thought_chunk" => "Thinking",
                    _ => "You",
                };
                let text = update["content"]["text"].as_str().map_or_else(|| update["content"].to_string(), str::to_owned);
                let mut row = if self.rows.back().is_some_and(|row| row.key.as_deref() == Some(kind)) {
                    let row = self.rows.pop_back().expect("Matched last chunk");
                    self.bytes -= row.bytes();
                    row
                } else {
                    Row {
                        key: Some(kind.into()), label: label.into(), text: "".into(),
                        stream: Some(VecDeque::new()), details: None,
                    }
                };
                row.stream.as_mut().expect("ACP message chunk row").extend(text.bytes());
                self.push(row);
            }
            "tool_call" | "tool_call_update" => {
                if let Some(id) = update["toolCallId"].as_str() {
                    let key = format!("tool:{id}");
                    let mut details = self.remove(&key).and_then(|row| row.details).unwrap_or_default();
                    if let Some(fields) = update.as_object() {
                        for (name, value) in fields {
                            if name != "sessionUpdate" {
                                details[name] = value.clone();
                            }
                        }
                    }
                    let title = details["title"].as_str().unwrap_or("Tool call");
                    let status = details["status"].as_str().unwrap_or("pending");
                    let text = serde_json::to_string_pretty(&details).unwrap_or_default();
                    let label = format!("{title} · {status}");
                    self.push(Row {
                        key: Some(key), label: label.into(), text: text.into(), stream: None, details: Some(details),
                    });
                }
            }
            "config_option_update" | "current_mode_update" => {}
            _ => self.text("Session update", serde_json::to_string_pretty(&update).unwrap_or_default()),
        }
    }

    pub fn terminal(&mut self, id: &str, output: Value) {
        let key = format!("terminal:{id}");
        self.remove(&key);
        let text = output["output"].as_str().unwrap_or_default();
        let status = output.get("exitStatus").map_or("running".into(), Value::to_string);
        let prefix = if output["truncated"] == true { "[Output truncated]\n" } else { "" };
        self.push(Row {
            key: Some(key), label: format!("Bash · {status}").into(),
            text: format!("{prefix}{text}").into(), stream: None, details: None,
        });
    }

    fn remove(&mut self, key: &str) -> Option<Row> {
        let index = self.rows.iter().rposition(|row| row.key.as_deref() == Some(key))?;
        let row = self.rows.remove(index)?;
        self.bytes -= row.bytes();
        Some(row)
    }

    fn push(&mut self, mut row: Row) {
        let mut size = row.bytes();
        if size > self.limit {
            self.truncated = true;
            row.details = None;
            let fixed = row.label.len() + row.key.as_ref().map_or(0, String::len);
            if fixed >= self.limit {
                return;
            }
            if let Some(stream) = row.stream.as_mut() {
                let remove = (fixed + stream.len()).saturating_sub(self.limit);
                stream.drain(..remove);
                while stream.front().is_some_and(|byte| byte & 0b1100_0000 == 0b1000_0000) {
                    stream.pop_front();
                }
            } else {
                let mut start = (fixed + row.text.len()).saturating_sub(self.limit);
                while !row.text.is_char_boundary(start) {
                    start += 1;
                }
                row.text = row.text[start..].to_owned().into();
            }
            size = row.bytes();
        }
        while size > self.limit.saturating_sub(self.bytes) {
            let old = self.rows.pop_front().expect("History contains retained bytes");
            self.bytes -= old.bytes();
            self.truncated = true;
        }
        self.bytes += size;
        self.rows.push_back(row);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn streaming_buffer_keeps_a_utf8_tail_after_history_fills() {
        let prefix = "agent_message_chunk".len() + "Agent".len();
        let mut history = History::new(prefix + 3);
        for text in ["old", "路", "ab"] {
            history.update(json!({"sessionUpdate":"agent_message_chunk","content":{"text":text}}));
        }
        assert!(history.truncated);
        assert_eq!(history.rows.len(), 1);
        assert_eq!(history.rows[0].display_text().as_ref(), "ab");
    }
}
