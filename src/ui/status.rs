use unicode_width::UnicodeWidthStr;

use super::style::{BRAND, SECONDARY, SUCCESS, WARNING};
use super::text::{Line, Span, truncate};

const GLYPHS: [&str; 6] = ["·", "✢", "✳", "✶", "✻", "✽"];
const RIGHT_MARGIN: usize = 2;

pub const VERBS: [(&str, &str); 12] = [
    ("Brewing", "Brewed"),
    ("Churning", "Churned"),
    ("Cooking", "Cooked"),
    ("Crafting", "Crafted"),
    ("Crunching", "Crunched"),
    ("Forging", "Forged"),
    ("Mulling", "Mulled"),
    ("Pondering", "Pondered"),
    ("Simmering", "Simmered"),
    ("Tinkering", "Tinkered"),
    ("Weaving", "Wove"),
    ("Working", "Worked"),
];

pub struct Mode<'a> {
    pub name: &'a str,
    pub default: bool,
    pub cycles: bool,
}

pub struct Status<'a> {
    pub cwd: &'a str,
    pub model: Option<&'a str>,
    pub context: Option<u64>,
    pub effort: Option<(String, usize, usize)>,
    pub mode: Option<Mode<'a>>,
    pub busy: bool,
    pub updated: Option<&'a str>,
}

impl Status<'_> {
    pub fn effort(&self, width: usize) -> Option<Line> {
        let spans = self.effort_spans()?;
        let used: usize = spans.iter().map(Span::width).sum();
        let mut line = vec![Span::plain(" ".repeat(width.saturating_sub(used + RIGHT_MARGIN)))];
        line.extend(spans);
        Some(Line::new(line))
    }

    fn effort_spans(&self) -> Option<Vec<Span>> {
        let (value, index, count) = self.effort.as_ref()?;
        let glyph = match *index {
            0 => "○",
            index if index + 1 == *count => "●",
            _ => "◐",
        };
        Some(vec![Span::new(format!("{glyph} {} · /effort", value.to_lowercase()), SECONDARY)])
    }

    pub fn lines(&self, width: usize, fullscreen: bool) -> Vec<Line> {
        let model = self.model.map(|model| format!(" | {model}")).unwrap_or_default();
        let context = self.context.map(|context| format!(" ctx:{context}%")).unwrap_or_default();
        let left = format!("  {}{model}{context}", self.cwd);
        let mut first = vec![Span::new(left.clone(), SECONDARY)];
        if let Some(effort) = self.effort_spans().filter(|_| !fullscreen) {
            let used = left.width() + effort.iter().map(Span::width).sum::<usize>();
            if used + RIGHT_MARGIN < width {
                first.push(Span::plain(" ".repeat(width - used - RIGHT_MARGIN)));
                first.extend(effort);
            }
        }
        if left.width() > width {
            first = vec![Span::new(truncate(&left, width), SECONDARY)];
        }
        let mut second = vec![Span::plain("  ")];
        match &self.mode {
            Some(mode) if mode.default => second.push(Span::new(format!("⏸ {} on", mode_phrase(mode.name)), SECONDARY)),
            Some(mode) => {
                second.push(Span::new(format!("⏵⏵ {} on", mode_phrase(mode.name)), WARNING));
                if mode.cycles {
                    second.push(Span::new(" (shift+tab to cycle)", SECONDARY));
                }
            }
            None => {}
        }
        if self.busy {
            let lead = if second.len() > 1 { " · " } else { "" };
            second.push(Span::new(format!("{lead}esc to interrupt"), SECONDARY));
        }
        if let Some(version) = self.updated {
            let notice = format!("✓ Updated to {version} · restart to apply");
            let used: usize = second.iter().map(Span::width).sum();
            if used + notice.width() + RIGHT_MARGIN < width {
                second.push(Span::plain(" ".repeat(width - used - notice.width() - RIGHT_MARGIN)));
                second.push(Span::new(notice, SUCCESS));
            }
        }
        vec![Line::new(first), Line::new(second)]
    }
}

fn mode_phrase(name: &str) -> String {
    let name = name.to_lowercase();
    if name.contains(' ') { name } else { format!("{name} mode") }
}

pub fn spinner(frame: usize, verb: &str) -> Line {
    let cycle = GLYPHS.len() * 2 - 2;
    let step = frame % cycle;
    let glyph = GLYPHS[if step < GLYPHS.len() { step } else { cycle - step }];
    Line::new(vec![Span::new(format!("{glyph} {verb}…"), BRAND)])
}
