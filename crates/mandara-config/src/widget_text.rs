//! What a desktop widget's digits and dates are when nobody chose them:
//! Clock → Desktop clocks ([`DateTimeConfig::desktop_numerals`],
//! [`DateTimeConfig::desktop_calendar`]) first, then the language.
//!
//! Until [`WIDGETS_VERSION`] 2 the depth faces had both calendars, the
//! Arabic face Eastern digits and every Hijri date was in Arabic, whatever
//! the language. [`upgrade`] leaves those to the language, once; where Hijri
//! dates are at home ([`hijri_at_home`]) only what looks the same by itself.

use mandara_i18n::Lang;

use crate::desktop_widgets::{
    self as dw, Calendar, ClockFace, ClockWidget, DesktopWidget, Numerals, TextOptions,
    WIDGETS_VERSION, WidgetKind,
};
use crate::schema::ShellConfig;
use crate::{desktop::DateTimeConfig, desktop_cards, user_looks};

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
        let (numerals, calendar, hijri_in_arabic) = self.with(chosen);
        Self { numerals, calendar, hijri_in_arabic, language: self.language.clone() }
    }

    /// [`Self::following`], but for the language.
    fn with(&self, chosen: &DateTimeConfig) -> (Numerals, Calendar, Option<bool>) {
        let (mut numerals, mut calendar, mut hijri_in_arabic) = (self.numerals, self.calendar, self.hijri_in_arabic);
        if numerals == Numerals::Auto {
            numerals = chosen.desktop_numerals;
            // Western digits are asked for in every date.
            if numerals == Numerals::Western {
                hijri_in_arabic.get_or_insert(false);
            }
        }
        if calendar == Calendar::Auto {
            calendar = chosen.desktop_calendar;
        }
        (numerals, calendar, hijri_in_arabic)
    }

    /// Turns the Arabic Hijri date `on` or off in a widget written in
    /// `lang`. What it would be by itself stays left to the language.
    pub fn set_hijri_arabic(&mut self, on: bool, lang: Lang, chosen: &DateTimeConfig) {
        self.hijri_in_arabic = None;
        if self.with(chosen).2.unwrap_or(hijri_at_home(lang)) != on {
            self.hijri_in_arabic = Some(on);
        }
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

/// Whether a widget (a clock with `face`) set to `numerals` writes Eastern
/// Arabic digits in `lang`.
fn eastern(numerals: Numerals, face: Option<ClockFace>, lang: Lang) -> bool {
    match (numerals, face) {
        (Numerals::Auto, Some(ClockFace::Arabic)) => hijri_at_home(lang),
        (numerals, _) => numerals.eastern(lang == Lang::Ar),
    }
}

impl ClockWidget {
    /// Whether it writes Eastern Arabic digits in `lang`.
    pub fn eastern(&self, lang: Lang) -> bool {
        eastern(self.locale.numerals, Some(self.face), lang)
    }

    /// The calendar of its date in `lang`.
    pub fn calendar(&self, lang: Lang) -> Calendar {
        self.locale.calendar.or_of(lang, self.has_room_for_both())
    }

    fn has_room_for_both(&self) -> bool {
        self.face.depth_style().is_some() && !self.single_date
    }

    /// [`Self::eastern`], [`Self::calendar`] and
    /// [`TextOptions::hijri_arabic`] once it follows `chosen`
    /// ([`TextOptions::following`]).
    pub fn text_in(&self, lang: Lang, chosen: &DateTimeConfig) -> (bool, Calendar, bool) {
        let (numerals, calendar, hijri_in_arabic) = self.locale.with(chosen);
        (eastern(numerals, Some(self.face), lang), calendar.or_of(lang, self.has_room_for_both()), hijri_in_arabic.unwrap_or(hijri_at_home(lang)))
    }
}

impl DesktopWidget {
    /// The widget as the desktop shows it: [`TextOptions::following`]. Verses
    /// and hadith show no clock and no date, so they keep the digits of
    /// their language, those of the reference beside them.
    pub fn following(mut self, chosen: &DateTimeConfig) -> Self {
        if matches!(self.kind, WidgetKind::Hadith(_) | WidgetKind::Quran(_) | WidgetKind::Jannah(_)) {
            return self;
        }
        if let Some(text) = self.kind.locale_mut() {
            *text = text.following(chosen);
        }
        self
    }

    /// Leaves to the language what only the old defaults had set. Where
    /// Hijri dates are at home it goes on looking the same: what would not
    /// by itself is written out. `of_look`: a built-in Look brought it,
    /// whose clocks had the Gregorian date alone.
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
        // About the Hijri day: another calendar was chosen.
        let prayer = matches!(self.kind, WidgetKind::Prayer(_));
        let Some(text) = self.kind.locale_mut() else { return };
        let lang = text.lang(interface);
        let stays = hijri_at_home(lang) || hijri_at_home(interface);
        // Not for a widget in another language on such an interface.
        let hijri_by_itself = hijri_at_home(lang) || !stays;
        if text.hijri_in_arabic == Some(true) && hijri_by_itself {
            text.hijri_in_arabic = None;
        }
        // The Arabic face had them unless told otherwise.
        if (text.numerals, face) == (Numerals::Auto, Some(ClockFace::Arabic)) {
            text.numerals = Numerals::EasternArabic;
        }
        let was = match face {
            Some(ClockFace::Arabic) => Some(Numerals::EasternArabic),
            Some(_) => Some(Numerals::Western),
            None => monitor.then_some(Numerals::Western),
        };
        if Some(text.numerals) == was && (!stays || eastern(text.numerals, face, lang) == eastern(Numerals::Auto, face, lang)) {
            text.numerals = Numerals::Auto;
        }
        let single = depth && of_look && text.calendar == Calendar::Gregorian;
        let by_itself = match text.calendar {
            Calendar::Gregorian => single || !depth && !prayer,
            Calendar::Both => depth && hijri_by_itself,
            _ => false,
        };
        if by_itself {
            text.calendar = Calendar::Auto;
        }
        if let WidgetKind::Clock(clock) = &mut self.kind {
            clock.single_date |= single;
        }
    }
}

/// Leaves to the language what only the old defaults had set in `items`,
/// written for `version`. Returns whether they were for an older one.
pub(crate) fn upgrade_items<'a>(items: impl IntoIterator<Item = &'a mut DesktopWidget>, version: u32, interface: Lang, of_look: impl Fn(&str) -> bool) -> bool {
    if version >= WIDGETS_VERSION {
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
    // An active Look nobody had changed still counts as unchanged.
    let untouched = cfg.desktop.widgets.version < WIDGETS_VERSION && !cfg.looks.active.is_empty() && user_looks::owned_print(cfg) == cfg.looks.print;
    let first = dw::upgrade(&mut cfg.desktop.widgets);
    let looks = &cfg.looks;
    let desktop = &mut cfg.desktop.widgets;
    let left = upgrade_items(&mut desktop.items, desktop.version, interface, |id| looks.widgets.iter().any(|w| w.id == id));
    if left {
        desktop.version = WIDGETS_VERSION;
    }
    if untouched {
        cfg.looks.print = user_looks::owned_print(cfg);
    }
    first | left | cfg.lock.widgets.upgrade(interface)
}

#[cfg(test)]
mod tests;
