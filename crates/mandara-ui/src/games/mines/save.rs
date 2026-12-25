//! Minesweeper's save file, `~/.local/state/mandara/games/minesweeper.json`:
//! the field, time and the records of each level. Versioned; a field that
//! doesn't check out is ignored and the records kept.

use serde::{Deserialize, Serialize};

use super::super::save_io::{hex, unhex};
use super::board::{Game, Level, MAX_CELLS, RECORDS, Shape, State, Stats};

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameFile>,
    /// Beginner, intermediate, expert.
    #[serde(default)]
    pub stats: [Stats; RECORDS],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameFile {
    pub level: Level,
    pub shape: Shape,
    /// One hex pair per cell ([`Game::cells`]).
    pub cells: String,
    pub state: State,
    pub opened: u16,
    pub flags: u16,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub assisted: bool,
    #[serde(default)]
    pub no_guess: bool,
    /// Its level was picked in the game, not taken from the settings.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub picked: bool,
}

/// What a save holds: the game with its time, and the records.
pub type Loaded = (Option<(Game, u64)>, [Stats; RECORDS]);

impl GameFile {
    fn game(&self) -> Option<(Game, u64)> {
        let bytes = unhex(&self.cells)?;
        if bytes.len() != self.shape.cells() || bytes.len() > MAX_CELLS {
            return None;
        }
        let mut cells = [0; MAX_CELLS];
        cells[..bytes.len()].copy_from_slice(&bytes);
        let game = Game { level: self.level, shape: self.shape, cells, state: self.state, opened: self.opened, flags: self.flags, assisted: self.assisted, no_guess: self.no_guess, picked: self.picked };
        game.valid().then_some((game, self.elapsed_ms))
    }
}

pub fn to_bytes(game: Option<&Game>, elapsed_ms: u64, stats: &[Stats; RECORDS]) -> Vec<u8> {
    let game = game.map(|g| GameFile {
        level: g.level,
        shape: g.shape,
        cells: hex(&g.cells[..g.len()]),
        state: g.state,
        opened: g.opened,
        flags: g.flags,
        elapsed_ms,
        assisted: g.assisted,
        no_guess: g.no_guess,
        picked: g.picked,
    });
    serde_json::to_vec(&File { v: VERSION, game, stats: *stats }).unwrap_or_default()
}

pub fn parse(bytes: &[u8]) -> Option<Loaded> {
    let f: File = serde_json::from_slice(bytes).ok()?;
    (f.v == VERSION).then(|| (f.game.as_ref().and_then(GameFile::game), f.stats))
}

#[cfg(test)]
mod tests {
    use super::super::board::Mark;
    use super::*;

    fn played() -> Game {
        let mut g = Game::new(Level::Intermediate, Level::Intermediate.shape().unwrap());
        g.set_mark(3, Mark::Ask);
        g.lay(100, 8);
        g.open(100);
        let mine = (0..g.len()).find(|c| g.mine(*c)).unwrap();
        g.set_mark(mine, Mark::Flag);
        g
    }

    #[test]
    fn a_field_round_trips_fresh_played_and_lost() {
        let mut stats = [Stats::default(); RECORDS];
        stats[1].record_win(88_000, false);
        let mut lost = played();
        let mine = (0..lost.len()).filter(|c| lost.mine(*c)).nth(1).unwrap();
        lost.open(mine);
        for g in [Game::new(Level::Custom, Shape::custom(12, 7, 9)), played(), lost] {
            assert!(g.valid());
            assert_eq!(parse(&to_bytes(Some(&g), 1_500, &stats)), Some((Some((g, 1_500)), stats)));
        }
    }

    #[test]
    fn fields_play_cannot_reach_are_dropped_and_the_records_kept() {
        let stats = [Stats { best_ms: 7, ..Stats::default() }; RECORDS];
        let good: File = serde_json::from_slice(&to_bytes(Some(&played()), 0, &stats)).unwrap();
        let tampers: [fn(&mut GameFile); 7] = [
            |f| f.shape.w = 0,
            |f| f.shape = Shape { w: 255, h: 255, mines: 3 },
            |f| f.level = Level::Expert,
            |f| f.cells = "01".repeat(256),
            |f| f.opened += 1,
            |f| f.flags = 0,
            |f| f.state = State::Won,
        ];
        for tamper in tampers {
            let mut bad = good.clone();
            tamper(bad.game.as_mut().unwrap());
            assert_eq!(parse(&serde_json::to_vec(&bad).unwrap()), Some((None, stats)), "{bad:?}");
        }
        assert!(parse(b"{").is_none() && parse(br#"{"v":2}"#).is_none());
    }
}
