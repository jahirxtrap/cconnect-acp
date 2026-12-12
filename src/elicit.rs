use std::collections::BTreeMap;

use agent_client_protocol_schema::v1::{
    CreateElicitationRequest, ElicitationAcceptAction, ElicitationAction, ElicitationContentValue, ElicitationMode, ElicitationPropertySchema,
    MultiSelectItems,
};
use tokio::sync::oneshot;

use crate::ui::dialog::{Choice, Dialog};
use crate::ui::editor::Editor;
use crate::ui::text::{Line, Span};

const YES: &str = "Yes";
const NO: &str = "No";
const SKIP: &str = "Skip";
const OPEN: &str = "Open the link";
const DECLINE: &str = "Decline";
const FIELD_FOOTER: &str = "enter to continue · esc to cancel";
const PICK_FOOTER: &str = "enter to select · esc to cancel";

enum Kind {
    Text,
    Number,
    Integer,
    List,
    Flag,
    Choice(Vec<(String, String)>),
}

struct Field {
    key: String,
    title: String,
    description: Option<String>,
    required: bool,
    kind: Kind,
    default: Option<String>,
}

pub struct Asked {
    message: String,
    fields: Vec<Field>,
    index: usize,
    url: Option<String>,
    problem: Option<String>,
    answers: BTreeMap<String, ElicitationContentValue>,
    reply: Option<oneshot::Sender<ElicitationAction>>,
}

pub enum Step {
    Ask(Box<Dialog>),
    Done,
}

impl Asked {
    pub fn new(request: CreateElicitationRequest, reply: oneshot::Sender<ElicitationAction>) -> Option<Self> {
        let (fields, url) = match request.mode {
            ElicitationMode::Form(form) => {
                let required = form.requested_schema.required.unwrap_or_default();
                let fields = form.requested_schema.properties.into_iter().filter_map(|(key, schema)| field(key, schema, &required)).collect();
                (fields, None)
            }
            ElicitationMode::Url(url) => (Vec::new(), Some(url.url)),
            _ => {
                let _ = reply.send(ElicitationAction::Decline);
                return None;
            }
        };
        Some(Self { message: request.message, fields, index: 0, url, problem: None, answers: BTreeMap::new(), reply: Some(reply) })
    }

    pub fn dialog(&self) -> Dialog {
        if let Some(url) = &self.url {
            let mut dialog = Dialog::new(self.message.clone(), vec![Choice::new(OPEN, None), Choice::new(DECLINE, None)], PICK_FOOTER);
            dialog.body = vec![Line::new(vec![Span::plain(format!(" {url}"))])];
            return dialog;
        }
        let Some(field) = self.fields.get(self.index) else { return Dialog::new(self.message.clone(), Vec::new(), PICK_FOOTER) };
        let progress = if self.fields.len() > 1 { format!(" ({}/{})", self.index + 1, self.fields.len()) } else { String::new() };
        let mut choices: Vec<Choice> = match &field.kind {
            Kind::Flag => vec![Choice::new(YES, None), Choice::new(NO, None)],
            Kind::Choice(options) => options.iter().map(|(_, label)| Choice::new(label.clone(), None)).collect(),
            _ => Vec::new(),
        };
        if !field.required && !choices.is_empty() {
            choices.push(Choice::new(SKIP, None));
        }
        let footer = if choices.is_empty() { FIELD_FOOTER } else { PICK_FOOTER };
        let mut dialog = Dialog::new(self.message.clone(), choices, footer);
        dialog.subtitle = self.problem.clone().or_else(|| field.description.clone());
        dialog.question = Some(format!("{}{progress}", field.title));
        if matches!(field.kind, Kind::Text | Kind::Number | Kind::Integer | Kind::List) {
            let mut editor = Editor::default();
            editor.set(field.default.clone().unwrap_or_default());
            dialog.field = Some(editor);
        }
        if let (Kind::Flag, Some(default)) = (&field.kind, &field.default) {
            dialog.selected = usize::from(default != "true");
        }
        dialog
    }

    pub fn answer(&mut self, dialog: &Dialog) -> Step {
        if self.url.is_some() {
            let action = if dialog.selected == 0 { ElicitationAction::Accept(ElicitationAcceptAction::new()) } else { ElicitationAction::Decline };
            self.finish(action);
            return Step::Done;
        }
        let Some(field) = self.fields.get(self.index) else {
            self.accept();
            return Step::Done;
        };
        let typed = dialog.field.as_ref().map(|editor| editor.text.trim().to_owned()).unwrap_or_default();
        let skipped = !field.required && dialog.choices.get(dialog.selected).is_some_and(|choice| choice.label == SKIP);
        let value = match &field.kind {
            _ if skipped => Ok(None),
            Kind::Flag => Ok(Some(ElicitationContentValue::Boolean(dialog.selected == 0))),
            Kind::Choice(options) => Ok(options.get(dialog.selected).map(|(value, _)| ElicitationContentValue::String(value.clone()))),
            _ if typed.is_empty() && field.required => Err("This field is required".to_owned()),
            _ if typed.is_empty() => Ok(None),
            Kind::Number => typed.parse::<f64>().map(|number| Some(ElicitationContentValue::Number(number))).map_err(|_| "Enter a number".to_owned()),
            Kind::Integer => typed.parse::<i64>().map(|number| Some(ElicitationContentValue::Integer(number))).map_err(|_| "Enter a whole number".to_owned()),
            Kind::List => Ok(Some(ElicitationContentValue::StringArray(typed.split(',').map(|item| item.trim().to_owned()).filter(|item| !item.is_empty()).collect()))),
            Kind::Text => Ok(Some(ElicitationContentValue::String(typed))),
        };
        match value {
            Err(problem) => {
                self.problem = Some(problem);
                return Step::Ask(Box::new(self.dialog()));
            }
            Ok(Some(value)) => {
                self.answers.insert(field.key.clone(), value);
            }
            Ok(None) => {}
        }
        self.problem = None;
        self.index += 1;
        if self.index < self.fields.len() {
            return Step::Ask(Box::new(self.dialog()));
        }
        self.accept();
        Step::Done
    }

    pub fn cancel(&mut self) {
        self.finish(ElicitationAction::Cancel);
    }

    fn accept(&mut self) {
        let content = std::mem::take(&mut self.answers);
        self.finish(ElicitationAction::Accept(ElicitationAcceptAction::new().content(content)));
    }

    fn finish(&mut self, action: ElicitationAction) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(action);
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.finish(ElicitationAction::Cancel);
    }
}

fn field(key: String, schema: ElicitationPropertySchema, required: &[String]) -> Option<Field> {
    let required = required.contains(&key);
    let (title, description, kind, default) = match schema {
        ElicitationPropertySchema::String(string) => {
            let titled = string.one_of.map(|options| options.into_iter().map(|option| (option.value, option.title)).collect::<Vec<_>>());
            let choices = titled.or_else(|| string.enum_values.map(|values| values.into_iter().map(|value| (value.clone(), value)).collect()));
            let kind = choices.map_or(Kind::Text, Kind::Choice);
            (string.title, string.description, kind, string.default)
        }
        ElicitationPropertySchema::Number(number) => (number.title, number.description, Kind::Number, number.default.map(|value| value.to_string())),
        ElicitationPropertySchema::Integer(integer) => (integer.title, integer.description, Kind::Integer, integer.default.map(|value| value.to_string())),
        ElicitationPropertySchema::Boolean(flag) => (flag.title, flag.description, Kind::Flag, flag.default.map(|value| value.to_string())),
        ElicitationPropertySchema::Array(list) => {
            let kind = match list.items {
                MultiSelectItems::String(_) | MultiSelectItems::Titled(_) => Kind::List,
                _ => return None,
            };
            (list.title, list.description, kind, list.default.map(|items| items.join(", ")))
        }
        _ => return None,
    };
    Some(Field { title: title.unwrap_or_else(|| key.clone()), key, description, required, kind, default })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn walks_every_field_and_answers_the_agent() {
        let request: CreateElicitationRequest = serde_json::from_value(json!({
            "mode": "form",
            "sessionId": "s",
            "message": "Set up",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "agree": { "type": "boolean", "title": "Agree" },
                    "color": { "type": "string", "enum": ["red", "blue"] },
                    "count": { "type": "integer" }
                },
                "required": ["color", "count"]
            }
        }))
        .unwrap();
        let (reply, mut answered) = oneshot::channel();
        let mut asked = Asked::new(request, reply).unwrap();
        let mut dialog = asked.dialog();
        assert_eq!(dialog.choices.iter().map(|choice| choice.label.as_str()).collect::<Vec<_>>(), [YES, NO, SKIP]);
        dialog.selected = 0;
        let Step::Ask(mut dialog) = asked.answer(&dialog) else { panic!("color comes next") };
        dialog.selected = 1;
        let Step::Ask(mut dialog) = asked.answer(&dialog) else { panic!("count comes next") };
        dialog.field.as_mut().unwrap().set("x".to_owned());
        let Step::Ask(mut dialog) = asked.answer(&dialog) else { panic!("a wrong number asks again") };
        assert_eq!(dialog.subtitle.as_deref(), Some("Enter a whole number"));
        dialog.field.as_mut().unwrap().set("3".to_owned());
        assert!(matches!(asked.answer(&dialog), Step::Done));
        let ElicitationAction::Accept(accepted) = answered.try_recv().unwrap() else { panic!("accepted") };
        let content = accepted.content.unwrap();
        assert!(matches!(content.get("agree"), Some(ElicitationContentValue::Boolean(true))));
        assert!(matches!(content.get("color"), Some(ElicitationContentValue::String(color)) if color == "blue"));
        assert!(matches!(content.get("count"), Some(ElicitationContentValue::Integer(3))));
    }

    #[test]
    fn dropping_an_unanswered_form_cancels_it() {
        let request: CreateElicitationRequest = serde_json::from_value(json!({
            "mode": "url", "sessionId": "s", "message": "Sign in", "elicitationId": "e", "url": "https://example.com"
        }))
        .unwrap();
        let (reply, mut answered) = oneshot::channel();
        drop(Asked::new(request, reply).unwrap());
        assert!(matches!(answered.try_recv().unwrap(), ElicitationAction::Cancel));
    }
}
