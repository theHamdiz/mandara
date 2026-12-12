//! Studio → About: the people who built Mandara, loaded off the UI thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, FontWeight, ImageSource, InteractiveElement,
    IntoElement, ObjectFit, ParentElement, Pixels, RenderImage, SharedString,
    StatefulInteractiveElement, Styled, StyledImage as _, WeakEntity, Window, canvas, div, img, px,
};
use mandara_core::ToGpui;
use mandara_i18n::{t, tf};
use mandara_services::studio_feed::{self, Contributor};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::components::surfaces::{CardSurface as _, Fill};

use super::{StudioView, grid, grouped};
use crate::tokens::*;

/// Avatar edge, logical px.
const AVATAR_PX: f32 = 36.0;
/// Contributor cards: minimum width, maximum width, gap.
const CARD_GRID: CardGrid = CardGrid {
    min_w: 196.0,
    max_w: 280.0,
    gap: SPACE_10_PX,
};
/// Decoded avatars kept while About is open.
const AVATAR_BUDGET_BYTES: usize = 4 * 1024 * 1024;

/// Load state of the contributor list.
#[derive(Default)]
pub(super) struct Board {
    pub people: Vec<Contributor>,
    pub loading: bool,
    pub error: Option<String>,
    pub started: bool,
    pub(super) generation: u64,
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
                        studio.contributors.people = people;
                        studio.contributors.error = None;
                    }
                    Err(error) => studio.contributors.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Contributor cards under the project links.
    pub(super) fn contributors_card(
        &mut self,
        p: &MandaraPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.contributors_prime(cx);
        let column = self.page.column_w;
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
            let fit = grid::fit(column, CARD_GRID);
            let cards = self
                .contributors
                .people
                .iter()
                .enumerate()
                .map(|(index, person)| person_card(index, person, fit.card_w, p));
            fit.render(cards).into_any_element()
        };
        let count = self.contributors.people.len();
        let caption = (count > 0)
            .then(|| SharedString::from(tf("{count} people", &[("count", &count.to_string())])));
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
                .row()
                .flex_col()
                .gap(px(SPACE_12_PX))
                .child(
                    div()
                        .text_size(px(TEXT_12_5_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .child(t("People who built Mandara")),
                )
                .child(body),
        )
        .into_any_element()
    }
}

fn person_card(index: usize, person: &Contributor, width: f32, p: &MandaraPalette) -> AnyElement {
    let login = person.login.clone();
    let url = profile_url(person);
    let count = tf(
        "{count} contributions",
        &[("count", &person.contributions.to_string())],
    );
    div()
        .id(SharedString::from(format!("about-contributor-{index}")))
        .w(px(width))
        .p(px(SPACE_10_PX))
        .rounded(px(RADIUS_14_PX))
        .bg(p.surface_container_high.with_alpha(ALPHA_70).hsla())
        .row()
        .items_center()
        .gap(px(SPACE_10_PX))
        .cursor_pointer()
        .hover(|s| s.bg(p.primary.with_alpha(ALPHA_10).hsla()))
        .child(avatar(&person.avatar_url, &person.login, p))
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .row()
                .flex_col()
                .gap(px(SPACE_3_PX))
                .child(
                    div()
                        .truncate()
                        .text_size(px(TEXT_13_PX))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(login),
                )
                .child(
                    div()
                        .text_size(px(TEXT_11_5_PX))
                        .text_color(p.on_surface_variant.hsla())
                        .font_features(mandara_ui::fonts::tabular_nums())
                        .child(count),
                ),
        )
        .on_click(move |_, _, _| open_url(url.clone()))
        .into_any_element()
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

fn avatar(url: &str, login: &str, p: &MandaraPalette) -> AnyElement {
    let letter = login
        .chars()
        .next()
        .unwrap_or('?')
        .to_uppercase()
        .to_string();
    let fallback = div()
        .size(px(AVATAR_PX))
        .rounded_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .bg(p.primary.with_alpha(ALPHA_18).hsla())
        .text_color(p.primary.hsla())
        .text_size(px(TEXT_13_PX))
        .font_weight(FontWeight::SEMIBOLD)
        .child(letter)
        .into_any_element();
    if url.is_empty() {
        return fallback;
    }
    let key = url.to_string();
    let ready = FACES.with(|faces| match faces.borrow().get(&key) {
        Some(Face::Ready(image)) => Some(image.clone()),
        _ => None,
    });
    let content = match ready {
        Some(image) => img(ImageSource::Render(image))
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element(),
        None => fallback,
    };
    let request = key.clone();
    div()
        .relative()
        .size(px(AVATAR_PX))
        .rounded_full()
        .overflow_hidden()
        .flex_none()
        .child(content)
        .child(
            canvas(
                move |bounds, window, cx| want_face(request.clone(), bounds, window, cx),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .into_any_element()
}

fn want_face(url: String, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    if !bounds.intersects(&window.content_mask().bounds) {
        return;
    }
    let fresh = FACES.with(|faces| {
        let mut faces = faces.borrow_mut();
        if faces.contains_key(&url) {
            false
        } else {
            faces.insert(url.clone(), Face::Loading);
            true
        }
    });
    if !fresh {
        return;
    }
    let job = url.clone();
    let edge = (AVATAR_PX * 2.0) as u32;
    let task = cx.background_executor().spawn(async move {
        let bytes = studio_feed::image_bytes(&job).ok()?;
        mandara_ui::plugin_art::bytes_thumb(&bytes, edge, edge)
    });
    let view = ABOUT_VIEW.with(|view| view.borrow().clone());
    let visit = FACE_VISIT.with(|visit| *visit.borrow());
    cx.spawn(async move |cx| {
        let image = task.await;
        if FACE_VISIT.with(|current| *current.borrow()) != visit {
            return;
        }
        FACES.with(|faces| {
            let mut faces = faces.borrow_mut();
            if !faces.contains_key(&url) {
                return;
            }
            let bytes = image.as_ref().map_or(0, |img| {
                let size = img.size(0);
                size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
            });
            let over = FACE_BYTES.with(|total| {
                let mut total = total.borrow_mut();
                *total = total.saturating_add(bytes);
                *total > AVATAR_BUDGET_BYTES
            });
            faces.insert(
                url,
                if over {
                    Face::Missing
                } else {
                    image.map_or(Face::Missing, Face::Ready)
                },
            );
        });
        if let Some(view) = view {
            let _ = view.update(cx, |_, cx| cx.notify());
        }
    })
    .detach();
}

fn open_url(url: String) {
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
}
