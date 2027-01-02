//! Your own desktop widgets while a Look that brings a whole desktop is on.
//!
//! An ordinary Look replaces the kinds of widgets it can carry
//! ([`crate::user_looks::portable_kind`]) and leaves your notes, weather or
//! photos where they are. A made Look is composed as one picture
//! ([`crate::user_looks::UserLook::whole_desktop`]): what the last theme
//! left on the desktop would lie across it. So your widgets are set aside,
//! never deleted, and are back as soon as another Look, or your own setup,
//! is on.
//!
//! Each whole Look has a set of its own, for the widgets you add while it is
//! on; all ordinary Looks and your own setup share one ([`SHARED`]).

use serde::{Deserialize, Serialize};

use super::LooksState;
use crate::ShellConfig;
use crate::desktop_widgets::{DesktopWidget, DesktopWidgetsConfig, ranges::MAX_WIDGETS};
use crate::look_maker::TRIAL_ID;
use crate::user_looks::portable_kind;

/// The widgets set aside for one Look.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Aside {
    /// The Look they belong to ([`SHARED`]: the ordinary ones).
    pub look: String,
    pub widgets: Vec<DesktopWidget>,
}

/// Whose set the ordinary Looks and your own setup share.
pub const SHARED: &str = "";

/// Whose widgets are on the desktop.
pub(super) fn owner(looks: &LooksState) -> &str {
    if looks.kept.widgets {
        &looks.kept_from
    } else if looks.whole_desktop {
        &looks.active
    } else {
        SHARED
    }
}

/// Sets the widgets of `from` aside and brings those of `to` back.
///
/// What you added while trying a Look on belongs to no Look yet, so it stays
/// in sight when you go on. The next Look places `incoming` widgets of its
/// own; what finds no room beside them stays aside.
pub(super) fn change(list: &mut DesktopWidgetsConfig, from: &str, to: &str, incoming: usize) {
    if from != to && from != TRIAL_ID {
        let (yours, looks): (Vec<_>, Vec<_>) = std::mem::take(&mut list.items).into_iter().partition(|w| !portable_kind(&w.kind));
        list.items = looks;
        put(list, from, yours);
    }
    let mut back = take(list, to);
    let room = MAX_WIDGETS.saturating_sub(list.items.iter().filter(|w| !portable_kind(&w.kind)).count() + incoming);
    let rest = back.split_off(room.min(back.len()));
    put(list, to, rest);
    add(list, back);
}

/// Adds to `list`, the desktop of a snapshot with the widgets of `whose`,
/// what `now` has of yours since then; what finds no room stays aside.
pub(super) fn add_to_snapshot(list: &mut DesktopWidgetsConfig, mut now: DesktopWidgetsConfig, whose: &str) {
    let waiting = take(&mut now, whose);
    let live = std::mem::take(&mut now.items).into_iter().filter(|w| !portable_kind(&w.kind));
    list.aside = now.aside;
    let mut added: Vec<_> = live.chain(waiting).filter(|w| !list.items.iter().any(|x| x.id == w.id)).collect();
    let rest = added.split_off(MAX_WIDGETS.saturating_sub(list.items.len()).min(added.len()));
    list.items.extend(added);
    put(list, whose, rest);
}

/// `theirs` takes the place of the widgets of the kinds a Look brings. Your
/// others go on after them; what finds no room is set aside.
pub(super) fn around(c: &mut ShellConfig, theirs: Vec<DesktopWidget>) {
    let whose = owner(&c.looks).to_string();
    let list = &mut c.desktop.widgets;
    let mut yours: Vec<_> = std::mem::replace(&mut list.items, theirs).into_iter().filter(|w| !portable_kind(&w.kind)).collect();
    let rest = yours.split_off(MAX_WIDGETS.saturating_sub(list.items.len()).min(yours.len()));
    put(list, &whose, rest);
    add(list, yours);
}

/// `widgets` go on the desktop, each under an id of its own.
fn add(list: &mut DesktopWidgetsConfig, widgets: Vec<DesktopWidget>) {
    for mut w in widgets {
        if list.items.iter().any(|x| x.id == w.id) {
            w.id = list.next_id(w.kind.id());
        }
        list.items.push(w);
    }
}

fn take(list: &mut DesktopWidgetsConfig, look: &str) -> Vec<DesktopWidget> {
    let (theirs, others): (Vec<_>, Vec<_>) = std::mem::take(&mut list.aside).into_iter().partition(|a| a.look == look);
    list.aside = others;
    theirs.into_iter().flat_map(|a| a.widgets).collect()
}

fn put(list: &mut DesktopWidgetsConfig, look: &str, widgets: Vec<DesktopWidget>) {
    if widgets.is_empty() {
        return;
    }
    match list.aside.iter_mut().find(|a| a.look == look) {
        Some(aside) => aside.widgets.extend(widgets),
        None => list.aside.push(Aside { look: look.into(), widgets }),
    }
}

/// Your Look `id` is deleted: your setup stays as it is, and a new Look with
/// the same id starts in the gallery. What was set aside for it goes to your
/// ordinary desktop, and what it had set aside is back.
pub fn forget(c: &mut ShellConfig, id: &str) {
    let hand_over = |list: &mut DesktopWidgetsConfig, whose: &mut String| {
        let theirs = take(list, id);
        put(list, SHARED, theirs);
        if whose == id {
            whose.clear();
        }
    };
    hand_over(&mut c.desktop.widgets, &mut c.looks.kept_from);
    // What going back from a trial brings is none of its either.
    if let Some(under) = c.looks.trial.as_mut().and_then(|trial| trial.under.as_mut()) {
        hand_over(&mut under.widgets, &mut under.whose);
    }
    if c.looks.active == id {
        no_look(c);
    } else if owner(&c.looks) == SHARED {
        bring_back(&mut c.desktop.widgets);
    }
    LooksState::set_hidden(&mut c.looks.hidden, id, false);
}

/// No Look is on any more, and the desktop stays as it is: all of it is
/// yours now, so nothing on it leaves, and what was set aside is back.
pub(crate) fn no_look(c: &mut ShellConfig) {
    bring_back(&mut c.desktop.widgets);
    c.looks.active.clear();
    c.looks.whole_desktop = false;
    (c.looks.kept, c.looks.kept_own, c.looks.kept_from) = Default::default();
}

/// Adds what waits aside for your ordinary desktop to the widgets in sight,
/// as far as there is room.
fn bring_back(list: &mut DesktopWidgetsConfig) {
    let mut back = take(list, SHARED);
    let room = MAX_WIDGETS.saturating_sub(list.items.len());
    let rest = back.split_off(room.min(back.len()));
    put(list, SHARED, rest);
    add(list, back);
}

/// Whether anything of `c` names your Look `id`: it is on, put away, or has
/// widgets set aside.
pub fn names(c: &ShellConfig, id: &str) -> bool {
    let under = c.looks.trial.as_ref().and_then(|trial| trial.under.as_ref());
    c.looks.active == id || c.looks.kept_from == id || under.is_some_and(|u| u.whose == id || u.widgets.aside.iter().any(|a| a.look == id)) || c.looks.hidden.iter().any(|x| x == id) || c.desktop.widgets.aside.iter().any(|a| a.look == id)
}
