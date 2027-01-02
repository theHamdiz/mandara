//! What of your desktop a Look leaves as you have it.
//!
//! A made Look ([`crate::look_maker`]) may bring no bar, or no desktop
//! widgets: yours stay, whatever Look you had on before. It owns nothing
//! there, so what you change meanwhile is yours and never saved into it.

use serde::{Deserialize, Serialize};
use toml::Table;

use super::{LooksState, OwnedWidget, SettingUndo};
use crate::ShellConfig;
use crate::desktop::DesignLanguage;
use crate::desktop_widgets::{DesktopWidget, DesktopWidgetsConfig};
use crate::user_looks::portable_kind;

/// The parts of your desktop a Look keeps its hands off.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Kept {
    /// Every bar and side bar, with what is on them.
    pub bars: bool,
    /// The widgets on the desktop, ornaments among them.
    pub widgets: bool,
}

/// What belongs to the bars, wherever it is set.
const BAR_PATHS: &[&str] = &["bar", "bars", "side_bars", "dock.share_bar_edge", "grain.bars", "appearance.bar_icons"];

impl Kept {
    pub fn any(self) -> bool {
        self.bars || self.widgets
    }

    pub(crate) fn nothing(&self) -> bool {
        !self.any()
    }

    /// Whether the setting at `path` is left alone.
    pub(crate) fn holds(self, path: &str) -> bool {
        self.bars && BAR_PATHS.iter().any(|p| path.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
    }

    /// Takes what is left alone out of `settings`.
    pub(crate) fn leave_out(self, settings: &mut Table) {
        if self.bars {
            for path in BAR_PATHS.iter().filter(|p| crate::profiles::get_path(settings, p).is_some()).collect::<Vec<_>>() {
                crate::profiles::set_path(settings, path, None);
            }
        }
    }

    /// What of this is your own setup's: `prev` was no Look, or left it alone
    /// as well.
    pub(super) fn own_after(self, prev: &LooksState) -> Self {
        let own = |kept: bool, was: bool| kept && (prev.active.is_empty() || was);
        Self { bars: own(self.bars, prev.kept_own.bars), widgets: own(self.widgets, prev.kept_own.widgets) }
    }

    /// These parts of `c` stay as `now` has them.
    pub(crate) fn stay(self, c: &mut ShellConfig, now: &ShellConfig) {
        if self.bars {
            Bars::of(now).put(c, true);
        }
        if self.widgets {
            c.desktop.widgets.clone_from(&now.desktop.widgets);
        }
    }

    /// The bars of `from` on `c` as they are there, the plugins on them on.
    /// (`prev`: the Look that may have brought them.) Returns the ids to keep
    /// on for them.
    pub(super) fn bars(self, c: &mut ShellConfig, from: &ShellConfig, prev: &LooksState, settings: &mut Vec<SettingUndo>) -> Vec<String> {
        if !self.bars {
            return Vec::new();
        }
        Bars::of(from).put(c, false);
        c.plugins.clone_from(&from.plugins);
        // The next Look still gives back what the one before set there.
        settings.retain(|u| !self.holds(&u.path));
        settings.extend(prev.settings.iter().filter(|u| self.holds(&u.path)).cloned());
        prev.plugins_enabled.iter().chain(&prev.plugins_undisabled).filter(|id| *id != super::DOCK_ID && crate::bar_styles::placed_by_you(from, id)).cloned().collect()
    }
}

/// Every bar of a setup, with what belongs to them elsewhere, in the form
/// they have in its design language.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bars {
    pub bars: crate::bars::BarsConfig,
    pub side_bars: crate::side_bars::SideBarsConfig,
    pub share_dock_edge: bool,
    pub grain: crate::grain::Grain,
    pub icons: crate::IconStyle,
    pub language: DesignLanguage,
}

impl Bars {
    fn of(c: &ShellConfig) -> Self {
        Self { bars: c.bars.clone(), side_bars: c.side_bars.clone(), share_dock_edge: c.dock.share_bar_edge, grain: c.grain.bars, icons: c.appearance.bar_icons, language: c.style.language }
    }

    /// On `c`. `back`: they were there before.
    fn put(&self, c: &mut ShellConfig, back: bool) {
        let before = std::mem::replace(&mut c.bars, self.bars.clone());
        c.side_bars.clone_from(&self.side_bars);
        (c.dock.share_bar_edge, c.grain.bars, c.appearance.bar_icons) = (self.share_dock_edge, self.grain, self.icons);
        c.bars_follow_from(self.language, back.then_some(&before));
    }
}

/// The parts of a desktop a Look on trial leaves alone, as they were before
/// the first one was tried on ([`crate::look_maker::Trial`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Under {
    pub bars: Bars,
    pub widgets: DesktopWidgetsConfig,
    /// Whose widgets those are ([`LooksState::kept_from`]).
    pub whose: String,
    /// What of it was your own setup's, and what an earlier Look had set on
    /// the bars.
    pub own: Kept,
    pub settings: Vec<SettingUndo>,
    /// The switches of the items a bar brings along.
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

impl Under {
    pub(crate) fn of(c: &ShellConfig) -> Self {
        let shipped_off = |list: &[String]| list.iter().filter(|id| super::OPT_IN_ITEMS.contains(&id.as_str())).cloned().collect();
        let settings = c.looks.settings.iter().filter(|u| c.looks.kept.holds(&u.path)).cloned().collect();
        Self { bars: Bars::of(c), widgets: c.desktop.widgets.clone(), whose: super::aside::owner(&c.looks).to_owned(), own: c.looks.kept_own, settings, enabled: shipped_off(&c.plugins.enabled), disabled: shipped_off(&c.plugins.disabled) }
    }

    /// The record of them on `looks`, as it was.
    pub(crate) fn recorded(&self, looks: &mut LooksState) {
        looks.kept_own = self.own;
        if looks.kept.widgets {
            looks.kept_from.clone_from(&self.whose);
        }
        looks.settings.retain(|u| !looks.kept.holds(&u.path));
        looks.settings.extend(self.settings.iter().cloned());
    }

    /// What `kept` leaves alone, back on `c` as it was; widgets of yours that
    /// came since stay.
    pub(crate) fn put_back(&self, kept: Kept, c: &mut ShellConfig) {
        if kept.bars {
            // (The Look they were under comes back with its own.)
            c.style.language = self.bars.language;
            self.bars.put(c, true);
            for (list, was) in [(&mut c.plugins.enabled, &self.enabled), (&mut c.plugins.disabled, &self.disabled)] {
                list.retain(|id| !super::OPT_IN_ITEMS.contains(&id.as_str()));
                list.extend(was.iter().cloned());
            }
        }
        if kept.widgets {
            let now = std::mem::replace(&mut c.desktop.widgets, self.widgets.clone());
            super::aside::add_to_snapshot(&mut c.desktop.widgets, now, &self.whose);
        }
    }
}

/// What you changed on a part a Look on trial left alone, while another one
/// is tried on that brings its own: it is back with what you had.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Changed {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bars: Option<Bars>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub widgets: Option<Widgets>,
}

/// The widgets of the kinds a Look brings, and which of them the one before
/// the trial did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Widgets {
    pub items: Vec<DesktopWidget>,
    pub owned: Vec<OwnedWidget>,
    pub mirrored: Option<bool>,
}

impl Widgets {
    fn of(c: &ShellConfig) -> Self {
        let items = c.desktop.widgets.items.iter().filter(|w| portable_kind(&w.kind)).cloned().collect();
        Self { items, owned: c.looks.widgets.clone(), mirrored: c.looks.mirrored }
    }

    /// The others on `c` stay, over these.
    fn put(&self, c: &mut ShellConfig) {
        let list = &mut c.desktop.widgets;
        let others = std::mem::replace(&mut list.items, self.items.clone()).into_iter().filter(|w| !portable_kind(&w.kind));
        for mut w in others.collect::<Vec<_>>() {
            if list.items.iter().any(|x| x.id == w.id) {
                w.id = list.next_id(w.kind.id());
            }
            list.items.push(w);
        }
        if !c.looks.active.is_empty() {
            (c.looks.widgets, c.looks.mirrored) = (self.owned.clone(), self.mirrored);
        }
    }
}

impl Changed {
    pub(crate) fn nothing(&self) -> bool {
        *self == Self::default()
    }

    /// Before the Look on `c`, which left `on` alone, gives way to one that
    /// leaves `next` alone. (What both do stays where it is.)
    pub(crate) fn note(&mut self, c: &ShellConfig, on: Kept, next: Kept) {
        if next.bars {
            self.bars = None;
        } else if on.bars {
            self.bars = Some(Bars::of(c));
        }
        if next.widgets {
            self.widgets = None;
        } else if on.widgets {
            self.widgets = Some(Widgets::of(c));
        }
    }

    /// On `c`, which is back to what you had.
    pub(crate) fn put(&self, c: &mut ShellConfig) {
        if let Some(bars) = &self.bars {
            bars.put(c, true);
        }
        if let Some(widgets) = &self.widgets {
            widgets.put(c);
        }
    }
}
