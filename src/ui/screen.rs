use std::io::{BufWriter, Stdout, Write, stdout};

use anyhow::Result;
use crossterm::cursor::{Hide, MoveTo, MoveToColumn, MoveToNextLine, MoveUp, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::style::Print;
use crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode, size,
    supports_keyboard_enhancement,
};
use crossterm::{execute, queue};
use unicode_width::UnicodeWidthChar;

use super::style::{RESET, Style, Theme};
use super::text::Line;

pub struct Screen {
    out: BufWriter<Stdout>,
    pub theme: Theme,
    pub fullscreen: bool,
    pub width: usize,
    pub height: usize,
    drawn: Vec<Line>,
    enhanced: bool,
}

impl Screen {
    pub fn enter(theme: Theme, fullscreen: bool) -> Result<Self> {
        enable_raw_mode()?;
        let mut out = BufWriter::with_capacity(1 << 16, stdout());
        let enhanced = supports_keyboard_enhancement().unwrap_or(false);
        if enhanced {
            queue!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES))?;
        }
        queue!(out, Hide, EnableBracketedPaste)?;
        if fullscreen {
            queue!(out, EnterAlternateScreen, EnableMouseCapture, Clear(ClearType::All))?;
        }
        out.flush()?;
        let (width, height) = size()?;
        Ok(Self { out, theme, fullscreen, width: width as usize, height: height as usize, drawn: Vec::new(), enhanced })
    }

    pub fn leave(&mut self) -> Result<()> {
        if self.fullscreen {
            queue!(self.out, DisableMouseCapture, LeaveAlternateScreen)?;
        } else {
            self.classic(&[], &[])?;
        }
        if self.enhanced {
            queue!(self.out, PopKeyboardEnhancementFlags)?;
        }
        execute!(self.out, DisableBracketedPaste, Show)?;
        disable_raw_mode()?;
        Ok(())
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.width = width as usize;
        self.height = height as usize;
    }

    pub fn reset(&mut self) -> Result<()> {
        self.drawn.clear();
        queue!(self.out, Clear(ClearType::All), Clear(ClearType::Purge), MoveTo(0, 0))?;
        Ok(())
    }

    pub fn classic(&mut self, statics: &[Line], live: &[Line]) -> Result<()> {
        let live = &live[live.len().saturating_sub(self.height)..];
        let old = self.drawn.len();
        queue!(self.out, MoveToColumn(0))?;
        if old > 1 {
            queue!(self.out, MoveUp((old - 1) as u16))?;
        }
        let mut row = 0;
        for line in statics {
            self.advance(row, old)?;
            self.write(line)?;
            row += 1;
        }
        for (index, line) in live.iter().enumerate() {
            self.advance(row, old)?;
            if !statics.is_empty() || self.drawn.get(index) != Some(line) {
                queue!(self.out, MoveToColumn(0))?;
                self.write(line)?;
            }
            row += 1;
        }
        if row < old {
            queue!(self.out, MoveToNextLine(1), Clear(ClearType::FromCursorDown), MoveUp(1))?;
        }
        self.drawn = live.to_vec();
        self.out.flush()?;
        Ok(())
    }

    pub fn full(&mut self, frame: &[Line]) -> Result<()> {
        for (row, line) in frame.iter().enumerate().take(self.height) {
            if self.drawn.get(row) != Some(line) {
                queue!(self.out, MoveTo(0, row as u16))?;
                self.write(line)?;
            }
        }
        for row in frame.len()..self.drawn.len().min(self.height) {
            queue!(self.out, MoveTo(0, row as u16), Clear(ClearType::CurrentLine))?;
        }
        self.drawn = frame.to_vec();
        self.out.flush()?;
        Ok(())
    }

    fn advance(&mut self, row: usize, old: usize) -> Result<()> {
        if row == 0 {
            return Ok(());
        }
        if row < old {
            queue!(self.out, MoveToNextLine(1))?;
        } else {
            queue!(self.out, Print("\r\n"))?;
        }
        Ok(())
    }

    fn write(&mut self, line: &Line) -> Result<()> {
        let (text, used) = paint(line, Some(self.theme), self.width);
        queue!(self.out, Print(text))?;
        if used < self.width && line.fill.is_none() {
            queue!(self.out, Clear(ClearType::UntilNewLine))?;
        }
        Ok(())
    }
}

pub fn paint(line: &Line, theme: Option<Theme>, width: usize) -> (String, usize) {
    let mut used = 0;
    let mut text = String::new();
    let sgr = |style: Style| theme.and_then(|theme| style.sgr(theme));
    for span in &line.spans {
        let codes = sgr(span.style);
        text.extend(codes.as_deref());
        for character in span.text.chars().filter(|character| !character.is_control()) {
            let size = character.width().unwrap_or(0);
            if used + size > width {
                break;
            }
            used += size;
            text.push(character);
        }
        if codes.is_some() {
            text.push_str(RESET);
        }
    }
    if let Some(codes) = line.fill.filter(|_| used < width).and_then(|fill| sgr(Style::new().bg(fill))) {
        text.push_str(&codes);
        text.push_str(&" ".repeat(width - used));
        text.push_str(RESET);
        used = width;
    }
    (text, used)
}
