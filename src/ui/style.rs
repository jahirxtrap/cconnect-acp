use clap::ValueEnum;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Secondary,
    Border,
    Brand,
    Bright,
    Success,
    Error,
    Suggestion,
    Warning,
    UserBackground,
    Faint,
    Function,
    Type,
    Literal,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
}

#[derive(Clone, Copy)]
enum Ansi {
    Black,
    Red,
    Green,
    Yellow,
    Blue,
    Cyan,
    White,
    BrightBlack,
    BrightRed,
    BrightGreen,
    BrightYellow,
    BrightBlue,
    BrightWhite,
}

impl Ansi {
    const fn foreground(self) -> u8 {
        match self {
            Ansi::Black => 30,
            Ansi::Red => 31,
            Ansi::Green => 32,
            Ansi::Yellow => 33,
            Ansi::Blue => 34,
            Ansi::Cyan => 36,
            Ansi::White => 37,
            Ansi::BrightBlack => 90,
            Ansi::BrightRed => 91,
            Ansi::BrightGreen => 92,
            Ansi::BrightYellow => 93,
            Ansi::BrightBlue => 94,
            Ansi::BrightWhite => 97,
        }
    }
}

const BACKGROUND_OFFSET: u8 = 10;

impl Theme {
    fn color(self, role: Role) -> Ansi {
        let (dark, light) = match role {
            Role::Secondary => (Ansi::White, Ansi::BrightBlack),
            Role::Border => (Ansi::White, Ansi::White),
            Role::Brand | Role::Error => (Ansi::BrightRed, Ansi::Red),
            Role::Bright => (Ansi::BrightWhite, Ansi::Black),
            Role::Success => (Ansi::BrightGreen, Ansi::Green),
            Role::Suggestion => (Ansi::BrightBlue, Ansi::Blue),
            Role::Warning => (Ansi::BrightYellow, Ansi::Yellow),
            Role::UserBackground | Role::Faint => (Ansi::BrightBlack, Ansi::White),
            Role::Function => (Ansi::Yellow, Ansi::Yellow),
            Role::Type => (Ansi::Cyan, Ansi::Cyan),
            Role::Literal => (Ansi::Red, Ansi::Red),
        };
        if self == Theme::Dark { dark } else { light }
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
        let colors = [
            self.fg.map(|role| theme.color(role).foreground()),
            self.bg.map(|role| theme.color(role).foreground() + BACKGROUND_OFFSET),
        ];
        let attributes = [(self.bold, 1), (self.dim, 2), (self.italic, 3), (self.underline, 4), (self.inverse, 7), (self.strike, 9)];
        let codes: Vec<String> = colors
            .into_iter()
            .flatten()
            .chain(attributes.into_iter().filter(|(on, _)| *on).map(|(_, code)| code))
            .map(|code| code.to_string())
            .collect();
        (!codes.is_empty()).then(|| format!("\x1b[{}m", codes.join(";")))
    }
}

pub const RESET: &str = "\x1b[0m";

pub const SECONDARY: Style = Style::new().fg(Role::Secondary);
pub const BOLD: Style = Style::new().bold();
pub const WARNING: Style = Style::new().fg(Role::Warning);
pub const BRAND: Style = Style::new().fg(Role::Brand);
pub const ERROR: Style = Style::new().fg(Role::Error);
pub const SUCCESS: Style = Style::new().fg(Role::Success);
