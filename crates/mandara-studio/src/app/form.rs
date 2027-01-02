//! Small building blocks shared by the Network, Input, Applications and
//! Profiles pages: page-local text inputs (values kept outside the
//! config), background jobs, an on/off switch, a status note and a Wi-Fi
//! QR code.

use mandara_ui::components::glass::Lit as _;
use mandara_ui::components::notice::{ERROR_LINES, Level, notice};
use mandara_ui::bidi::Bidi as _;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{AnyElement, App, AppContext as _, Context, Entity, Global, IntoElement, ParentElement, Styled, Window, div, px};
use mandara_core::ToGpui;
use mandara_i18n::tk;
use mandara_theme::{Color, MandaraPalette};
use mandara_ui::icons::icon;

use super::StudioView;
use crate::text_field::TextField;
use crate::tokens::*;

/// Page-local inputs by key: the field and its current text.
#[derive(Default)]
struct Inputs {
    fields: HashMap<String, (Entity<TextField>, String)>,
}
impl Global for Inputs {}

/// A text input whose value lives in Studio (not the config): read it with
/// [`value`], reset it with [`clear`].
pub(super) fn input(key: &str, placeholder: &'static str, masked: bool, cx: &mut Context<StudioView>) -> Entity<TextField> {
    made(key, placeholder, move |f| if masked { f.masked() } else { f }, cx)
}

/// An [`input`] that narrows a list: a magnifier before the text and a
/// button that empties it after.
pub(super) fn search(key: &str, placeholder: &'static str, cx: &mut Context<StudioView>) -> Entity<TextField> {
    made(key, placeholder, TextField::search, cx)
}

fn made(key: &str, placeholder: &'static str, finish: impl FnOnce(TextField) -> TextField, cx: &mut Context<StudioView>) -> Entity<TextField> {
    if let Some((f, _)) = cx.default_global::<Inputs>().fields.get(key) {
        return f.clone();
    }
    let k = key.to_string();
    let field = cx.new(|cx| {
        let f = TextField::new(
            String::new(),
            placeholder,
            true,
            Rc::new(move |value, _, cx| {
                if let Some(entry) = cx.default_global::<Inputs>().fields.get_mut(&k) {
                    entry.1 = value;
                }
            }),
            cx,
        );
        finish(f)
    });
    cx.default_global::<Inputs>().fields.insert(key.to_string(), (field.clone(), String::new()));
    field
}

/// The text typed into input `key` (trimmed).
pub(super) fn value(key: &str, cx: &App) -> String {
    cx.try_global::<Inputs>().and_then(|i| i.fields.get(key)).map(|(_, v)| v.trim().to_string()).unwrap_or_default()
}

/// Empties input `key`.
pub(super) fn clear(key: &str, cx: &mut App) {
    let field = cx.try_global::<Inputs>().and_then(|i| i.fields.get(key)).map(|(f, _)| f.clone());
    if let Some(f) = field {
        f.update(cx, |f, _| f.set(""));
    }
    if let Some(entry) = cx.default_global::<Inputs>().fields.get_mut(key) {
        entry.1.clear();
    }
}

/// Lets go of input `key` and its text.
pub(super) fn discard(key: &str, cx: &mut App) {
    cx.default_global::<Inputs>().fields.remove(key);
}

/// Sets input `key`'s text (pre-filling an editor).
pub(super) fn fill(key: &str, text: &str, cx: &mut App) {
    let field = cx.try_global::<Inputs>().and_then(|i| i.fields.get(key)).map(|(f, _)| f.clone());
    if let Some(f) = field {
        f.update(cx, |f, _| f.set(text));
    }
    if let Some(entry) = cx.default_global::<Inputs>().fields.get_mut(key) {
        entry.1 = text.to_string();
    }
}

/// Moves the keyboard to input `key` with its text selected.
pub(super) fn type_over(key: &str, window: &mut Window, cx: &mut App) {
    let field = cx.try_global::<Inputs>().and_then(|i| i.fields.get(key)).map(|(f, _)| f.clone());
    if let Some(field) = field {
        field.update(cx, |f, cx| {
            f.select_all();
            f.focus(window, cx);
            cx.notify();
        });
    }
}

/// Runs blocking `work` on the background executor, then `done` on the UI
/// thread with its result.
pub(super) fn job<T: Send + 'static>(
    cx: &mut Context<StudioView>,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(&mut StudioView, Result<T, String>, &mut Context<StudioView>) + 'static,
) {
    let task = cx.background_executor().spawn(async move { work() });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |view, cx| {
            done(view, result, cx);
            cx.notify();
        });
    })
    .detach();
}

/// Runs a shell command over IPC (`["bluetooth", "trust", "on", addr]`)
/// and hands back its JSON; an error when the shell isn't running.
pub(super) fn shell(args: Vec<String>, cx: &mut Context<StudioView>, done: impl FnOnce(&mut StudioView, Result<serde_json::Value, String>, &mut Context<StudioView>) + 'static) {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let task = crate::perf::query(&words, cx);
    cx.spawn(async move |this, cx| {
        let result = match task {
            Some(task) => task.await,
            None => Err(mandara_i18n::t("Studio isn't connected to the shell").to_string()),
        };
        let _ = this.update(cx, |view, cx| {
            done(view, result, cx);
            cx.notify();
        });
    })
    .detach();
}

/// A pill switch (matches the shell's panel switches).
pub(super) fn switch(on: bool, p: &MandaraPalette) -> AnyElement {
    mandara_ui::plugins::network::switch(on, p).into_any_element()
}

/// What came of something: done, or what went wrong.
pub(super) fn note(text: &str, error: bool, p: &MandaraPalette) -> AnyElement {
    notice(if error { Level::Error } else { Level::Success }, text.to_owned()).lines(ERROR_LINES).draw(p).into_any_element()
}

/// QR modules must contrast whatever the theme: dark on light.
const QR_LIGHT: &str = "#ffffff";
const QR_DARK: &str = "#111111";
/// Quiet zone around the code, in modules (the QR spec asks for 4).
const QR_QUIET_MODULES: f32 = 4.0;

/// A QR code for `payload` (`WIFI:…`), `module_px` per module.
pub(super) fn qr(payload: &str, module_px: f32) -> AnyElement {
    let Ok(code) = qrcodegen::QrCode::encode_text(payload, qrcodegen::QrCodeEcc::Medium) else {
        return div().into_any_element();
    };
    let n = code.size();
    let (light, dark) = (Color::hex(QR_LIGHT).hsla(), Color::hex(QR_DARK).hsla());
    let rows = (0..n).map(|y| {
        // Consecutive dark modules become one bar (fewer elements).
        // Never mirrored: a QR code reads the same in every language.
        let mut row = div().ltr_row().h(px(module_px));
        let mut x = 0;
        while x < n {
            let on = code.get_module(x, y);
            let start = x;
            while x < n && code.get_module(x, y) == on {
                x += 1;
            }
            let w = (x - start) as f32 * module_px;
            row = row.child(div().w(px(w)).h_full().when_dark(on, dark));
        }
        row
    });
    div()
        .p(px(module_px * QR_QUIET_MODULES))
        .bg(light)
        .rounded(px(RADIUS_12_PX))
        .row()
        .flex_col()
        .flex_none()
        .children(rows)
        .into_any_element()
}

trait WhenDark {
    fn when_dark(self, on: bool, color: gpui::Hsla) -> Self;
}

impl WhenDark for gpui::Div {
    fn when_dark(self, on: bool, color: gpui::Hsla) -> Self {
        if on { self.bg(color) } else { self }
    }
}

/// Labels of settings inside a tab, which its search result covers too.
const TAB_SETTINGS: &[(&str, &[&str])] = &[("typography/library", &[tk("Browse online"), tk("Sources"), tk("Add a font index"), tk("Install fonts from files")])];

/// Whether `text` holds `q` (lowercase), in English or translated.
fn names(text: &str, q: &str) -> bool {
    text.to_lowercase().contains(q) || mandara_i18n::tr(text).to_lowercase().contains(q)
}

fn covers(keywords: &str, q: &str) -> bool {
    keywords.split_whitespace().any(|k| k.starts_with(q)) || keywords.contains(q)
}

/// `(icon, section)` of every page whose title or topics match `q`
/// (lowercase).
fn matching_pages(q: &str) -> Vec<(&'static str, crate::registry::Section)> {
    mandara_ui::overlays::STUDIO_SECTIONS
        .iter()
        .filter(|(_, title, _, keywords)| names(title, q) || covers(keywords, q))
        .filter_map(|(slug, _, icon_name, _)| crate::resolve_section(slug).map(|s| (*icon_name, s)))
        .collect()
}

/// `(target, title, icon)` of every tab whose title, topics or settings
/// match `q` (lowercase).
fn matching_tabs(q: &str) -> Vec<(&'static str, &'static str, &'static str)> {
    mandara_ui::overlays::STUDIO_TABS
        .iter()
        .filter(|(target, title, _, keywords)| names(title, q) || covers(keywords, q) || TAB_SETTINGS.iter().any(|(tab, labels)| tab == target && labels.iter().any(|label| names(label, q))))
        .map(|(target, title, icon_name, _)| (*target, *title, *icon_name))
        .collect()
}

/// What a search finds besides settings.
#[derive(Default)]
pub(super) struct Found {
    /// See [`matching_pages`].
    pub pages: Vec<(&'static str, crate::registry::Section)>,
    /// See [`matching_tabs`].
    pub tabs: Vec<(&'static str, &'static str, &'static str)>,
}

/// The pages and tabs `query` finds. The sidebar and the page ask for the
/// same ones with every frame, so the last answer is kept, by query and
/// language.
pub(super) fn found(query: &str) -> Rc<Found> {
    thread_local! {
        static LAST: RefCell<(String, Option<mandara_i18n::Lang>, Rc<Found>)> = RefCell::default();
    }
    LAST.with_borrow_mut(|(asked, lang, found)| {
        let now = mandara_i18n::language();
        if asked != query || *lang != Some(now) {
            let q = query.trim().to_lowercase();
            *found = Rc::new(if q.is_empty() { Found::default() } else { Found { pages: matching_pages(&q), tabs: matching_tabs(&q) } });
            *lang = Some(now);
            query.clone_into(asked);
        }
        found.clone()
    })
}

/// Pages matched by a search: their title (English or translated) or the
/// topics they cover (the launcher's keywords), as chips that open them.
pub(super) fn page_matches(query: &str, p: &MandaraPalette, cx: &mut Context<StudioView>) -> Option<AnyElement> {
    use gpui::{ClickEvent, InteractiveElement as _, SharedString, StatefulInteractiveElement as _};
    let found = found(query);
    if found.pages.is_empty() && found.tabs.is_empty() {
        return None;
    }
    let chip = |id: &str, icon_name: &'static str, label: &str| {
        div()
            .id(SharedString::from(format!("page-hit-{id}")))
            .h(px(DIM_36_PX))
            .px(px(SPACE_14_PX))
            .rounded_full()
            .row()
            .items_center()
            .gap(px(SPACE_8_PX))
            .cursor_pointer()
            .bg(p.surface_container_high.hsla())
            .hover(|s| s.bg(p.primary.with_alpha(ALPHA_12).hsla()))
            .lit_button(DIM_36_PX)
            .child(icon(icon_name, ICON_15_PX, p.primary))
            .child(label.to_owned())
            .child(icon(mandara_ui::bidi::dir_icon("chevron-right"), ICON_12_PX, p.on_surface_variant))
    };
    let mut chips = Vec::new();
    for &(icon_name, section) in &found.pages {
        chips.push(chip(section.title(), icon_name, &section.label()).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.search.update(cx, |f, _| f.set(""));
            this.query.clear();
            this.show(section, cx);
        })));
    }
    for &(target, title, icon_name) in &found.tabs {
        chips.push(chip(target, icon_name, mandara_i18n::t(title)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.search.update(cx, |f, _| f.set(""));
            this.query.clear();
            // Studio is busy with this click until then.
            cx.defer(move |cx| crate::open_at(Some(target), cx));
        })));
    }
    Some(
        div()
            .row()
            .flex_col()
            .gap(px(SPACE_10_PX))
            .child(super::compositor_page::group_title(mandara_i18n::t("Pages"), p))
            .child(div().row().flex_wrap().gap(px(SPACE_8_PX)).children(chips))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_finds_pages_by_topic() {
        use crate::registry::Section;
        let pages = |q: &str| super::matching_pages(q).into_iter().map(|(_, s)| s).collect::<Vec<_>>();
        assert!(pages("vpn").contains(&Section::Network));
        assert!(pages("cursor").contains(&Section::Input));
        assert!(pages("autostart").contains(&Section::Applications));
        assert!(pages("undo").contains(&Section::Profiles));
        assert!(pages("zzzz-nothing").is_empty());
    }

    /// The font library has no settings rows, so its words lead to its tab.
    #[test]
    fn search_finds_the_font_library() {
        let found = |q: &str| super::matching_tabs(q).iter().any(|(target, ..)| *target == "typography/library");
        for q in ["font library", "install", "download", "google fonts", "noto", "ttf", "otf", "browse online", "sources"] {
            assert!(found(q), "{q}");
        }
        assert!(!found("cursor") && !found("zzzz-nothing"));
        for (target, _) in super::TAB_SETTINGS {
            assert!(mandara_ui::overlays::STUDIO_TABS.iter().any(|(tab, ..)| tab == target), "{target}");
        }
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            for label in ["Font library", "Browse online"] {
                assert!(found(&mandara_i18n::tr(label)), "{label}");
            }
        });
    }

    /// Every frame asks twice; the words are gone through once for each
    /// query, and again in another language.
    #[test]
    fn a_search_goes_through_the_words_once() {
        let first = super::found(" Font Library ");
        assert!(first.tabs.iter().any(|(target, ..)| *target == "typography/library"));
        assert!(std::rc::Rc::ptr_eq(&first, &super::found(" Font Library ")));
        mandara_i18n::with_language(Some(mandara_i18n::Lang::Ar), || {
            let word = mandara_i18n::tr("Font library");
            assert!(!std::rc::Rc::ptr_eq(&first, &super::found(" Font Library ")));
            assert!(super::found(&word).tabs.iter().any(|(target, ..)| *target == "typography/library"));
        });
        assert!(super::found("  ").pages.is_empty() && super::found("").tabs.is_empty());
    }

    #[test]
    fn wifi_payload_encodes() {
        let payload = mandara_config::connectivity::wifi_qr_payload("Mandara hotspot", Some("k3yp4ss-word"), false);
        let code = qrcodegen::QrCode::encode_text(&payload, qrcodegen::QrCodeEcc::Medium).unwrap();
        assert!(code.size() >= 21);
    }
}
