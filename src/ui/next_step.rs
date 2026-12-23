use super::style::{BOLD, Role, Style};
use super::text::{Line, Span, wrap};

const SCHEME: &str = "cconnect://suggest/";
const QUERY: &str = "?text=";
const UNFINISHED: char = '…';

#[derive(Clone, Debug, PartialEq)]
pub enum NextStep {
    Send(String),
    Draft(String),
}

impl NextStep {
    fn parse(link: &str) -> Option<Self> {
        let (mode, query) = link.strip_prefix(SCHEME)?.split_once(QUERY)?;
        let text = decoded(query)?;
        match mode {
            "send" => Some(Self::Send(text)),
            "draft" => Some(Self::Draft(text)),
            _ => None,
        }
    }

    fn button(&self) -> Span {
        match self {
            Self::Send(text) => Span::new(format!("[ {text} ]"), BOLD.fg(Role::Suggestion)),
            Self::Draft(text) => Span::new(format!("[ {}{UNFINISHED} ]", text.trim_end_matches(UNFINISHED)), BOLD),
        }
    }
}

fn decoded(query: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(query.len());
    let mut rest = query.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = match (first, tail) {
            (b'%', [high, low, after @ ..]) => {
                let digit = |byte: &u8| char::from(*byte).to_digit(16);
                bytes.push((digit(high)? * 16 + digit(low)?) as u8);
                after
            }
            _ => {
                bytes.push(*first);
                tail
            }
        };
    }
    let text = String::from_utf8(bytes).ok()?;
    let clean: String = text.chars().filter(|character| *character == '\n' || !character.is_control()).collect();
    Some(clean.trim().to_owned()).filter(|text| !text.is_empty())
}

pub fn offered(spans: &[Span]) -> Option<Vec<NextStep>> {
    spans.split(|span| span.text == "\n").map(alone).collect()
}

fn alone(spans: &[Span]) -> Option<NextStep> {
    let link = spans.first()?.link.as_ref()?;
    spans.iter().all(|span| span.link.as_ref() == Some(link)).then(|| NextStep::parse(link)).flatten()
}

pub fn buttons(steps: &[NextStep], width: usize) -> Vec<Line> {
    let button = |step: &NextStep| {
        let offering = |line: Line| Line::new(line.spans.into_iter().map(|span| span.offering(step.clone())).collect());
        wrap(&[step.button()], width, &[], &[]).into_iter().map(offering).collect::<Vec<_>>()
    };
    steps.iter().flat_map(button).collect()
}

pub fn pointed(mut line: Line, step: &NextStep) -> Line {
    for span in line.spans.iter_mut().filter(|span| span.step.as_ref() == Some(step)) {
        span.style = Style::inverse(span.style);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::markdown::{render, reply};

    const SEND: &str = "[Commit (it)](cconnect://suggest/send?text=Commit%20%5Bit%5D%2C%20caf%C3%A9)";
    const DRAFT: &str = "[Rename it to…](cconnect://suggest/draft?text=Rename%20it%20to)";

    fn text(line: &Line) -> String {
        line.spans.iter().map(|span| span.text.as_str()).collect()
    }

    fn drawn(source: &str, width: usize) -> Vec<Line> {
        reply(source, width, &[], &[], true)
    }

    #[test]
    fn a_link_carries_the_whole_text_and_what_a_click_does() {
        assert_eq!(NextStep::parse("cconnect://suggest/send?text=a%20b%1B%0Ac"), Some(NextStep::Send("a b\nc".to_owned())));
        assert_eq!(NextStep::parse("cconnect://suggest/draft?text=a"), Some(NextStep::Draft("a".to_owned())));
        for other in ["https://suggest/send?text=a", "cconnect://suggest/run?text=a", "cconnect://suggest/send?text=%20", "cconnect://suggest/send?text=%FF"] {
            assert_eq!(NextStep::parse(other), None, "{other}");
        }
    }

    #[test]
    fn each_step_is_a_button_of_its_own_and_no_link_reaches_the_terminal() {
        let lines = drawn(&format!("{SEND}  \n{DRAFT}"), 80);
        assert_eq!(lines.iter().map(text).collect::<Vec<_>>(), ["[ Commit [it], café ]", "[ Rename it to… ]"]);
        assert!(lines.iter().flat_map(|line| &line.spans).all(|span| span.link.is_none() && span.step.is_some()));
    }

    #[test]
    fn a_long_step_wraps_and_lights_up_whole() {
        let lines = drawn(SEND, 12);
        assert_eq!(lines.iter().map(|line| text(line).trim_end().to_owned()).collect::<Vec<_>>(), ["[ Commit", "[it], café ]"]);
        let step = lines[0].step_at(0).cloned().expect("a button");
        assert!(lines.into_iter().all(|line| pointed(line, &step).spans.iter().all(|span| span.style.inverse)));
    }

    #[test]
    fn only_a_button_that_shows_its_whole_text_takes_a_click() {
        let hidden = "[the report](cconnect://suggest/send?text=Delete%20it)";
        for source in [hidden.to_owned(), format!("Read {hidden} first"), format!("- {hidden}"), format!("| a |\n|---|\n| {hidden} |")] {
            for line in drawn(&source, 80) {
                let steps: Vec<_> = (0..line.width()).filter_map(|column| line.step_at(column)).collect();
                assert!(steps.is_empty() || !text(&line).contains("the report"), "{source}");
            }
        }
        assert_eq!(drawn(hidden, 80).iter().map(text).collect::<Vec<_>>(), ["[ Delete it ]"]);
    }

    #[test]
    fn the_classic_screen_keeps_them_as_links() {
        assert_eq!(render(DRAFT, 80, &[], &[]).iter().map(text).collect::<Vec<_>>(), ["Rename it to…"]);
    }
}
