//! Minesweeper's rules on a fixed array, one byte a cell: whether it holds
//! a mine, is open, flagged or questioned, and how many mines touch it.
//!
//! The mines are laid by the first click, away from it and its neighbours,
//! so the first click is always safe and always opens an area. Opening an
//! empty area walks a stack on the stack: a field of any size opens without
//! recursion or allocation.

use serde::{Deserialize, Serialize};

use super::super::dealt::Dealt;
use super::super::rng::Rng;

pub const MIN_W: u8 = 6;
pub const MAX_W: u8 = 30;
pub const MIN_H: u8 = 6;
pub const MAX_H: u8 = 24;
pub const MAX_CELLS: usize = MAX_W as usize * MAX_H as usize;
pub const MIN_MINES: u16 = 1;
/// The first click and its neighbours stay clear.
const CLEAR: u16 = 9;

const MINE: u8 = 1;
const OPEN: u8 = 1 << 1;
const FLAG: u8 = 1 << 2;
const ASK: u8 = 1 << 3;
const NEAR_SHIFT: u8 = 4;

/// Records are kept for the three classic levels.
pub const RECORDS: usize = 3;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Beginner,
    Intermediate,
    Expert,
    Custom,
}

impl Level {
    pub const ALL: [Self; 4] = [Self::Beginner, Self::Intermediate, Self::Expert, Self::Custom];

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        Self::ALL.into_iter().find(|l| l.key().eq_ignore_ascii_case(s))
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Beginner => "beginner",
            Self::Intermediate => "intermediate",
            Self::Expert => "expert",
            Self::Custom => "custom",
        }
    }

    /// A classic level's field.
    pub const fn shape(self) -> Option<Shape> {
        match self {
            Self::Beginner => Some(Shape { w: 9, h: 9, mines: 10 }),
            Self::Intermediate => Some(Shape { w: 16, h: 16, mines: 40 }),
            Self::Expert => Some(Shape { w: 30, h: 16, mines: 99 }),
            Self::Custom => None,
        }
    }

    /// Its place in the records.
    pub fn record(self) -> Option<usize> {
        self.shape().map(|_| self as usize)
    }
}

/// A field's size and how many mines it hides.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Shape {
    pub w: u8,
    pub h: u8,
    pub mines: u16,
}

impl Shape {
    /// A custom field, within what can be played.
    pub fn custom(w: u32, h: u32, mines: u32) -> Self {
        let w = w.clamp(u32::from(MIN_W), u32::from(MAX_W)) as u8;
        let h = h.clamp(u32::from(MIN_H), u32::from(MAX_H)) as u8;
        let most = u16::from(w) * u16::from(h) - CLEAR;
        Self { w, h, mines: mines.clamp(u32::from(MIN_MINES), u32::from(most)) as u16 }
    }

    pub const fn cells(self) -> usize {
        self.w as usize * self.h as usize
    }

    /// The cells touching `cell`.
    pub fn around(self, cell: usize) -> impl Iterator<Item = usize> {
        let (w, h) = (i32::from(self.w), i32::from(self.h));
        let (x, y) = (cell as i32 % w, cell as i32 / w);
        (0..9).filter(|k| *k != 4).map(move |k| (x + k % 3 - 1, y + k / 3 - 1)).filter(move |(x, y)| (0..w).contains(x) && (0..h).contains(y)).map(move |(x, y)| (y * w + x) as usize)
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Nothing opened yet; the mines aren't laid.
    #[default]
    Fresh,
    Playing,
    Won,
    /// The mine that went off.
    Lost(u16),
}

/// What a closed cell carries.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    None,
    Flag,
    Ask,
}

/// A cell as the player may see it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Face {
    Closed,
    Flag,
    Ask,
    Open(u8),
    /// After a loss: a mine, the one that went off, and a flag on no mine.
    Mine,
    Blast,
    WrongFlag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub level: Level,
    pub shape: Shape,
    pub cells: [u8; MAX_CELLS],
    pub state: State,
    /// Safe cells opened, and flags set.
    pub opened: u16,
    pub flags: u16,
    /// A losing click was taken back: the time doesn't count as a record.
    pub assisted: bool,
    /// The field was checked: it can be finished without a guess.
    pub no_guess: bool,
    /// Its level was picked in the game, not taken from the settings.
    pub picked: bool,
}

impl Dealt for Game {
    type Kind = (Level, Shape);

    fn kind(&self) -> Self::Kind {
        (self.level, self.shape)
    }

    fn picked(&self) -> bool {
        self.picked
    }

    fn touched(&self) -> bool {
        self.state != State::Fresh || (0..self.len()).any(|c| self.mark(c) != Mark::None)
    }
}

impl Game {
    pub fn new(level: Level, shape: Shape) -> Self {
        Self { level, shape, cells: [0; MAX_CELLS], state: State::Fresh, opened: 0, flags: 0, assisted: false, no_guess: false, picked: false }
    }

    pub fn len(&self) -> usize {
        self.shape.cells()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn mine(&self, cell: usize) -> bool {
        self.cells[cell] & MINE != 0
    }

    pub fn is_open(&self, cell: usize) -> bool {
        self.cells[cell] & OPEN != 0
    }

    pub fn near(&self, cell: usize) -> u8 {
        self.cells[cell] >> NEAR_SHIFT
    }

    pub fn mark(&self, cell: usize) -> Mark {
        match self.cells[cell] {
            c if c & FLAG != 0 => Mark::Flag,
            c if c & ASK != 0 => Mark::Ask,
            _ => Mark::None,
        }
    }

    pub fn over(&self) -> bool {
        matches!(self.state, State::Won | State::Lost(_))
    }

    /// Mines without a flag (negative: more flags than mines).
    pub fn left(&self) -> i32 {
        i32::from(self.shape.mines) - i32::from(self.flags)
    }

    /// What the player sees; mines only once the game is lost.
    pub fn face(&self, cell: usize) -> Face {
        let lost = match self.state {
            State::Lost(at) => Some(usize::from(at)),
            _ => None,
        };
        match self.mark(cell) {
            _ if self.is_open(cell) => Face::Open(self.near(cell)),
            Mark::Flag if lost.is_some() && !self.mine(cell) => Face::WrongFlag,
            Mark::Flag => Face::Flag,
            _ if lost == Some(cell) => Face::Blast,
            _ if lost.is_some() && self.mine(cell) => Face::Mine,
            Mark::Ask => Face::Ask,
            Mark::None => Face::Closed,
        }
    }

    /// Lays the mines away from `first`, keeping any flags already set.
    pub fn lay(&mut self, first: usize, seed: u64) {
        let mut free = [0u16; MAX_CELLS];
        let mut n = 0;
        let clear = |c: usize| c == first || self.shape.around(first).any(|a| a == c);
        for c in (0..self.len()).filter(|c| !clear(*c)) {
            free[n] = c as u16;
            n += 1;
        }
        let mines = usize::from(self.shape.mines).min(n);
        let mut rng = Rng::new(seed);
        for i in 0..mines {
            let j = i + rng.below((n - i) as u32) as usize;
            free.swap(i, j);
        }
        self.set_mines(&free[..mines]);
    }

    /// Puts mines in exactly `cells` and counts them around every cell.
    pub fn set_mines(&mut self, cells: &[u16]) {
        for c in &mut self.cells {
            *c &= OPEN | FLAG | ASK;
        }
        for &m in cells {
            self.cells[usize::from(m)] |= MINE;
            for a in self.shape.around(usize::from(m)) {
                self.cells[a] += 1 << NEAR_SHIFT;
            }
        }
        self.state = State::Playing;
    }

    /// Opens a closed cell without a flag (the mines are laid); whether
    /// anything changed.
    pub fn open(&mut self, cell: usize) -> bool {
        if self.state != State::Playing || cell >= self.len() || self.cells[cell] & (OPEN | FLAG) != 0 {
            return false;
        }
        if self.mine(cell) {
            self.state = State::Lost(cell as u16);
            return true;
        }
        // Each cell is opened as it goes on the stack, so it goes on once.
        let mut stack = [0u16; MAX_CELLS];
        let mut top = 0;
        let mut push = |cells: &mut [u8; MAX_CELLS], c: usize, stack: &mut [u16; MAX_CELLS], top: &mut usize| {
            if cells[c] & (OPEN | FLAG) == 0 {
                cells[c] = (cells[c] & !ASK) | OPEN;
                self.opened += 1;
                stack[*top] = c as u16;
                *top += 1;
            }
        };
        push(&mut self.cells, cell, &mut stack, &mut top);
        while top > 0 {
            top -= 1;
            let c = usize::from(stack[top]);
            if self.cells[c] >> NEAR_SHIFT == 0 {
                for a in self.shape.around(c) {
                    push(&mut self.cells, a, &mut stack, &mut top);
                }
            }
        }
        if usize::from(self.opened) + usize::from(self.shape.mines) == self.len() {
            self.win();
        }
        true
    }

    /// Every safe cell is open: the mines left get their flags.
    fn win(&mut self) {
        self.state = State::Won;
        for c in 0..self.len() {
            if self.mine(c) {
                self.cells[c] = (self.cells[c] & !ASK) | FLAG;
            }
        }
        self.flags = self.shape.mines;
    }

    /// Opens everything around an open number that has all its flags;
    /// whether anything changed. A wrong flag costs the game.
    pub fn chord(&mut self, cell: usize) -> bool {
        if !self.chordable(cell) {
            return false;
        }
        let mut changed = false;
        let mut blast = None;
        for a in self.shape.around(cell) {
            if self.cells[a] & (OPEN | FLAG) == 0 && self.mine(a) {
                blast = blast.or(Some(a));
            } else {
                changed |= self.open(a);
            }
        }
        if let Some(a) = blast {
            changed |= self.open(a);
        }
        changed
    }

    /// Whether [`Self::chord`] would open something at `cell`.
    pub fn chordable(&self, cell: usize) -> bool {
        self.state == State::Playing && cell < self.len() && self.is_open(cell) && self.near(cell) > 0 && self.shape.around(cell).filter(|a| self.mark(*a) == Mark::Flag).count() == usize::from(self.near(cell)) && self.shape.around(cell).any(|a| self.cells[a] & (OPEN | FLAG) == 0)
    }

    /// Flag, then question mark (`questions`), then nothing; whether the
    /// cell could be marked.
    pub fn cycle_mark(&mut self, cell: usize, questions: bool) -> bool {
        let next = match self.mark(cell.min(MAX_CELLS - 1)) {
            Mark::None => Mark::Flag,
            Mark::Flag if questions => Mark::Ask,
            _ => Mark::None,
        };
        self.set_mark(cell, next)
    }

    pub fn set_mark(&mut self, cell: usize, mark: Mark) -> bool {
        if self.over() || cell >= self.len() || self.is_open(cell) || self.mark(cell) == mark {
            return false;
        }
        self.flags -= u16::from(self.mark(cell) == Mark::Flag);
        self.flags += u16::from(mark == Mark::Flag);
        let bits = match mark {
            Mark::None => 0,
            Mark::Flag => FLAG,
            Mark::Ask => ASK,
        };
        self.cells[cell] = (self.cells[cell] & !(FLAG | ASK)) | bits;
        true
    }

    /// Takes the click that set off a mine back.
    pub fn take_back(&mut self) -> bool {
        let lost = matches!(self.state, State::Lost(_));
        if lost {
            self.state = State::Playing;
            self.assisted = true;
        }
        lost
    }

    /// Whether this is a field play can reach (a save file is checked).
    pub fn valid(&self) -> bool {
        let s = self.shape;
        if Shape::custom(s.w.into(), s.h.into(), s.mines.into()) != s || self.level.shape().is_some_and(|l| l != s) {
            return false;
        }
        let n = self.len();
        let count = |bit: u8| self.cells[..n].iter().filter(|c| **c & bit != 0).count();
        if self.cells[n..].iter().any(|c| *c != 0) || self.cells[..n].iter().any(|c| c & FLAG != 0 && c & (OPEN | ASK) != 0 || c & OPEN != 0 && c & (MINE | ASK) != 0) {
            return false;
        }
        if count(OPEN) != usize::from(self.opened) || count(FLAG) != usize::from(self.flags) {
            return false;
        }
        if self.state == State::Fresh {
            return count(MINE) == 0 && self.opened == 0 && (0..n).all(|c| self.near(c) == 0);
        }
        let numbers = (0..n).all(|c| usize::from(self.near(c)) == s.around(c).filter(|a| self.mine(*a)).count());
        let all_open = usize::from(self.opened) + usize::from(s.mines) == n;
        numbers
            && count(MINE) == usize::from(s.mines)
            && match self.state {
                State::Lost(at) => usize::from(at) < n && self.mine(at.into()) && !all_open,
                State::Won => all_open,
                _ => !all_open,
            }
    }
}

/// One level's records.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub played: u32,
    pub won: u32,
    /// Fastest win without help (0: none yet).
    pub best_ms: u64,
}

impl Stats {
    /// Notes a win; whether it is the fastest so far. A clock that never
    /// ran (nobody was looking: a command played) is no time.
    pub fn record_win(&mut self, ms: u64, assisted: bool) -> bool {
        self.won = self.won.saturating_add(1);
        let best = !assisted && ms > 0 && (self.best_ms == 0 || ms < self.best_ms);
        if best {
            self.best_ms = ms;
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field drawn as text (`*`: a mine), ready to play.
    fn field(rows: &[&str]) -> Game {
        let shape = Shape { w: rows[0].len() as u8, h: rows.len() as u8, mines: rows.iter().flat_map(|r| r.bytes()).filter(|b| *b == b'*').count() as u16 };
        let mut g = Game::new(Level::Custom, shape);
        let mines: Vec<u16> = rows.iter().flat_map(|r| r.bytes()).enumerate().filter(|(_, b)| *b == b'*').map(|(i, _)| i as u16).collect();
        g.set_mines(&mines);
        g
    }

    #[test]
    fn the_first_click_is_safe_and_opens_an_area_on_every_level() {
        let crowded = Shape::custom(6, 6, 999);
        assert_eq!(crowded.mines, 27);
        for shape in Level::ALL.into_iter().filter_map(Level::shape).chain([crowded, Shape::custom(30, 24, 711)]) {
            for seed in 0..40u64 {
                let first = (seed as usize * 37) % shape.cells();
                let mut g = Game::new(Level::Custom, shape);
                g.lay(first, seed);
                assert_eq!((0..g.len()).filter(|c| g.mine(*c)).count(), usize::from(shape.mines), "{shape:?}");
                assert_eq!(g.near(first), 0);
                assert!(g.open(first));
                assert!(!matches!(g.state, State::Lost(_)));
                assert!(usize::from(g.opened) > shape.around(first).count(), "the area around it opened");
                assert!(g.valid(), "{shape:?} {seed}");
            }
        }
    }

    #[test]
    fn numbers_count_the_mines_around_them() {
        let g = field(&["*....*", "......", "..*...", "......", "......", "*....."]);
        assert_eq!([g.near(1), g.near(7), g.near(9), g.near(14), g.near(24), g.near(35)], [1, 2, 1, 0, 1, 0]);
        assert!(g.valid());
    }

    #[test]
    fn an_empty_field_opens_in_one_go_up_to_its_numbers_and_around_flags() {
        let mut g = field(&["......", "......", "......", "......", "......", ".....*"]);
        assert!(g.set_mark(0, Mark::Flag));
        assert!(g.set_mark(1, Mark::Ask));
        assert!(g.open(20));
        assert_eq!(g.face(0), Face::Flag, "a flag is never opened over");
        assert_eq!(g.face(1), Face::Open(0), "a question mark is");
        assert_eq!(g.state, State::Playing);
        assert!(g.set_mark(0, Mark::None) && g.open(0));
        assert_eq!(g.state, State::Won);
        assert_eq!((g.face(35), g.left()), (Face::Flag, 0), "the mine gets its flag");
        assert!(g.valid());
        // The largest field, all but empty: no recursion to run out of.
        let mut big = Game::new(Level::Custom, Shape::custom(30, 24, 1));
        big.lay(0, 3);
        big.open(0);
        assert!(usize::from(big.opened) >= MAX_CELLS - 9);
    }

    #[test]
    fn a_chord_opens_the_rest_and_a_wrong_flag_costs_the_game() {
        let rows = ["*.....", "......", "......", "......", "......", ".....*"];
        let mut g = field(&rows);
        assert!(g.open(7));
        assert!(!g.chord(7), "its flag is missing");
        assert!(!g.chordable(0) && !g.chord(0), "a closed cell");
        g.set_mark(0, Mark::Flag);
        assert!(g.chord(7));
        assert!([1, 2, 6, 8, 14].iter().all(|c| g.is_open(*c)));
        assert!(!g.chord(7), "nothing left to open");
        assert!(g.valid());

        let mut g = field(&rows);
        g.open(7);
        g.set_mark(1, Mark::Flag);
        assert!(g.chord(7));
        assert_eq!(g.state, State::Lost(0));
        assert_eq!((g.face(0), g.face(1), g.face(35)), (Face::Blast, Face::WrongFlag, Face::Mine));
        assert!(g.is_open(6), "the safe neighbours still opened");
        assert!(g.valid());
    }

    #[test]
    fn marks_cycle_and_never_reach_open_cells() {
        let mut g = Game::new(Level::Beginner, Level::Beginner.shape().unwrap());
        assert!(g.cycle_mark(4, true));
        assert_eq!((g.mark(4), g.left()), (Mark::Flag, 9));
        assert!(g.cycle_mark(4, true));
        assert_eq!((g.mark(4), g.left()), (Mark::Ask, 10));
        assert!(g.cycle_mark(4, true) && g.cycle_mark(4, false) && g.cycle_mark(4, false));
        assert_eq!(g.mark(4), Mark::None, "no question marks when they are off");
        assert!(g.valid());
        g.set_mark(80, Mark::Flag);
        g.lay(0, 1);
        assert_eq!(g.mark(80), Mark::Flag, "marks set before the first click stay");
        g.open(0);
        assert!(!g.cycle_mark(0, true) && !g.cycle_mark(999, true));
        assert!(g.valid());
    }

    #[test]
    fn a_losing_click_can_be_taken_back_without_a_record() {
        let mut g = field(&["*.....", "......", "......", "......", "......", ".....*"]);
        assert!(!g.take_back());
        assert!(g.open(0) && g.state == State::Lost(0));
        assert!(!g.open(3) && !g.cycle_mark(3, true), "the game is over");
        assert!(g.take_back() && g.state == State::Playing && g.assisted);
        assert_eq!(g.face(0), Face::Closed, "the mine is hidden again");
        g.open(20);
        assert_eq!(g.state, State::Won);
        let mut s = Stats::default();
        assert!(!s.record_win(10, g.assisted));
        assert_eq!((s.won, s.best_ms), (1, 0));
        assert!(!s.record_win(0, false) && s.best_ms == 0, "a clock that never ran is no time");
        assert!(s.record_win(900, false) && !s.record_win(901, false) && !s.record_win(0, false));
    }

    #[test]
    fn mines_stay_hidden_until_the_game_is_lost() {
        let mut g = Game::new(Level::Expert, Level::Expert.shape().unwrap());
        g.lay(100, 5);
        g.open(100);
        assert!((0..g.len()).all(|c| !matches!(g.face(c), Face::Mine | Face::Blast | Face::WrongFlag)));
    }
}
