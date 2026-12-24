//! Fields that never need a guess.
//!
//! [`solves`] plays a field from its first click with what a careful player
//! works out: a number that has all its mines, a number that needs every
//! closed neighbour, two numbers whose neighbourhoods overlap, and the
//! count of mines left. [`lay`] deals a field, and where the player would
//! get stuck moves one mine away and tries again, until the whole field can
//! be worked out. The result is always played through from the start, so a
//! field marked as guess-free is one. The work is bounded: a field too
//! crowded to manage is dealt as it is, and says so.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::super::rng::Rng;
use super::board::{Game, MAX_CELLS, Shape};

/// Fields tried before settling for an ordinary one, and mines moved in
/// each before dealing afresh.
const DEALS: u32 = 60;
const REPAIRS: u32 = 60;

/// What the player knows about a cell.
#[derive(Copy, Clone, PartialEq, Eq)]
enum Known {
    Closed,
    Open,
    Mine,
}

struct Player<'a> {
    game: &'a Game,
    known: [Known; MAX_CELLS],
    /// Closed cells, and mines not placed yet.
    closed: u16,
    mines: u16,
}

/// The window two overlapping neighbourhoods are compared in: 7 × 7 cells
/// around the first number.
const WINDOW: i32 = 7;
/// How far apart two numbers can be and still share a neighbour.
const REACH: i32 = 2;

impl<'a> Player<'a> {
    fn new(game: &'a Game) -> Self {
        Self { game, known: [Known::Closed; MAX_CELLS], closed: game.len() as u16, mines: game.shape.mines }
    }

    fn open(&mut self, first: usize) {
        let mut stack = [0u16; MAX_CELLS];
        let mut top = 0;
        let mut push = |known: &mut [Known; MAX_CELLS], c: usize, stack: &mut [u16; MAX_CELLS], top: &mut usize| {
            if known[c] == Known::Closed {
                known[c] = Known::Open;
                self.closed -= 1;
                stack[*top] = c as u16;
                *top += 1;
            }
        };
        push(&mut self.known, first, &mut stack, &mut top);
        while top > 0 {
            top -= 1;
            let c = usize::from(stack[top]);
            if self.game.near(c) == 0 {
                for a in self.game.shape.around(c) {
                    push(&mut self.known, a, &mut stack, &mut top);
                }
            }
        }
    }

    fn place(&mut self, cell: usize) {
        if self.known[cell] == Known::Closed {
            self.known[cell] = Known::Mine;
            self.closed -= 1;
            self.mines -= 1;
        }
    }

    /// An open number's closed neighbours, as bits of the window around
    /// `(cx, cy)`, and how many mines are among them.
    fn number(&self, cell: usize, cx: i32, cy: i32) -> (u64, u32) {
        let w = i32::from(self.game.shape.w);
        let (mut bits, mut placed) = (0u64, 0);
        for a in self.game.shape.around(cell) {
            match self.known[a] {
                Known::Closed => {
                    let (dx, dy) = (a as i32 % w - cx + REACH + 1, a as i32 / w - cy + REACH + 1);
                    bits |= 1 << (dy * WINDOW + dx);
                }
                Known::Mine => placed += 1,
                Known::Open => {}
            }
        }
        (bits, u32::from(self.game.near(cell)) - placed)
    }

    /// Opens (`safe`) or places a mine in every cell of `bits`.
    fn settle(&mut self, bits: u64, cx: i32, cy: i32, safe: bool) {
        let w = i32::from(self.game.shape.w);
        let mut rest = bits;
        while rest != 0 {
            let b = rest.trailing_zeros() as i32;
            rest &= rest - 1;
            let cell = ((cy + b / WINDOW - REACH - 1) * w + cx + b % WINDOW - REACH - 1) as usize;
            if safe {
                self.open(cell);
            } else {
                self.place(cell);
            }
        }
    }

    /// One pass over the open numbers; `pairs`: compare neighbours too.
    fn pass(&mut self, pairs: bool) -> bool {
        let (w, h) = (i32::from(self.game.shape.w), i32::from(self.game.shape.h));
        let mut moved = false;
        for cell in 0..self.game.len() {
            if self.known[cell] != Known::Open || self.game.near(cell) == 0 {
                continue;
            }
            let (cx, cy) = (cell as i32 % w, cell as i32 / w);
            let (bits, mines) = self.number(cell, cx, cy);
            if bits == 0 {
                continue;
            }
            if mines == 0 || mines == bits.count_ones() {
                self.settle(bits, cx, cy, mines == 0);
                moved = true;
                continue;
            }
            if !pairs {
                continue;
            }
            for (x, y) in (-REACH..=REACH).flat_map(|dy| (-REACH..=REACH).map(move |dx| (cx + dx, cy + dy))) {
                if !(0..w).contains(&x) || !(0..h).contains(&y) || (x, y) == (cx, cy) {
                    continue;
                }
                let other = (y * w + x) as usize;
                if self.known[other] != Known::Open || self.game.near(other) == 0 {
                    continue;
                }
                let (theirs, their_mines) = self.number(other, cx, cy);
                let (ours_only, theirs_only) = (bits & !theirs, theirs & !bits);
                // Our extra mines fill every cell only we touch: those are
                // mines, and the cells only they touch are safe.
                if bits & theirs != 0 && ours_only | theirs_only != 0 && mines == their_mines + ours_only.count_ones() {
                    self.settle(theirs_only, cx, cy, true);
                    self.settle(ours_only, cx, cy, false);
                    moved = true;
                    break;
                }
            }
        }
        moved
    }

    /// The count of mines left decides the closed cells.
    fn count(&mut self) -> bool {
        if self.closed == 0 || (self.mines != 0 && self.mines != self.closed) {
            return false;
        }
        let safe = self.mines == 0;
        for c in 0..self.game.len() {
            if self.known[c] == Known::Closed {
                if safe { self.open(c) } else { self.place(c) }
            }
        }
        true
    }

    /// Plays on until nothing more follows; whether the field is finished.
    fn run(&mut self) -> bool {
        while self.closed > 0 && (self.pass(false) || self.pass(true) || self.count()) {}
        self.closed == 0
    }
}

/// Whether `game` can be finished from a first click on `first` without a
/// guess.
pub fn solves(game: &Game, first: usize) -> bool {
    let mut p = Player::new(game);
    p.open(first);
    p.run()
}

/// Moves one mine the stuck player is up against somewhere they can't see
/// yet (`None`: there is no such mine or no such place).
fn repair(mines: &mut [u16], stuck: &Player, first: usize, rng: &mut Rng) -> Option<()> {
    let shape: Shape = stuck.game.shape;
    let seen = |c: usize| shape.around(c).any(|a| stuck.known[a] == Known::Open);
    let pick = |rng: &mut Rng, test: &dyn Fn(usize) -> bool| {
        let n = (0..shape.cells()).filter(|c| test(*c)).count() as u32;
        (n > 0).then(|| rng.below(n)).and_then(|k| (0..shape.cells()).filter(|c| test(*c)).nth(k as usize))
    };
    let closed = |c: usize| stuck.known[c] == Known::Closed;
    let from = pick(rng, &|c| closed(c) && stuck.game.mine(c) && seen(c)).or_else(|| pick(rng, &|c| closed(c) && stuck.game.mine(c)))?;
    let clear = |c: usize| c != first && !shape.around(first).any(|a| a == c);
    let to = pick(rng, &|c| closed(c) && !stuck.game.mine(c) && !seen(c) && clear(c)).or_else(|| pick(rng, &|c| !stuck.game.mine(c) && clear(c)))?;
    *mines.iter_mut().find(|m| usize::from(**m) == from)? = to as u16;
    Some(())
}

/// How long [`lay`] may look (an ordinary processor tries everything it
/// would in half of it): past it an ordinary field is dealt.
const BUDGET: Duration = Duration::from_millis(2500);

/// Lays `game`'s mines away from `first` so that it never needs a guess,
/// if such a field turns up in time ([`Game::no_guess`]); else an ordinary
/// one. The same seed deals the same field. It ends at once when `stop`
/// is set: nobody waits for the field any more.
pub fn lay(game: &mut Game, first: usize, seed: u64, stop: &AtomicBool) {
    let until = Instant::now() + BUDGET;
    lay_until(game, first, seed, || stop.load(Ordering::Relaxed) || Instant::now() >= until);
}

/// [`lay`], trying until `over` says so.
fn lay_until(game: &mut Game, first: usize, seed: u64, mut over: impl FnMut() -> bool) {
    let mut rng = Rng::new(seed);
    let mut plain = game.clone();
    plain.lay(first, seed);
    let mut mines = Vec::with_capacity(usize::from(game.shape.mines));
    'deals: for _ in 0..DEALS {
        game.lay(first, rng.next_u64());
        mines.clear();
        mines.extend((0..game.len()).filter(|c| game.mine(*c)).map(|c| c as u16));
        for _ in 0..REPAIRS {
            if over() {
                break 'deals;
            }
            let mut p = Player::new(game);
            p.open(first);
            if p.run() {
                game.no_guess = true;
                return;
            }
            if repair(&mut mines, &p, first, &mut rng).is_none() {
                break;
            }
            game.set_mines(&mines);
        }
    }
    *game = plain;
}

#[cfg(test)]
mod tests {
    use super::super::board::{Level, State};
    use super::*;

    fn field(rows: &[&str]) -> Game {
        let cells: Vec<u8> = rows.iter().flat_map(|r| r.bytes()).collect();
        let mines: Vec<u16> = cells.iter().enumerate().filter(|(_, b)| **b == b'*').map(|(i, _)| i as u16).collect();
        let mut g = Game::new(Level::Custom, Shape { w: rows[0].len() as u8, h: rows.len() as u8, mines: mines.len() as u16 });
        g.set_mines(&mines);
        g
    }

    #[test]
    fn overlapping_numbers_are_worked_out_and_a_coin_flip_is_not() {
        // 1-2-1 against a wall: only the pair rule opens the middle.
        assert!(solves(&field(&["..*.*..", ".......", ".......", ".......", ".......", "......."]), 38));
        // Three safe cells and a mine behind a wall of mines.
        let flip = field(&["*.*...", "..*...", "***...", "......", "......", "......"]);
        assert!(!solves(&flip, 35), "nothing tells the walled-in cells apart");
    }

    /// Whatever the solver opens is safe: it never opens a mine, so a
    /// field it finishes really was finished by reasoning.
    #[test]
    fn the_player_never_opens_a_mine_or_places_one_wrongly() {
        for (level, seeds) in [(Level::Beginner, 200), (Level::Intermediate, 60), (Level::Expert, 40)] {
            for seed in 0..seeds {
                let mut g = Game::new(level, level.shape().unwrap());
                g.lay(5, seed);
                let mut p = Player::new(&g);
                p.open(5);
                p.run();
                for (c, known) in p.known.iter().enumerate() {
                    match known {
                        Known::Open => assert!(!g.mine(c), "{level:?} {seed}: opened a mine"),
                        Known::Mine => assert!(g.mine(c), "{level:?} {seed}: flagged a safe cell"),
                        Known::Closed => {}
                    }
                }
            }
        }
    }

    /// [`lay`] with `tries` fields to try, however slow the machine is.
    fn lay_in(tries: usize, game: &mut Game, first: usize, seed: u64) {
        let mut left = tries;
        lay_until(game, first, seed, || {
            let over = left == 0;
            left = left.saturating_sub(1);
            over
        });
    }

    #[test]
    fn classic_fields_come_out_guess_free_and_keep_the_first_click_open() {
        const TRIES: usize = 1_000;
        for level in [Level::Beginner, Level::Intermediate, Level::Expert] {
            let shape = level.shape().unwrap();
            for seed in 0..12u64 {
                let first = (seed as usize * 53) % shape.cells();
                let mut g = Game::new(level, shape);
                lay_in(TRIES, &mut g, first, seed);
                assert!(g.no_guess, "{level:?} {seed}");
                assert!(solves(&g, first) && g.near(first) == 0 && !g.mine(first));
                assert!(g.valid());
                let mut again = Game::new(level, shape);
                lay_in(TRIES, &mut again, first, seed);
                assert_eq!(g, again, "a seed deals one field");
            }
        }
    }

    #[test]
    fn a_crowded_field_is_dealt_as_it_is_and_says_so() {
        let mut g = Game::new(Level::Custom, Shape::custom(30, 24, 700));
        lay_in(20, &mut g, 0, 1);
        assert!(!g.no_guess && g.valid() && g.state == State::Playing);
    }

    /// A field nobody waits for any more is not worked out: 350 mines on
    /// the largest one take over a second to try.
    #[test]
    fn a_field_no_longer_wanted_stops_at_once_and_is_still_a_field() {
        let mut g = Game::new(Level::Custom, Shape::custom(30, 24, 350));
        lay(&mut g, 40, 1, &AtomicBool::new(true));
        assert!(!g.no_guess && g.valid() && g.near(40) == 0 && !g.mine(40));
        let mut plain = Game::new(Level::Custom, Shape::custom(30, 24, 350));
        plain.lay(40, 1);
        assert_eq!(g, plain, "the ordinary field of that seed");
    }

    /// `cargo test --release -p mandara-ui guess_free_timing -- --ignored --nocapture`
    #[test]
    #[ignore = "prints timings"]
    fn guess_free_timing() {
        for level in [Level::Beginner, Level::Intermediate, Level::Expert] {
            let mut times: Vec<_> = (0..50u64)
                .map(|seed| {
                    let mut g = Game::new(level, level.shape().unwrap());
                    let t = std::time::Instant::now();
                    lay(&mut g, 40, seed, &AtomicBool::new(false));
                    t.elapsed()
                })
                .collect();
            times.sort();
            eprintln!("{level:?}: median {:?}, slowest {:?}", times[25], times[49]);
        }
    }
}
