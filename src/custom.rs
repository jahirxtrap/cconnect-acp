use crossterm::event::{KeyCode, KeyEvent};

use crate::registry::{self, Launch, Variables};
use crate::ui::editor::{Editor, rule};
use crate::ui::screen::Cursor;
use crate::ui::style::{BOLD, ERROR, SECONDARY};
use crate::ui::text::{Line, Span, wrap};

const INDENT: &str = "  ";
const TITLE: &str = "Add custom agent";
const EXAMPLES: [&str; 3] = ["my-agent --acp", "npx -y @scope/agent --acp", "API_KEY=… uvx some-agent"];

enum Step {
    Command,
    Name,
}

pub enum Outcome {
    Stay,
    Back,
    Added(Launch),
}

pub struct Form {
    step: Step,
    editor: Editor,
    typed: String,
    command: Vec<String>,
    env: Variables,
    error: Option<String>,
}

impl Form {
    pub fn new() -> Self {
        Self { step: Step::Command, editor: Editor::default(), typed: String::new(), command: Vec::new(), env: Vec::new(), error: None }
    }

    pub fn key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => match self.step {
                Step::Command => return Outcome::Back,
                Step::Name => {
                    self.step = Step::Command;
                    self.editor.set(self.typed.clone());
                }
            },
            KeyCode::Enter => return self.submit(),
            _ => {
                self.editor.edit(key);
            }
        }
        self.error = None;
        Outcome::Stay
    }

    pub fn paste(&mut self, text: &str) {
        self.editor.insert(&text.replace(['\r', '\n'], " "));
    }

    fn submit(&mut self) -> Outcome {
        let text = self.editor.text.trim().to_owned();
        match self.step {
            Step::Command => match split(&text) {
                Ok((env, command)) if !command.is_empty() => {
                    self.editor.set(registry::program_name(&command));
                    (self.typed, self.env, self.command, self.step) = (text, env, command, Step::Name);
                }
                Ok(_) => self.error = Some("Enter the command that starts the agent".to_owned()),
                Err(error) => self.error = Some(error),
            },
            Step::Name => match registry::add(&text, self.command.clone(), self.env.clone()) {
                Ok(launch) => return Outcome::Added(launch),
                Err(error) => self.error = Some(format!("{error:#}")),
            },
        }
        Outcome::Stay
    }

    pub fn lines(&self, width: usize) -> (Vec<Line>, Cursor) {
        let mut lines = vec![rule(width, None), Line::new(vec![Span::plain(INDENT), Span::new(TITLE, BOLD)]), Line::blank()];
        match self.step {
            Step::Command => {
                lines.push(Line::new(vec![Span::plain(format!("{INDENT}Enter the command that starts the agent:"))]));
                lines.push(Line::new(vec![Span::new(format!("{INDENT}Examples:"), SECONDARY)]));
                lines.extend(EXAMPLES.iter().map(|example| Line::new(vec![Span::new(format!("{INDENT} · {example}"), SECONDARY)])));
            }
            Step::Name => {
                lines.extend(wrap(&[Span::new(&self.typed, SECONDARY)], width, &[Span::plain(INDENT)], &[Span::plain(INDENT)]));
                lines.push(Line::blank());
                lines.push(Line::new(vec![Span::plain(format!("{INDENT}Name it:"))]));
            }
        }
        lines.push(Line::blank());
        let (field, (row, column)) = self.editor.lines(width.saturating_sub(INDENT.len()), None, 0, None);
        let cursor = Some((lines.len() + row, INDENT.len() + column));
        lines.extend(field.into_iter().map(|line| Line::new([vec![Span::plain(INDENT)], line.spans].concat())));
        if let Some(error) = &self.error {
            lines.push(Line::blank());
            lines.push(Line::new(vec![Span::new(format!("{INDENT}{error}"), ERROR)]));
        }
        lines.push(Line::blank());
        let hint = match self.step {
            Step::Command => "enter to continue · esc to go back",
            Step::Name => "enter to add · esc to go back",
        };
        lines.push(Line::new(vec![Span::new(format!("{INDENT}{hint}"), SECONDARY.italic())]));
        (lines, cursor)
    }
}

#[cfg(windows)]
fn words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let (mut quoted, mut started, mut slashes) = (false, false, 0);
    for character in text.chars() {
        match character {
            '\\' => {
                slashes += 1;
                started = true;
                continue;
            }
            '"' => {
                current.push_str(&"\\".repeat(slashes / 2));
                if slashes % 2 == 1 {
                    current.push('"');
                } else {
                    quoted = !quoted;
                }
                started = true;
            }
            ' ' | '\t' if !quoted => {
                current.push_str(&"\\".repeat(slashes));
                if started {
                    words.push(std::mem::take(&mut current));
                }
                started = false;
            }
            _ => {
                current.push_str(&"\\".repeat(slashes));
                current.push(character);
                started = true;
            }
        }
        slashes = 0;
    }
    current.push_str(&"\\".repeat(slashes));
    if quoted {
        return Err("missing closing quote".to_owned());
    }
    if started {
        words.push(current);
    }
    Ok(words)
}

#[cfg(not(windows))]
fn words(text: &str) -> Result<Vec<String>, String> {
    shell_words::split(text).map_err(|error| error.to_string())
}

fn split(text: &str) -> Result<(Variables, Vec<String>), String> {
    let words = words(text)?;
    let count = words.iter().take_while(|word| assignment(word).is_some()).count();
    let env = words[..count].iter().filter_map(|word| assignment(word)).map(|(key, value)| (key.to_owned(), value.to_owned())).collect();
    Ok((env, words[count..].to_vec()))
}

fn assignment(word: &str) -> Option<(&str, &str)> {
    word.split_once('=').filter(|(key, _)| {
        key.chars().next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && key.chars().all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}
