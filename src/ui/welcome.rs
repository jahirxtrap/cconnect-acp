use super::style::{BOLD, Role, SECONDARY, Style};
use super::text::{Line, Span, truncate};
use crate::acp::{CLIENT_VERSION, PRODUCT};

const MARK: Style = Style::new().fg(Role::Bright);
const RING: Style = Style::new().fg(Role::Faint);
const GAP: &str = "  ";
const LOGO_WIDTH: usize = 9;

const LOGO: [&[(&str, Style)]; 3] = [
    &[(" ▗▟▀▀▀▙", MARK), ("▖", RING), (" ", MARK)],
    &[(" █▌❯▂ ", MARK), ("▐█", RING), (" ", MARK)],
    &[(" ▝▜▄▄▄▛", MARK), ("▘", RING), (" ", MARK)],
];

pub fn header(agent: &str, cwd: &str, width: usize) -> Vec<Line> {
    let room = width.saturating_sub(LOGO_WIDTH + GAP.len());
    let texts: [Vec<Span>; 3] = [
        vec![Span::new(PRODUCT, BOLD), Span::new(format!(" v{CLIENT_VERSION}"), SECONDARY)],
        vec![Span::new(truncate(agent, room), SECONDARY)],
        vec![Span::new(truncate(cwd, room), SECONDARY)],
    ];
    LOGO.iter()
        .zip(texts)
        .map(|(logo, text)| {
            let mut spans: Vec<Span> = logo.iter().map(|(piece, style)| Span::new(*piece, *style)).collect();
            spans.push(Span::plain(GAP));
            spans.extend(text);
            Line::new(spans)
        })
        .collect()
}
