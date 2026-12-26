//! When a board makes way for one as the settings say now: one rule for
//! every game with a size, level or piece count to choose, the same when a
//! setting changes and when a save is read.

/// A board, dealt as the settings said or as someone chose in the game.
pub trait Dealt {
    /// What the settings say of a new board.
    type Kind: PartialEq;

    fn kind(&self) -> Self::Kind;

    /// Chosen in the game (or in a command), even if the settings said the
    /// same: set as the choice is made.
    fn picked(&self) -> bool;

    /// It is no longer as it was dealt.
    fn touched(&self) -> bool;
}

/// Whether `board` follows the settings, which say `now`: only one that
/// nobody picked and nobody has touched does.
pub fn outdated<B: Dealt>(board: &B, now: B::Kind) -> bool {
    !board.picked() && !board.touched() && board.kind() != now
}

/// `picked` of a save that doesn't say it (an older version's): the board
/// may have been chosen, so it stays.
pub fn unknown() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::super::{jigsaw, mines, slide, tiles};
    use super::*;

    /// The same in every game: `board` was dealt as the settings said, they
    /// say `other` now.
    fn follows<B: Dealt + Clone>(board: &B, other: impl Fn() -> B::Kind, pick: impl Fn(&mut B), touch: impl Fn(&mut B)) {
        assert!(outdated(board, other()));
        assert!(!outdated(board, board.kind()), "it is what they say");
        let mut picked = board.clone();
        pick(&mut picked);
        assert!(!outdated(&picked, other()), "it was picked in the game");
        let mut touched = board.clone();
        touch(&mut touched);
        assert!(!outdated(&touched, other()), "someone plays on it");
    }

    #[test]
    fn only_a_board_nobody_picked_or_touched_follows_the_settings() {
        use mines::board::{Level, Mark};
        follows(&tiles::board::Game::new(4, 1), || 5, |g| g.picked = true, |g| assert!(tiles::board::Dir::ALL.into_iter().any(|d| g.slide(d).is_some())));
        follows(&slide::board::Game::new(4, 1), || 5, |g| g.picked = true, |g| assert!((0..16).any(|c| g.tap(c))));
        follows(&jigsaw::board::Game::new(1, (6, 4), 1, false), || (2, false), |g| g.picked = true, |g| assert!(g.put(3, (2000, 1000)).is_some()));
        assert!(outdated(&jigsaw::board::Game::new(1, (6, 4), 1, false), (1, true)), "turned pieces are a setting too");
        let field = |level: Level| mines::board::Game::new(level, level.shape().unwrap());
        let expert = || (Level::Expert, Level::Expert.shape().unwrap());
        follows(&field(Level::Beginner), expert, |g| g.picked = true, |g| assert!(g.set_mark(3, Mark::Flag)));
        // A question mark is no flag, and still someone's.
        follows(&field(Level::Beginner), expert, |g| g.picked = true, |g| assert!(g.cycle_mark(3, true) && g.cycle_mark(3, true) && g.flags == 0));
    }
}
