//! The main menu in Material 3: an expanded navigation rail, and a page of
//! tonal cards under a top app bar. Home leads with you, in a container of
//! its own.

// AI agents: follow the rules for plugin code in docs/performance.md.

use super::*;
use crate::m3::{self, Tone};

const WIDTH: f32 = 744.0;
const RAIL_W: f32 = 180.0;
const RAIL_COMPACT_W: f32 = 52.0;
/// What stays free of the screen on either side of the menu.
const SCREEN_MARGIN: f32 = 40.0;
const PAD: f32 = 14.0;
const GAP: f32 = 10.0;
/// Between the rail's edge and its buttons, around the rule in it, and the
/// rule's own inset.
const RAIL_PAD: f32 = 6.0;
const RULE_GAP: f32 = 6.0;
const RULE_INSET: f32 = 8.0;
const ROW_H: f32 = 36.0;
const ROW_ICON_PX: f32 = 20.0;
const AVATAR: f32 = 52.0;
const ACTION: f32 = 36.0;
/// The padding and icon of an action's card where the page holds the most
/// rows: with its two lines it still fits them.
const TIGHT_PAD: f32 = 6.0;
const TIGHT_ACTION: f32 = 30.0;
pub(super) const TOGGLES_W: f32 = 300.0;

/// One destination of the rail: a full pill, filled while its page is open.
fn destination(id: (&'static str, usize), glyph: &'static str, label: &'static str, on: bool, compact: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let tone = Tone::secondary_container(p);
    let ink = if on { tone.fg } else { p.on_surface_variant };
    let hover = if on { tone.hovered() } else { p.on_surface.with_alpha(m3::HOVER) };
    let row = m3::set(div(), m3::LABEL_LARGE).id(id).h(px(ROW_H)).flex_none().rounded(m3::corner(ROW_H / 2.0)).row().items_center().cursor_pointer().text_color(ink.hsla()).when(on, |el| el.bg(tone.bg.hsla())).hover(move |s| s.bg(hover.hsla()));
    let row = crate::components::ripple::feedback(row, id, f32::from(m3::corner(ROW_H / 2.0)), ink).child(icon(glyph, ROW_ICON_PX, ink));
    if compact {
        return row.w_full().justify_center();
    }
    row.w_full().px(px(PAD)).gap(px(GAP)).child(div().flex_1().min_w(px(0.0)).truncate().text_start().child(crate::bidi::paragraph(tr(label))))
}

/// The rail: a container of its own beside the page, with the menu's pages at
/// its head and the panels it leads to at its foot. Stretched, it is as tall
/// as the page; else as tall as its buttons, its first one level
/// with the title.
fn rail(now: Page, page: &Rc<Cell<Page>>, compact: bool, stretch: bool, p: &MandaraPalette, window: &Window) -> gpui::Div {
    let view = window.current_view();
    let pages = Page::ALL.into_iter().enumerate().map(|(i, pg)| {
        let page = page.clone();
        destination(("menu-page", i), pg.icon(), pg.title(), pg == now, compact, p).on_click(move |_, _, cx| {
            page.set(pg);
            cx.notify(view);
        })
    });
    let shortcuts = SHORTCUTS
        .into_iter()
        .enumerate()
        .map(|(i, (glyph, id, name))| destination(("menu-shortcut", i), glyph, name, false, compact, p).on_click(move |_, _, cx| shell(cx).update(cx, |s, cx| s.set_panel(Some(id.into()), cx))));
    let between = if compact {
        div().h(px(1.0)).mx(px(RULE_INSET)).bg(m3::Roles::of(p).outline_variant.hsla())
    } else {
        div().px(px(PAD)).child(m3::line(t("Panels"), m3::LABEL_MEDIUM, p.on_surface_variant))
    };
    div()
        .w(px(if compact { RAIL_COMPACT_W } else { RAIL_W }))
        .flex_none()
        .when(stretch, |el| el.flex_1())
        .p(px(RAIL_PAD))
        // Round its buttons' pills, at one distance all the way.
        .rounded(m3::corner(ROW_H / 2.0 + RAIL_PAD))
        .bg(Tone::surface(p).bg.hsla())
        .flex()
        .flex_col()
        .children(pages)
        .child(div().flex_1().py(px(RULE_GAP)).flex().flex_col().when(compact, |el| el.justify_center()).when(!compact, |el| el.justify_end()).child(between))
        .children(shortcuts)
}

/// You: your picture and name, and what this computer is.
pub(super) fn profile(p: &MandaraPalette) -> gpui::AnyElement {
    let me = me();
    let tone = Tone::primary_container(p);
    let avatar = match &me.picture {
        Some(path) => img(path.clone()).size(px(AVATAR)).rounded_full().object_fit(ObjectFit::Cover).into_any_element(),
        None => div()
            .size(px(AVATAR))
            .flex_none()
            .rounded_full()
            .bg(p.primary.hsla())
            .flex()
            .items_center()
            .justify_center()
            .child(m3::line(mandara_services::accounts::initials(&me.name), m3::HEADLINE_SMALL, p.on_primary))
            .into_any_element(),
    };
    let mut about = format!("{}@{}", me.login, me.host);
    if let Some(up) = uptime() {
        about.push_str(" · ");
        about.push_str(&tf("Up {time}", &[("time", &up)]));
    }
    m3::hero(tone)
        .row()
        .items_center()
        .gap(px(PAD))
        .child(avatar)
        .child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(m3::line(me.name, m3::HEADLINE_SMALL, tone.fg))
                .child(m3::line(about, m3::BODY_MEDIUM, tone.fg))
                .child(m3::line(format!("Mandara {}", mandara_services::self_update::running_version()), m3::BODY_SMALL, tone.fg).font_features(crate::fonts::tabular_nums())),
        )
        .into_any_element()
}

/// An action's card: its icon on a shape, its name and what it does;
/// `tight` on a full page.
pub(super) fn action(id: (&'static str, usize), a: &MenuTile, tight: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let tone = Tone::surface(p);
    let r = m3::corner(m3::CORNER_L_PLUS);
    let (pad, side) = if tight { (TIGHT_PAD, TIGHT_ACTION) } else { (GAP, ACTION) };
    let plate = crate::components::badges::badge(crate::components::BadgeShape::Circle, a.key(), a.icon(), p.primary, side, p);
    let card = div().id(id).relative().flex_1().min_w(px(0.0)).p(px(pad)).rounded(r).bg(tone.bg.hsla()).hover(move |s| s.bg(tone.hovered().hsla())).cursor_pointer().flex().flex_col().justify_between();
    crate::components::ripple::feedback(card, id, f32::from(r), tone.fg)
        .child(div().row().children(plate))
        .child(div().flex().flex_col().child(m3::line(a.label(), m3::TITLE_SMALL, p.on_surface)).when_some(a.hint(), |el, hint| el.child(m3::line(hint, m3::BODY_SMALL, p.on_surface_variant))))
}

#[expect(clippy::too_many_arguments, reason = "everything the menu keeps, as for the other design languages")]
pub(super) fn render(
    page: &Rc<Cell<Page>>,
    glow: &Rc<RefCell<Glow>>,
    cover: &Rc<RefCell<crate::plugins::media::CoverSlot>>,
    themes: &Rc<RefCell<theme_card::Catalog>>,
    apps: &Rc<RefCell<Tiles>>,
    fit: &Rc<Cell<gpui::Size<gpui::Pixels>>>,
    sheet: &m3::Sheet,
    p: &MandaraPalette,
    panel: &PanelCx,
    window: &mut Window,
    cx: &mut App,
) -> gpui::AnyElement {
    let now = page.get();
    let panels = &config(cx).read(cx).get().panels;
    let compact = panels.menu_rail == MenuRail::Compact;
    let stretch = panels.menu_rail_height == MenuRailHeight::Stretch;
    let tc = TileCx { view: window.current_view(), glow, cover, patterns: false, calligraphy: false, compact: false, surface: MenuTileSurface::Flat, shadow: 0.0 };
    let actions = [
        m3::icon_button("menu-studio", "sliders", ACTION, None, p, |_, cx| {
            close(cx);
            crate::state::open_studio(cx);
        })
        .into_any_element(),
        m3::icon_button("menu-power", "power", ACTION, Some(Tone::secondary_container(p)), p, |_, cx| {
            close(cx);
            shell(cx).update(cx, |s, cx| s.set_session(true, cx));
        })
        .into_any_element(),
        m3::icon_button("menu-close", "close", ACTION, None, p, |_, cx| close(cx)).into_any_element(),
    ];
    let body = match now {
        Page::Home => home(p, panel, &tc, window, cx),
        Page::Apps => tiles(&apps.borrow_mut().of(config(cx).read(cx).get()), p, panel, &tc, window),
        Page::Look => look(p, panel, &tc, themes, window, cx),
    };
    // Home is as tall as what it holds; the other pages keep its height and
    // spread over it, so switching pages doesn't jump.
    let kept = (now != Page::Home).then(|| (f32::from(fit.get().height) - m3::SHEET_PAD_Y).max(0.0));
    let room = window.display(cx).map_or(f32::MAX, |d| f32::from(d.bounds().size.width) - SCREEN_MARGIN * 2.0);
    // A screen too narrow for the names beside the icons keeps the icons.
    let compact = compact || room < WIDTH;
    let width = if compact { WIDTH - RAIL_W + RAIL_COMPACT_W } else { WIDTH }.min(room);
    let content = div()
        .row()
        .gap(px(PAD))
        .when_some(kept, |el, h| el.h(px(h)))
        .child(crate::kit::reveal_box(panel, 0).flex().flex_col().child(rail(now, page, compact, stretch, p, window)))
        .child(div().flex_1().min_w(px(0.0)).flex().flex_col().gap(px(tokens::SM)).child(m3::top_bar(tr(now.title()), None, actions, p)).child(div().flex_1().min_h(px(0.0)).flex().flex_col().child(body)));
    sheet.draw(width, [content.into_any_element()], p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page is at least as tall as the rail beside it.
    #[test]
    fn a_full_page_of_tiles_holds_both_lines_of_each() {
        let rail = ROW_H * (Page::ALL.len() + SHORTCUTS.len()) as f32 + 2.0 * (RULE_GAP + RAIL_PAD) + 1.0;
        let rows = rail - m3::TOP_BAR_H - tokens::SM - tokens::SM * (APPS_MAX_ROWS - 1) as f32;
        let tile = 2.0 * TIGHT_PAD + TIGHT_ACTION + m3::TITLE_SMALL.line + m3::BODY_SMALL.line;
        assert!(tile <= rows / APPS_MAX_ROWS as f32, "{tile} in {rows}");
    }
}
