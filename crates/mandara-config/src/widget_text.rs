//! What a desktop widget's digits and dates are when nobody chose them:
//! Clock → Desktop clocks ([`DateTimeConfig::desktop_numerals`],
//! [`DateTimeConfig::desktop_calendar`]) first, then the language.
//!
//! Until [`WIDGETS_VERSION`] 2 the depth faces had both calendars, the
//! Arabic face Eastern digits and every Hijri date was in Arabic, whatever
//! the language. [`upgrade`] leaves those to the language, once.

use mandara_i18n::Lang;

use crate::desktop_widgets::{
    self as dw, Calendar, ClockFace, ClockWidget, DesktopWidget, Numerals, TextOptions,
    WIDGETS_VERSION, WidgetKind,
};
use crate::schema::ShellConfig;
use crate::{desktop::DateTimeConfig, desktop_cards};

/// Whether readers of `lang` get the Hijri date, in Arabic, beside the
/// Gregorian one, and Eastern digits on the Arabic face.
pub fn hijri_at_home(lang: Lang) -> bool {
    matches!(lang, Lang::Ar | Lang::Fa | Lang::Ur)
}

impl TextOptions {
    /// The language it is written in, on an interface in `interface`.
    pub fn lang(&self, interface: Lang) -> Lang {
        let code = self.language.trim();
        Lang::from_code(code).filter(|_| !code.is_empty()).unwrap_or(interface)
    }

    /// With what it leaves open as chosen for all desktop widgets.
    pub fn following(&self, chosen: &DateTimeConfig) -> Self {
        let mut text = self.clone();
        if text.numerals == Numerals::Auto {
            text.numerals = chosen.desktop_numerals;
            // Western digits are asked for in every date.
            if text.numerals == Numerals::Western {
                text.hijri_in_arabic.get_or_insert(false);
            }
        }
        if text.calendar == Calendar::Auto {
            text.calendar = chosen.desktop_calendar;
        }
        text
    }

    /// Whether a Hijri date is in Arabic in a widget written in `lang`.
    pub fn hijri_arabic(&self, lang: Lang) -> bool {
        self.hijri_in_arabic.unwrap_or(hijri_at_home(lang))
    }
}

impl Calendar {
    /// The calendar in a widget written in `lang`. `both`: it has room for
    /// the two dates.
    pub fn or_of(self, lang: Lang, both: bool) -> Self {
        match self {
            Calendar::Auto if both && hijri_at_home(lang) => Calendar::Both,
            Calendar::Auto => Calendar::Gregorian,
            chosen => chosen,
        }
    }
}

impl ClockWidget {
    /// Whether it writes Eastern Arabic digits in `lang`.
    pub fn eastern(&self, lang: Lang) -> bool {
        match (self.locale.numerals, self.face) {
            (Numerals::Auto, ClockFace::Arabic) => hijri_at_home(lang),
            (numerals, _) => numerals.eastern(lang == Lang::Ar),
        }
    }

    /// The calendar of its date in `lang`.
    pub fn calendar(&self, lang: Lang) -> Calendar {
        self.locale.calendar.or_of(lang, self.face.depth_style().is_some() && !self.single_date)
    }
}

impl DesktopWidget {
    /// The widget as the desktop shows it: [`TextOptions::following`].
    pub fn following(mut self, chosen: &DateTimeConfig) -> Self {
        if let Some(text) = self.kind.locale_mut() {
            *text = text.following(chosen);
        }
        self
    }

    /// Leaves to the language what only the old defaults had set. Text in
    /// Arabic stays as it is. `of_look`: a built-in Look brought it, whose
    /// clocks had the Gregorian date alone.
    fn leave_to_language(&mut self, interface: Lang, of_look: bool) {
        if let WidgetKind::Card(card) = &mut self.kind {
            // Saved along with any other option of a plugin's widget.
            let calendar = card.options.get("calendar").and_then(|v| v.as_str());
            if calendar == Some("gregorian") && desktop_cards::parse_plugin_card(&card.card).is_some() {
                card.options.remove("calendar");
            }
            return;
        }
        let monitor = matches!(self.kind, WidgetKind::Monitor(_));
        let face = match &self.kind {
            WidgetKind::Clock(clock) => Some(clock.face),
            _ => None,
        };
        let depth = face.is_some_and(|face| face.depth_style().is_some());
        let Some(text) = self.kind.locale_mut() else { return };
        if text.lang(interface) == Lang::Ar {
            return;
        }
        if text.hijri_in_arabic == Some(true) {
            text.hijri_in_arabic = None;
        }
        let was = match face {
            Some(ClockFace::Arabic) => Some(Numerals::EasternArabic),
            Some(_) => Some(Numerals::Western),
            None => monitor.then_some(Numerals::Western),
        };
        if Some(text.numerals) == was {
            text.numerals = Numerals::Auto;
        }
        let single = depth && of_look && text.calendar == Calendar::Gregorian;
        if single || text.calendar == if depth { Calendar::Both } else { Calendar::Gregorian } {
            text.calendar = Calendar::Auto;
        }
        if let WidgetKind::Clock(clock) = &mut self.kind {
            clock.single_date |= single;
        }
    }
}

/// Leaves to the language what only the old defaults had set in `items`,
/// written for `version`. Returns whether they are for this version now:
/// with an Arabic interface nothing is touched.
pub(crate) fn upgrade_items<'a>(items: impl IntoIterator<Item = &'a mut DesktopWidget>, version: u32, interface: Lang, of_look: impl Fn(&str) -> bool) -> bool {
    if version >= WIDGETS_VERSION || interface == Lang::Ar {
        return false;
    }
    for item in items {
        let of_look = of_look(&item.id);
        item.leave_to_language(interface, of_look);
    }
    true
}

/// Brings the desktop's and the lock screen's widgets forward. Returns
/// whether anything changed.
pub fn upgrade(cfg: &mut ShellConfig) -> bool {
    let interface = cfg.general.locale.lang();
    let first = dw::upgrade(&mut cfg.desktop.widgets);
    let looks = &cfg.looks;
    let desktop = &mut cfg.desktop.widgets;
    let left = upgrade_items(&mut desktop.items, desktop.version, interface, |id| looks.widgets.iter().any(|w| w.id == id));
    if left {
        desktop.version = WIDGETS_VERSION;
    }
    first | left | cfg.lock.widgets.upgrade(interface)
}

#[cfg(test)]
mod tests;
