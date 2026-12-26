//! Number slide's save file, `~/.local/state/mandara/games/number-slide.json`:
//! the board, moves, time, the moves that can be taken back and the records
//! of every size. Versioned; a board that doesn't check out is ignored and
//! the records kept.

use serde::{Deserialize, Serialize};

use super::super::save_io::{self, hex, unhex};
use super::board::{Game, MAX_CELLS, SIZES, Stats, clamp_side};

pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameFile>,
    /// Sizes 3 to 8.
    #[serde(default)]
    pub stats: [Stats; SIZES],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameFile {
    pub side: u8,
    /// One hex pair per cell, 00 the gap.
    pub cells: String,
    pub moves: u32,
    pub elapsed_ms: u64,
    #[serde(default)]
    pub won: bool,
    /// It counts among the games played.
    #[serde(default)]
    pub counted: bool,
    /// Its size was picked in the game, not taken from the settings.
    #[serde(default = "super::super::dealt::unknown")]
    pub picked: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub undo: String,
}

/// What a save holds: the game with its time, and the records.
pub type Loaded = (Option<(Game, u64)>, [Stats; SIZES]);

impl GameFile {
    fn game(&self) -> Option<(Game, u64)> {
        if clamp_side(self.side) != self.side {
            return None;
        }
        let bytes = unhex(&self.cells)?;
        let mut cells = [0; MAX_CELLS];
        if bytes.len() != usize::from(self.side) * usize::from(self.side) {
            return None;
        }
        cells[..bytes.len()].copy_from_slice(&bytes);
        let mut game = Game { side: self.side, cells, moves: self.moves, won: self.won, counted: self.counted, picked: self.picked, undo: unhex(&self.undo)? };
        if !game.can_go_back() {
            game.undo.clear();
        }
        game.valid().then_some((game, self.elapsed_ms))
    }
}

pub fn to_bytes(game: Option<&Game>, elapsed_ms: u64, stats: &[Stats; SIZES]) -> Vec<u8> {
    let game = game.map(|g| GameFile { side: g.side, cells: hex(&g.cells[..g.len()]), moves: g.moves, elapsed_ms, won: g.won, counted: g.counted, picked: g.picked, undo: hex(&g.undo) });
    serde_json::to_vec(&File { v: VERSION, game, stats: *stats }).unwrap_or_default()
}

pub fn parse(bytes: &[u8]) -> Option<Loaded> {
    let (game, stats, _) = save_io::parts::<GameFile, _, SIZES>(bytes, VERSION)?;
    Some((game.as_ref().and_then(GameFile::game), stats))
}

#[cfg(test)]
mod tests {
    use super::super::super::tiles::board::Dir;
    use super::*;

    #[test]
    fn a_game_round_trips_with_its_undo_time_and_records() {
        let mut g = Game::new(6, 11);
        for d in [Dir::Left, Dir::Up, Dir::Right, Dir::Down] {
            g.slide(d, true);
        }
        let mut stats = [Stats::default(); SIZES];
        stats[3].record_win(61_000, 412);
        let bytes = to_bytes(Some(&g), 4_200, &stats);
        assert_eq!(parse(&bytes), Some((Some((g, 4_200)), stats)));
    }

    #[test]
    fn boards_play_cannot_reach_are_dropped_and_the_records_kept() {
        assert!(parse(b"nonsense").is_none());
        assert!(parse(br#"{"v":9}"#).is_none());
        let stats = [Stats { best_ms: 5, ..Stats::default() }; SIZES];
        let good: File = serde_json::from_slice(&to_bytes(Some(&Game::new(3, 4)), 0, &stats)).unwrap();
        let tampers: [fn(&mut GameFile); 6] = [
            |f| f.side = 200,
            |f| f.side = 4,
            |f| f.cells = "zz".repeat(9),
            |f| f.cells = "00".repeat(9),
            // Solved but for two swapped tiles: out of reach.
            |f| f.cells = "020103040506070800".into(),
            |f| f.won = true,
        ];
        for tamper in tampers {
            let mut bad = good.clone();
            tamper(bad.game.as_mut().unwrap());
            assert_eq!(parse(&serde_json::to_vec(&bad).unwrap()), Some((None, stats)), "{bad:?}");
        }
        let good = serde_json::to_string(&good).unwrap();
        for (key, wrong) in [(r#""side":3"#, r#""side":256"#), (r#""moves":0"#, r#""moves":-1"#), (r#""cells":"#, r#""tiles":"#)] {
            assert!(good.contains(key), "{good}");
            assert_eq!(parse(good.replacen(key, wrong, 1).as_bytes()), Some((None, stats)), "{wrong}");
        }
    }

    /// Taking such a move back would say that it did and move nothing. The
    /// board is as good as ever.
    #[test]
    fn steps_back_the_gap_cannot_take_are_forgotten() {
        // One move: 8 went from the last cell but one into the gap's corner.
        let file = |moves: u32, undo: &str| GameFile { side: 3, cells: "010203040506070008".into(), moves, elapsed_ms: 0, won: false, counted: true, picked: false, undo: undo.into() };
        for (moves, undo, steps) in [(1, "08", 1), (2, "0608", 2), (1, "00", 0), (1, "07", 0), (1, "ff", 0), (2, "0008", 0), (0, "08", 0)] {
            let (mut game, _) = file(moves, undo).game().expect("the board is fine");
            assert_eq!(game.undo.len(), steps, "{undo}");
            for _ in 0..steps {
                let gap = game.gap();
                assert!(game.take_back() && game.gap() != gap);
            }
        }
    }
}
