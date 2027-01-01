//! Tables with a frame, as the Python version draws them.

use anstyle::Style;
use unicode_width::UnicodeWidthStr;

use crate::output::{QUIET, styled};

/// One cell: its text and how it looks.
pub(crate) struct Cell {
    text: String,
    style: Style,
}

impl Cell {
    pub(crate) fn new(text: impl Into<String>) -> Self {
        Self::styled(text, Style::new())
    }

    pub(crate) fn styled(text: impl Into<String>, style: Style) -> Self {
        // A line break or another control character would tear the frame.
        let text = text.into().replace(char::is_control, " ");
        Self { text, style }
    }
}

/// On which side a column is filled up.
#[derive(Clone, Copy)]
pub(crate) enum Align {
    Left,
    Right,
}

/// Draw a table. Every row has as many cells as there are columns.
pub(crate) fn draw(columns: &[(&str, Align)], rows: &[Vec<Cell>]) -> String {
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(index, (title, _))| {
            let cells = rows.iter().filter_map(|row| row.get(index));
            cells
                .map(|cell| cell.text.width())
                .chain([title.width()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |left: char, fill: &str, between: &str, right: char| {
        let parts: Vec<String> = widths.iter().map(|width| fill.repeat(width + 2)).collect();
        format!("{left}{}{right}\n", parts.join(between))
    };
    let row = |bar: char, cells: &mut dyn Iterator<Item = (&str, Style)>| {
        let mut out = String::from(bar);
        for (((_, align), width), (text, style)) in columns.iter().zip(&widths).zip(cells) {
            let fill = " ".repeat(width.saturating_sub(text.width()));
            let text = styled(style, text);
            out += &match align {
                Align::Left => format!(" {text}{fill} {bar}"),
                Align::Right => format!(" {fill}{text} {bar}"),
            };
        }
        out + "\n"
    };
    let mut out = line('┏', "━", "┳", '┓');
    out += &row('┃', &mut columns.iter().map(|(title, _)| (*title, QUIET)));
    out += &line('┡', "━", "╇", '┩');
    for cells in rows {
        out += &row(
            '│',
            &mut cells.iter().map(|cell| (cell.text.as_str(), cell.style)),
        );
    }
    out + &line('└', "─", "┴", '┘')
}
