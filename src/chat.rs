use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_client_protocol_schema::MaybeUndefined;
use agent_client_protocol_schema::v1::{
    CompactionStatus, ContentBlock, ContentChunk, MessageId, Meta, PlanEntry, PlanEntryStatus, SessionUpdate, ToolCall, ToolCallUpdate,
};
use serde_json::Value;

use crate::files;

pub struct Thought {
    pub text: String,
    started: Option<Instant>,
    pub took: Option<Duration>,
}

impl Thought {
    pub fn live(&self) -> bool {
        self.started.is_some() && self.took.is_none()
    }

    pub fn lasted(&self) -> Option<Duration> {
        self.took.or_else(|| self.started.map(|started| started.elapsed()))
    }
}

pub enum Item {
    Notice(String),
    User(String),
    Agent(String),
    Thought(Thought),
    Tool(Box<ToolCall>),
    Interrupted,
    Info(String),
    Failure(String),
    Compacted(String),
    Done { verb: &'static str, elapsed: Duration, at: String },
}

pub struct Entry {
    pub item: Item,
    pub sealed: bool,
}

#[derive(Default)]
pub struct Chat {
    pub entries: Vec<Entry>,
    pub plan: Vec<PlanEntry>,
    tools: HashMap<String, usize>,
    compactions: HashMap<String, usize>,
    message: Option<MessageId>,
}

impl Chat {
    pub fn clear(&mut self) {
        self.entries.clear();
        self.plan.clear();
        self.tools.clear();
        self.compactions.clear();
        self.message = None;
    }

    pub fn push(&mut self, item: Item) {
        self.seal();
        self.entries.push(Entry { item, sealed: true });
    }

    fn notice(&mut self, title: String) {
        let user = |entry: &Entry| matches!(entry.item, Item::User(_));
        match self.entries.iter().position(user) {
            Some(first) if self.entries[first..].iter().all(user) => {
                self.entries.insert(first, Entry { item: Item::Notice(title), sealed: true });
                self.tools.values_mut().filter(|index| **index >= first).for_each(|index| *index += 1);
            }
            _ => self.push(Item::Notice(title)),
        }
    }

    pub fn seal(&mut self) {
        if let Some(last) = self.entries.last_mut() {
            last.sealed = true;
            if let Item::Thought(thought) = &mut last.item
                && thought.took.is_none()
            {
                thought.took = thought.started.map(|started| started.elapsed());
            }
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
            SessionUpdate::UserMessageChunk(chunk) if replaying => self.append(&chunk, Item::User, |item| match item {
                Item::User(text) => Some(text),
                _ => None,
            }),
            SessionUpdate::AgentMessageChunk(chunk) => self.append(&chunk, Item::Agent, |item| match item {
                Item::Agent(text) => Some(text),
                _ => None,
            }),
            SessionUpdate::AgentThoughtChunk(chunk) => self.append(
                &chunk,
                |text| Item::Thought(Thought { text, started: (!replaying).then(Instant::now), took: None }),
                |item| match item {
                    Item::Thought(thought) => Some(&mut thought.text),
                    _ => None,
                },
            ),
            SessionUpdate::ToolCall(call) => self.tool(call),
            SessionUpdate::ToolCallUpdate(update) => self.update_tool(update),
            SessionUpdate::Plan(plan) => {
                let finished = plan.entries.iter().all(|entry| entry.status == PlanEntryStatus::Completed);
                self.plan = if finished { Vec::new() } else { plan.entries };
            }
            SessionUpdate::Notice(notice) => self.notice(notice.title),
            SessionUpdate::CompactionUpdate(update) => match update.status {
                CompactionStatus::Completed => {
                    let summary = match &update.summary {
                        MaybeUndefined::Value(blocks) => blocks.iter().filter_map(content_text).collect::<Vec<_>>().join(""),
                        _ => String::new(),
                    };
                    let text = self.compacted(update.compaction_id.0.to_string());
                    if !summary.is_empty() {
                        *text = summary;
                    }
                }
                CompactionStatus::Failed => {
                    let error = match update.error {
                        MaybeUndefined::Value(error) => error,
                        _ => "the agent could not compact the conversation".to_owned(),
                    };
                    self.push(Item::Failure(error));
                }
                _ => return false,
            },
            SessionUpdate::CompactionSummaryChunk(chunk) => {
                if let Some(piece) = content_text(&chunk.content) {
                    self.compacted(chunk.compaction_id.0.to_string()).push_str(&piece);
                }
            }
            _ => return false,
        }
        true
    }

    fn compacted(&mut self, id: String) -> &mut String {
        let index = match self.compactions.get(&id) {
            Some(index) => *index,
            None => {
                self.push(Item::Compacted(String::new()));
                self.compactions.insert(id, self.entries.len() - 1);
                self.entries.len() - 1
            }
        };
        match &mut self.entries[index].item {
            Item::Compacted(text) => text,
            _ => unreachable!(),
        }
    }

    fn append(&mut self, chunk: &ContentChunk, make: impl FnOnce(String) -> Item, text_of: fn(&mut Item) -> Option<&mut String>) {
        let Some(piece) = content_text(&chunk.content) else { return };
        let fresh = chunk.message_id.as_ref().is_some_and(|id| self.message.as_ref() != Some(id));
        if let Some(id) = &chunk.message_id {
            self.message = Some(id.clone());
        }
        if !fresh
            && let Some(entry) = self.entries.last_mut().filter(|entry| !entry.sealed)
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
            merge(&mut existing.meta, update.meta);
        } else if let Ok(call) = ToolCall::try_from(update) {
            self.tool(call);
        }
    }
}

fn merge(meta: &mut Option<Meta>, update: Option<Meta>) {
    let Some(update) = update else { return };
    let existing = meta.get_or_insert_with(Meta::new);
    for (key, value) in update {
        match (existing.get_mut(&key), value) {
            (Some(Value::Object(current)), Value::Object(more)) => current.extend(more),
            (_, value) => {
                existing.insert(key, value);
            }
        }
    }
}

pub fn content_text(content: &ContentBlock) -> Option<String> {
    match content {
        ContentBlock::Text(text) => Some(text.text.clone()),
        ContentBlock::ResourceLink(link) => Some(format!("@{}", link.name)),
        ContentBlock::Image(image) => Some(media_link("Image", &image.data, &image.mime_type)),
        ContentBlock::Audio(audio) => Some(media_link("Audio", &audio.data, &audio.mime_type)),
        _ => None,
    }
}

fn media_link(label: &str, data: &str, mime: &str) -> String {
    files::saved_media(data, mime).map_or_else(|| format!("[{label}]"), |path| format!("[{label}]({})", files::file_uri(&path)))
}
