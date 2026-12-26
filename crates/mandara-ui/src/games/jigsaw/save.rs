//! The picture puzzle's save file,
//! `~/.local/state/mandara/games/picture-puzzle.json`: the grid, where every
//! piece lies, time and the records of each piece count. The picture is a
//! small copy in Mandara's data folder ([`super::picture::kept_path`]).
//! Versioned; a table that doesn't check out is ignored and the records
//! kept, but one whose pieces only lie too far out gets them back.

use mandara_services::commons::Credit;
use serde::{Deserialize, Serialize};

use super::super::save_io;
use super::board::{COUNTS, Game, Piece, Place, Stats};

pub const VERSION: u32 = 1;
/// Records per piece count, upright and turned.
pub const RECORDS: usize = COUNTS.len() * 2;

pub fn record(count: u8, turned: bool) -> usize {
    usize::from(count).min(COUNTS.len() - 1) + if turned { COUNTS.len() } else { 0 }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct File {
    pub v: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<GameFile>,
    /// 12 to 300 pieces upright, then turned.
    #[serde(default)]
    pub stats: [Stats; RECORDS],
    /// The first photo was called off before there was any puzzle: it isn't
    /// looked for again until someone asks for one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub declined: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GameFile {
    pub grid: (u8, u8),
    pub count: u8,
    pub seed: u64,
    pub turned: bool,
    /// The private copy of its picture (none: the bundled one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<u64>,
    /// Whose photo it is, if it was found online.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<Credit>,
    /// The picture was the wallpaper: the next puzzle shows today's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wallpaper: bool,
    /// The finished picture shows faintly on the table.
    pub ghost: bool,
    pub moves: u32,
    /// It counts among the puzzles played.
    #[serde(default)]
    pub counted: bool,
    /// Its piece count or the turning was picked in the game.
    #[serde(default = "super::super::dealt::unknown")]
    pub picked: bool,
    pub elapsed_ms: u64,
    /// `[place, group, turn, x, y]` per piece; place 0 tray, 1 table,
    /// 2 placed.
    pub pieces: Vec<(u8, u16, u8, i32, i32)>,
    pub tray: Vec<u16>,
    pub loose: Vec<u16>,
}

/// A saved puzzle.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub game: Game,
    pub copy: Option<u64>,
    pub credit: Option<Credit>,
    pub wallpaper: bool,
    pub ghost: bool,
    pub elapsed_ms: u64,
}

/// The puzzle a save is written from.
pub struct Table<'a> {
    pub game: &'a Game,
    pub copy: Option<u64>,
    pub credit: Option<&'a Credit>,
    pub wallpaper: bool,
    pub ghost: bool,
    pub elapsed_ms: u64,
}

/// The puzzle, the records, and whether the first photo was called off.
pub type Loaded = (Option<Saved>, [Stats; RECORDS], bool);

impl GameFile {
    fn saved(self) -> Option<Saved> {
        let mut game = Game::new(0, (2, 2), self.seed, self.turned);
        (game.cols, game.rows, game.count, game.moves, game.counted, game.picked) = (self.grid.0, self.grid.1, self.count, self.moves, self.counted, self.picked);
        game.pieces = self
            .pieces
            .into_iter()
            .map(|(place, group, turn, x, y)| {
                let place = [Place::Tray, Place::Table, Place::Placed].get(usize::from(place)).copied()?;
                Some(Piece { at: (x, y), group, turn, place })
            })
            .collect::<Option<_>>()?;
        (game.tray, game.loose) = (self.tray, self.loose);
        Some(Saved { game: game.checked()?, copy: self.copy, credit: self.credit, wallpaper: self.wallpaper, ghost: self.ghost, elapsed_ms: self.elapsed_ms })
    }
}

pub fn to_bytes(saved: Option<Table>, stats: &[Stats; RECORDS], declined: bool) -> Vec<u8> {
    let game = saved.map(|Table { game: g, copy, credit, wallpaper, ghost, elapsed_ms }| GameFile {
        grid: (g.cols, g.rows),
        count: g.count,
        seed: g.seed,
        turned: g.turned,
        copy,
        credit: credit.cloned(),
        wallpaper,
        ghost,
        moves: g.moves,
        counted: g.counted,
        picked: g.picked,
        elapsed_ms,
        pieces: g.pieces.iter().map(|p| (p.place as u8, p.group, p.turn, p.at.0, p.at.1)).collect(),
        tray: g.tray.clone(),
        loose: g.loose.clone(),
    });
    serde_json::to_vec(&File { v: VERSION, game, stats: *stats, declined }).unwrap_or_default()
}

pub fn parse(bytes: &[u8]) -> Option<Loaded> {
    let (game, stats, rest) = save_io::parts::<GameFile, _, RECORDS>(bytes, VERSION)?;
    Some((game.and_then(GameFile::saved), stats, rest.get("declined").and_then(serde_json::Value::as_bool).unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn played() -> Game {
        let mut g = Game::new(1, (6, 4), 21, true);
        g.put(3, (2000, 1000));
        g.put(4, (3000, 1000));
        while g.pieces[7].turn != 0 {
            g.turn(7);
        }
        let home = g.home(7);
        assert!(g.put(7, home).unwrap().placed);
        g
    }

    /// Nobody loses a half-finished puzzle and its picture because a group
    /// lies too far out.
    #[test]
    fn pieces_that_lie_too_far_out_come_back_to_the_table() {
        for far in [(-30_000, 0), (0, 90_000), (i32::MAX, i32::MIN), (i32::MIN, i32::MIN)] {
            let mut g = played();
            let joined: Vec<usize> = g.members(3).collect();
            for p in &joined {
                g.pieces[*p].at = far;
            }
            assert!(!g.valid());
            let bytes = to_bytes(Some(Table { game: &g, copy: Some(7), credit: None, wallpaper: false, ghost: false, elapsed_ms: 5 }), &Default::default(), false);
            let saved = parse(&bytes).unwrap().0.expect("the puzzle stays");
            assert!(saved.game.valid());
            assert_eq!((saved.copy, saved.game.placed(), saved.game.members(3).count()), (Some(7), g.placed(), joined.len()));
            let ((x0, x1), (y0, y1)) = saved.game.table();
            let c = saved.game.centre(joined[0]);
            assert!((x0..=x1).contains(&c.0) && (y0..=y1).contains(&c.1), "{far:?}: {c:?}");
        }
        // Anything else that is wrong still isn't a table.
        let mut g = played();
        g.pieces[3].at = (-30_000, 0);
        g.pieces[3].turn = 9;
        assert!(parse(&to_bytes(Some(Table { game: &g, copy: None, credit: None, wallpaper: false, ghost: false, elapsed_ms: 0 }), &Default::default(), false)).unwrap().0.is_none());
    }

    #[test]
    fn a_puzzle_round_trips_with_every_piece_where_it_was() {
        let mut g = played();
        g.counted = true;
        let mut stats = [Stats::default(); RECORDS];
        stats[record(1, true)].record_win(77_000);
        let credit = Credit { subject: mandara_services::commons::Subject::Birds, title: "A gull".into(), author: "Ann".into(), licence: "CC0".into(), page: "https://commons.wikimedia.org/wiki/File:A.jpg".into() };
        let (saved, back, _) = parse(&to_bytes(Some(Table { game: &g, copy: Some(u64::MAX - 1), credit: Some(&credit), wallpaper: false, ghost: false, elapsed_ms: 9_000 }), &stats, false)).unwrap();
        let saved = saved.unwrap();
        assert_eq!((saved.game.pieces, saved.game.tray, saved.game.loose, saved.game.moves, saved.game.counted), (g.pieces, g.tray, g.loose, g.moves, true));
        assert_eq!((saved.copy, saved.ghost, saved.elapsed_ms, back), (Some(u64::MAX - 1), false, 9_000, stats));
        assert_eq!(saved.credit, Some(credit), "whose photo it is outlasts a restart");
    }

    #[test]
    fn tables_play_cannot_reach_are_dropped_and_the_records_kept() {
        let stats = [Stats { best_ms: 3, ..Stats::default() }; RECORDS];
        let good: File = serde_json::from_slice(&to_bytes(Some(Table { game: &played(), copy: None, credit: None, wallpaper: false, ghost: false, elapsed_ms: 0 }), &stats, false)).unwrap();
        let tampers: [fn(&mut GameFile); 9] = [
            |f| f.grid = (255, 255),
            |f| f.grid = (4, 7),
            |f| f.count = 99,
            |f| f.pieces.truncate(3),
            |f| f.pieces[0].0 = 9,
            |f| f.pieces[0].1 = 500,
            |f| f.pieces[3].2 = 7,
            |f| f.tray.push(f.tray[0]),
            |f| f.loose.clear(),
        ];
        for tamper in tampers {
            let mut bad = good.clone();
            tamper(bad.game.as_mut().unwrap());
            assert_eq!(parse(&serde_json::to_vec(&bad).unwrap()), Some((None, stats, false)));
        }
        let good = serde_json::to_string(&good).unwrap();
        for (key, wrong) in [(r#""grid":[6,4]"#, r#""grid":[256,4]"#), (r#""turned":true"#, r#""turned":2"#), (r#""pieces":"#, r#""bits":"#)] {
            assert!(good.contains(key), "{good}");
            assert_eq!(parse(good.replacen(key, wrong, 1).as_bytes()), Some((None, stats, false)), "{wrong}");
        }
        assert!(parse(b"[]").is_none() && parse(br#"{"v":0}"#).is_none());
    }
}
