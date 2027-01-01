//! What a terminal shows. Programs that draw on all of it, or ask for a password, need one.
//!
//! This keeps the text, and where it is. Colors, and sequences that nobody needs to read a
//! screen, are left out. What goes out at the top stays, as in any window with a terminal.

use std::collections::VecDeque;
use std::mem;

use unicode_width::UnicodeWidthChar as _;

use crate::Shown;

/// So many bytes of the lines above the screen are kept, from their end (CLI-01).
const KEPT: usize = 8 * 1024 * 1024;
/// No sequence needs more numbers, or a longer text.
const NUMBERS: usize = 32;
const LONGEST_TEXT: usize = 4096;
/// Marks that change the letter before them. More of them are a game.
const MARKS: usize = 8;

/// A place on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Cell {
    Empty,
    Letter(char),
    /// A letter with marks.
    Marked(String),
    /// The right half of a wide letter.
    Half,
}

#[derive(Debug, Clone)]
struct Line {
    cells: Vec<Cell>,
    /// It goes on in the next one, because the screen wasn't wide enough.
    goes_on: bool,
    /// How much had come when it was last changed.
    changed: u64,
}

impl Line {
    fn empty(columns: usize, now: u64) -> Self {
        Self {
            cells: vec![Cell::Empty; columns],
            goes_on: false,
            changed: now,
        }
    }

    fn write(&self, out: &mut String) {
        // Nobody sees spaces at the end of a line.
        let is_seen = |cell: &Cell| !matches!(cell, Cell::Empty | Cell::Letter(' '));
        let last = self.cells.iter().rposition(is_seen);
        let used = if self.goes_on {
            self.cells.len()
        } else {
            last.map_or(0, |last| last + 1)
        };
        for cell in &self.cells[..used] {
            match cell {
                Cell::Empty => out.push(' '),
                Cell::Letter(letter) => out.push(*letter),
                Cell::Marked(letter) => out.push_str(letter),
                Cell::Half => {}
            }
        }
    }

    /// Put empty places here. Half of a wide letter says nothing, so the other half goes too.
    fn clear(&mut self, from: usize, to: usize, now: u64) {
        let to = to.min(self.cells.len());
        if from >= to {
            return;
        }
        if self.cells[from] == Cell::Half {
            self.cells[from - 1] = Cell::Empty;
        }
        if self.cells.get(to) == Some(&Cell::Half) {
            self.cells[to] = Cell::Empty;
        }
        self.cells[from..to].fill(Cell::Empty);
        self.changed = now;
    }
}

/// Where the next letter goes, and how.
#[derive(Debug, Clone, Copy, Default)]
struct Cursor {
    row: usize,
    column: usize,
    /// The line is full. The next letter begins a new one, and nothing else does.
    is_over: bool,
    /// The letters are those for drawing lines (0 to 3: in which of the sets).
    draws: [bool; 2],
    set: usize,
    /// Rows count from the top of the part that scrolls.
    from_top: bool,
    /// What is written isn't shown.
    is_hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum State {
    #[default]
    Text,
    Escape,
    /// After `ESC (` and others like it. The number says which set is meant, if any.
    Set(Option<usize>),
    Sequence,
    /// A text for the window, such as its title.
    Window,
    /// One that nobody needs.
    Other,
}

/// A terminal that somebody looks at.
#[derive(Debug)]
pub(super) struct Screen {
    columns: usize,
    rows: usize,
    lines: VecDeque<Line>,
    /// What went out at the top, and how many bytes that is.
    above: VecDeque<(String, bool, u64)>,
    above_size: usize,
    dropped: u64,
    cursor: Cursor,
    saved: Cursor,
    /// The first and the last row of the part that scrolls.
    region: (usize, usize),
    tabs: Vec<bool>,
    wraps: bool,
    inserts: bool,
    /// The lines and the cursor of the usual screen, while a program has one of its own.
    usual: Option<(VecDeque<Line>, Cursor)>,
    /// The arrow keys say something else, because a program asked for that.
    keys_for_programs: bool,
    title: String,
    /// What a program gets for its questions to the terminal.
    answers: Vec<u8>,
    /// How many bytes have come.
    total: u64,
    /// The last letter that was written.
    last: Option<char>,
    state: State,
    /// The beginning of a letter that isn't complete.
    part: Vec<u8>,
    mark: Option<char>,
    numbers: Vec<Option<u16>>,
    text: String,
    /// The text of a window ends with `ESC \`, and the first of them has come.
    may_end: bool,
}

impl Screen {
    pub(super) fn new(columns: u16, rows: u16) -> Self {
        let (columns, rows) = (usize::from(columns.max(2)), usize::from(rows.max(1)));
        Self {
            columns,
            rows,
            lines: (0..rows).map(|_| Line::empty(columns, 0)).collect(),
            above: VecDeque::new(),
            above_size: 0,
            dropped: 0,
            cursor: Cursor::default(),
            saved: Cursor::default(),
            region: (0, rows - 1),
            tabs: (0..columns).map(|column| column % 8 == 0).collect(),
            wraps: true,
            inserts: false,
            usual: None,
            keys_for_programs: false,
            title: String::new(),
            answers: Vec::new(),
            total: 0,
            last: None,
            state: State::Text,
            part: Vec::new(),
            mark: None,
            numbers: Vec::new(),
            text: String::new(),
            may_end: false,
        }
    }

    /// How much has come so far.
    pub(super) fn total(&self) -> u64 {
        self.total
    }

    pub(super) fn title(&self) -> &str {
        &self.title
    }

    /// Whether a program wants to get other codes for the arrow keys.
    pub(super) fn keys_for_programs(&self) -> bool {
        self.keys_for_programs
    }

    /// What the terminal answers to the program.
    pub(super) fn take_answers(&mut self) -> Vec<u8> {
        mem::take(&mut self.answers)
    }

    /// What can be read: all that was written, or only the screen of a program that has one of
    /// its own. And how many bytes are missing before it. Otherwise only the lines that were
    /// written since so much had come. Of a line that was changed, that is all of it.
    pub(super) fn since(&self, place: u64) -> (String, u64) {
        let mut text = String::new();
        self.each_line(|changed, write| {
            if place == 0 || changed > place {
                write(&mut text);
            }
        });
        text.truncate(text.trim_end().len());
        let has_all = self.usual.is_some() || place > 0;
        (text, if has_all { 0 } else { self.dropped })
    }

    /// Whether a text can be read, and some of its lines were written since so much had come. The
    /// others can have been there before.
    pub(super) fn has_new(&self, wanted: &str, place: u64) -> bool {
        let mut text = String::new();
        let mut lines = Vec::new();
        self.each_line(|changed, write| {
            write(&mut text);
            lines.push((text.len(), changed));
        });
        let found = text.match_indices(wanted);
        // A text can be in it more than once, and the first one can be the old one.
        found.into_iter().any(|(start, _)| {
            let end = start + wanted.len().max(1);
            let first = lines.partition_point(|(line_end, _)| *line_end <= start);
            let last = lines.partition_point(|(line_end, _)| *line_end < end);
            let all = lines.get(first..=last).unwrap_or(&lines[first..]);
            all.iter().any(|(_, changed)| *changed > place)
        })
    }

    /// Go through all that can be read, line by line: how much had come when it was last changed,
    /// and something that writes it down.
    fn each_line(&self, mut take: impl FnMut(u64, &dyn Fn(&mut String))) {
        let has_own = self.usual.is_some();
        for (line, goes_on, changed) in self.above.iter().filter(|_| !has_own) {
            take(*changed, &|text| {
                text.push_str(line);
                text.push_str(if *goes_on { "" } else { "\n" });
            });
        }
        for line in &self.lines {
            take(line.changed, &|text| {
                line.write(text);
                text.push_str(if line.goes_on { "" } else { "\n" });
            });
        }
    }

    /// What somebody sees now.
    pub(super) fn shown(&self) -> Shown {
        let mut text = String::new();
        let mut last = 0;
        for (row, line) in self.lines.iter().enumerate() {
            let before = text.len();
            line.write(&mut text);
            if !text[before..].trim().is_empty() {
                last = row;
            }
            text.push('\n');
        }
        text.truncate(text.trim_end().len());
        Shown {
            text,
            // Nothing is written below the line of a shell.
            is_drawn: self.usual.is_some() || self.cursor.row < last,
        }
    }

    /// Something has come from the program.
    pub(super) fn add(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.total += 1;
            self.byte(*byte);
        }
    }

    fn byte(&mut self, byte: u8) {
        if byte < 0x80 {
            if !mem::take(&mut self.part).is_empty() {
                self.letter(char::REPLACEMENT_CHARACTER);
            }
            self.letter(char::from(byte));
            return;
        }
        self.part.push(byte);
        match str::from_utf8(&self.part) {
            Ok(text) => {
                let letter = text.chars().next();
                self.part.clear();
                if let Some(letter) = letter {
                    self.letter(letter);
                }
            }
            // The rest is still to come.
            Err(error) if error.error_len().is_none() => {}
            Err(_) => {
                let begins = byte >= 0xC0 && self.part.len() > 1;
                self.part.clear();
                self.letter(char::REPLACEMENT_CHARACTER);
                if begins {
                    self.byte(byte);
                }
            }
        }
    }

    fn letter(&mut self, letter: char) {
        match (self.state, letter) {
            // These two end whatever has begun.
            (_, '\x18' | '\x1a') => self.state = State::Text,
            (State::Window | State::Other, _) => self.in_text(letter),
            (_, '\x1b') => {
                self.state = State::Escape;
                self.mark = None;
                self.numbers.clear();
            }
            // These count inside of a sequence too.
            (_, '\0'..='\x1f') => self.control(letter),
            (_, '\x7f'..='\u{9f}') => {}
            (State::Text, _) => self.write(letter),
            (State::Escape, _) => self.escape(letter),
            (State::Set(set), _) => {
                if let Some(draws) = set.and_then(|set| self.cursor.draws.get_mut(set)) {
                    *draws = letter == '0';
                }
                self.state = State::Text;
            }
            (State::Sequence, _) => self.in_sequence(letter),
        }
    }

    fn in_text(&mut self, letter: char) {
        let ends = letter == '\x07' || (self.may_end && letter == '\\');
        if ends || self.may_end {
            if let Some((number, title)) = self.text.split_once(';')
                && self.state == State::Window
                && ends
                && matches!(number, "0" | "2")
            {
                self.title = title.to_owned();
            }
            self.text.clear();
            self.may_end = false;
            self.state = State::Text;
            if !ends {
                // Another sequence has begun.
                self.state = State::Escape;
                self.letter(letter);
            }
        } else if letter == '\x1b' {
            self.may_end = true;
        } else if self.text.len() < LONGEST_TEXT && !letter.is_control() {
            self.text.push(letter);
        }
    }

    fn control(&mut self, letter: char) {
        match letter {
            '\x08' => {
                self.cursor.column = self.cursor.column.saturating_sub(1);
                self.cursor.is_over = false;
            }
            '\t' => {
                let rest = (self.cursor.column + 1)..self.columns;
                let next = rest.into_iter().find(|column| self.tabs[*column]);
                self.cursor.column = next.unwrap_or(self.columns - 1);
            }
            '\n' | '\x0b' | '\x0c' => self.down(),
            '\r' => {
                self.cursor.column = 0;
                self.cursor.is_over = false;
            }
            '\x0e' => self.cursor.set = 1,
            '\x0f' => self.cursor.set = 0,
            _ => {}
        }
    }

    fn escape(&mut self, letter: char) {
        self.state = State::Text;
        match letter {
            '[' => self.state = State::Sequence,
            ']' => self.state = State::Window,
            'P' | 'X' | '^' | '_' => self.state = State::Other,
            '(' => self.state = State::Set(Some(0)),
            ')' => self.state = State::Set(Some(1)),
            '*' | '+' | '-' | '.' | '/' | '#' | '%' | ' ' => self.state = State::Set(None),
            '7' => self.saved = self.cursor,
            '8' => self.cursor = self.saved,
            'D' => self.down(),
            'E' => {
                self.cursor.column = 0;
                self.down();
            }
            'M' => self.up(),
            'H' => self.tabs[self.cursor.column] = true,
            'c' => self.reset(),
            _ => {}
        }
    }

    fn in_sequence(&mut self, letter: char) {
        match letter {
            '0'..='9' => {
                if self.numbers.is_empty() {
                    self.numbers.push(None);
                }
                let digit = letter
                    .to_digit(10)
                    .and_then(|digit| u16::try_from(digit).ok());
                if let (Some(number), Some(digit)) = (self.numbers.last_mut(), digit) {
                    let before = number.unwrap_or_default();
                    *number = Some(before.saturating_mul(10).saturating_add(digit));
                }
            }
            ';' | ':' => {
                if self.numbers.is_empty() {
                    self.numbers.push(None);
                }
                if self.numbers.len() < NUMBERS {
                    self.numbers.push(None);
                }
            }
            '<'..='?' | ' '..='/' => self.mark = Some(letter),
            _ => {
                self.state = State::Text;
                match self.mark {
                    None => self.sequence(letter),
                    Some('?') => self.private(letter),
                    Some(_) => {}
                }
            }
        }
    }

    /// A number of a sequence. Nothing and 0 both mean what is usual.
    fn number(&self, place: usize, usual: usize) -> usize {
        let number = self.numbers.get(place).copied().flatten();
        number
            .filter(|number| *number > 0)
            .map_or(usual, usize::from)
    }

    fn sequence(&mut self, letter: char) {
        let count = self.number(0, 1);
        let (row, column) = (self.cursor.row, self.cursor.column);
        let (top, bottom) = self.region;
        // The cursor stays inside of the part that scrolls, if it is there.
        let highest = if row >= top { top } else { 0 };
        let lowest = if row <= bottom { bottom } else { self.rows - 1 };
        match letter {
            'A' => self.go(row.saturating_sub(count).max(highest), column),
            'B' | 'e' => self.go((row + count).min(lowest), column),
            'C' | 'a' => self.go(row, column + count),
            'D' => self.go(row, column.saturating_sub(count)),
            'E' => self.go((row + count).min(lowest), 0),
            'F' => self.go(row.saturating_sub(count).max(highest), 0),
            'G' | '`' => self.go(row, count - 1),
            'd' => self.go_from_top(count - 1, column),
            'H' | 'f' => self.go_from_top(count - 1, self.number(1, 1) - 1),
            'I' => (0..count.min(self.columns)).for_each(|_| self.control('\t')),
            'Z' => {
                for _ in 0..count.min(self.columns) {
                    let before = (0..self.cursor.column).rev();
                    let tab = before.into_iter().find(|column| self.tabs[*column]);
                    self.go(row, tab.unwrap_or(0));
                }
            }
            'J' => self.erase_screen(self.number(0, 0)),
            'K' => {
                let (from, to) = match self.number(0, 0) {
                    0 => (column, self.columns),
                    1 => (0, column + 1),
                    _ => (0, self.columns),
                };
                let now = self.total;
                let line = &mut self.lines[row];
                line.clear(from, to, now);
                line.goes_on &= to < self.columns;
                self.cursor.is_over = false;
            }
            'X' => {
                let now = self.total;
                self.lines[row].clear(column, column + count, now);
                self.cursor.is_over = false;
            }
            '@' => self.shift(count, true),
            'P' => self.shift(count, false),
            'L' if (top..=bottom).contains(&row) => self.scroll(row, bottom, count, false),
            'M' if (top..=bottom).contains(&row) => self.scroll(row, bottom, count, true),
            'S' => self.scroll(top, bottom, count, true),
            'T' if self.numbers.len() < 2 => self.scroll(top, bottom, count, false),
            'b' => {
                if let Some(letter) = self.last {
                    for _ in 0..count.min(self.columns * self.rows) {
                        self.write(letter);
                    }
                }
            }
            'g' => match self.number(0, 0) {
                0 => self.tabs[column] = false,
                3 => self.tabs.fill(false),
                _ => {}
            },
            'h' | 'l' if self.numbers.contains(&Some(4)) => self.inserts = letter == 'h',
            'm' => self.look(),
            'n' => match self.number(0, 0) {
                5 => self.answers.extend_from_slice(b"\x1b[0n"),
                6 => {
                    let from = if self.cursor.from_top { top } else { 0 };
                    let answer = format!("\x1b[{};{}R", row - from.min(row) + 1, column + 1);
                    self.answers.extend_from_slice(answer.as_bytes());
                }
                _ => {}
            },
            'c' => self.answers.extend_from_slice(b"\x1b[?1;2c"),
            'r' => {
                let (first, last) = (count - 1, self.number(1, self.rows).min(self.rows) - 1);
                if first < last {
                    self.region = (first, last);
                    self.go_from_top(0, 0);
                }
            }
            's' => self.saved = self.cursor,
            'u' => self.cursor = self.saved,
            _ => {}
        }
    }

    /// A sequence with `?`, for what only some terminals have.
    fn private(&mut self, letter: char) {
        let on = match letter {
            'h' => true,
            'l' => false,
            'J' => return self.sequence('J'),
            'K' => return self.sequence('K'),
            _ => return,
        };
        for number in mem::take(&mut self.numbers).into_iter().flatten() {
            match number {
                1 => self.keys_for_programs = on,
                6 => {
                    self.cursor.from_top = on;
                    self.go_from_top(0, 0);
                }
                7 => self.wraps = on,
                47 | 1047 => self.own_screen(on),
                1048 if on => self.saved = self.cursor,
                1048 => self.cursor = self.saved,
                1049 => {
                    if on {
                        self.saved = self.cursor;
                    }
                    self.own_screen(on);
                    if !on {
                        self.cursor = self.saved;
                    }
                }
                _ => {}
            }
        }
    }

    /// Give the program a screen of its own, or take it away again.
    fn own_screen(&mut self, on: bool) {
        if on && self.usual.is_none() {
            let (now, columns) = (self.total, self.columns);
            let empty = (0..self.rows).map(|_| Line::empty(columns, now)).collect();
            self.usual = Some((mem::replace(&mut self.lines, empty), self.cursor));
        } else if !on && let Some((lines, cursor)) = self.usual.take() {
            self.lines = lines;
            self.cursor = cursor;
        }
        self.region = (0, self.rows - 1);
    }

    /// How the next letters look. Only whether they can be seen counts here.
    fn look(&mut self) {
        let mut numbers = self.numbers.iter().map(|number| number.unwrap_or(0));
        if self.numbers.is_empty() {
            self.cursor.is_hidden = false;
        }
        while let Some(number) = numbers.next() {
            match number {
                0 | 28 => self.cursor.is_hidden = false,
                8 => self.cursor.is_hidden = true,
                // A color with more numbers, which mean nothing by themselves.
                38 | 48 | 58 => {
                    let more = match numbers.next() {
                        Some(5) => 1,
                        Some(2) => 3,
                        _ => 0,
                    };
                    (0..more).for_each(|_| {
                        numbers.next();
                    });
                }
                _ => {}
            }
        }
    }

    fn go(&mut self, row: usize, column: usize) {
        self.cursor.row = row.min(self.rows - 1);
        self.cursor.column = column.min(self.columns - 1);
        self.cursor.is_over = false;
    }

    /// Go to a place that a program names.
    fn go_from_top(&mut self, row: usize, column: usize) {
        if self.cursor.from_top {
            let (top, bottom) = self.region;
            self.go((top + row).min(bottom), column);
        } else {
            self.go(row, column);
        }
    }

    fn down(&mut self) {
        self.cursor.is_over = false;
        let (top, bottom) = self.region;
        if self.cursor.row == bottom {
            self.scroll(top, bottom, 1, true);
        } else if self.cursor.row + 1 < self.rows {
            self.cursor.row += 1;
        }
    }

    fn up(&mut self) {
        self.cursor.is_over = false;
        let (top, bottom) = self.region;
        if self.cursor.row == top {
            self.scroll(top, bottom, 1, false);
        } else {
            self.cursor.row = self.cursor.row.saturating_sub(1);
        }
    }

    /// Move the lines of a part up or down. What goes out at the top of the screen is kept.
    fn scroll(&mut self, first: usize, last: usize, count: usize, up: bool) {
        for _ in 0..count.min(last - first + 1) {
            let (from, to) = if up { (first, last) } else { (last, first) };
            if let Some(line) = self.lines.remove(from)
                && up
                && first == 0
                && self.usual.is_none()
            {
                self.keep(&line);
            }
            let empty = Line::empty(self.columns, self.total);
            self.lines.insert(to, empty);
        }
        self.cursor.is_over = false;
    }

    fn keep(&mut self, line: &Line) {
        let mut text = String::new();
        line.write(&mut text);
        self.above_size += text.len() + 1;
        self.above.push_back((text, line.goes_on, line.changed));
        while self.above_size > KEPT
            && let Some((text, ..)) = self.above.pop_front()
        {
            self.above_size -= text.len() + 1;
            self.dropped += text.len() as u64 + 1;
        }
    }

    fn erase_screen(&mut self, which: usize) {
        let Cursor { row, column, .. } = self.cursor;
        let (now, columns) = (self.total, self.columns);
        let whole = match which {
            0 => row + 1..self.rows,
            1 => 0..row,
            2 => 0..self.rows,
            3 => {
                self.above.clear();
                self.above_size = 0;
                return;
            }
            _ => return,
        };
        // What was there before somebody cleared the screen can still be read above it.
        if which == 2 && self.usual.is_none() {
            let used = self.lines.iter().rposition(|line| {
                let is_used = |cell: &Cell| *cell != Cell::Empty;
                line.cells.iter().any(is_used)
            });
            for place in 0..used.map_or(0, |used| used + 1) {
                let line = self.lines[place].clone();
                self.keep(&line);
            }
        }
        for line in self.lines.range_mut(whole) {
            *line = Line::empty(columns, now);
        }
        match which {
            0 => {
                self.lines[row].clear(column, columns, now);
                self.lines[row].goes_on = false;
            }
            1 => self.lines[row].clear(0, column + 1, now),
            _ => {}
        }
        self.cursor.is_over = false;
    }

    /// Make room for letters in the line, or take some out.
    fn shift(&mut self, count: usize, makes_room: bool) {
        let Cursor { row, column, .. } = self.cursor;
        let (now, columns) = (self.total, self.columns);
        let count = count.min(columns - column);
        let line = &mut self.lines[row];
        // No wide letter may be cut in two.
        let ends = if makes_room {
            columns - count
        } else {
            column + count
        };
        for place in [column, ends] {
            if line.cells.get(place) == Some(&Cell::Half) {
                line.clear(place, place + 1, now);
            }
        }
        if makes_room {
            line.cells[column..].rotate_right(count);
            line.cells[column..column + count].fill(Cell::Empty);
        } else {
            line.cells[column..].rotate_left(count);
            line.cells[columns - count..].fill(Cell::Empty);
        }
        line.changed = now;
        line.goes_on = false;
        self.cursor.is_over = false;
    }

    fn write(&mut self, letter: char) {
        let letter = if self.cursor.draws[self.cursor.set] {
            drawn(letter)
        } else {
            letter
        };
        let width = letter.width().unwrap_or(0);
        let now = self.total;
        if width == 0 {
            self.add_mark(letter);
            return;
        }
        self.last = Some(letter);
        let is_over = self.cursor.is_over || self.cursor.column + width > self.columns;
        if is_over && self.wraps {
            self.lines[self.cursor.row].goes_on = true;
            self.down();
            self.cursor.column = 0;
        } else if is_over {
            self.cursor.column = self.columns - width;
        }
        self.cursor.is_over = false;
        if self.inserts {
            self.shift(width, true);
        }
        let Cursor { row, column, .. } = self.cursor;
        let line = &mut self.lines[row];
        line.clear(column, column + width, now);
        line.cells[column] = if self.cursor.is_hidden {
            Cell::Empty
        } else {
            Cell::Letter(letter)
        };
        if width == 2 && !self.cursor.is_hidden {
            line.cells[column + 1] = Cell::Half;
        }
        let next = column + width;
        // It stays at the last place until another letter comes.
        self.cursor.is_over = next >= self.columns;
        self.cursor.column = next.min(self.columns - 1);
    }

    /// A mark belongs to the letter before it.
    fn add_mark(&mut self, mark: char) {
        let Cursor {
            row,
            column,
            is_over,
            ..
        } = self.cursor;
        let Some(mut place) = (if is_over {
            Some(column)
        } else {
            column.checked_sub(1)
        }) else {
            return;
        };
        let line = &mut self.lines[row];
        if line.cells[place] == Cell::Half {
            place -= 1;
        }
        let cell = &mut line.cells[place];
        match cell {
            Cell::Letter(letter) => *cell = Cell::Marked(String::from_iter([*letter, mark])),
            Cell::Marked(letter) if letter.chars().count() < MARKS => letter.push(mark),
            _ => return,
        }
        line.changed = self.total;
    }

    /// Begin again, as after switching the terminal off and on. What was there stays above.
    fn reset(&mut self) {
        self.own_screen(false);
        self.erase_screen(2);
        self.cursor = Cursor::default();
        self.saved = self.cursor;
        self.tabs = (0..self.columns).map(|column| column % 8 == 0).collect();
        (self.wraps, self.inserts) = (true, false);
        self.keys_for_programs = false;
    }
}

/// What a letter is in the set for drawing lines.
fn drawn(letter: char) -> char {
    const DRAWN: [char; 31] = [
        '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻', '─',
        '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
    ];
    let place = u32::from(letter).checked_sub(u32::from('`'));
    let place = place.and_then(|place| usize::try_from(place).ok());
    place
        .and_then(|place| DRAWN.get(place))
        .copied()
        .unwrap_or(letter)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(text: &str) -> Screen {
        let mut screen = Screen::new(10, 4);
        screen.add(text.as_bytes());
        screen
    }

    fn shown(text: &str) -> String {
        screen(text).since(0).0
    }

    #[test]
    fn text_is_where_a_program_puts_it() {
        for (written, read) in [
            ("a\r\nb", "a\nb"),
            ("a\nb", "a\n b"),
            ("abc\rx", "xbc"),
            ("abc\x08\x08x", "axc"),
            ("a\tb", "a       b"),
            ("\x1b[2;3Hx\x1b[Hy", "y\n  x"),
            ("abcdef\x1b[3G\x1b[K", "ab"),
            ("abcdef\x1b[3G\x1b[1K", "   def"),
            ("abcdef\x1b[3G\x1b[2P", "abef"),
            ("abcdef\x1b[3G\x1b[2@", "ab  cdef"),
            ("abcdef\x1b[3G\x1b[2X", "ab  ef"),
            ("abc\x1b[2D\x1b[4hx\x1b[4ly", "axyc"),
            ("a\x1b[5b", "aaaaaa"),
            ("\x1b[31;1mred\x1b[0m!", "red!"),
            ("\x1b[38;5;8mred\x1b[38;2;8;8;8m!\x1b[38:5:8m!", "red!!"),
            ("a\x1b[8mb\x1b[28mc", "a c"),
            ("\x1b(0lqk\x1b(Bq", "┌─┐q"),
            ("\x1b)0a\x0eq\x0fq", "a─q"),
            ("one\x1b7\x1b[4;1Htwo\x1b8!", "one!\n\n\ntwo"),
            // What nobody needs leaves nothing behind.
            ("a\x1b]0;title\x07b\x1b]8;;http://a\x1b\\c", "abc"),
            ("a\x1bP1$r0m\x1b\\b\x1b[>4;2mc\x1b[?25ld\x1b=e", "abcde"),
            ("a\x1b[12\x18b\x07c", "abc"),
        ] {
            assert_eq!(shown(written), read, "{written:?}");
        }
        assert_eq!(screen("\x1b]2;My title\x1b\\").title(), "My title");
    }

    #[test]
    fn long_lines_are_one() {
        assert_eq!(shown("0123456789abcdef"), "0123456789abcdef");
        // A full line is no reason for an empty one.
        assert_eq!(shown("0123456789\r\nabc"), "0123456789\nabc");
        assert_eq!(shown("\x1b[?7l0123456789abc"), "012345678c");
        let many = (1..=9).map(|line| line.to_string()).collect::<Vec<_>>();
        let screen = screen(&many.join("\r\n"));
        assert_eq!(screen.since(0), (many.join("\n"), 0));
        assert_eq!(screen.lines.len(), 4);
    }

    #[test]
    fn letters_of_every_width_fit() {
        assert_eq!(shown("日本語!"), "日本語!");
        // Half of a letter is nothing.
        assert_eq!(shown("日本\x1b[2Gx"), " x本");
        assert_eq!(shown("日本\x1b[3Gx"), "日x");
        assert_eq!(shown("012345678日"), "012345678日".replace('日', " 日"));
        assert_eq!(shown("e\u{301}a"), "e\u{301}a");
        assert_eq!(shown("日\u{301}a"), "日\u{301}a");
        let mut bytes = screen("");
        bytes.add(b"caf\xc3");
        assert_eq!(bytes.since(0).0, "caf");
        bytes.add(b"\xa9\xff\xe6\x97a\xe6\xc3\xa9");
        assert_eq!(bytes.since(0).0, "café\u{fffd}\u{fffd}a\u{fffd}é");
    }

    #[test]
    fn a_part_can_scroll() {
        let all = "a\r\nb\r\nc\r\nd";
        for (moved, read) in [
            ("\x1b[2;3r\x1b[3;1H\nx", "a\nc\nx\nd"),
            ("\x1b[2;3r\x1b[2;1H\x1bMx", "a\nx\nb\nd"),
            ("\x1b[2;1H\x1b[Mx", "a\nx\nd"),
            ("\x1b[2;1H\x1b[Lx", "a\nx\nb\nc"),
            ("\x1b[2;3r\x1b[?6h\x1b[1;1Hx\x1b[9;1Hy", "a\nx\ny\nd"),
            ("\x1b[2T", "\n\na\nb"),
        ] {
            assert_eq!(shown(&format!("{all}{moved}")), read, "{moved:?}");
        }
        // Only what goes out at the top of the screen is kept.
        assert_eq!(shown(&format!("{all}\x1b[2S")), "a\nb\nc\nd");
    }

    #[test]
    fn a_program_can_have_a_screen_of_its_own() {
        let mut screen = screen("before\r\n$ edit");
        let now = screen.shown();
        assert_eq!((now.text.as_str(), now.is_drawn), ("before\n$ edit", false));
        screen.add(b"\x1b[?1049h\x1b[Hmenu\x1b[?1h");
        assert_eq!(screen.since(0).0, "menu");
        assert_eq!(screen.shown().text, "menu");
        assert!(screen.shown().is_drawn && screen.keys_for_programs());
        for _ in 0..20 {
            screen.add(b"\r\nmore");
        }
        screen.add(b"\x1b[?1049l\x1b[?1l!");
        assert_eq!(screen.since(0).0, "before\n$ edit!");
        assert!(!screen.keys_for_programs());
        // What was there before somebody cleared the screen was there.
        screen.add(b"\x1b[H\x1b[2Jafter");
        assert_eq!(screen.since(0).0, "before\n$ edit!\nafter");
        assert_eq!(screen.shown().text, "after");
        screen.add(b"\x1b[3J");
        assert_eq!(screen.since(0).0, "after");
        assert!(!screen.shown().is_drawn);
        // Some draw on the usual one.
        screen.add(b"\r\n\r\n<OK>\x1b[2;3H");
        assert!(screen.shown().is_drawn);
    }

    #[test]
    fn what_is_new_can_be_read_alone() {
        let mut screen = screen("one\r\ntwo\r\n> ");
        let place = screen.total();
        assert_eq!(screen.since(place).0, "");
        screen.add(b"2+2\r\n4\r\n> ");
        assert_eq!(screen.since(place).0, "> 2+2\n4\n>");
        let place = screen.total();
        for number in 0..30 {
            screen.add(format!("{number}\r\n").as_bytes());
        }
        let (text, _) = screen.since(place);
        assert!(
            text.starts_with("> 0\n1\n") && text.ends_with("\n29"),
            "{text}"
        );
    }

    #[test]
    fn a_text_is_new_if_a_part_of_it_is() {
        let mut screen = Screen::new(20, 4);
        screen.add(b"\x1b[?1049h\x1b[HStatus: loading\r\nPress Enter\r\nok");
        let all = "Status: done\nPress Enter";
        assert!(screen.has_new("loading\nPress", 0) && !screen.has_new(all, 0));
        let place = screen.total();
        for old in ["Press Enter", "Enter\nok", "loading", ""] {
            assert!(!screen.has_new(old, place), "{old}");
        }
        screen.add(b"\x1b[H\x1b[2KStatus: done");
        assert!(screen.has_new(all, place) && screen.has_new("done", place));
        assert!(!screen.has_new("Press Enter\nok", place));
        // The second one is the new one.
        screen.add(b"\x1b[4;1Hok");
        assert!(screen.has_new("ok", place));
    }

    #[test]
    fn a_program_gets_its_answers() {
        let mut screen = screen("ab\r\nc\x1b[6n\x1b[5n\x1b[c");
        assert_eq!(screen.take_answers(), b"\x1b[2;2R\x1b[0n\x1b[?1;2c");
        assert!(screen.take_answers().is_empty());
    }

    /// Whatever comes, a terminal goes on.
    #[test]
    fn nothing_breaks_it() {
        let mut seed = 1_u64;
        let mut next = |limit: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % limit as u64).unwrap()
        };
        let parts: [&[u8]; 20] = [
            b"\x1b[",
            b"\x1b[?",
            b"\x1b",
            b";",
            b"0",
            b"1",
            b"3",
            b"999",
            b"1049h",
            b"1049l",
            b"r",
            b"\n",
            b"\r",
            "日".as_bytes(),
            b"\xcc\x81",
            b"\x1b]",
            b"\x07",
            b"\xff",
            b"abcdefgh",
            b"\t",
        ];
        for columns in [2, 3, 10] {
            let mut screen = Screen::new(columns, 3);
            for _ in 0..40_000 {
                match next(3) {
                    0 => screen.add(&[u8::try_from(next(256)).unwrap()]),
                    1 => screen.add(&[u8::try_from(0x40 + next(63)).unwrap()]),
                    _ => screen.add(parts[next(parts.len())]),
                }
                assert!(screen.lines.len() == screen.rows);
                let is_whole =
                    |line: &Line| line.cells.len() == screen.columns && line.cells[0] != Cell::Half;
                assert!(screen.lines.iter().all(is_whole));
                assert!(screen.cursor.row < screen.rows && screen.cursor.column < screen.columns);
            }
            screen.since(0);
            screen.take_answers();
        }
    }
}
