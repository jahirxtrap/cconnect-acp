use std::collections::HashMap;
use std::time::Duration;

use agent_client_protocol_schema::v1::{ContentBlock, PlanEntry, SessionUpdate, ToolCall, ToolCallUpdate};

pub enum Item {
    Notice(String),
    User(String),
    Agent(String),
    Thought(String),
    Tool(Box<ToolCall>),
    Plan(Vec<PlanEntry>),
    Interrupted,
    Info(String),
    Failure(String),
    Done { verb: &'static str, elapsed: Duration, at: String },
}

pub struct Entry {
    pub item: Item,
    pub sealed: bool,
}

#[derive(Default)]
pub struct Chat {
    pub entries: Vec<Entry>,
    tools: HashMap<String, usize>,
}

impl Chat {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.tools.clear();
    }

    pub fn push(&mut self, item: Item) {
        self.seal();
        self.entries.push(Entry { item, sealed: true });
    }

    pub fn seal(&mut self) {
        if let Some(last) = self.entries.last_mut() {
            last.sealed = true;
        }
    }

    pub fn resolve(&self, update: &ToolCallUpdate) -> ToolCall {
        let known = self.tools.get(update.tool_call_id.0.as_ref()).and_then(|index| self.entries.get(*index));
        let mut call = match known {
            Some(Entry { item: Item::Tool(call), .. }) => call.as_ref().clone(),
            _ => ToolCall::new(update.tool_call_id.clone(), ""),
        };
        call.update(update.fields.clone());
        call
    }

    pub fn apply(&mut self, update: SessionUpdate, replaying: bool) -> bool {
        match update {
            SessionUpdate::UserMessageChunk(chunk) if replaying => self.append(&chunk.content, Item::User, |item| match item {
                Item::User(text) => Some(text),
                _ => None,
            }),
            SessionUpdate::AgentMessageChunk(chunk) => self.append(&chunk.content, Item::Agent, |item| match item {
                Item::Agent(text) => Some(text),
                _ => None,
            }),
            SessionUpdate::AgentThoughtChunk(chunk) => self.append(&chunk.content, Item::Thought, |item| match item {
                Item::Thought(text) => Some(text),
                _ => None,
            }),
            SessionUpdate::ToolCall(call) => self.tool(call),
            SessionUpdate::ToolCallUpdate(update) => self.update_tool(update),
            SessionUpdate::Plan(plan) => {
                match self.entries.last_mut() {
                    Some(Entry { item: Item::Plan(entries), .. }) => *entries = plan.entries,
                    _ => self.push(Item::Plan(plan.entries)),
                }
            }
            SessionUpdate::Notice(notice) => self.push(Item::Notice(notice.title)),
            _ => return false,
        }
        true
    }

    fn append(&mut self, content: &ContentBlock, make: fn(String) -> Item, text_of: fn(&mut Item) -> Option<&mut String>) {
        let Some(piece) = content_text(content) else { return };
        if let Some(entry) = self.entries.last_mut().filter(|entry| !entry.sealed)
            && let Some(text) = text_of(&mut entry.item)
        {
            text.push_str(&piece);
            return;
        }
        self.seal();
        self.entries.push(Entry { item: make(piece), sealed: false });
    }

    fn tool(&mut self, call: ToolCall) {
        let id = call.tool_call_id.0.to_string();
        match self.tools.get(&id).and_then(|index| self.entries.get_mut(*index)) {
            Some(Entry { item: Item::Tool(existing), .. }) => **existing = call,
            _ => {
                self.push(Item::Tool(Box::new(call)));
                self.tools.insert(id, self.entries.len() - 1);
            }
        }
    }

    fn update_tool(&mut self, update: ToolCallUpdate) {
        let id = update.tool_call_id.0.to_string();
        if let Some(Entry { item: Item::Tool(existing), .. }) = self.tools.get(&id).and_then(|index| self.entries.get_mut(*index)) {
            existing.update(update.fields);
        } else if let Ok(call) = ToolCall::try_from(update) {
            self.tool(call);
        }
    }
}

pub fn content_text(content: &ContentBlock) -> Option<String> {
    match content {
        ContentBlock::Text(text) => Some(text.text.clone()),
        ContentBlock::ResourceLink(link) => Some(format!("@{}", link.name)),
        ContentBlock::Image(_) => Some("[Image]".to_owned()),
        _ => None,
    }
}
