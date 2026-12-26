//! The picture puzzle's rules.
//!
//! The picture is a grid of square cells, one piece each. Lengths are in
//! units of 1/1000 cell from the picture's top-left corner. A piece's place
//! is a quarter turn and an offset: its centre lies at `turn(home) +
//! offset`. Pieces that belong together have the same turn and offset, so
//! joining is comparing two offsets, a joined group moves as one offset,
//! and the picture is finished when every offset is zero, upright.
//!
//! Pieces wait in the tray in shuffled order, lie loose on the table, or
//! are placed: a group that comes to rest where it belongs is fixed there.

use serde::{Deserialize, Serialize};

use super::super::dealt::Dealt;
use super::super::rng::Rng;

/// Units in a cell.
pub const CELL: i32 = 1000;
/// How far off a piece may be dropped and still snap (each way).
pub const SNAP: i32 = 280;
/// Piece counts on offer (about: the grid follows the picture's shape).
pub const COUNTS: [u16; 6] = [12, 24, 48, 96, 150, 300];
pub const DEFAULT_COUNT: usize = 1;
pub const MAX_PIECES: usize = 360;
/// Pictures longer than this are cropped to it.
const MAX_ASPECT: f32 = 3.0;
/// How a grid is chosen: a cropped picture against a different count.
const CROP_WEIGHT: f32 = 2.5;
/// The table the picture's frame lies on, in the panel's px, and the least
/// room around the frame.
pub const TABLE: (f32, f32) = (568.0, 400.0);
pub const TABLE_MARGIN: f32 = 12.0;
/// Moves that can be taken back.
const MAX_UNDO: usize = 24;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Tray,
    Table,
    /// Where it belongs, for good.
    Placed,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Offset from home, after the turn.
    pub at: (i32, i32),
    /// The lowest piece it is joined with (itself: none).
    pub group: u16,
    /// Clockwise quarter turns, 0 to 3.
    pub turn: u8,
    pub place: Place,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Before {
    pieces: Vec<Piece>,
    tray: Vec<u16>,
    loose: Vec<u16>,
    moves: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub cols: u8,
    pub rows: u8,
    /// Index in [`COUNTS`].
    pub count: u8,
    /// Cuts the outlines and shuffles the tray.
    pub seed: u64,
    /// Pieces were dealt turned.
    pub turned: bool,
    pub pieces: Vec<Piece>,
    /// Pieces in the tray, in order, and on the table, topmost last.
    pub tray: Vec<u16>,
    pub loose: Vec<u16>,
    pub moves: u32,
    /// It counts among the puzzles played, once, however often the first
    /// move is taken back.
    pub counted: bool,
    /// Its piece count or the turning was picked in the game, not taken from
    /// the settings.
    pub picked: bool,
    undo: Vec<Before>,
}

/// What a drop did.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// Joined other pieces, or found its place.
    pub snapped: bool,
    pub placed: bool,
}

/// The grid for about `count` pieces of a picture `aspect` wide for its
/// height: square cells, cropping as little as possible.
pub fn grid(count: u16, aspect: f32) -> (u8, u8) {
    let aspect = if aspect.is_finite() { aspect.clamp(1.0 / MAX_ASPECT, MAX_ASPECT) } else { 1.0 };
    let count = f32::from(count);
    let ideal = (count / aspect).sqrt();
    let mut best = ((2, 2), f32::MAX);
    for rows in (ideal * 0.6).floor().max(2.0) as u16..=(ideal * 1.6).ceil() as u16 {
        for cols in [(f32::from(rows) * aspect).floor(), (f32::from(rows) * aspect).ceil()] {
            let cols = cols.max(2.0) as u16;
            if usize::from(cols * rows) > MAX_PIECES {
                continue;
            }
            let crop = (f32::from(cols) / f32::from(rows) / aspect).ln().abs();
            let off = (f32::from(cols * rows) / count).ln().abs();
            let cost = crop * CROP_WEIGHT + off;
            if cost < best.1 {
                best = ((cols as u8, rows as u8), cost);
            }
        }
    }
    best.0
}

/// `p` turned clockwise by `turn` quarters around the origin.
pub fn turned(p: (i32, i32), turn: u8) -> (i32, i32) {
    match turn % 4 {
        0 => p,
        1 => (-p.1, p.0),
        2 => (-p.0, -p.1),
        _ => (p.1, -p.0),
    }
}

/// The px of a cell in the panel's table.
pub fn table_cell(cols: u8, rows: u8) -> f32 {
    ((TABLE.0 - 2.0 * TABLE_MARGIN) / f32::from(cols)).min((TABLE.1 - 2.0 * TABLE_MARGIN) / f32::from(rows))
}

/// The piece count and the turning.
impl Dealt for Game {
    type Kind = (u8, bool);

    fn kind(&self) -> Self::Kind {
        (self.count, self.turned)
    }

    fn picked(&self) -> bool {
        self.picked
    }

    fn touched(&self) -> bool {
        self.moves > 0
    }
}

impl Game {
    pub fn new(count: u8, (cols, rows): (u8, u8), seed: u64, turned: bool) -> Self {
        let n = u16::from(cols) * u16::from(rows);
        let mut rng = Rng::new(seed);
        let mut tray: Vec<u16> = (0..n).collect();
        rng.shuffle(&mut tray);
        let pieces = (0..n).map(|i| Piece { at: (0, 0), group: i, turn: if turned { rng.below(4) as u8 } else { 0 }, place: Place::Tray }).collect();
        Self { cols, rows, count, seed, turned, pieces, tray, loose: Vec::new(), moves: 0, counted: false, picked: false, undo: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.pieces.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// A piece's column and row in the picture.
    pub fn cell(&self, piece: usize) -> (i32, i32) {
        let cols = usize::from(self.cols);
        ((piece % cols) as i32, (piece / cols) as i32)
    }

    /// The centre of a piece where it belongs.
    pub fn home(&self, piece: usize) -> (i32, i32) {
        let (c, r) = self.cell(piece);
        (c * CELL + CELL / 2, r * CELL + CELL / 2)
    }

    /// The centre of a piece where it lies.
    pub fn centre(&self, piece: usize) -> (i32, i32) {
        let p = self.pieces[piece];
        let h = turned(self.home(piece), p.turn);
        (h.0 + p.at.0, h.1 + p.at.1)
    }

    /// A piece of the picture's border.
    pub fn is_edge(&self, piece: usize) -> bool {
        let (c, r) = self.cell(piece);
        c == 0 || r == 0 || c + 1 == i32::from(self.cols) || r + 1 == i32::from(self.rows)
    }

    pub fn placed(&self) -> usize {
        self.pieces.iter().filter(|p| p.place == Place::Placed).count()
    }

    pub fn won(&self) -> bool {
        self.pieces.iter().all(|p| p.place == Place::Placed)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && !self.won()
    }

    /// Where a piece is (`None`: this puzzle has no such piece).
    pub fn place(&self, piece: usize) -> Option<Place> {
        self.pieces.get(piece).map(|p| p.place)
    }

    /// The pieces joined with `piece`, itself included.
    pub fn members(&self, piece: usize) -> impl Iterator<Item = usize> + '_ {
        let group = self.pieces.get(piece).map(|p| p.group);
        self.pieces.iter().enumerate().filter(move |(_, p)| Some(p.group) == group).map(|(i, _)| i)
    }

    fn neighbours(&self, piece: usize) -> impl Iterator<Item = usize> + use<> {
        let (c, r) = self.cell(piece);
        let (cols, rows) = (i32::from(self.cols), i32::from(self.rows));
        [(1, 0), (-1, 0), (0, 1), (0, -1)].into_iter().map(move |(dx, dy)| (c + dx, r + dy)).filter(move |(c, r)| (0..cols).contains(c) && (0..rows).contains(r)).map(move |(c, r)| (r * cols + c) as usize)
    }

    /// How far from the frame's corner a centre may lie: anywhere on the
    /// table, which is larger than the frame.
    pub fn table(&self) -> ((i32, i32), (i32, i32)) {
        let cell = table_cell(self.cols, self.rows);
        let range = |table: f32, n: u8| {
            let around = ((table / cell - f32::from(n)) / 2.0 * CELL as f32) as i32;
            (-around, i32::from(n) * CELL + around)
        };
        (range(TABLE.0, self.cols), range(TABLE.1, self.rows))
    }

    fn remember(&mut self) {
        if self.undo.len() >= MAX_UNDO {
            self.undo.remove(0);
        }
        self.undo.push(Before { pieces: self.pieces.clone(), tray: self.tray.clone(), loose: self.loose.clone(), moves: self.moves });
        self.moves = self.moves.saturating_add(1);
    }

    fn movable(&self, piece: usize) -> bool {
        self.pieces.get(piece).is_some_and(|p| p.place != Place::Placed)
    }

    /// Puts `piece` (and all it is joined with) down with its centre at
    /// `to`, kept on the table; it snaps to its place and to its
    /// neighbours. `None`: a placed piece doesn't move.
    pub fn put(&mut self, piece: usize, to: (i32, i32)) -> Option<Dropped> {
        if !self.movable(piece) {
            return None;
        }
        self.remember();
        let (xs, ys) = self.table();
        let to = (to.0.clamp(xs.0, xs.1), to.1.clamp(ys.0, ys.1));
        let h = turned(self.home(piece), self.pieces[piece].turn);
        self.set_at(piece, (to.0 - h.0, to.1 - h.1));
        self.raise(piece);
        let done = self.settle(piece);
        self.bring_back();
        Some(done)
    }

    fn set_at(&mut self, piece: usize, at: (i32, i32)) {
        let group = self.pieces[piece].group;
        for p in self.pieces.iter_mut().filter(|p| p.group == group) {
            p.at = at;
            p.place = Place::Table;
        }
    }

    /// Lifts a group above the other loose pieces.
    fn raise(&mut self, piece: usize) {
        let group = self.pieces[piece].group;
        let pieces = &self.pieces;
        self.tray.retain(|p| pieces[usize::from(*p)].group != group);
        self.loose.retain(|p| pieces[usize::from(*p)].group != group);
        self.loose.extend((0..pieces.len()).filter(|i| pieces[*i].group == group).map(|i| i as u16));
    }

    /// Snaps a group home and to neighbours close enough, until nothing
    /// more is.
    fn settle(&mut self, piece: usize) -> Dropped {
        let near = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs() <= SNAP && (a.1 - b.1).abs() <= SNAP;
        let mut done = Dropped::default();
        loop {
            let me = self.pieces[piece];
            if me.turn == 0 && near(me.at, (0, 0)) {
                for p in self.pieces.iter_mut().filter(|p| p.group == me.group) {
                    p.at = (0, 0);
                    p.place = Place::Placed;
                }
                let pieces = &self.pieces;
                self.loose.retain(|p| pieces[usize::from(*p)].place == Place::Table);
                return Dropped { snapped: true, placed: true };
            }
            let next = self.members(piece).flat_map(|m| self.neighbours(m)).find(|q| {
                let q = &self.pieces[*q];
                q.group != me.group && q.place == Place::Table && q.turn == me.turn && near(q.at, me.at)
            });
            let Some(q) = next else { return done };
            let other = self.pieces[q];
            self.set_at(piece, other.at);
            let joined = me.group.min(other.group);
            for p in self.pieces.iter_mut().filter(|p| p.group == me.group || p.group == other.group) {
                p.group = joined;
            }
            self.raise(piece);
            done.snapped = true;
        }
    }

    /// Turns a piece, and all it is joined with around it, a quarter
    /// clockwise.
    pub fn turn(&mut self, piece: usize) -> Option<Dropped> {
        if !self.movable(piece) {
            return None;
        }
        self.remember();
        // The piece it turns around lies on the table, or the rest would
        // swing further out with every turn.
        let ((x0, x1), (y0, y1)) = self.table();
        let (centre, group) = (self.centre(piece), self.pieces[piece].group);
        let centre = (centre.0.clamp(x0, x1), centre.1.clamp(y0, y1));
        let turn = (self.pieces[piece].turn + 1) % 4;
        let h = turned(self.home(piece), turn);
        for p in self.pieces.iter_mut().filter(|p| p.group == group) {
            p.turn = turn;
        }
        if self.pieces[piece].place == Place::Tray {
            return Some(Dropped::default());
        }
        self.set_at(piece, (centre.0 - h.0, centre.1 - h.1));
        self.raise(piece);
        let done = self.settle(piece);
        self.bring_back();
        Some(done)
    }

    /// Puts a single loose piece back in the tray before `slot`; whether it
    /// could.
    pub fn to_tray(&mut self, piece: usize, slot: usize) -> bool {
        if !self.movable(piece) || self.members(piece).nth(1).is_some() {
            return false;
        }
        let was = self.tray.iter().position(|p| usize::from(*p) == piece);
        if was == Some(slot) {
            return false;
        }
        let moves = self.moves;
        self.remember();
        if was.is_some() {
            // Rearranging the tray isn't a move.
            self.moves = moves;
        }
        self.tray.retain(|p| usize::from(*p) != piece);
        self.loose.retain(|p| usize::from(*p) != piece);
        self.pieces[piece].place = Place::Tray;
        self.pieces[piece].at = (0, 0);
        self.tray.insert(slot.min(self.tray.len()), piece as u16);
        true
    }

    /// Takes the last move back.
    pub fn take_back(&mut self) -> bool {
        if self.won() {
            return false;
        }
        let Some(b) = self.undo.pop() else { return false };
        (self.pieces, self.tray, self.loose, self.moves) = (b.pieces, b.tray, b.loose, b.moves);
        true
    }

    /// How far a group reaches past the table at most: the picture's
    /// length.
    fn reach(&self) -> i32 {
        CELL * i32::from(self.cols.max(self.rows))
    }

    /// Whether a piece lies on the table, or as far past it as a group does
    /// that has one of its pieces there.
    fn within(&self, piece: usize) -> bool {
        let far = self.reach();
        let (at, lim) = (self.pieces[piece].at, far.unsigned_abs() * 4);
        at.0.unsigned_abs() < lim && at.1.unsigned_abs() < lim && {
            let (((x0, x1), (y0, y1)), c) = (self.table(), self.centre(piece));
            (x0 - far..=x1 + far).contains(&c.0) && (y0 - far..=y1 + far).contains(&c.1)
        }
    }

    /// Moves groups that lie too far out until their first piece is on the
    /// table again.
    fn bring_back(&mut self) {
        let ((x0, x1), (y0, y1)) = self.table();
        for i in 0..self.pieces.len() {
            let p = self.pieces[i];
            if p.place != Place::Table || self.within(i) {
                continue;
            }
            let first = self.members(i).next().unwrap_or(i);
            let h = turned(self.home(first), p.turn);
            let back = |h: i32, at: i32, from: i32, to: i32| h.saturating_add(at).clamp(from, to) - h;
            self.set_at(first, (back(h.0, p.at.0, x0, x1), back(h.1, p.at.1, y0, y1)));
        }
    }

    /// A table from a save, with pieces that lie too far out brought back
    /// (`None`: play can't reach it).
    pub fn checked(mut self) -> Option<Self> {
        self.sound().then(|| {
            self.bring_back();
            self
        })
    }

    /// Whether this is a table play can reach.
    #[cfg(test)]
    pub fn valid(&self) -> bool {
        self.sound() && (0..self.pieces.len()).all(|i| self.pieces[i].place != Place::Table || self.within(i))
    }

    /// [`Self::valid`], wherever the pieces lie.
    fn sound(&self) -> bool {
        let n = usize::from(self.cols) * usize::from(self.rows);
        if self.cols < 2 || self.rows < 2 || n > MAX_PIECES || self.pieces.len() != n || usize::from(self.count) >= COUNTS.len() {
            return false;
        }
        let mut seen = [false; MAX_PIECES];
        for (list, place) in [(&self.tray, Place::Tray), (&self.loose, Place::Table)] {
            for &p in list {
                let p = usize::from(p);
                if p >= n || self.pieces[p].place != place || std::mem::replace(&mut seen[p], true) {
                    return false;
                }
            }
        }
        self.pieces.iter().enumerate().all(|(i, p)| {
            let Some(lead) = self.pieces.get(usize::from(p.group)) else { return false };
            let together = usize::from(p.group) <= i && lead.group == p.group && lead.at == p.at && lead.turn == p.turn && lead.place == p.place;
            let spot = match p.place {
                Place::Tray => seen[i] && p.at == (0, 0) && usize::from(p.group) == i,
                Place::Placed => !seen[i] && p.at == (0, 0) && p.turn == 0,
                Place::Table => seen[i],
            };
            p.turn < 4 && together && spot
        })
    }
}

/// One piece count's records.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stats {
    pub played: u32,
    pub won: u32,
    /// Fastest finish (0: none yet).
    pub best_ms: u64,
}

impl Stats {
    /// Notes a finished puzzle; whether it is the fastest so far. A clock
    /// that never ran (nobody was looking: a command played) is no time.
    pub fn record_win(&mut self, ms: u64) -> bool {
        self.won = self.won.saturating_add(1);
        let best = ms > 0 && (self.best_ms == 0 || ms < self.best_ms);
        if best {
            self.best_ms = ms;
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Game {
        Game::new(0, (4, 3), 7, false)
    }

    /// A centre `(dx, dy)` away from where `piece` belongs.
    fn off(g: &Game, piece: usize, dx: i32, dy: i32) -> (i32, i32) {
        let h = g.home(piece);
        (h.0 + dx, h.1 + dy)
    }

    /// Turned around a piece far off the table, a long group swings even
    /// further out.
    #[test]
    fn turning_a_group_keeps_the_table_one_a_save_takes() {
        let mut g = Game::new(1, (6, 4), 3, true);
        for p in &mut g.pieces {
            p.turn = 0;
        }
        for c in 0..6 {
            g.put(c, off(&g, c, 0, 1500));
        }
        assert_eq!(g.members(0).count(), 6, "the top row is joined");
        let y = g.centre(5).1;
        g.put(5, (-9_000, y));
        assert!(g.valid());
        for _ in 0..4 {
            g.turn(0);
            assert!(g.valid(), "{:?}", g.pieces[0]);
        }
    }

    #[test]
    fn whatever_is_played_leaves_a_table_a_save_takes() {
        for seed in 0..60u64 {
            let mut rng = Rng::new(seed ^ 0xF00D);
            let grids = [(6, 4), (4, 6), (4, 3), (2, 12), (12, 2), (8, 6)];
            let (cols, rows) = grids[seed as usize % grids.len()];
            let mut g = Game::new(1, (cols, rows), seed, true);
            let n = u32::from(cols) * u32::from(rows);
            for step in 0..400 {
                let p = rng.below(n) as usize;
                let near = |rng: &mut Rng| rng.below(2 * SNAP as u32) as i32 - SNAP;
                match rng.below(8) {
                    0..=2 => drop(g.put(p, (rng.below(40_000) as i32 - 20_000, rng.below(40_000) as i32 - 20_000))),
                    // Beside a neighbour, turned the way it is.
                    3 | 4 => {
                        if let Some(q) = g.neighbours(p).find(|q| g.pieces[*q].place == Place::Table) {
                            for _ in 0..(4 + g.pieces[q].turn - g.pieces[p].turn) % 4 {
                                g.turn(p);
                            }
                            let (h, at) = (turned(g.home(p), g.pieces[q].turn), g.pieces[q].at);
                            g.put(p, (h.0 + at.0 + near(&mut rng), h.1 + at.1 + near(&mut rng)));
                        }
                    }
                    5 => drop(g.turn(p)),
                    6 => drop(g.to_tray(p, rng.below(n) as usize)),
                    _ => drop(g.take_back()),
                }
                assert!(g.valid(), "seed {seed}, step {step}: piece {p}");
            }
        }
    }

    #[test]
    fn grids_follow_the_picture_and_crop_little() {
        assert_eq!(grid(12, 4.0 / 3.0), (4, 3));
        assert_eq!(grid(24, 1.5), (6, 4));
        assert_eq!(grid(150, 1.5), (15, 10));
        for aspect in [0.2f32, 1.0 / 3.0, 0.5625, 0.75, 1.0, 1.5, 16.0 / 9.0, 21.0 / 9.0, 9.0, f32::NAN] {
            for count in COUNTS {
                let (c, r) = grid(count, aspect);
                let n = u16::from(c) * u16::from(r);
                assert!((f32::from(n) / f32::from(count)).ln().abs() < 0.36, "{count} at {aspect}: {c}x{r}");
                assert!(usize::from(n) <= MAX_PIECES);
                if aspect.is_finite() {
                    let kept = f32::from(c) / f32::from(r) / aspect.clamp(1.0 / 3.0, 3.0);
                    assert!((0.86..=1.17).contains(&kept), "{count} at {aspect}: keeps {kept}");
                }
            }
        }
    }

    #[test]
    fn a_new_puzzle_waits_in_the_tray_shuffled() {
        let g = Game::new(5, (20, 15), 3, true);
        assert_eq!((g.tray.len(), g.placed(), g.loose.len()), (300, 0, 0));
        assert_ne!(g.tray, (0..300).collect::<Vec<_>>());
        assert!(g.pieces.iter().any(|p| p.turn != 0));
        assert!(g.valid());
        assert_eq!(g, Game::new(5, (20, 15), 3, true));
        assert!(Game::new(5, (20, 15), 3, false).pieces.iter().all(|p| p.turn == 0));
    }

    #[test]
    fn a_piece_dropped_near_its_place_snaps_in_and_stays() {
        let mut g = game();
        assert_eq!(g.put(5, off(&g, 5, SNAP, -SNAP)), Some(Dropped { snapped: true, placed: true }));
        assert_eq!((g.pieces[5].at, g.pieces[5].place, g.placed()), ((0, 0), Place::Placed, 1));
        assert_eq!(g.put(5, (0, 0)), None, "placed for good");
        assert_eq!(g.turn(5), None);
        assert!(!g.to_tray(5, 0));
        assert_eq!(g.put(6, off(&g, 6, SNAP + 1, 0)), Some(Dropped::default()), "too far off");
        assert!(g.valid());
    }

    #[test]
    fn neighbours_join_and_move_as_one() {
        let mut g = game();
        g.put(0, off(&g, 0, 1500, 900));
        // Its right neighbour, a little off.
        assert_eq!(g.put(1, off(&g, 1, 1600, 800)), Some(Dropped { snapped: true, placed: false }));
        assert_eq!(g.pieces[0].at, g.pieces[1].at);
        assert_eq!(g.members(1).collect::<Vec<_>>(), [0, 1]);
        // Diagonal pieces don't touch, whatever their offset.
        assert!(!g.put(6, off(&g, 6, 1500, 900)).unwrap().snapped);
        // 5 touches both: everything becomes one group.
        assert!(g.put(5, off(&g, 5, 1500, 900)).unwrap().snapped);
        assert_eq!(g.members(6).collect::<Vec<_>>(), [0, 1, 5, 6]);
        assert!(!g.to_tray(6, 0), "a joined piece doesn't go back");
        // Dragging any of them home places them all.
        assert!(g.put(6, off(&g, 6, 100, 100)).unwrap().placed);
        assert_eq!(g.placed(), 4);
        assert!(g.loose.is_empty() && g.valid());
    }

    #[test]
    fn a_group_snaps_home_through_the_piece_that_joined_it() {
        let mut g = game();
        g.put(0, off(&g, 0, 350, 0));
        assert_eq!(g.placed(), 0);
        // Joining moves the dropped piece to its neighbour's offset, never
        // the resting one.
        g.put(1, off(&g, 1, 500, 0));
        assert_eq!((g.pieces[1].at, g.placed()), ((350, 0), 0));
    }

    #[test]
    fn turned_pieces_join_turned_and_go_home_only_upright() {
        let mut g = game();
        for p in [0, 1] {
            g.put(p, off(&g, p, 1400, 0));
        }
        assert_eq!(g.members(0).count(), 2);
        let pivot = g.centre(0);
        g.turn(0);
        assert_eq!((g.centre(0), g.pieces[1].turn), (pivot, 1), "it turns around the piece in hand");
        assert_eq!(g.centre(1), (pivot.0, pivot.1 + CELL), "its right neighbour is now below it");
        // A loose piece with the same turn joins; one with another doesn't.
        g.put(2, (3000, 1500));
        assert!(!g.put(2, (pivot.0, pivot.1 + 2 * CELL)).unwrap().snapped);
        assert!(g.turn(2).unwrap().snapped);
        assert_eq!(g.members(2).count(), 3);
        assert!(!g.put(0, off(&g, 0, 0, 0)).unwrap().placed, "sideways isn't home");
        g.turn(0);
        g.turn(0);
        assert!(g.turn(0).unwrap().placed, "the last turn puts it upright and home");
        assert_eq!(g.placed(), 3);
        assert!(g.valid());
    }

    #[test]
    fn every_puzzle_can_be_finished_in_any_order() {
        for (seed, turned) in [(1, false), (2, true)] {
            let mut g = Game::new(3, (12, 8), seed, turned);
            for p in g.tray.clone() {
                let p = usize::from(p);
                while g.pieces[p].turn != 0 {
                    g.turn(p);
                }
                assert!(!g.won());
                g.put(p, off(&g, p, -90, 90));
                assert!(g.valid());
            }
            assert!(g.won() && g.tray.is_empty() && g.loose.is_empty());
            assert!(!g.take_back(), "a finished picture stays finished");
        }
    }

    #[test]
    fn drops_stay_on_the_table_and_undo_restores_everything() {
        let mut g = game();
        let start = g.clone();
        g.put(3, (999_999, -999_999));
        let ((_, x1), (y0, _)) = g.table();
        assert_eq!(g.centre(3), (x1, y0));
        assert!(x1 > 4 * CELL && y0 < 0, "the table is larger than the picture");
        g.put(5, off(&g, 5, 0, 0));
        g.turn(3);
        assert!(g.to_tray(3, 0) && g.tray[0] == 3);
        assert!(g.valid());
        assert_eq!(g.moves, 4);
        while g.take_back() {}
        assert_eq!((g.pieces, g.tray, g.loose, g.moves), (start.pieces, start.tray, start.loose, 0));
    }

    #[test]
    fn taking_back_a_new_order_in_the_tray_leaves_the_moves_alone() {
        let mut g = game();
        g.put(3, off(&g, 3, 1500, 900));
        let last = usize::from(*g.tray.last().unwrap());
        assert!(g.to_tray(last, 0));
        assert_eq!(g.moves, 1);
        assert!(g.take_back());
        assert_eq!((g.moves, g.tray.last()), (1, Some(&(last as u16))));
        assert!(g.take_back());
        assert_eq!(g.moves, 0);
    }

    /// A view may still hold a piece of the puzzle before.
    #[test]
    fn a_piece_of_a_larger_puzzle_is_no_piece_of_this_one() {
        let mut g = game();
        assert_eq!((g.place(299), g.members(299).count()), (None, 0));
        assert!(g.put(299, (0, 0)).is_none() && g.turn(299).is_none() && !g.to_tray(299, 0));
        assert_eq!((g.moves, g.can_undo()), (0, false));
    }

    #[test]
    fn a_clock_that_never_ran_sets_no_record() {
        let mut s = Stats::default();
        assert!(!s.record_win(0));
        assert_eq!((s.won, s.best_ms), (1, 0));
        assert!(s.record_win(5_000) && !s.record_win(0) && !s.record_win(5_000));
        assert_eq!((s.won, s.best_ms), (4, 5_000));
    }

    #[test]
    fn the_last_piece_touched_lies_on_top() {
        let mut g = game();
        g.put(0, (0, 0));
        g.put(11, (100, 100));
        assert_eq!(g.loose, [0, 11]);
        g.put(0, (200, 0));
        assert_eq!(g.loose, [11, 0]);
    }
}
