//! Number slide's rules: tiles 1 to n²−1 and one gap on an n × n board,
//! slid into reading order. A move slides one tile, or every tile between
//! it and the gap when they share a row or a column.
//!
//! Every shuffle can be solved. A slide swaps the gap with a neighbour, so
//! it keeps one parity: the number of inversions on an odd board, and the
//! inversions plus the gap's row (counted from the bottom) on an even one.
//! Half of all arrangements have the solved board's parity; a shuffle that
//! landed in the other half swaps two tiles, which moves it over
//! ([`solvable`], and the tests walk every 3 × 3 board).

use serde::{Deserialize, Serialize};

use super::super::dealt::Dealt;
use super::super::rng::Rng;
use super::super::tiles::board::Dir;

pub const MIN_SIDE: u8 = 3;
pub const MAX_SIDE: u8 = 8;
pub const DEFAULT_SIDE: u8 = 4;
/// Board sizes on offer.
pub const SIZES: usize = (MAX_SIDE - MIN_SIDE + 1) as usize;
pub const MAX_CELLS: usize = MAX_SIDE as usize * MAX_SIDE as usize;
/// Moves that can be taken back; the oldest half goes when it is full.
const MAX_UNDO: usize = 512;

pub fn clamp_side(side: u8) -> u8 {
    side.clamp(MIN_SIDE, MAX_SIDE)
}

/// A size's place in the records.
pub fn size_index(side: u8) -> usize {
    usize::from(clamp_side(side) - MIN_SIDE)
}

/// One size's records.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub played: u32,
    pub won: u32,
    /// Fastest win (0: none yet).
    pub best_ms: u64,
    /// Fewest moves of a win (0: none yet).
    pub best_moves: u32,
}

impl Stats {
    /// Notes a win; whether it is the fastest so far. A clock that never
    /// ran (nobody was looking: a command played) is no time.
    pub fn record_win(&mut self, ms: u64, moves: u32) -> bool {
        self.won = self.won.saturating_add(1);
        if self.best_moves == 0 || moves < self.best_moves {
            self.best_moves = moves;
        }
        let best = ms > 0 && (self.best_ms == 0 || ms < self.best_ms);
        if best {
            self.best_ms = ms;
        }
        best
    }
}

/// A board: tile numbers in reading order, 0 the gap.
pub type Cells = [u8; MAX_CELLS];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub side: u8,
    pub cells: Cells,
    pub moves: u32,
    pub won: bool,
    /// It counts among the games played, once, however often the first
    /// move is taken back.
    pub counted: bool,
    /// Its size was picked in the game, not taken from the settings.
    pub picked: bool,
    /// Where the gap was before each move, oldest first.
    pub undo: Vec<u8>,
}

/// The finished board.
pub fn solved(side: u8) -> Cells {
    let n = usize::from(side) * usize::from(side);
    let mut cells = [0; MAX_CELLS];
    for (i, c) in cells[..n - 1].iter_mut().enumerate() {
        *c = i as u8 + 1;
    }
    cells
}

/// Whether slides alone can finish `cells` (see the module's notes).
pub fn solvable(cells: &[u8], side: u8) -> bool {
    let inversions: usize = cells.iter().enumerate().filter(|(_, a)| **a != 0).map(|(i, a)| cells[i + 1..].iter().filter(|b| **b != 0 && *b < a).count()).sum();
    if side % 2 == 1 {
        return inversions.is_multiple_of(2);
    }
    let Some(gap) = cells.iter().position(|c| *c == 0) else { return false };
    let from_bottom = usize::from(side) - gap / usize::from(side);
    (inversions + from_bottom) % 2 == 1
}

impl Dealt for Game {
    type Kind = u8;

    fn kind(&self) -> Self::Kind {
        self.side
    }

    fn picked(&self) -> bool {
        self.picked
    }

    fn touched(&self) -> bool {
        self.moves > 0
    }
}

impl Game {
    /// A shuffled board of `side` that can be solved and isn't already.
    pub fn new(side: u8, seed: u64) -> Self {
        let side = clamp_side(side);
        let n = usize::from(side) * usize::from(side);
        let mut rng = Rng::new(seed);
        let mut cells = solved(side);
        while cells == solved(side) {
            rng.shuffle(&mut cells[..n]);
            if !solvable(&cells[..n], side) {
                // Any swap of two tiles moves the board to the other half.
                let mut tiles = (0..n).filter(|i| cells[*i] != 0);
                if let (Some(a), Some(b)) = (tiles.next(), tiles.next()) {
                    cells.swap(a, b);
                }
            }
        }
        Self { side, cells, moves: 0, won: false, counted: false, picked: false, undo: Vec::new() }
    }

    pub fn len(&self) -> usize {
        usize::from(self.side) * usize::from(self.side)
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn gap(&self) -> usize {
        self.cells[..self.len()].iter().position(|c| *c == 0).unwrap_or(0)
    }

    /// Whether the tile in `cell` is where it belongs.
    pub fn in_place(&self, cell: usize) -> bool {
        self.cells[cell] != 0 && usize::from(self.cells[cell]) == cell + 1
    }

    /// Tiles where they belong.
    pub fn placed(&self) -> usize {
        (0..self.len()).filter(|i| self.in_place(*i)).count()
    }

    /// The tile in the row or column of the gap that [`Self::slide`] moves.
    fn neighbour(&self, dir: Dir, whole_line: bool) -> Option<usize> {
        let n = usize::from(self.side);
        let (r, c) = (self.gap() / n, self.gap() % n);
        // The tiles that can move `dir` sit on the gap's other side.
        let room = match dir {
            Dir::Left => n - 1 - c,
            Dir::Right => c,
            Dir::Up => n - 1 - r,
            Dir::Down => r,
        };
        let far = if whole_line { room } else { room.min(1) };
        (far > 0).then(|| match dir {
            Dir::Left => r * n + c + far,
            Dir::Right => r * n + c - far,
            Dir::Up => (r + far) * n + c,
            Dir::Down => (r - far) * n + c,
        })
    }

    /// Moves the gap to `cell`, sliding every tile between; whether it could.
    fn shift(&mut self, cell: usize) -> bool {
        let n = usize::from(self.side);
        let gap = self.gap();
        if cell >= self.len() || cell == gap {
            return false;
        }
        let step: isize = if cell / n == gap / n {
            if cell > gap { 1 } else { -1 }
        } else if cell % n == gap % n {
            if cell > gap { n as isize } else { -(n as isize) }
        } else {
            return false;
        };
        let mut at = gap;
        while at != cell {
            let next = at.wrapping_add_signed(step);
            self.cells.swap(at, next);
            at = next;
        }
        true
    }

    /// Slides the tile in `cell` (and those between it and the gap) toward
    /// the gap, as one move; whether anything moved.
    pub fn tap(&mut self, cell: usize) -> bool {
        let gap = self.gap();
        if self.won || !self.shift(cell) {
            return false;
        }
        if self.undo.len() >= MAX_UNDO {
            self.undo.drain(..MAX_UNDO / 2);
        }
        self.undo.push(gap as u8);
        self.moves = self.moves.saturating_add(1);
        self.won = self.cells == solved(self.side);
        true
    }

    /// Notes that the game was played; whether that is new.
    pub fn count(&mut self) -> bool {
        self.moves > 0 && !std::mem::replace(&mut self.counted, true)
    }

    /// Slides one tile (`whole_line`: every tile beside the gap) in `dir`.
    pub fn slide(&mut self, dir: Dir, whole_line: bool) -> bool {
        self.neighbour(dir, whole_line).is_some_and(|cell| self.tap(cell))
    }

    /// Takes the last move back.
    pub fn take_back(&mut self) -> bool {
        if self.won {
            return false;
        }
        let Some(gap) = self.undo.pop() else { return false };
        self.shift(usize::from(gap));
        self.moves = self.moves.saturating_sub(1);
        true
    }

    /// Whether this is a board play can reach (a save file is checked).
    pub fn valid(&self) -> bool {
        if clamp_side(self.side) != self.side {
            return false;
        }
        let n = self.len();
        let mut seen = 0u64;
        for &c in &self.cells[..n] {
            if usize::from(c) >= n || seen & (1 << c) != 0 {
                return false;
            }
            seen |= 1 << c;
        }
        self.cells[n..].iter().all(|c| *c == 0) && solvable(&self.cells[..n], self.side) && self.won == (self.cells == solved(self.side))
    }

    /// Whether every step back is one the gap can take, from where it is now
    /// (a save file is checked).
    pub fn can_go_back(&self) -> bool {
        let n = usize::from(self.side);
        let mut gap = self.gap();
        self.undo.len() <= MAX_UNDO
            && self.undo.len() as u64 <= self.moves.into()
            && self.undo.iter().rev().all(|to| {
                let from = std::mem::replace(&mut gap, usize::from(*to));
                gap < self.len() && gap != from && (gap / n == from / n || gap % n == from % n)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every board slides can reach on 3 × 3 is counted by walking them
    /// all, and exactly those are the ones the parity rule accepts.
    #[test]
    fn the_parity_rule_is_exactly_what_slides_can_reach_on_3x3() {
        let key = |c: &[u8]| c.iter().fold(0u32, |k, &v| k * 9 + u32::from(v));
        let start = solved(3);
        let mut seen = std::collections::HashSet::from([key(&start[..9])]);
        let mut queue = vec![start];
        while let Some(cells) = queue.pop() {
            assert!(solvable(&cells[..9], 3));
            for dir in Dir::ALL {
                let mut g = Game { side: 3, cells, moves: 0, won: false, counted: false, picked: false, undo: Vec::new() };
                if g.slide(dir, false) && seen.insert(key(&g.cells[..9])) {
                    queue.push(g.cells);
                }
            }
        }
        // 9! / 2 boards: half of all arrangements, and the rule is even-handed.
        assert_eq!(seen.len(), 181_440);
    }

    #[test]
    fn walks_stay_solvable_and_a_swap_leaves_the_reachable_half_at_every_size() {
        for side in MIN_SIDE..=MAX_SIDE {
            let mut rng = Rng::new(u64::from(side));
            let mut g = Game { side, cells: solved(side), moves: 0, won: false, counted: false, picked: false, undo: Vec::new() };
            for _ in 0..500 {
                g.slide(Dir::ALL[rng.below(4) as usize], rng.below(2) == 0);
                g.won = false;
                let n = g.len();
                assert!(solvable(&g.cells[..n], side), "{side}: {:?}", &g.cells[..n]);
                let mut other = g.cells;
                let mut tiles = (0..n).filter(|i| other[*i] != 0);
                let (a, b) = (tiles.next().unwrap(), tiles.next_back().unwrap());
                other.swap(a, b);
                assert!(!solvable(&other[..n], side), "{side}: a swap is out of reach");
            }
        }
    }

    #[test]
    fn every_shuffle_can_be_solved_and_is_not_solved_yet() {
        for side in MIN_SIDE..=MAX_SIDE {
            for seed in 0..300 {
                let g = Game::new(side, seed);
                assert!(g.valid() && !g.won, "{side} {seed}");
                assert_ne!(g.cells, solved(side));
            }
            assert_eq!(Game::new(side, 9).cells, Game::new(side, 9).cells, "a seed deals one board");
        }
        // Both halves of the shuffle are met, so the repair is exercised.
        let raw = |seed| {
            let mut c = solved(4);
            Rng::new(seed).shuffle(&mut c[..16]);
            solvable(&c[..16], 4)
        };
        assert!((0..50).any(raw) && !(0..50).all(raw));
    }

    #[test]
    fn a_tap_slides_the_whole_line_as_one_move_and_undo_brings_it_back() {
        let mut g = Game { side: 4, cells: solved(4), moves: 0, won: false, counted: false, picked: false, undo: Vec::new() };
        let before = g.cells;
        assert!(g.tap(12), "the far end of the gap's row");
        assert_eq!(&g.cells[12..16], &[0, 13, 14, 15]);
        assert_eq!(g.moves, 1);
        assert!(g.tap(0), "then the far end of its column");
        assert_eq!([g.cells[0], g.cells[4], g.cells[8], g.cells[12]], [0, 1, 5, 9]);
        assert!(!g.tap(5), "neither in the row nor in the column");
        assert!(!g.tap(0), "the gap itself");
        assert!(!g.tap(99));
        assert!(g.take_back() && g.take_back() && !g.take_back());
        assert_eq!((g.cells, g.moves), (before, 0));
    }

    #[test]
    fn arrows_move_the_tile_beside_the_gap() {
        let mut g = Game { side: 3, cells: solved(3), moves: 0, won: false, counted: false, picked: false, undo: Vec::new() };
        assert!(!g.slide(Dir::Left, false) && !g.slide(Dir::Up, false), "the gap is in the corner");
        assert!(g.slide(Dir::Right, false));
        assert_eq!(&g.cells[6..9], &[7, 0, 8]);
        assert!(g.slide(Dir::Down, true));
        assert_eq!([g.cells[1], g.cells[4], g.cells[7]], [0, 2, 5]);
    }

    #[test]
    fn the_last_slide_wins_and_the_board_then_rests() {
        let mut g = Game { side: 3, cells: solved(3), moves: 0, won: false, counted: false, picked: false, undo: Vec::new() };
        g.slide(Dir::Right, false);
        assert!(!g.won);
        assert!(g.slide(Dir::Left, false) && g.won);
        assert!(!g.slide(Dir::Right, false) && !g.take_back(), "a finished board stays finished");
        assert_eq!(g.placed(), 8);
        let mut s = Stats::default();
        assert!(s.record_win(9_000, 40));
        assert!(!s.record_win(12_000, 30));
        assert!(!s.record_win(0, 28), "a clock that never ran is no time");
        assert_eq!((s.won, s.best_ms, s.best_moves), (3, 9_000, 28));
    }

    #[test]
    fn a_game_counts_once_however_often_its_first_move_is_taken_back() {
        let mut g = Game::new(4, 3);
        assert!(!g.count(), "not played yet");
        let dir = Dir::ALL.into_iter().find(|d| g.clone().slide(*d, false)).unwrap();
        g.slide(dir, false);
        assert!(g.count() && !g.count());
        g.take_back();
        g.slide(dir, false);
        assert_eq!((g.moves, g.count()), (1, false));
    }

    #[test]
    fn the_undo_list_stays_bounded() {
        let mut g = Game::new(3, 1);
        for i in 0..5_000 {
            g.won = false;
            g.slide(Dir::ALL[i % 4], false);
        }
        assert!(g.undo.len() <= MAX_UNDO);
    }
}
