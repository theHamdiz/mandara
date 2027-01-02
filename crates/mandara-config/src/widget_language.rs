//! Desktop widgets in the design language everything follows: what they stand
//! on is the language's, what they show and where stays the user's. Settings
//! are never changed by this: [`DesktopWidget::in_language`] is what the
//! desktop draws.

use crate::desktop::DesignLanguage;
use crate::desktop_widgets::{Chrome, ClockFace, DesktopWidget, Effect, HandStyle, Look, Plate, PlateShape, ShadowKind, Tone, WidgetKind};

/// The plate of a widget that had none: its corners and padding, reference px.
const RADIUS: f32 = 28.0;
const PADDING: f32 = 20.0;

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
    /// filled cookie and rings are waves.
    fn in_material(&mut self) {
        match self {
            Self::Clock(clock) if clock.face == ClockFace::Analog => {
                let dial = &mut clock.analog;
                dial.dial_fill = true;
                if dial.dial == PlateShape::Circle {
                    dial.dial = PlateShape::Cookie;
                }
                if dial.hour_hand == HandStyle::Classic {
                    dial.hour_hand = HandStyle::Fill;
                }
            }
            Self::Monitor(monitor) => monitor.wavy = true,
            _ => {}
        }
    }
}

impl Look {
    /// On the language's own plate: no second shadow, glow or line, and words
    /// in colours that read on it.
    fn on_plate(&mut self, plate: Plate) {
        if self.plate == Plate::None {
            (self.plate_radius, self.plate_padding) = (RADIUS, PADDING);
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

impl DesktopWidget {
    /// The widget as `language` draws it.
    pub fn in_language(mut self, language: DesignLanguage) -> Self {
        let plate = match language {
            DesignLanguage::Mandara => return self,
            DesignLanguage::LiquidGlass => Plate::Glass,
            DesignLanguage::Material => Plate::Solid,
        };
        if language == DesignLanguage::Material {
            self.kind.in_material();
        }
        let card = self.kind.is_card();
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
    fn material_has_solid_plates_and_cookie_dials() {
        let weather = widget(WidgetKind::Weather(WeatherWidget::default())).in_language(DesignLanguage::Material);
        assert_eq!((look(&weather).plate, weather.kind.container()), (Plate::Solid, Container::Secondary));
        let dial = widget(WidgetKind::Clock(ClockWidget { face: ClockFace::Analog, ..ClockWidget::default() })).in_language(DesignLanguage::Material);
        let WidgetKind::Clock(clock) = &dial.kind else { panic!("still a clock") };
        assert_eq!((clock.analog.dial, clock.analog.dial_fill, clock.look.plate), (PlateShape::Cookie, true, Plate::None));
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
