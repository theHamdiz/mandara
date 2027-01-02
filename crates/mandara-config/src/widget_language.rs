//! Desktop widgets in the design language everything follows: what they stand
//! on is the language's, what they show and where stays the user's. Settings
//! are never changed by this: [`DesktopWidget::in_language`] is what the
//! desktop draws.

use crate::desktop::DesignLanguage;
use crate::desktop_widgets::{Chrome, ClockFace, DesktopWidget, Effect, HandStyle, Look, MonitorStyle, Plate, PlateShape, ProgressStyle, ShadowKind, TimerStyle, Tone, WidgetKind};

/// The plate of a widget that had none: its corners and padding, reference px.
const RADIUS: f32 = 28.0;
const PADDING: f32 = 20.0;
/// Of a small widget's shorter side, its padding takes no more than this.
const PADDING_SHARE: f32 = 0.14;
/// A short list of readings is fewer rows than two columns of pills need,
/// and a narrow one (reference px) has no room for two beside each other.
const PILL_ROWS: usize = 6;
pub const PILLS_MIN_W: f32 = 210.0;

/// Which of a design language's containers a widget stands on.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Container {
    Surface,
    Primary,
    Secondary,
    Tertiary,
}

/// Whether a clock of this face reads as a card.
pub(crate) fn stands_on_a_card(face: ClockFace) -> bool {
    matches!(
        face,
        ClockFace::Minimal | ClockFace::Headline | ClockFace::Greeting | ClockFace::DayNumeral | ClockFace::Stack | ClockFace::Superscript | ClockFace::Ring | ClockFace::Boxes | ClockFace::DotMatrix | ClockFace::Pixel | ClockFace::Word | ClockFace::SplitFlap | ClockFace::Binary
    )
}

impl WidgetKind {
    /// The time stands out, the day's weather and what is counted follow it,
    /// everything to read is quiet.
    pub fn container(&self) -> Container {
        match self {
            Self::Clock(_) => Container::Primary,
            Self::Weather(_) | Self::Sky(_) | Self::Media(_) => Container::Secondary,
            Self::Countdown(_) | Self::Progress(_) | Self::Pomodoro(_) => Container::Tertiary,
            _ => Container::Surface,
        }
    }

    /// Whether it reads as a card: words, readings and lists do. Pictures,
    /// ornaments, pets, lines set by hand and clocks that are a shape of
    /// their own stand free.
    fn is_card(&self) -> bool {
        match self {
            Self::Clock(clock) => stands_on_a_card(clock.face),
            Self::Decoration(_) | Self::Visualizer(_) | Self::Pet(_) | Self::Bubbles(_) | Self::Photo(_) | Self::Sticker(_) | Self::Note(_) | Self::Notebook(_) | Self::Jannah(_) | Self::Card(_) => false,
            _ => true,
        }
    }
}

impl WidgetKind {
    /// Material's own shapes, where a widget has the plain ones: a dial is a
    /// filled cookie, rings are waves, stacked digits take turns in two
    /// colours and a list of readings with room for it is one of pills.
    fn in_material(&mut self) {
        // (A circle is the plain shape of a mark.)
        let cookie = |shape: &mut PlateShape| {
            if *shape == PlateShape::Circle {
                *shape = PlateShape::Cookie;
            }
        };
        match self {
            Self::Clock(clock) if clock.face == ClockFace::Analog => {
                let dial = &mut clock.analog;
                dial.dial_fill = true;
                cookie(&mut dial.dial);
                if dial.hour_hand == HandStyle::Classic {
                    dial.hour_hand = HandStyle::Fill;
                }
            }
            Self::Clock(clock) => clock.face_options.two_tone = true,
            Self::Monitor(monitor) => {
                monitor.wavy |= monitor.style == MonitorStyle::Gauges;
                if monitor.style == MonitorStyle::Column && monitor.rows.len() >= PILL_ROWS && monitor.width >= PILLS_MIN_W {
                    monitor.style = MonitorStyle::Pills;
                }
            }
            Self::Weather(weather) => weather.badge = true,
            Self::Media(media) => {
                media.wavy = true;
                cookie(&mut media.button);
            }
            Self::Progress(progress) if progress.style == ProgressStyle::Ring => progress.style = ProgressStyle::WavyRing,
            Self::Pomodoro(timer) if timer.style == TimerStyle::Ring => timer.style = TimerStyle::Wave,
            Self::Date(date) => cookie(&mut date.marker),
            Self::Profile(profile) => cookie(&mut profile.avatar),
            _ => {}
        }
    }

    /// Whether each of its parts has a solid ground of its own.
    fn is_tiles(&self) -> bool {
        matches!(self, Self::Monitor(monitor) if monitor.style == MonitorStyle::Pills)
    }
}

impl Look {
    /// On the language's own plate: no second shadow, glow or line, and words
    /// in colours that read on it.
    fn on_plate(&mut self, plate: Plate) {
        // (An outline is a frame already, with room of its own.)
        if self.plate == Plate::None && self.outline_width <= 0.0 {
            (self.plate_radius, self.plate_padding, self.plate_shape) = (RADIUS, PADDING, PlateShape::Rect);
            self.lent = true;
        }
        if plate == Plate::Solid && self.plate_shape == PlateShape::Rect {
            self.plate_radius = RADIUS;
        }
        self.plate = plate;
        (self.effect, self.shadow, self.outline_width) = (Effect::None, ShadowKind::None, 0.0);
        for tone in [&mut self.tone, &mut self.accent] {
            if matches!(tone, Tone::Custom) {
                *tone = Tone::Auto;
            }
        }
    }
}

impl Look {
    /// How a widget wears a lent plate without growing: the size of what it
    /// shows, of its own, and the look its plate has around that. `content`
    /// is what it shows at full size, reference px. `None`: nothing to fit.
    pub fn worn(&self, content: (f32, f32)) -> Option<(f32, Self)> {
        let side = content.0.min(content.1);
        if !self.lent || side <= 0.0 {
            return None;
        }
        let padding = PADDING.min(side * PADDING_SHARE);
        Some((side / (side + 2.0 * padding), Self { plate_padding: padding, plate_radius: RADIUS * padding / PADDING, ..self.clone() }))
    }
}

impl DesktopWidget {
    /// The widget as `language` draws it.
    pub fn in_language(mut self, language: DesignLanguage) -> Self {
        let plate = match language {
            DesignLanguage::Mandara => return self,
            DesignLanguage::LiquidGlass => Plate::Glass,
            DesignLanguage::Material => Plate::Solid,
        };
        if language == DesignLanguage::Material {
            let before = self.clone();
            self.kind.in_material();
            // (A clock's digits and dials are as large in any colour and shape.)
            if !matches!(self.kind, WidgetKind::Clock(_)) && self.kind != before.kind {
                self.plain = Some(Box::new(before));
            }
        }
        let card = self.kind.is_card() && !(plate == Plate::Solid && self.kind.is_tiles());
        if let Some(look) = self.kind.look_mut()
            && look.chrome == Chrome::None
            && (card || look.plate != Plate::None)
        {
            look.on_plate(plate);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_widgets::{ClockWidget, Decoration, WeatherWidget};

    fn widget(kind: WidgetKind) -> DesktopWidget {
        DesktopWidget { kind, ..DesktopWidget::default() }
    }

    fn look(widget: &DesktopWidget) -> &Look {
        widget.kind.look().unwrap()
    }

    #[test]
    fn mandaras_own_language_leaves_widgets_alone() {
        let plain = widget(WidgetKind::Weather(WeatherWidget::default()));
        assert_eq!(plain.clone().in_language(DesignLanguage::Mandara), plain);
    }

    #[test]
    fn words_stand_on_the_languages_plate_and_ornaments_stand_free() {
        let weather = widget(WidgetKind::Weather(WeatherWidget { look: Look { effect: Effect::Glow, tone: Tone::Custom, ..Look::default() }, ..WeatherWidget::default() })).in_language(DesignLanguage::LiquidGlass);
        assert_eq!((look(&weather).plate, look(&weather).effect, look(&weather).tone, look(&weather).plate_radius), (Plate::Glass, Effect::None, Tone::Auto, RADIUS));
        let free = widget(WidgetKind::Decoration(Decoration::default()));
        assert_eq!(free.clone().in_language(DesignLanguage::LiquidGlass), free);
        let clock = |face| widget(WidgetKind::Clock(ClockWidget { face, ..ClockWidget::default() })).in_language(DesignLanguage::LiquidGlass);
        assert_eq!((look(&clock(ClockFace::Minimal)).plate, look(&clock(ClockFace::Shape)).plate), (Plate::Glass, Plate::None));
    }

    #[test]
    fn a_lent_plate_takes_no_more_room_than_the_widget() {
        let weather = widget(WidgetKind::Weather(WeatherWidget::default())).in_language(DesignLanguage::Material);
        for (w, h) in [(300.0, 40.0), (240.0, 250.0), (900.0, 500.0), (60.0, 400.0)] {
            let (scale, worn) = look(&weather).worn((w, h)).unwrap();
            let around = 2.0 * worn.plate_padding;
            assert!((w + around) * scale <= w + 0.01 && (h + around) * scale <= h + 0.01 && scale > 0.75, "{w}×{h}: {scale}");
        }
        // One of its own is as large as it was made.
        let own = widget(WidgetKind::Weather(WeatherWidget { look: Look { plate: Plate::Glass, ..Look::default() }, ..WeatherWidget::default() }));
        for drawn in [own.clone().in_language(DesignLanguage::Material), own, widget(WidgetKind::Weather(WeatherWidget::default()))] {
            assert_eq!(look(&drawn).worn((300.0, 200.0)), None);
        }
    }

    #[test]
    fn material_has_solid_plates_and_cookie_dials() {
        let weather = widget(WidgetKind::Weather(WeatherWidget::default())).in_language(DesignLanguage::Material);
        assert_eq!((look(&weather).plate, weather.kind.container()), (Plate::Solid, Container::Secondary));
        let dial = widget(WidgetKind::Clock(ClockWidget { face: ClockFace::Analog, ..ClockWidget::default() })).in_language(DesignLanguage::Material);
        let WidgetKind::Clock(clock) = &dial.kind else { panic!("still a clock") };
        assert_eq!((clock.analog.dial, clock.analog.dial_fill, clock.look.plate), (PlateShape::Cookie, true, Plate::None));
    }

    #[test]
    fn material_has_its_own_shape_for_every_plain_one() {
        use crate::desktop_widgets::{DateWidget, MediaWidget, MonitorWidget, ProgressWidget};
        let drawn = |kind| widget(kind).in_language(DesignLanguage::Material);
        // Readings are pills that stand free, each on a ground of its own.
        let pills = drawn(WidgetKind::Monitor(MonitorWidget::default()));
        assert!(matches!(&pills.kind, WidgetKind::Monitor(m) if m.style == MonitorStyle::Pills && m.look.plate == Plate::None));
        // Too few of them, or too narrow a column: rows, on a plate.
        for (rows, width) in [(2, 240.0), (13, 160.0)] {
            let mut short = MonitorWidget { width, ..MonitorWidget::default() };
            short.rows.truncate(rows);
            assert!(matches!(&drawn(WidgetKind::Monitor(short)).kind, WidgetKind::Monitor(m) if m.style == MonitorStyle::Column && m.look.plate == Plate::Solid));
        }
        // Another style stays as it was chosen, on a plate.
        let meters = drawn(WidgetKind::Monitor(MonitorWidget { style: MonitorStyle::Meters, ..MonitorWidget::default() }));
        assert!(matches!(&meters.kind, WidgetKind::Monitor(m) if m.style == MonitorStyle::Meters && m.look.plate == Plate::Solid));
        assert!(matches!(drawn(WidgetKind::Clock(ClockWidget::default())).kind, WidgetKind::Clock(c) if c.face_options.two_tone));
        assert!(matches!(drawn(WidgetKind::Media(MediaWidget::default())).kind, WidgetKind::Media(m) if m.wavy && m.button == PlateShape::Cookie));
        assert!(matches!(drawn(WidgetKind::Progress(ProgressWidget::default())).kind, WidgetKind::Progress(p) if p.style != ProgressStyle::Ring));
        // A shape you chose stays yours.
        assert!(matches!(drawn(WidgetKind::Date(DateWidget { marker: PlateShape::Squircle, ..DateWidget::default() })).kind, WidgetKind::Date(d) if d.marker == PlateShape::Squircle));
    }

    #[test]
    fn a_plate_keeps_its_shape_and_a_frame_its_plate() {
        let own = Look { plate: Plate::Solid, plate_radius: 6.0, ..Look::default() };
        let ornament = widget(WidgetKind::Decoration(Decoration { look: own.clone(), ..Decoration::default() })).in_language(DesignLanguage::LiquidGlass);
        assert_eq!((look(&ornament).plate, look(&ornament).plate_radius), (Plate::Glass, 6.0));
        let window = widget(WidgetKind::Weather(WeatherWidget { look: Look { chrome: Chrome::Window, ..own }, ..WeatherWidget::default() }));
        assert_eq!(window.clone().in_language(DesignLanguage::LiquidGlass), window);
    }
}
