//! Choosing with the keyboard among the buttons of a card over a board: the
//! arrows, WASD or Tab walk along them in reading order and round the ends,
//! Enter or Space takes one. A ring shows where the keyboard is, and the
//! card scrolls to it; the pointer needs none.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{App, Context, Div, KeyDownEvent, ParentElement as _, ScrollHandle, Stateful, StatefulInteractiveElement as _, Styled as _, Window, canvas, div, point, px};
use mandara_core::ToGpui as _;
use mandara_theme::catalog::ensure_contrast;

use super::chrome::{Look, is_press};

/// The ring: how far off its button it lies (off plain words: further along
/// them), its line, and what it needs to stand out from the card.
const OFF_PX: f32 = 5.0;
const OFF_WORDS_PX: f32 = 12.0;
const LINE_PX: f32 = 2.0;
const CONTRAST: f32 = 3.0;
/// A button scrolled to keeps this far from the card's edge.
const MARGIN_PX: f32 = 12.0;

/// What a card offers, in the order it is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices<C> {
    pub all: Vec<C>,
    /// The filled one: what Enter takes before an arrow was pressed.
    pub main: Option<C>,
}

/// What a key did.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Turn<C> {
    Moved,
    Take(C),
}

pub struct Picker<C> {
    /// Where the keyboard is, once it was used.
    at: Cell<Option<C>>,
    scroll: ScrollHandle,
    /// The ring moved: scroll to it once it is laid out.
    reveal: Rc<Cell<bool>>,
}

impl<C: Copy> Default for Picker<C> {
    fn default() -> Self {
        Self { at: Cell::new(None), scroll: ScrollHandle::new(), reveal: Rc::default() }
    }
}

impl<C: Copy + PartialEq> Picker<C> {
    /// Puts the ring round `at`.
    fn go(&self, at: Option<C>) {
        self.at.set(at);
        self.reveal.set(at.is_some());
    }

    /// Another card, or none: no ring, from the top.
    pub fn reset(&self) {
        self.go(None);
        self.scroll.set_offset(point(px(0.0), px(0.0)));
    }

    /// `None`: the key does nothing among `choices`.
    fn key(&self, e: &KeyDownEvent, choices: &Choices<C>, rtl: bool) -> Option<Turn<C>> {
        let k = &e.keystroke;
        if k.modifiers.control || k.modifiers.platform || k.modifiers.alt {
            return None;
        }
        let all = &choices.all;
        let at = self.at.get().filter(|c| all.contains(c));
        if is_press(&k.key) {
            match at.or(choices.main) {
                // A key held down takes one, not what the next card offers.
                Some(c) if !e.is_held => return Some(Turn::Take(c)),
                Some(_) => {}
                // Nothing shows what it would take: show it first.
                None => self.go(all.first().copied()),
            }
            return Some(Turn::Moved);
        }
        let on = match k.key.as_str() {
            "tab" => !k.modifiers.shift,
            "right" | "d" => !rtl,
            "left" | "a" => rtl,
            "down" | "s" => true,
            "up" | "w" => false,
            _ => return None,
        };
        let n = all.len();
        let next = match at.or(choices.main).and_then(|c| all.iter().position(|o| *o == c)) {
            Some(i) => (i + if on { 1 } else { n - 1 }) % n,
            None if on => 0,
            None => n.saturating_sub(1),
        };
        self.go(all.get(next).copied());
        Some(Turn::Moved)
    }

    /// The ring round a button or, `off` further along, round words.
    fn ring(&self, el: Stateful<Div>, choice: C, off: f32, look: Look) -> Stateful<Div> {
        if self.at.get() != Some(choice) {
            return el;
        }
        let (scroll, reveal) = (self.scroll.clone(), self.reveal.clone());
        let place = canvas(
            move |at, window, _| {
                if !reveal.take() {
                    return;
                }
                let (card, was) = (scroll.bounds(), scroll.offset());
                let (above, below) = (card.top() + px(MARGIN_PX) - at.top(), at.bottom() - card.bottom() + px(MARGIN_PX));
                let y = if above > px(0.0) { (was.y + above).min(px(0.0)) } else { was.y - below.max(px(0.0)) };
                if y != was.y {
                    scroll.set_offset(point(was.x, y));
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        );
        el.relative().child(
            div()
                .absolute()
                .top(px(-OFF_PX))
                .bottom(px(-OFF_PX))
                .left(px(-off))
                .right(px(-off))
                .rounded_full()
                .border(px(LINE_PX))
                .border_color(ensure_contrast(look.accent, crate::glass::opaque(look.p.surface_container, look.p), CONTRAST).hsla())
                .child(place.absolute().size_full()),
        )
    }

    /// Scrolls `card` to the ring.
    pub fn scrolls(&self, card: Stateful<Div>) -> Stateful<Div> {
        card.track_scroll(&self.scroll)
    }

    #[cfg(test)]
    pub fn at(&self) -> Option<C> {
        self.at.get()
    }

    #[cfg(test)]
    pub fn scrolled(&self) -> f32 {
        -f32::from(self.scroll.offset().y)
    }
}

/// A view whose board gives way to cards with choices.
pub trait Choosing: Sized + 'static {
    type Choice: Copy + PartialEq + 'static;

    fn picker(&self) -> &Picker<Self::Choice>;
    /// What the card over the board offers (`None`: there is none).
    fn choices(&self, cx: &App) -> Option<Choices<Self::Choice>>;
    fn take(&mut self, choice: Self::Choice, window: &mut Window, cx: &mut Context<Self>);

    /// A key while a card may lie over the board; whether it was the card's.
    fn choice_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(choices) = self.choices(cx) else { return false };
        match self.picker().key(e, &choices, crate::bidi::rtl()) {
            None => return false,
            Some(Turn::Moved) => {}
            Some(Turn::Take(choice)) => {
                self.take(choice, window, cx);
                match self.choices(cx) {
                    Some(now) if now.all.contains(&choice) => self.picker().go(Some(choice)),
                    now => {
                        self.picker().reset();
                        self.picker().go(now.and_then(|n| n.main));
                    }
                }
            }
        }
        cx.notify();
        cx.stop_propagation();
        true
    }

    /// A key opened a card, or put it away: the ring is there at once.
    fn ring_at_start(&self, cx: &App) {
        self.picker().reset();
        self.picker().go(self.choices(cx).and_then(|c| c.main.or(c.all.first().copied())));
    }

    /// As a view draws: a card that went by itself leaves no ring for the
    /// next one.
    fn forget_choice(&self, cx: &App) {
        if self.picker().at.get().is_some() && self.choices(cx).is_none() {
            self.picker().reset();
        }
    }

    /// `button` takes `choice`.
    fn offer(&self, button: Stateful<Div>, choice: Self::Choice, look: Look, cx: &Context<Self>) -> Stateful<Div> {
        self.picker().ring(button, choice, OFF_PX, look).on_click(cx.listener(move |this, _, window, cx| {
            this.picker().go(None);
            this.take(choice, window, cx);
        }))
    }

    /// The same for a [`Look::quiet`] one.
    fn offer_words(&self, words: Stateful<Div>, choice: Self::Choice, look: Look, cx: &Context<Self>) -> Stateful<Div> {
        self.picker().ring(words, choice, OFF_WORDS_PX, look).on_click(cx.listener(move |this, _, window, cx| {
            this.picker().go(None);
            this.take(choice, window, cx);
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Shown, in_shell};
    use super::*;
    use gpui::{FocusHandle, InteractiveElement as _, IntoElement, Keystroke, Render};

    fn press(key: &'static str, is_held: bool) -> KeyDownEvent {
        KeyDownEvent { keystroke: Keystroke::parse(key).unwrap(), is_held, prefer_character_input: false }
    }

    #[test]
    fn arrows_walk_in_reading_order_and_round_the_ends() {
        let card = Choices { all: vec![3, 4, 5], main: Some(4) };
        for (rtl, on, back) in [(false, ["right", "d", "down", "s", "tab"], ["left", "a", "up", "w", "shift-tab"]), (true, ["left", "a", "down", "s", "tab"], ["right", "d", "up", "w", "shift-tab"])] {
            for (keys, met) in [(on, [5, 3, 4, 5, 3]), (back, [3, 5, 4, 3, 5])] {
                let p = Picker::default();
                for (key, at) in keys.into_iter().zip(met) {
                    assert_eq!(p.key(&press(key, false), &card, rtl), Some(Turn::Moved));
                    assert_eq!(p.at(), Some(at), "{key}, right to left: {rtl}");
                }
            }
        }
    }

    #[test]
    fn enter_takes_what_shows_and_only_once_when_held() {
        let p = Picker::default();
        let card = Choices { all: vec![1, 2], main: Some(2) };
        assert_eq!(p.key(&press("enter", false), &card, false), Some(Turn::Take(2)), "the filled one");
        assert_eq!(p.key(&press("enter", true), &card, false), Some(Turn::Moved));
        p.key(&press("right", false), &card, false);
        assert_eq!(p.key(&press("space", false), &card, false), Some(Turn::Take(1)));
        // Where no button is filled, the first press shows the ring.
        let (p, card) = (Picker::default(), Choices { main: None, ..card });
        assert_eq!((p.key(&press("enter", false), &card, false), p.at()), (Some(Turn::Moved), Some(1)));
        assert_eq!(p.key(&press("enter", false), &card, false), Some(Turn::Take(1)));
        // What another card offered isn't here.
        let other = Choices { all: vec![7, 8], main: Some(7) };
        assert_eq!(p.key(&press("enter", false), &other, false), Some(Turn::Take(7)));
        for key in ["escape", "n", "5", "ctrl-d", "super-right"] {
            assert_eq!(p.key(&press(key, false), &other, false), None, "{key}");
        }
        let none = Choices { all: Vec::<u8>::new(), main: None };
        assert_eq!(Picker::default().key(&press("up", false), &none, false), Some(Turn::Moved));
    }

    /// A card with twelve wide choices, and room for a few.
    struct Small {
        picker: Picker<u8>,
        focus: FocusHandle,
    }

    impl Choosing for Small {
        type Choice = u8;

        fn picker(&self) -> &Picker<u8> {
            &self.picker
        }

        fn choices(&self, _: &App) -> Option<Choices<u8>> {
            Some(Choices { all: (0..12).collect(), main: None })
        }

        fn take(&mut self, _: u8, _: &mut Window, _: &mut Context<Self>) {}
    }

    impl Render for Small {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let p = mandara_core::frame_palette(window, cx);
            let look = Look { p: &p, accent: p.primary, u: 1.0 };
            let chips = look.chips((0..12).map(|i| self.offer(look.chip(("chip", usize::from(i)), "A choice as wide as the card has room", false), i, look, cx)));
            div()
                .track_focus(&self.focus)
                .on_key_down(cx.listener(|this, e, window, cx| {
                    this.choice_key(e, window, cx);
                }))
                .relative()
                .size(px(260.0))
                .child(look.cover(look.over("New game").child(chips), &self.focus, &self.picker))
        }
    }

    #[test]
    fn the_card_scrolls_to_the_ring() {
        in_shell(async |cx| {
            let mut card = Shown::new(&cx, |_, cx| Small { picker: Picker::default(), focus: cx.focus_handle() });
            let mut at = |key: &'static str| {
                card.key(key);
                card.key("shift");
                card.view(|v, _| (v.picker.at().unwrap(), v.picker.scrolled()))
            };
            assert_eq!(at("down"), (0, 0.0));
            let (last, end) = at("up");
            assert!(last == 11 && end > 200.0, "{end}");
            let (_, near) = at("up");
            assert!(near <= end && near > 200.0, "{near}");
            let mut was = near;
            for i in (0..10).rev() {
                let (on, now) = at("up");
                assert!(on == i && now <= was, "{i}: {now} after {was}");
                was = now;
            }
            assert!(was < 60.0, "{was}");
        });
    }
}
