//! Image placeholder cells. Each one is a private-use character whose foreground colour
//! names the image and whose combining marks give its row and column within it, so an
//! image moves with the text around it and survives a reattach like any other cell.

use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::vte::ansi::Color;

use super::diacritics::DIACRITICS;

pub const PLACEHOLDER: char = '\u{10EEEE}';

/// The part of an image one placeholder cell shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub image: u32,
    pub row: u16,
    pub column: u16,
}

pub fn diacritic(index: u16) -> Option<char> {
    DIACRITICS.get(usize::from(index)).copied()
}

fn index_of(mark: char) -> Option<u16> {
    DIACRITICS
        .binary_search(&mark)
        .ok()
        .and_then(|index| u16::try_from(index).ok())
}

/// Reads a placeholder cell. A cell without a column follows the one before it.
pub fn read(cell: &Cell, previous: Option<Slot>) -> Option<Slot> {
    if cell.c != PLACEHOLDER {
        return None;
    }
    let low = match cell.fg {
        Color::Spec(rgb) => u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b]),
        Color::Indexed(index) => u32::from(index),
        Color::Named(_) => return None,
    };
    let mut marks = cell.zerowidth().unwrap_or_default().iter().copied();
    let row = marks.next().and_then(index_of);
    let column = marks.next().and_then(index_of);
    let high = marks.next().and_then(index_of);
    let image = low | (u32::from(high.unwrap_or(0)) << 24);
    let same_image = |slot: &Slot| match high {
        Some(_) => slot.image == image,
        None => slot.image & 0x00ff_ffff == low,
    };
    let follows = previous.filter(|slot| same_image(slot) && row.is_none_or(|row| row == slot.row));
    Some(match (row, column, follows) {
        (_, None, Some(slot)) => Slot {
            column: slot.column + 1,
            ..slot
        },
        (row, column, _) => Slot {
            image,
            row: row.unwrap_or(0),
            column: column.unwrap_or(0),
        },
    })
}

/// Escape sequences that draw an image's placeholders at the cursor, one line per row,
/// leaving the cursor just after the last cell. `start_column` is the cursor's column as
/// CHA counts it.
pub fn draw(image: u32, columns: u16, rows: u16, start_column: usize, foreground: &str) -> String {
    let [high, r, g, b] = image.to_be_bytes();
    let high = diacritic(u16::from(high)).unwrap_or(DIACRITICS[0]);
    let mut out = format!("\x1b[38;2;{r};{g};{b}m");
    for row in 0..rows {
        let Some(row_mark) = diacritic(row) else {
            break;
        };
        if row > 0 {
            out.push_str(&format!("\n\x1b[{}G", start_column + 1));
        }
        for column in 0..columns {
            let Some(column_mark) = diacritic(column) else {
                break;
            };
            out.extend([PLACEHOLDER, row_mark, column_mark, high]);
        }
    }
    out.push_str(&format!("\x1b[{foreground}m"));
    out
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::vte::ansi::Rgb;

    use super::*;

    fn cell(image: u32, marks: &[char]) -> Cell {
        let [_, r, g, b] = image.to_be_bytes();
        let mut cell = Cell {
            c: PLACEHOLDER,
            fg: Color::Spec(Rgb { r, g, b }),
            ..Cell::default()
        };
        for mark in marks {
            cell.push_zerowidth(*mark);
        }
        cell
    }

    #[test]
    fn cells_name_their_image_row_and_column() {
        let marks = [diacritic(2).unwrap(), diacritic(5).unwrap()];
        assert_eq!(
            read(&cell(0x0a0b0c, &marks), None),
            Some(Slot {
                image: 0x0a0b0c,
                row: 2,
                column: 5
            })
        );
    }

    #[test]
    fn bare_cells_continue_the_previous_one() {
        let first = read(
            &cell(7, &[diacritic(1).unwrap(), diacritic(0).unwrap()]),
            None,
        );
        let second = read(&cell(7, &[]), first);
        assert_eq!(
            second,
            Some(Slot {
                image: 7,
                row: 1,
                column: 1
            })
        );
        assert_eq!(read(&Cell::default(), first), None);
    }

    #[test]
    fn bare_cells_inherit_the_high_byte_of_the_id() {
        let marks = [
            diacritic(0).unwrap(),
            diacritic(0).unwrap(),
            diacritic(3).unwrap(),
        ];
        let first = read(&cell(9, &marks), None);
        let second = read(&cell(9, &[]), first).unwrap();
        assert_eq!((second.image, second.column), (0x0300_0009, 1));
    }

    #[test]
    fn the_third_mark_carries_the_high_byte_of_the_id() {
        let marks = [
            diacritic(0).unwrap(),
            diacritic(0).unwrap(),
            diacritic(3).unwrap(),
        ];
        assert_eq!(read(&cell(9, &marks), None).unwrap().image, 0x0300_0009);
    }
}
