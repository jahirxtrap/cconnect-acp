use std::collections::HashMap;
use std::sync::LazyLock;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Text,
    Inactive,
    Subtle,
    PromptBorder,
    Claude,
    Success,
    Error,
    Warning,
    Suggestion,
    Permission,
    AutoAccept,
    PlanMode,
    UserMessageBackground,
    UserMessageBackgroundHover,
    SelectionBg,
    InverseText,
    Faint,
    Keyword,
    Storage,
    Function,
    Type,
    Literal,
    String,
    Comment,
    Attr,
    Code,
    DiffAddedMarker,
    DiffRemovedMarker,
    DiffAddedLine,
    DiffRemovedLine,
    DiffAddedWord,
    DiffRemovedWord,
    DiffText,
    DiffContext,
    #[serde(rename = "red_FOR_SUBAGENTS_ONLY")]
    Red,
    #[serde(rename = "blue_FOR_SUBAGENTS_ONLY")]
    Blue,
    #[serde(rename = "green_FOR_SUBAGENTS_ONLY")]
    Green,
    #[serde(rename = "yellow_FOR_SUBAGENTS_ONLY")]
    Yellow,
    #[serde(rename = "purple_FOR_SUBAGENTS_ONLY")]
    Purple,
    #[serde(rename = "orange_FOR_SUBAGENTS_ONLY")]
    Orange,
    #[serde(rename = "pink_FOR_SUBAGENTS_ONLY")]
    Pink,
    #[serde(rename = "cyan_FOR_SUBAGENTS_ONLY")]
    Cyan,
}

pub const SESSION_COLORS: [(&str, Role); 8] = [
    ("red", Role::Red),
    ("blue", Role::Blue),
    ("green", Role::Green),
    ("yellow", Role::Yellow),
    ("purple", Role::Purple),
    ("orange", Role::Orange),
    ("pink", Role::Pink),
    ("cyan", Role::Cyan),
];

pub fn session_color(name: &str) -> Option<Role> {
    SESSION_COLORS.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, role)| *role)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    Dark,
    Light,
    DarkDaltonized,
    LightDaltonized,
    DarkAnsi,
    LightAnsi,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(try_from = "String")]
enum Color {
    Rgb(u8, u8, u8),
    Ansi(u8),
}

const ANSI: [&str; 16] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white", "blackBright", "redBright", "greenBright",
    "yellowBright", "blueBright", "magentaBright", "cyanBright", "whiteBright",
];
const BACKGROUND_OFFSET: u8 = 10;

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if let Some(name) = value.strip_prefix("ansi:") {
            let index = ANSI.iter().position(|known| *known == name).ok_or_else(|| format!("unknown color {value}"))? as u8;
            return Ok(Color::Ansi(if index < 8 { 30 + index } else { 82 + index }));
        }
        let channels: Vec<u8> = value
            .strip_prefix("rgb(")
            .and_then(|rest| rest.strip_suffix(')'))
            .map(|inner| inner.split(',').filter_map(|part| part.trim().parse().ok()).collect())
            .unwrap_or_default();
        match channels[..] {
            [red, green, blue] => Ok(Color::Rgb(red, green, blue)),
            _ => Err(format!("unknown color {value}")),
        }
    }
}

impl Color {
    fn code(self, background: bool) -> String {
        match self {
            Color::Rgb(red, green, blue) => format!("{};2;{red};{green};{blue}", if background { 48 } else { 38 }),
            Color::Ansi(code) => (code + if background { BACKGROUND_OFFSET } else { 0 }).to_string(),
        }
    }
}

static THEMES: LazyLock<HashMap<Theme, HashMap<Role, Option<Color>>>> =
    LazyLock::new(|| serde_json::from_str(include_str!("themes.json")).expect("themes.json matches the roles"));

impl Theme {
    pub const ALL: [Theme; 6] =
        [Theme::Dark, Theme::Light, Theme::DarkDaltonized, Theme::LightDaltonized, Theme::DarkAnsi, Theme::LightAnsi];

    pub const fn label(self) -> &'static str {
        match self {
            Theme::Dark => "Dark mode",
            Theme::Light => "Light mode",
            Theme::DarkDaltonized => "Dark mode (colorblind-friendly)",
            Theme::LightDaltonized => "Light mode (colorblind-friendly)",
            Theme::DarkAnsi => "Dark mode (ANSI colors only)",
            Theme::LightAnsi => "Light mode (ANSI colors only)",
        }
    }

    fn code(self, role: Role, background: bool) -> Option<String> {
        THEMES.get(&self).and_then(|colors| colors.get(&role)).copied().flatten().map(|color| color.code(background))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Style {
    pub fg: Option<Role>,
    pub bg: Option<Role>,
    pub bold: bool,
    pub italic: bool,
    pub dim: bool,
    pub strike: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Style {
    pub const fn new() -> Self {
        Self { fg: None, bg: None, bold: false, italic: false, dim: false, strike: false, underline: false, inverse: false }
    }

    pub const fn fg(mut self, role: Role) -> Self {
        self.fg = Some(role);
        self
    }

    pub const fn bg(mut self, role: Role) -> Self {
        self.bg = Some(role);
        self
    }

    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub const fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    pub const fn dim(mut self) -> Self {
        self.dim = true;
        self
    }

    pub const fn strike(mut self) -> Self {
        self.strike = true;
        self
    }

    pub const fn underline(mut self) -> Self {
        self.underline = true;
        self
    }

    pub const fn inverse(mut self) -> Self {
        self.inverse = true;
        self
    }

    pub fn sgr(self, theme: Theme) -> Option<String> {
        let colors = [self.fg.and_then(|role| theme.code(role, false)), self.bg.and_then(|role| theme.code(role, true))];
        let attributes = [(self.bold, 1), (self.dim, 2), (self.italic, 3), (self.underline, 4), (self.inverse, 7), (self.strike, 9)];
        let codes: Vec<String> = colors
            .into_iter()
            .flatten()
            .chain(attributes.into_iter().filter(|(on, _)| *on).map(|(_, code)| code.to_string()))
            .collect();
        (!codes.is_empty()).then(|| format!("\x1b[{}m", codes.join(";")))
    }
}

pub const RESET: &str = "\x1b[0m";

pub const SECONDARY: Style = Style::new().fg(Role::Inactive);
pub const BOLD: Style = Style::new().bold();
pub const WARNING: Style = Style::new().fg(Role::Warning);
pub const BRAND: Style = Style::new().fg(Role::Claude);
pub const ERROR: Style = Style::new().fg(Role::Error);
pub const SUCCESS: Style = Style::new().fg(Role::Success);
