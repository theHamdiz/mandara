//! Studio → About: the people who built Mandara, loaded off the UI thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Entity, FontWeight, ImageSource,
    InteractiveElement as _, IntoElement, MouseButton, ObjectFit, ParentElement, Pixels, RenderImage,
    SharedString, StatefulInteractiveElement as _, Styled, StyledImage as _, WeakEntity, Window,
    canvas, div, img, px,
};
use mandara_config::ShellConfig;
use mandara_core::ToGpui;
use mandara_i18n::{t, tn};
use mandara_services::studio_feed::{self, Contributor};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::surfaces::{CardSurface as _, Fill};

use super::{StudioView, grouped};
use crate::text_field::TextField;
use crate::tokens::*;

mod crowd;

/// Search field height, matching the plugin store.
const SEARCH_H_PX: f32 = 40.0;
/// Decoded avatars kept while About is open. A 112 px thumb is 49 KiB, so
/// this holds the [`SHOWN`] faces of a page and as many found by searching.
const AVATAR_BUDGET_BYTES: usize = 8 * 1024 * 1024;
/// The most people in the grid at once, most contributions first. Searching
/// finds everyone.
const SHOWN: usize = 100;
/// The sharpest picture kept, in pixels per logical one.
const MAX_DENSITY: f32 = 2.0;

/// Load state of the contributor list.
#[derive(Default)]
pub(super) struct Board {
    pub people: Rc<[Contributor]>,
    pub loading: bool,
    pub error: Option<String>,
    pub started: bool,
    pub(super) generation: u64,
    pub query: String,
    pub search: Option<Entity<TextField>>,
    /// The people in the grid, as places in `people`.
    shown: Vec<usize>,
    crowd: crowd::Crowd,
}

impl Board {
    /// Forgets the visit: the list, the search and the open cards.
    pub(super) fn leave(&mut self) {
        *self = Self {
            generation: self.generation.wrapping_add(1),
            ..Self::default()
        };
    }

    /// Picks the people for the grid: those the search finds, up to
    /// [`SHOWN`]. The list comes with the most contributions first.
    fn pick(&mut self) {
        let query = self.query.trim();
        self.shown.clear();
        self.shown.extend(
            self.people
                .iter()
                .enumerate()
                .filter(|(_, person)| finds(&person.login, query))
                .map(|(index, _)| index)
                .take(SHOWN),
        );
    }
}

/// Whether `login` contains `query`, in capitals or not. (Logins are ASCII.)
fn finds(login: &str, query: &str) -> bool {
    query.is_empty()
        || login
            .as_bytes()
            .windows(query.len())
            .any(|part| part.eq_ignore_ascii_case(query.as_bytes()))
}

thread_local! {
    static ABOUT_VIEW: RefCell<Option<WeakEntity<StudioView>>> = const { RefCell::new(None) };
}

enum Face {
    Loading,
    Ready(Arc<RenderImage>),
    Missing,
}

thread_local! {
    static FACES: RefCell<HashMap<String, Face>> = RefCell::default();
    static FACE_BYTES: RefCell<usize> = const { RefCell::new(0) };
    static FACE_VISIT: RefCell<u64> = const { RefCell::new(0) };
}

/// Drops decoded avatars when About is left.
pub(super) fn release(cx: &mut App) {
    let images: Vec<Arc<RenderImage>> = FACES.with(|faces| {
        faces
            .borrow_mut()
            .drain()
            .filter_map(|(_, face)| match face {
                Face::Ready(image) => Some(image),
                Face::Loading | Face::Missing => None,
            })
            .collect()
    });
    FACE_BYTES.with(|bytes| *bytes.borrow_mut() = 0);
    FACE_VISIT.with(|visit| {
        let mut visit = visit.borrow_mut();
        *visit = visit.wrapping_add(1);
    });
    for image in images {
        cx.drop_image(image, None);
    }
}

impl StudioView {
    /// Starts the contributor load once per About visit.
    pub(super) fn contributors_prime(&mut self, cx: &mut Context<Self>) {
        if self.contributors.started {
            return;
        }
        self.contributors.started = true;
        ABOUT_VIEW.with(|view| *view.borrow_mut() = Some(cx.entity().downgrade()));
        if self.contributors.people.is_empty()
            && let Some(cached) = studio_feed::contributors_cached()
        {
            self.contributors.people = cached.into();
        }
        self.contributors.loading = true;
        self.contributors.generation = self.contributors.generation.wrapping_add(1);
        let generation = self.contributors.generation;
        let task = cx
            .background_executor()
            .spawn(async move { studio_feed::contributors() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |studio, cx| {
                if studio.contributors.generation != generation {
                    return;
                }
                studio.contributors.loading = false;
                match result {
                    Ok(people) => {
                        if *studio.contributors.people != *people {
                            studio.contributors.people = people.into();
                            studio.contributors.crowd.reset();
                        }
                        studio.contributors.error = None;
                    }
                    Err(error) => studio.contributors.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn contributors_search(&mut self, cx: &mut Context<Self>) -> Entity<TextField> {
        if let Some(field) = &self.contributors.search {
            return field.clone();
        }
        let this = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                String::new(),
                t("Search contributors…"),
                true,
                Rc::new(move |value: String, _, cx| {
                    let _ = this.update(cx, |studio, cx| {
                        studio.contributors.query = value;
                        studio.contributors.crowd.reset();
                        cx.notify();
                    });
                }),
                cx,
            )
            .bare()
        });
        self.contributors.search = Some(field.clone());
        field
    }

    /// The people who built Mandara, under the project links.
    pub(super) fn contributors_card(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.contributors_prime(cx);
        let width = self.page.column_w - 2.0 * SPACE_16_PX;
        let body = if self.contributors.loading && self.contributors.people.is_empty() {
            div()
                .text_size(px(TEXT_13_PX))
                .text_color(p.on_surface_variant.hsla())
                .child(t("Loading contributors…"))
                .into_any_element()
        } else if self.contributors.people.is_empty() {
            let message = self
                .contributors
                .error
                .clone()
                .unwrap_or_else(|| t("Couldn't load contributors").into());
            div()
                .row()
                .items_center()
                .gap(px(SPACE_12_PX))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(TEXT_13_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .child(message),
                )
                .child(
                    super::store_page::pill(
                        "about-contributors-retry",
                        Some("refresh"),
                        t("Retry"),
                        super::store_page::Tone::Glass,
                        super::store_page::ButtonSize::Small,
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.contributors.started = false;
                        this.contributors_prime(cx);
                        cx.notify();
                    })),
                )
                .into_any_element()
        } else {
            self.contributors.pick();
            let search = self.contributors_search(cx);
            let people = if self.contributors.shown.is_empty() {
                div()
                    .text_size(px(TEXT_13_PX))
                    .text_color(p.on_surface_variant.hsla())
                    .child(t("No matches"))
                    .into_any_element()
            } else {
                self.crowd(width, cfg, p, window, cx)
            };
            div()
                .row()
                .flex_col()
                .gap(px(SPACE_16_PX))
                .child(
                    div()
                        .h(px(SEARCH_H_PX))
                        .px(px(SPACE_12_PX))
                        .rounded(px(RADIUS_12_PX))
                        .bg(p.surface_container_high.with_alpha(ALPHA_70).hsla())
                        .row()
                        .items_center()
                        .gap(px(SPACE_8_PX))
                        .on_mouse_down(MouseButton::Left, super::keyboard::focus_field(&search))
                        .child(mandara_ui::icons::icon(
                            "search",
                            ICON_14_PX,
                            p.on_surface_variant,
                        ))
                        .child(div().flex_1().min_w(px(0.0)).child(search)),
                )
                .child(people)
                .into_any_element()
        };
        let count = self.contributors.people.len();
        let caption = (count > 0).then(|| {
            SharedString::from(tn("1 person", "{count} people", count, &[("count", &count)]))
        });
        grouped::section(
            grouped::header(t("Contributors"), caption, Vec::new(), p),
            div()
                .clipped_card_surface(
                    grouped::radius(),
                    Fill(p.surface_container, None),
                    Vec::new(),
                    p,
                )
                .p(px(SPACE_16_PX))
                .child(body),
        )
        .into_any_element()
    }
}

fn profile_url(person: &Contributor) -> String {
    if person.html_url.starts_with("https://github.com/") {
        person.html_url.clone()
    } else if person
        .login
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        format!("https://github.com/{}", person.login)
    } else {
        "https://github.com/theHamdiz/mandara/graphs/contributors".into()
    }
}

/// The round picture at `url`, `edge` px wide, or the first letter of `login`.
fn avatar(url: &str, login: &str, edge: f32, scale: f32, p: &MandaraPalette) -> AnyElement {
    let ready = FACES.with(|faces| match faces.borrow().get(url) {
        Some(Face::Ready(image)) => Some(image.clone()),
        _ => None,
    });
    let round = div().relative().size(px(edge)).rounded_full().overflow_hidden().flex_none();
    let round = match ready {
        // Square corners would show on the round frame.
        Some(image) => round.child(img(ImageSource::Render(image)).size_full().rounded_full().object_fit(ObjectFit::Cover)),
        None => round
            .flex()
            .items_center()
            .justify_center()
            .bg(p.primary.with_alpha(ALPHA_18).hsla())
            .text_color(p.primary.hsla())
            .text_size(px(TEXT_18_PX))
            .font_weight(FontWeight::SEMIBOLD)
            .child(login.chars().next().unwrap_or('?').to_uppercase().to_string()),
    };
    if url.is_empty() {
        return round.into_any_element();
    }
    let request = SharedString::from(url);
    let pixels = (edge * scale.clamp(1.0, MAX_DENSITY)).ceil() as u32;
    round
        .child(
            canvas(
                move |bounds, window, cx| want_face(&request, pixels, bounds, window, cx),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

fn want_face(url: &str, edge: u32, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    if !bounds.intersects(&window.content_mask().bounds) {
        return;
    }
    let fresh = FACES.with(|faces| {
        let mut faces = faces.borrow_mut();
        if faces.contains_key(url) {
            false
        } else {
            faces.insert(url.into(), Face::Loading);
            true
        }
    });
    if !fresh {
        return;
    }
    let visit = FACE_VISIT.with(|visit| *visit.borrow());
    let url = url.to_string();
    cx.spawn(async move |cx| {
        let thumb = move |bytes: Vec<u8>| mandara_ui::plugin_art::bytes_thumb(&bytes, edge, edge);
        // The saved picture shows at once, while GitHub is asked whether it
        // is still theirs.
        let job = url.clone();
        let saved = cx.background_executor().spawn(async move { studio_feed::avatar_saved(&job).and_then(thumb) }).await;
        let shown = saved.is_some();
        if shown && !cx.update(|cx| show_face(visit, &url, saved, cx)) {
            return;
        }
        let job = url.clone();
        let new = cx.background_executor().spawn(async move {
            let new = studio_feed::avatar_update(&job).ok().flatten();
            // Nothing new and nothing shown: an earlier visit's request may
            // have saved it since this one looked.
            new.or_else(|| (!shown).then(|| studio_feed::avatar_saved(&job)).flatten()).and_then(thumb)
        }).await;
        if new.is_some() || !shown {
            cx.update(|cx| show_face(visit, &url, new, cx));
        }
    })
    .detach();
}

/// Shows `image` (`None`: the letter) as the face of `url`, in place of the
/// one shown so far. Returns whether About is still open on that visit.
fn show_face(visit: u64, url: &str, image: Option<Arc<RenderImage>>, cx: &mut App) -> bool {
    let current = face_load_is_current(visit, url);
    let discard = if current { put_face(url, image) } else { image };
    if let Some(image) = discard {
        cx.drop_image(image, None);
    }
    if current && let Some(view) = ABOUT_VIEW.with(|view| view.borrow().clone()) {
        let _ = view.update(cx, |_, cx| cx.notify());
    }
    current
}

/// Keeps `image` as the face of `url` within [`AVATAR_BUDGET_BYTES`].
/// Returns the image that isn't shown (any longer).
fn put_face(url: &str, image: Option<Arc<RenderImage>>) -> Option<Arc<RenderImage>> {
    let bytes = |image: &Arc<RenderImage>| {
        let size = image.size(0);
        size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
    };
    FACES.with(|faces| {
        let mut faces = faces.borrow_mut();
        let before = match faces.get(url) {
            Some(Face::Ready(image)) => Some(image.clone()),
            _ => None,
        };
        let total = FACE_BYTES.with(|total| *total.borrow()) - before.as_ref().map_or(0, bytes) + image.as_ref().map_or(0, bytes);
        if total > AVATAR_BUDGET_BYTES {
            // The one shown stays.
            if before.is_none() {
                faces.insert(url.into(), Face::Missing);
            }
            return image;
        }
        FACE_BYTES.with(|bytes| *bytes.borrow_mut() = total);
        faces.insert(url.into(), image.map_or(Face::Missing, Face::Ready));
        before
    })
}

/// Whether a finished avatar still belongs to the open About visit.
fn face_load_is_current(visit: u64, url: &str) -> bool {
    FACE_VISIT.with(|current| *current.borrow()) == visit
        && FACES.with(|faces| faces.borrow().contains_key(url))
}

pub(super) fn open_url(url: String) {
    std::thread::spawn(move || {
        if let Err(err) = mandara_services::session::open_uri(&url) {
            tracing::warn!("opening {url}: {err}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_links_stay_on_github() {
        let person = Contributor {
            login: "ada".into(),
            contributions: 1,
            avatar_url: String::new(),
            html_url: "https://github.com/ada".into(),
            kind: "User".into(),
        };
        assert_eq!(profile_url(&person), "https://github.com/ada");
        let odd = Contributor {
            login: "ada lovelace".into(),
            contributions: 1,
            avatar_url: String::new(),
            html_url: "javascript:alert(1)".into(),
            kind: "User".into(),
        };
        assert_eq!(
            profile_url(&odd),
            "https://github.com/theHamdiz/mandara/graphs/contributors"
        );
    }

    /// A hundred people at most, the busiest first; a search looks through
    /// everyone.
    #[test]
    fn the_grid_holds_a_hundred_and_the_search_finds_the_rest() {
        let person = |i: u64| Contributor {
            login: format!("Person-{i}"),
            contributions: 250 - i,
            avatar_url: String::new(),
            html_url: String::new(),
            kind: "User".into(),
        };
        let mut board = Board {
            people: (0..250).map(person).collect(),
            ..Default::default()
        };
        board.pick();
        assert_eq!(board.shown, (0..SHOWN).collect::<Vec<_>>());
        board.query = " person-24 ".into();
        board.pick();
        assert_eq!(board.shown[..2], [24, 240]);
        board.query = "كاف".into();
        board.pick();
        assert!(board.shown.is_empty());
        let generation = board.generation;
        board.leave();
        assert!(board.people.is_empty() && board.query.is_empty() && board.generation != generation);
    }

    #[test]
    fn a_finished_avatar_is_dropped_after_about_is_left() {
        let url = "https://avatars.githubusercontent.com/u/1".to_string();
        FACES.with(|faces| {
            faces.borrow_mut().insert(url.clone(), Face::Loading);
        });
        let visit = FACE_VISIT.with(|visit| *visit.borrow());
        assert!(face_load_is_current(visit, &url));
        FACE_VISIT.with(|visit| {
            let mut visit = visit.borrow_mut();
            *visit = visit.wrapping_add(1);
        });
        assert!(!face_load_is_current(visit, &url), "leaving About drops a late avatar");
        FACES.with(|faces| faces.borrow_mut().remove(&url));
        FACE_VISIT.with(|current| *current.borrow_mut() = visit);
        FACES.with(|faces| {
            faces.borrow_mut().insert(url.clone(), Face::Loading);
        });
        assert!(face_load_is_current(visit, &url));
        FACES.with(|faces| faces.borrow_mut().remove(&url));
        assert!(!face_load_is_current(visit, &url), "a face no longer tracked is dropped");
    }
}
