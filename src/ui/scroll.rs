use std::env;
use std::time::{Duration, Instant};

const BURST_MS: f64 = 5.0;
const HALF_LIFE_MS: f64 = 150.0;
const WHEEL_IDLE_MS: f64 = 1500.0;
const FLIP_MS: f64 = 200.0;
const WHEEL_CAP: f64 = 15.0;
const WHEEL_BOOST: f64 = 15.0;
const WHEEL_STEP: f64 = 3.0;
const TRACKPAD_GAP_MS: f64 = 40.0;
const TRACKPAD_CAP: f64 = 6.0;
const TRACKPAD_STEP: f64 = 0.3;
const BURST_LIMIT: u32 = 5;
const MULTI_CLICK: Duration = Duration::from_millis(500);

pub struct Wheel {
    time: Option<Instant>,
    mult: f64,
    direction: i8,
    base: f64,
    flip: bool,
    wheel: bool,
    burst: u32,
}

impl Default for Wheel {
    fn default() -> Self {
        let base = if cfg!(windows) || env::var_os("WT_SESSION").is_some() { 3.0 } else { 1.0 };
        Self { time: None, mult: base, direction: 0, base, flip: false, wheel: false, burst: 0 }
    }
}

impl Wheel {
    pub fn step(&mut self, direction: i8) -> usize {
        let now = Instant::now();
        let elapsed = self.time.map_or(f64::INFINITY, |time| now.duration_since(time).as_secs_f64() * 1000.0);
        if self.wheel && elapsed > WHEEL_IDLE_MS {
            self.settle();
        }
        if self.flip {
            self.flip = false;
            if direction != self.direction || elapsed > FLIP_MS {
                self.direction = direction;
                self.time = Some(now);
                self.mult = self.base;
                return self.mult as usize;
            }
            self.wheel = true;
        }
        if direction != self.direction && self.direction != 0 {
            self.flip = true;
            self.time = Some(now);
            return 0;
        }
        self.direction = direction;
        self.time = Some(now);
        if self.wheel {
            if elapsed < BURST_MS {
                self.burst += 1;
                if self.burst < BURST_LIMIT {
                    return 1;
                }
                self.settle();
            } else {
                self.burst = 0;
            }
        }
        if self.wheel {
            let decay = 0.5_f64.powf(elapsed / HALF_LIFE_MS);
            let next = 1.0 + (self.mult - 1.0) * decay + WHEEL_BOOST * decay;
            self.mult = WHEEL_CAP.max(self.base * 2.0).min(next).min(self.mult + WHEEL_STEP);
        } else if elapsed > TRACKPAD_GAP_MS {
            self.mult = self.base;
        } else {
            self.mult = TRACKPAD_CAP.max(self.base * 2.0).min(self.mult + TRACKPAD_STEP);
        }
        self.mult as usize
    }

    fn settle(&mut self) {
        self.wheel = false;
        self.burst = 0;
        self.mult = self.base;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    pub row: usize,
    pub column: usize,
}

#[derive(Clone, Copy)]
pub enum Unit {
    Cell,
    Word(Point, Point),
    Line(usize),
}

#[derive(Clone, Copy)]
pub struct Selection {
    pub anchor: Point,
    pub focus: Option<Point>,
    pub dragging: bool,
    pub unit: Unit,
}

impl Selection {
    pub fn at(anchor: Point) -> Self {
        Self { anchor, focus: None, dragging: true, unit: Unit::Cell }
    }

    pub fn span(low: Point, high: Point, unit: Unit) -> Self {
        Self { anchor: low, focus: Some(high), dragging: true, unit }
    }

    pub fn range(&self) -> Option<(Point, Point)> {
        let focus = self.focus?;
        Some((self.anchor.min(focus), self.anchor.max(focus)))
    }

    pub fn drag(&mut self, point: Point, word: Option<(usize, usize)>, width: usize) {
        match self.unit {
            Unit::Cell => {
                if self.focus.is_some() || point != self.anchor {
                    self.focus = Some(point);
                }
            }
            Unit::Word(low, high) => {
                let (from, to) = word.unwrap_or((point.column, point.column));
                if point < low {
                    self.anchor = high;
                    self.focus = Some(Point { row: point.row, column: from });
                } else {
                    self.anchor = low;
                    self.focus = Some(Point { row: point.row, column: to });
                }
            }
            Unit::Line(row) => {
                let last = width.saturating_sub(1);
                if point.row < row {
                    self.anchor = Point { row, column: last };
                    self.focus = Some(Point { row: point.row, column: 0 });
                } else {
                    self.anchor = Point { row, column: 0 };
                    self.focus = Some(Point { row: point.row, column: last });
                }
            }
        }
    }

    pub fn extend(&mut self, row: isize, column: isize, width: usize, rows: usize) {
        let Some(focus) = self.focus.as_mut() else { return };
        focus.row = focus.row.saturating_add_signed(row).min(rows.saturating_sub(1));
        focus.column = focus.column.saturating_add_signed(column).min(width.saturating_sub(1));
    }
}

#[derive(Default)]
pub struct Clicks {
    time: Option<Instant>,
    column: usize,
    row: usize,
    count: u8,
}

impl Clicks {
    pub fn press(&mut self, column: usize, row: usize) -> u8 {
        let now = Instant::now();
        let near = self.time.is_some_and(|time| now.duration_since(time) < MULTI_CLICK)
            && self.column.abs_diff(column) <= 1
            && self.row.abs_diff(row) <= 1;
        self.count = if near { self.count.saturating_add(1) } else { 1 };
        self.time = Some(now);
        self.column = column;
        self.row = row;
        self.count.min(3)
    }

    pub fn forget(&mut self) {
        self.count = 0;
    }
}
