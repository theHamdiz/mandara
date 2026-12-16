//! Imported app templates and the user's own template document. The page
//! belongs to the App templates plugin: while it is off the page offers
//! it, loads no catalog and keeps no template state (released the moment
//! it goes off, `plugin_release`).

mod native;
mod review;
mod layout;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{
    AnyElement, AppContext as _, ClickEvent, Context, Entity, FocusHandle, IntoElement, ParentElement,
    SharedString, InteractiveElement as _, StatefulInteractiveElement as _, Styled, Task, Window, div, px,
};
use mandara_config::ShellConfig;
use mandara_core::ToGpui as _;
use mandara_i18n::{t, tf, tk, tr};
use mandara_services::app_themes::{catalog::Entry, jobs, manifest::Manifest, paths::Locations};
use mandara_theme::MandaraPalette;
use mandara_ui::bidi::Bidi as _;
use mandara_ui::state::update_config;

use super::StudioView;
use super::choice;
use crate::{text_field::TextField, tokens::*};

fn button(id: impl Into<SharedString>, icon: &'static str, label: impl Into<SharedString>, filled: bool, p: &MandaraPalette) -> gpui::Stateful<gpui::Div> {
    let focus = if filled { p.on_primary } else { p.primary }.hsla();
    super::compositor_page::button(id, icon, label, filled, p)
        .focusable()
        .tab_index(0)
        .focus(move |style| style.border_2().border_color(focus))
}

struct Job {
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[derive(Clone)]
struct Row {
    entry: Entry,
    search: String,
    aliases: SharedString,
}

impl Row {
    fn new(entry: Entry) -> Self {
        let aliases = entry.aliases.join(" · ");
        let search = format!("{} {} {} {} {aliases}", entry.name, entry.id, entry.source, entry.category).to_lowercase();
        Self { entry, search, aliases: aliases.into() }
    }
}

/// Keep catalog cards aligned with Studio's compact app tiles.
const TEMPLATE_CARD_MIN_PX: f32 = 200.0;
const TEMPLATE_CARD_MAX_PX: f32 = 320.0;

/// The category a catalog row belongs to, with a label for uncategorized
/// templates that need no translation of their own.
fn category_key(entry: &Entry) -> String {
    let category = entry.category.trim();
    if category.is_empty() { t("Other").to_string() } else { category.to_string() }
}

fn category_label(category: &str) -> SharedString {
    let mut chars = category.chars();
    match chars.next() {
        Some(first) => SharedString::from(format!("{}{}", first.to_uppercase(), chars.as_str())),
        None => t("All").into(),
    }
}

fn normalized_id(value: &str) -> String {
    value.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

/// A catalog entry already provided by a disabled user template has no remote
/// files to install; opening it there is the only sensible action. An enabled
/// catalog entry keeps its own disable and update controls.
fn has_local_template(cfg: &ShellConfig, entry: &Entry) -> bool {
    if cfg.integrations.app_themes.enabled.contains(&entry.qualified_id()) {
        return false;
    }
    let id = normalized_id(&entry.id);
    let name = normalized_id(&entry.name);
    cfg.integrations.app_themes.user.keys().any(|key| {
        let local = normalized_id(key);
        local == id || local == name
    })
}

/// The four views of the Templates page. They share one toolbar, so a
/// document is never hidden below a long catalog.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
enum TemplatesPanel {
    #[default]
    Catalog,
    Native,
    Own,
    Sources,
}

impl TemplatesPanel {
    const ALL: [TemplatesPanel; 4] = [TemplatesPanel::Native, TemplatesPanel::Catalog, TemplatesPanel::Own, TemplatesPanel::Sources];

    fn slug(self) -> &'static str {
        match self {
            TemplatesPanel::Catalog => "catalog",
            TemplatesPanel::Native => "native",
            TemplatesPanel::Own => "own",
            TemplatesPanel::Sources => "sources",
        }
    }

    /// Translation key; [`PageTab::label`] translates it at display time.
    fn title(self) -> &'static str {
        match self {
            TemplatesPanel::Catalog => tk("Browse app templates"),
            TemplatesPanel::Native => tk("Mandara apps"),
            TemplatesPanel::Own => tk("Your templates"),
            TemplatesPanel::Sources => tk("Template sources"),
        }
    }
}

impl super::page_tabs::PageTab for TemplatesPanel {
    fn slug(self) -> &'static str {
        TemplatesPanel::slug(self)
    }
    fn label(self) -> String {
        tr(self.title())
    }
    fn icon(self) -> &'static str {
        match self {
            TemplatesPanel::Catalog => "grid",
            TemplatesPanel::Native => "window",
            TemplatesPanel::Own => "note",
            TemplatesPanel::Sources => "globe",
        }
    }
}

#[derive(Default)]
pub(super) struct Templates {
    panel: TemplatesPanel,
    rows: Arc<[Row]>,
    terms: Vec<String>,
    search: Option<Entity<TextField>>,
    editor: Option<Entity<TextField>>,
    sources: Option<Entity<TextField>>,
    job: Option<Job>,
    busy: bool,
    error: Option<String>,
    review: Option<review::Pending>,
    review_focus: Option<FocusHandle>,
    category: Option<String>,
    loaded: bool,
}

fn matches(row: &Row, terms: &[String]) -> bool {
    terms.iter().all(|term| row.search.contains(term))
}

/// Your templates and Template sources focus their editor only on click,
/// Enter or Space — never when arrows move onto the tab.
fn focuses_template_field(panel: TemplatesPanel, how: super::page_tabs::TabActivation) -> bool {
    matches!(
        (panel, how),
        (
            TemplatesPanel::Own | TemplatesPanel::Sources,
            super::page_tabs::TabActivation::Activate
        )
    )
}

fn editor_document(cfg: mandara_config::app_themes::AppThemesConfig) -> anyhow::Result<String> {
    let mut document = Manifest {
        templates: cfg.user,
        config: mandara_services::app_themes::manifest::Options {
            custom_colors: cfg.custom_colors,
        },
        ..Default::default()
    };
    if document.templates.is_empty() {
        document.templates = Manifest::parse_user("[templates.example]\nenabled = false\noutput_path = '~/.config/example/colors.css'\ncontent = '''\n:root { --accent: {{ colors.primary.default.hex }}; }\n'''\n")?.templates;
    }
    Ok(toml::to_string_pretty(&document)?)
}

impl StudioView {
    /// App templates was switched off or removed: drop the catalog, the
    /// editors and any job (dropping it cancels it). Nothing loads again
    /// while it is off.
    pub(super) fn release_app_templates(&mut self, cx: &mut Context<Self>) {
        self.app_templates = Default::default();
        // An Apply already sent stops writing too.
        mandara_ui::state::stop_app_theme_exports(cx);
    }

    /// Entering the Templates page opens the catalog straight away, so there
    /// is no browse step left to discover.
    pub(super) fn enter_templates(&mut self, cx: &mut Context<Self>) {
        let plugins = &mandara_ui::state::config(cx).read(cx).get().plugins;
        if !mandara_ui::plugins::app_templates::on_in(plugins, cx) {
            return;
        }
        if !self.app_templates.loaded {
            self.load_app_templates(false, cx);
        }
        cx.notify();
    }

    fn set_template_panel(
        &mut self,
        panel: TemplatesPanel,
        how: super::page_tabs::TabActivation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.app_templates.panel != panel {
            match panel {
                TemplatesPanel::Native => {}
                TemplatesPanel::Own => {
                    if self.app_templates.editor.is_none() {
                        self.open_template_editor(cx);
                    }
                }
                TemplatesPanel::Sources => {
                    if self.app_templates.sources.is_none() {
                        self.open_template_sources(cx);
                    }
                }
                TemplatesPanel::Catalog => {
                    if !self.app_templates.loaded && !self.app_templates.busy {
                        self.load_app_templates(false, cx);
                    }
                }
            }
            self.app_templates.panel = panel;
        }
        // Outside the change guard so Enter / Space / click on an already-
        // selected Own or Sources tab (after arrowing onto it) still focus.
        self.focus_template_field(panel, how, window, cx);
        cx.notify();
    }

    fn focus_template_field(
        &mut self,
        panel: TemplatesPanel,
        how: super::page_tabs::TabActivation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !focuses_template_field(panel, how) {
            return;
        }
        match panel {
            TemplatesPanel::Own => {
                if self.app_templates.editor.is_none() {
                    self.open_template_editor(cx);
                }
                if let Some(editor) = self.app_templates.editor.clone() {
                    editor.update(cx, |field, cx| field.focus(window, cx));
                }
            }
            TemplatesPanel::Sources => {
                if self.app_templates.sources.is_none() {
                    self.open_template_sources(cx);
                }
                if let Some(field) = self.app_templates.sources.clone() {
                    field.update(cx, |field, cx| field.focus(window, cx));
                }
            }
            TemplatesPanel::Native | TemplatesPanel::Catalog => {}
        }
    }

    /// The page's four views as Studio's underlined page tabs (same bar as
    /// Themes, Desktop and Login screen).
    fn template_panel_bar(&mut self, current: TemplatesPanel, p: &MandaraPalette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        super::page_tabs::bar(
            "templates-tabs",
            &TemplatesPanel::ALL,
            current,
            p,
            |view, panel, how, window, cx| view.set_template_panel(panel, how, window, cx),
            window,
            cx,
        )
    }

    /// Clickable category filters keep a large catalog to one short list.
    fn template_category_bar(&self, rows: &[Row], p: &MandaraPalette, cx: &mut Context<Self>) -> AnyElement {
        let mut categories: BTreeMap<String, usize> = BTreeMap::new();
        for row in rows {
            *categories.entry(category_key(&row.entry)).or_default() += 1;
        }
        let view = cx.entity().downgrade();
        let mut items = Vec::with_capacity(categories.len() + 1);
        items.push(choice::ChoiceItem::new(
            SharedString::from("app-template-category-all"),
            t("All"),
            self.app_templates.category.is_none(),
            {
                let view = view.clone();
                move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.app_templates.category = None;
                        cx.notify();
                    });
                }
            },
        ));
        for category in categories.keys() {
            let id = SharedString::from(format!("app-template-category-{category}"));
            let label = category_label(category);
            let active = self.app_templates.category.as_deref() == Some(category.as_str());
            let selected = category.clone();
            let view = view.clone();
            items.push(choice::ChoiceItem::new(id, label, active, move |_, _, cx| {
                let _ = view.update(cx, |this, cx| {
                    this.app_templates.category = Some(selected.clone());
                    cx.notify();
                });
            }));
        }
        choice::segmented(
            choice::Room::beside(self.page.column_w),
            &choice::WIDGET_CHOICE,
            items,
            p,
        )
    }

    pub(super) fn app_templates(
        &mut self,
        cfg: &ShellConfig,
        p: &MandaraPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !mandara_ui::plugins::app_templates::on_in(&cfg.plugins, cx) {
            // Off: the page keeps no catalog, editors or jobs (released
            // when it went off); the apps keep the colours already written.
            return self.plugin_gate(mandara_ui::plugins::app_templates::ID, &TEMPLATES_GATE, p, window, cx);
        }
        let panel = self.app_templates.panel;
        let tabs = self.template_panel_bar(panel, p, window, cx);
        let mut content = div().flex().flex_col().gap(px(SPACE_12_PX));
        let mono = mandara_ui::fonts::fonts(cx).mono.clone();
        let focus = p.primary.hsla();
        // The page's own controls: one grouped inset, hairline between.
        let hooks = super::grouped::row(Some("terminal"), t("Run template setup commands"))
            .caption(t("Imported templates can run app setup commands. Check their instructions before switching them on."))
            .wrap()
            .trailing(
                super::keyboard::switch_role(div().id("app-templates-hooks"), t("Run template setup commands"), cfg.integrations.app_themes.run_hooks)
                    .cursor_pointer()
                    .flex_none()
                    .focusable()
                    .tab_index(0)
                    .focus(move |style| style.border_2().border_color(focus))
                    .child(mandara_ui::plugins::network::switch(cfg.integrations.app_themes.run_hooks, p))
                    .on_click(cx.listener(|_, _: &ClickEvent, _, cx| {
                        update_config(cx, |config| {
                            config.integrations.app_themes.run_hooks =
                                !config.integrations.app_themes.run_hooks
                        });
                    })),
            )
            .render(self.stack_rows, mono.clone(), p);
        content = content.child(super::grouped::group(vec![hooks, super::grouped::row(Some("palette"), t("Apply app themes now"))
            .caption(t("Theme changes use installed files without downloading again."))
            .wrap()
            .trailing(
                    button(
                        "app-templates-apply",
                        "check",
                        t("Apply"),
                        false,
                        p,
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        if this.app_templates.busy {
                            return;
                        }
                        let palette = mandara_core::theme_entity(cx).read(cx).target().clone();
                        let report = mandara_ui::state::export_app_themes_report(palette, cx);
                        let cancel = Arc::new(AtomicBool::new(false));
                        let token = cancel.clone();
                        this.app_templates.busy = true;
                        let task = cx.spawn(async move |view, cx| {
                            let report = report.await;
                            let _ = view.update(cx, |this, cx| {
                                if token.load(Ordering::Acquire) {
                                    return;
                                }
                                this.app_templates.error = (!report.errors.is_empty()).then(|| {
                                    report
                                        .errors
                                        .iter()
                                        .map(|(id, error)| format!("{id}: {error}"))
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                });
                                this.app_templates.busy = false;
                                cx.notify();
                            });
                        });
                        this.app_templates.job = Some(Job {
                            cancel,
                            _task: task,
                        });
                        cx.notify();
                    })),
                )
            .render(self.stack_rows, mono, p)], false, p));
        let status = mandara_ui::state::app_theme_status(cx);
        let automatic_error = (!status.errors.is_empty()).then(|| {
            status
                .errors
                .iter()
                .map(|(id, error)| format!("{id}: {error}"))
                .collect::<Vec<_>>()
                .join("\n")
        });
        if let Some(error) = self
            .app_templates
            .error
            .as_ref()
            .or(automatic_error.as_ref())
        {
            content = content.child(
                div()
                    .text_size(px(TEXT_12_PX))
                    .text_color(p.urgent_coral.hsla())
                    .child(error.clone()),
            );
        }
        match panel {
            TemplatesPanel::Catalog => {
                if !self.app_templates.loaded && !self.app_templates.busy {
                    self.load_app_templates(false, cx);
                }
                if self.app_templates.search.is_none() {
                    let view = cx.entity().downgrade();
                    self.app_templates.search = Some(cx.new(|cx| {
                        TextField::new(
                            String::new(),
                            t("Search app templates"),
                            true,
                            Rc::new(move |query, _, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    this.app_templates.terms =
                                        query.split_whitespace().map(str::to_lowercase).collect();
                                    cx.notify();
                                });
                            }),
                            cx,
                        )
                    }));
                }
                content = content.child(
                    layout::controls_row()
                        .child(
                            div()
                                .flex_1()
                                .child(self.app_templates.search.as_ref().unwrap().clone()),
                        )
                        .child(
                            button("app-templates-refresh", "refresh", t("Refresh"), false, p)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.load_app_templates(true, cx)
                                })),
                        ),
                );
                let rows: Vec<Row> = self
                    .app_templates
                    .rows
                    .iter()
                    .filter(|row| !has_local_template(cfg, &row.entry))
                    .cloned()
                    .collect();
                content = content.child(self.template_category_bar(&rows, p, cx));
                // The setup-commands caption above says what the old note here did.
                if self.app_templates.busy {
                    content = content.child(div().text_size(px(TEXT_12_PX)).child(t("Loading…")));
                }
                let terms = self.app_templates.terms.clone();
                let category = self.app_templates.category.clone();
                let fit = super::grid::fit(
                    self.page.column_w,
                    CardGrid {
                        min_w: TEMPLATE_CARD_MIN_PX,
                        max_w: TEMPLATE_CARD_MAX_PX,
                        gap: SPACE_8_PX,
                    },
                );
                let cards: Vec<AnyElement> = rows
                    .iter()
                    .filter(|row| matches(row, &terms) && category.as_deref().is_none_or(|selected| category_key(&row.entry) == selected))
                    .map(|row| {
                        let entry = row.entry.clone();
                        let id = entry.qualified_id();
                        let on = cfg.integrations.app_themes.enabled.contains(&id);
                        let focus = p.primary.hsla();
                        let switch = {
                            let id = id.clone();
                            let entry = entry.clone();
                            super::keyboard::switch_role(div().id(SharedString::from(format!("app-template-switch-{id}"))), entry.name.clone(), on)
                                .cursor_pointer()
                                .flex_none()
                                .focusable()
                                .tab_index(0)
                                .focus(move |style| style.border_2().border_color(focus))
                                .child(mandara_ui::plugins::network::switch(on, p))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if this.app_templates.busy {
                                        return;
                                    }
                                    if on {
                                        update_config(cx, |config| {
                                            config.integrations.app_themes.disable_catalog(&id);
                                        });
                                    } else {
                                        this.enable_app_template(entry.clone(), cx);
                                    }
                                    cx.notify();
                                }))
                        };
                        let mut card = super::compositor_page::card(p)
                            .p(px(SPACE_12_PX))
                            .gap(px(SPACE_8_PX))
                            .child(
                                div()
                                    .row()
                                    .items_center()
                                    .gap(px(SPACE_8_PX))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .line_height(px(LEADING_16_PX))
                                            .text_size(px(TEXT_13_5_PX))
                                            .child(entry.name.clone()),
                                    )
                                    .child(switch),
                            );
                        if on {
                            card = card
                                .bg(p.primary.with_alpha(ALPHA_8).hsla())
                                .border_1()
                                .border_color(p.primary.with_alpha(ALPHA_35).hsla());
                        }
                        if !row.aliases.is_empty() {
                            card = card.child(
                                div()
                                    .text_size(px(TEXT_11_5_PX))
                                    .text_color(p.on_surface_variant.hsla())
                                    .child(row.aliases.clone()),
                            );
                        }
                        card = card.child(
                            div()
                                .text_size(px(TEXT_11_5_PX))
                                .text_color(p.on_surface_variant.hsla())
                                .child(format!("{} · {}", entry.source, entry.category)),
                        );
                        let action_entry = entry.clone();
                        let action = if on {
                            button(
                                SharedString::from(format!("app-template-update-{id}")),
                                "refresh",
                                t("Update template"),
                                false,
                                p,
                            )
                        } else {
                            button(
                                SharedString::from(format!("app-template-review-{id}")),
                                "plus",
                                t("Review"),
                                false,
                                p,
                            )
                        };
                        card.child(action.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if this.app_templates.busy {
                                return;
                            }
                            if on {
                                this.enable_app_template(action_entry.clone(), cx);
                            } else {
                                this.install_app_template(action_entry.clone(), cx);
                            }
                        })))
                        .into_any_element()
                    })
                    .collect();
                content = content.child(fit.render(cards));
            }
            TemplatesPanel::Native => {
                content = content.child(self.native_app_section(cfg, p, cx));
            }
            TemplatesPanel::Own => {
                if let Some(editor) = &self.app_templates.editor {
                    content = content
                        .child(div().text_size(px(TEXT_12_PX)).text_color(p.on_surface_variant.hsla()).child(t(
                            "Write or paste a template document. Use content for an inline template, or input_path for a file. Set enabled = true to apply it. Save with Ctrl+Enter.",
                        )))
                        .child(editor.clone());
                }
            }
            TemplatesPanel::Sources => {
                if let Some(field) = &self.app_templates.sources {
                    content = content
                        .child(
                            div()
                                .text_size(px(TEXT_12_PX))
                                .text_color(p.on_surface_variant.hsla())
                                .child(t("The built-in catalogs ship with Mandara; catalogs you add use HTTPS. Edit their names and URLs, then save with Ctrl+Enter.")),
                        )
                        .child(field.clone());
                }
            }
        }
        div().row().flex_col().gap(px(GROUP_SECTION_GAP_PX)).child(tabs).child(content).into_any_element()
    }

    fn load_app_templates(&mut self, refresh: bool, cx: &mut Context<Self>) {
        if self.app_templates.busy {
            return;
        }
        let locations = match Locations::current() {
            Ok(value) => value,
            Err(error) => {
                // Mark loaded so Catalog / enter_templates stop retrying every
                // frame; Refresh still calls this with busy clear and retries.
                self.app_templates.error = Some(error.to_string());
                self.app_templates.loaded = true;
                cx.notify();
                return;
            }
        };
        let sources = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .sources
            .clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.app_templates.busy = true;
        self.app_templates.error = None;
        let task = cx.spawn(async move |view, cx| {
            let result = jobs::discover(sources, locations.catalogs(), refresh, token).await;
            let _ = view.update(cx, |this, cx| {
                this.app_templates.rows = result
                    .entries
                    .into_iter()
                    .map(Row::new)
                    .collect();
                this.app_templates.error =
                    (!result.errors.is_empty()).then(|| result.errors.join("\n"));
                this.app_templates.loaded = true;
                this.app_templates.busy = false;
                cx.notify();
            });
        });
        self.app_templates.job = Some(Job {
            cancel,
            _task: task,
        });
        cx.notify();
    }

    fn enable_app_template(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let source = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .sources
            .iter()
            .find(|source| source.id == entry.source)
            .cloned();
        let Some(source) = source else {
            self.app_templates.error = Some(tf("Could not install app template: {error}", &[("error", &format!("no source for {}", entry.qualified_id()))]));
            return;
        };
        let locations = match Locations::current() {
            Ok(value) => value,
            Err(error) => {
                self.app_templates.error = Some(error.to_string());
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.app_templates.busy = true;
        self.app_templates.error = None;
        let task = cx.spawn(async move |view, cx| {
            let result = jobs::install_review(source, entry, locations, token).await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(review) if review.shared_palette => {
                        this.app_templates.review = Some(review::Pending::for_approval(review));
                        this.app_templates.review_focus = None;
                        this.app_templates.busy = false;
                        cx.notify();
                    }
                    Ok(review) => this.approve_review(review.into(), cx),
                    Err(error) => {
                        this.app_templates.error = Some(tf("Could not install app template: {error}", &[("error", &format!("{error:#}"))]));
                        this.app_templates.busy = false;
                        cx.notify();
                    }
                }
            });
        });
        self.app_templates.job = Some(Job {
            cancel,
            _task: task,
        });
        cx.notify();
    }

    fn install_app_template(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let source = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .sources
            .iter()
            .find(|source| source.id == entry.source)
            .cloned();
        let Some(source) = source else { return };
        let locations = match Locations::current() {
            Ok(value) => value,
            Err(error) => {
                self.app_templates.error = Some(error.to_string());
                return;
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let token = cancel.clone();
        self.app_templates.busy = true;
        self.app_templates.error = None;
        self.app_templates.review = None;
        self.app_templates.review_focus = None;
        let task = cx.spawn(async move |view, cx| {
            let result = jobs::install_review(source, entry, locations, token).await;
            let _ = view.update(cx, |this, cx| {
                match result {
                    Ok(review) if review.shared_palette => {
                        this.app_templates.review = Some(review::Pending::for_approval(review));
                        this.app_templates.review_focus = None;
                    }
                    Ok(review) => this.app_templates.review = Some(review.into()),
                    Err(error) => this.app_templates.error = Some(tf("Could not install app template: {error}", &[("error", &format!("{error:#}"))])),
                }
                this.app_templates.busy = false;
                cx.notify();
            });
        });
        self.app_templates.job = Some(Job { cancel, _task: task });
        cx.notify();
    }

    fn open_template_sources(&mut self, cx: &mut Context<Self>) {
        #[derive(serde::Deserialize)]
        struct Sources {
            sources: Vec<mandara_config::app_themes::CatalogSource>,
        }
        // The built-in catalogs as `kind = "builtin"`, not the form the
        // config file keeps for older versions.
        let document = mandara_config::app_themes::sources_document(
            &mandara_ui::state::config(cx).read(cx).get().integrations.app_themes.sources,
        )
        .unwrap_or_default();
        let view = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                document,
                t("Catalog sources"),
                false,
                Rc::new(move |text, _, cx| {
                    let result = toml::from_str::<Sources>(&text)
                        .map_err(anyhow::Error::from)
                        .and_then(|sources| {
                            let mut config = mandara_ui::state::config(cx)
                                .read(cx)
                                .get()
                                .integrations
                                .app_themes
                                .clone();
                            config.sources = sources.sources;
                            config.validate()?;
                            update_config(cx, |current| {
                                current.integrations.app_themes.sources = config.sources
                            });
                            Ok(())
                        });
                    let _ = view.update(cx, |this, cx| {
                        let saved = result.is_ok();
                        this.app_templates.error = result.err().map(|error| {
                            tf(
                                "Could not save app templates: {error}",
                                &[("error", &error.to_string())],
                            )
                        });
                        if saved {
                            this.app_templates.job = None;
                            this.app_templates.rows = Arc::default();
                            this.app_templates.loaded = false;
                            this.app_templates.busy = false;
                            if this.app_templates.panel == TemplatesPanel::Catalog {
                                this.load_app_templates(false, cx);
                            }
                        }
                        cx.notify();
                    });
                }),
                cx,
            )
            .multiline()
        });
        self.app_templates.sources = Some(field);
    }

    fn open_template_editor(&mut self, cx: &mut Context<Self>) {
        let cfg = mandara_ui::state::config(cx)
            .read(cx)
            .get()
            .integrations
            .app_themes
            .clone();
        let document = match editor_document(cfg) {
            Ok(document) => document,
            Err(error) => {
                self.app_templates.error = Some(error.to_string());
                return;
            }
        };
        let view = cx.entity().downgrade();
        let field = cx.new(|cx| {
            TextField::new(
                document,
                t("Template document"),
                false,
                Rc::new(move |text, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        match Manifest::parse_user(&text) {
                            Ok(document) => {
                                let mut next = mandara_ui::state::config(cx)
                                    .read(cx)
                                    .get()
                                    .integrations
                                    .app_themes
                                    .clone();
                                next.user = document.templates;
                                next.custom_colors = document.config.custom_colors;
                                match next.validate() {
                                    Ok(()) => {
                                        update_config(cx, |config| {
                                            config.integrations.app_themes = next
                                        });
                                        this.app_templates.error = None;
                                    }
                                    Err(error) => {
                                        this.app_templates.error = Some(tf(
                                            "Could not save app templates: {error}",
                                            &[("error", &error.to_string())],
                                        ))
                                    }
                                }
                            }
                            Err(error) => {
                                this.app_templates.error = Some(tf(
                                    "Could not save app templates: {error}",
                                    &[("error", &error.to_string())],
                                ))
                            }
                        }
                        cx.notify();
                    });
                }),
                cx,
            )
            .multiline()
        });
        self.app_templates.editor = Some(field);
    }
}

const TEMPLATES_GATE: super::plugin_gate::Gate = super::plugin_gate::Gate {
    will: &[
        tk("Keeps GTK, Qt, terminals and the apps you choose in your palette as it changes"),
        tk("Lets you browse and review app templates, write your own and edit their sources"),
    ],
    wont: &[tk("Undo the colours apps already have, or forget the templates you chose")],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_document_keeps_existing_custom_colours_when_saved() {
        let mut config = mandara_config::app_themes::AppThemesConfig::default();
        config.custom_colors.insert(
            "warning".into(),
            mandara_theme::templates::custom::CustomColor::Hex("#ff8800".into()),
        );
        let expected = config.custom_colors.clone();
        let saved = Manifest::parse_user(&editor_document(config).unwrap()).unwrap();
        assert_eq!(saved.config.custom_colors, expected);
        assert!(!saved.templates["example"].enabled);
        assert!(saved.templates["example"].content.is_some());
    }

    #[test]
    fn a_suffixed_user_template_does_not_hide_a_catalog_entry() {
        let entry = Entry {
            id: "rofi".into(),
            source: "community".into(),
            name: "Rofi".into(),
            aliases: Vec::new(),
            category: "launcher".into(),
            documentation_url: String::new(),
            files: Vec::new(),
            manifest: None,
            folder: "rofi".into(),
        };
        let mut config = ShellConfig::default();
        config.integrations.app_themes.user.insert(
            "rofi_backup".into(),
            mandara_theme::templates::custom::Template::default(),
        );
        assert!(!has_local_template(&config, &entry));
        config.integrations.app_themes.user.insert(
            "rofi".into(),
            mandara_theme::templates::custom::Template::default(),
        );
        assert!(has_local_template(&config, &entry));
        config
            .integrations
            .app_themes
            .enabled
            .push(entry.qualified_id());
        assert!(!has_local_template(&config, &entry));
    }

    #[test]
    fn catalog_search_matches_all_terms_without_changing_app_identity() {
        let row = Row::new(Entry {
            id: "editor".into(),
            source: "community".into(),
            name: "Example Editor".into(),
            aliases: vec!["Helium".into()],
            category: "editor".into(),
            documentation_url: String::new(),
            files: Vec::new(),
            manifest: None,
            folder: "editor".into(),
        });
        assert!(matches(&row, &["editor".into(), "community".into()]));
        assert!(!matches(&row, &["terminal".into()]));
        assert!(matches(&row, &["helium".into()]));
        assert_eq!(row.aliases.as_ref(), "Helium");
        assert_eq!(row.entry.qualified_id(), "community:editor");
        assert_eq!(Templates::default().panel, TemplatesPanel::Catalog);
        assert!(
            Manifest::parse_user("[templates]")
                .unwrap()
                .templates
                .is_empty()
        );
    }

    #[test]
    fn templates_page_tabs_have_stable_slugs_and_icons() {
        use super::super::page_tabs::PageTab;
        let mut slugs = std::collections::BTreeSet::new();
        for tab in TemplatesPanel::ALL {
            assert!(slugs.insert(tab.slug()), "duplicate slug {}", tab.slug());
            assert!(!tab.label().is_empty());
            assert!(mandara_ui::icons::ICON_NAMES.contains(&tab.icon()), "unknown icon {}", tab.icon());
        }
        assert_eq!(slugs.len(), TemplatesPanel::ALL.len());
    }

    #[test]
    fn own_and_sources_focus_only_on_explicit_activation() {
        use super::super::page_tabs::TabActivation;
        assert!(focuses_template_field(TemplatesPanel::Own, TabActivation::Activate));
        assert!(focuses_template_field(TemplatesPanel::Sources, TabActivation::Activate));
        assert!(!focuses_template_field(TemplatesPanel::Own, TabActivation::Navigate));
        assert!(!focuses_template_field(TemplatesPanel::Sources, TabActivation::Navigate));
        assert!(!focuses_template_field(TemplatesPanel::Catalog, TabActivation::Activate));
        assert!(!focuses_template_field(TemplatesPanel::Native, TabActivation::Activate));
    }

    #[test]
    fn activate_after_navigate_on_the_same_panel_still_requests_focus() {
        use super::super::page_tabs::TabActivation;
        // Arrow onto Own (Navigate), then Enter (Activate): focus must still
        // run even though the panel did not change between the two calls.
        let panel = TemplatesPanel::Own;
        assert!(!focuses_template_field(panel, TabActivation::Navigate));
        assert!(focuses_template_field(panel, TabActivation::Activate));
        let panel = TemplatesPanel::Sources;
        assert!(!focuses_template_field(panel, TabActivation::Navigate));
        assert!(focuses_template_field(panel, TabActivation::Activate));
    }
}
