//! Lanes for a commit graph. Each commit takes a column; a line runs down from it in that
//! column to its first parent, other parents branch off into columns of their own, and
//! branches waiting for the same commit join it there. The layout carries on from one page
//! of history to the next.

/// Two characters per column: the lane's own, and what runs to its right.
const LINE: char = '┃';
const ACROSS: char = '━';
const DOT: char = '●';
/// Where a branch leaves a commit for a parent further right, or further left.
const OFF_RIGHT: char = '┓';
const OFF_LEFT: char = '┏';
/// Where a branch above joins a commit from the right, or from the left.
const IN_RIGHT: char = '┛';
const IN_LEFT: char = '┗';
/// A line that goes on while a branch joins it from the side.
const JOIN_RIGHT: char = '┫';
const JOIN_LEFT: char = '┣';
const CROSS: char = '╋';
/// A branch joining or leaving partway along a line that goes on past it.
const IN_ALONG: char = '┻';
const OFF_ALONG: char = '┳';

/// One column of a row: the lane's own character, and what runs to its right, each in
/// the colour of the lane it belongs to (an index into the lane colours, `None` for blank).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub own: (char, Option<usize>),
    pub right: (char, Option<usize>),
}

impl Cell {
    const BLANK: Cell = Cell {
        own: (' ', None),
        right: (' ', None),
    };

    fn lane(own: char, colour: usize) -> Self {
        Cell {
            own: (own, Some(colour)),
            right: (' ', None),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The commit's own column.
    pub column: usize,
    /// The commit's colour.
    pub lane: usize,
    pub cells: Vec<Cell>,
    /// What lines under this row repeat: the lanes that go on below it.
    pub below: Vec<Cell>,
}

#[derive(Debug, Clone)]
struct Lane {
    /// The commit this lane runs down to.
    wants: String,
    colour: usize,
}

#[derive(Debug, Default, Clone)]
pub struct Graph {
    lanes: Vec<Option<Lane>>,
    next_colour: usize,
}

/// What a column shows on the commit's row, before the characters are chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mark {
    Empty,
    Passing(usize),
    Dot(usize),
    /// A branch from above ends here, joining the commit.
    Into(usize),
    /// A new branch starts here, for a parent of the commit.
    Off(usize),
    /// A lane that goes on and also takes a parent of the commit.
    Join(usize),
}

impl Graph {
    pub fn new() -> Self {
        Self::default()
    }

    fn colour(&mut self) -> usize {
        self.next_colour += 1;
        self.next_colour - 1
    }

    fn free_column(&self) -> usize {
        self.lanes
            .iter()
            .position(Option::is_none)
            .unwrap_or(self.lanes.len())
    }

    fn put(&mut self, column: usize, lane: Option<Lane>) {
        if column == self.lanes.len() {
            self.lanes.push(lane);
        } else {
            self.lanes[column] = lane;
        }
    }

    /// Lays out the next commit, given its hash and its parents' hashes.
    pub fn push(&mut self, hash: &str, parents: &[String]) -> Row {
        let waiting: Vec<usize> = self
            .lanes
            .iter()
            .enumerate()
            .filter(|(_, lane)| lane.as_ref().is_some_and(|lane| lane.wants == hash))
            .map(|(column, _)| column)
            .collect();
        let column = waiting
            .first()
            .copied()
            .unwrap_or_else(|| self.free_column());
        let colour = match self.lanes.get(column).and_then(Option::as_ref) {
            Some(lane) if lane.wants == hash => lane.colour,
            _ => self.colour(),
        };
        let width = self.lanes.len().max(column + 1);
        let mut marks: Vec<Mark> = (0..width)
            .map(|at| match self.lanes.get(at).and_then(Option::as_ref) {
                Some(lane) => Mark::Passing(lane.colour),
                None => Mark::Empty,
            })
            .collect();
        marks[column] = Mark::Dot(colour);
        for &other in &waiting[waiting.len().min(1)..] {
            if let Some(lane) = self.lanes[other].as_ref() {
                marks[other] = Mark::Into(lane.colour);
            }
            self.lanes[other] = None;
        }
        self.put(
            column,
            parents.first().map(|parent| Lane {
                wants: parent.clone(),
                colour,
            }),
        );
        for parent in parents.iter().skip(1) {
            let taken = self
                .lanes
                .iter()
                .position(|lane| lane.as_ref().is_some_and(|lane| &lane.wants == parent));
            match taken {
                Some(at) if at != column => {
                    if let Some(lane) = &self.lanes[at] {
                        marks[at] = Mark::Join(lane.colour);
                    }
                }
                Some(_) => {}
                None => {
                    let at = self.free_column();
                    let lane_colour = self.colour();
                    self.put(
                        at,
                        Some(Lane {
                            wants: parent.clone(),
                            colour: lane_colour,
                        }),
                    );
                    if at == marks.len() {
                        marks.push(Mark::Empty);
                    }
                    marks[at] = Mark::Off(lane_colour);
                }
            }
        }
        while self.lanes.last().is_some_and(Option::is_none) {
            self.lanes.pop();
        }
        Row {
            column,
            lane: colour,
            cells: cells(&marks, column, colour),
            below: self
                .lanes
                .iter()
                .map(|lane| match lane {
                    Some(lane) => Cell::lane(LINE, lane.colour),
                    None => Cell::BLANK,
                })
                .collect(),
        }
    }
}

/// The characters for each column, with lines drawn across, in the commit's colour, to
/// every branch the commit starts or takes in.
fn cells(marks: &[Mark], column: usize, colour: usize) -> Vec<Cell> {
    let reaches = |mark: &Mark| matches!(mark, Mark::Into(_) | Mark::Off(_) | Mark::Join(_));
    let left = marks[..column].iter().position(reaches);
    let right = marks[column + 1..]
        .iter()
        .rposition(reaches)
        .map(|at| at + column + 1);
    let from = left.unwrap_or(column);
    let to = right.unwrap_or(column);
    // A line runs across from `from` to `to`; the right half of a column carries it when
    // the column is inside that span.
    let across = |at: usize| at >= from && at < to;
    marks
        .iter()
        .enumerate()
        .map(|(at, mark)| {
            let right = if across(at) {
                (ACROSS, Some(colour))
            } else {
                (' ', None)
            };
            let side_right = at > column;
            let inside = at > from && at < to;
            let own = match *mark {
                Mark::Dot(lane) => (DOT, Some(lane)),
                Mark::Into(lane) if inside => (IN_ALONG, Some(lane)),
                Mark::Into(lane) => (if side_right { IN_RIGHT } else { IN_LEFT }, Some(lane)),
                Mark::Off(lane) if inside => (OFF_ALONG, Some(lane)),
                Mark::Off(lane) => (if side_right { OFF_RIGHT } else { OFF_LEFT }, Some(lane)),
                Mark::Join(lane) if inside => (CROSS, Some(lane)),
                Mark::Join(lane) => (if side_right { JOIN_RIGHT } else { JOIN_LEFT }, Some(lane)),
                Mark::Passing(lane) if inside => (CROSS, Some(lane)),
                Mark::Passing(lane) => (LINE, Some(lane)),
                Mark::Empty if inside => (ACROSS, Some(colour)),
                Mark::Empty => (' ', None),
            };
            Cell { own, right }
        })
        .collect()
}

#[cfg(test)]
mod tests;
