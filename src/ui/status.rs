use unicode_width::UnicodeWidthStr;

use super::style::{BRAND, Role, SECONDARY, SUCCESS, Style};
use super::text::{Line, Span, truncate};

#[cfg(target_os = "macos")]
const GLYPHS: [&str; 6] = ["·", "✢", "✳", "✶", "✻", "✽"];
#[cfg(not(target_os = "macos"))]
const GLYPHS: [&str; 6] = ["·", "✢", "*", "✶", "✻", "✽"];
const RIGHT_MARGIN: usize = 2;

pub const VERBS: [&str; 187] = [
    "Accomplishing", "Actioning", "Actualizing", "Architecting", "Baking", "Beaming", "Beboppin'", "Befuddling",
    "Billowing", "Blanching", "Bloviating", "Boogieing", "Boondoggling", "Booping", "Bootstrapping", "Brewing",
    "Bunning", "Burrowing", "Calculating", "Canoodling", "Caramelizing", "Cascading", "Catapulting", "Cerebrating",
    "Channeling", "Channelling", "Choreographing", "Churning", "Clauding", "Coalescing", "Cogitating",
    "Combobulating", "Composing", "Computing", "Concocting", "Considering", "Contemplating", "Cooking", "Crafting",
    "Creating", "Crunching", "Crystallizing", "Cultivating", "Deciphering", "Deliberating", "Determining",
    "Dilly-dallying", "Discombobulating", "Doing", "Doodling", "Drizzling", "Ebbing", "Effecting", "Elucidating",
    "Embellishing", "Enchanting", "Envisioning", "Evaporating", "Fermenting", "Fiddle-faddling", "Finagling",
    "Flambéing", "Flibbertigibbeting", "Flowing", "Flummoxing", "Fluttering", "Forging", "Forming", "Frolicking",
    "Frosting", "Gallivanting", "Galloping", "Garnishing", "Generating", "Gesticulating", "Germinating",
    "Gitifying", "Grooving", "Gusting", "Harmonizing", "Hashing", "Hatching", "Herding", "Honking",
    "Hullaballooing", "Hyperspacing", "Ideating", "Imagining", "Improvising", "Incubating", "Inferring", "Infusing",
    "Ionizing", "Jitterbugging", "Julienning", "Kneading", "Leavening", "Levitating", "Lollygagging", "Manifesting",
    "Marinating", "Meandering", "Metamorphosing", "Misting", "Moonwalking", "Moseying", "Mulling", "Mustering",
    "Musing", "Nebulizing", "Nesting", "Newspapering", "Noodling", "Nucleating", "Orbiting", "Orchestrating",
    "Osmosing", "Perambulating", "Percolating", "Perusing", "Philosophising", "Photosynthesizing", "Pollinating",
    "Pondering", "Pontificating", "Pouncing", "Precipitating", "Prestidigitating", "Processing", "Proofing",
    "Propagating", "Puttering", "Puzzling", "Quantumizing", "Razzle-dazzling", "Razzmatazzing", "Recombobulating",
    "Reticulating", "Roosting", "Ruminating", "Sautéing", "Scampering", "Schlepping", "Scurrying", "Seasoning",
    "Shenaniganing", "Shimmying", "Simmering", "Skedaddling", "Sketching", "Slithering", "Smooshing",
    "Sock-hopping", "Spelunking", "Spinning", "Sprouting", "Stewing", "Sublimating", "Swirling", "Swooping",
    "Symbioting", "Synthesizing", "Tempering", "Thinking", "Thundering", "Tinkering", "Tomfoolering",
    "Topsy-turvying", "Transfiguring", "Transmuting", "Twisting", "Undulating", "Unfurling", "Unravelling", "Vibing",
    "Waddling", "Wandering", "Warping", "Whatchamacalliting", "Whirlpooling", "Whirring", "Whisking", "Wibbling",
    "Working", "Wrangling", "Zesting", "Zigzagging",
];

pub const DONE: [&str; 8] = ["Baked", "Brewed", "Churned", "Cogitated", "Cooked", "Crunched", "Sautéed", "Worked"];

pub struct Mode<'a> {
    pub id: &'a str,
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
    pub copy_hint: bool,
}

pub fn notice(spans: Vec<Span>, width: usize) -> Line {
    let used: usize = spans.iter().map(Span::width).sum();
    let mut line = vec![Span::plain(" ".repeat(width.saturating_sub(used + RIGHT_MARGIN)))];
    line.extend(spans);
    Line::new(line)
}

impl Status<'_> {
    pub fn effort(&self, width: usize) -> Option<Line> {
        Some(notice(self.effort_spans()?, width))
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
        match self.mode.as_ref().filter(|mode| !mode.default) {
            Some(mode) => {
                let (symbol, role, label) = mode_look(mode);
                second.push(Span::new(format!("{symbol} {label}"), Style::new().fg(role)));
                if mode.cycles {
                    second.push(Span::new(" (shift+tab to cycle)", SECONDARY));
                }
            }
            None if !self.busy => second.push(Span::new("? for shortcuts", SECONDARY)),
            None => {}
        }
        let hints = [self.busy.then_some("esc to interrupt"), self.copy_hint.then_some("ctrl+c to copy")];
        for hint in hints.into_iter().flatten() {
            let lead = if second.len() > 1 { " · " } else { "" };
            second.push(Span::new(format!("{lead}{hint}"), SECONDARY));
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

fn mode_look(mode: &Mode) -> (&'static str, Role, String) {
    let id: String = mode.id.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
    match id.as_str() {
        "plan" => ("⏸", Role::PlanMode, "plan mode on".to_owned()),
        "acceptedits" => ("⏵⏵", Role::AutoAccept, "accept edits on".to_owned()),
        "bypasspermissions" => ("⏵⏵", Role::Error, "bypass permissions on".to_owned()),
        "dontask" => ("⏵⏵", Role::Error, "don't ask on".to_owned()),
        "auto" => ("⏵⏵", Role::Warning, "auto mode on".to_owned()),
        _ => {
            let name = mode.name.to_lowercase();
            ("⏵⏵", Role::Warning, if name.contains(' ') { format!("{name} on") } else { format!("{name} mode on") })
        }
    }
}

pub fn spinner(frame: usize, verb: &str) -> Line {
    let cycle = GLYPHS.len() * 2 - 2;
    let step = frame % cycle;
    let glyph = GLYPHS[if step < GLYPHS.len() { step } else { cycle - step }];
    Line::new(vec![Span::new(format!("{glyph} {verb}…"), BRAND)])
}
