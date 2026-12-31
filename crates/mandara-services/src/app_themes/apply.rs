//! Ordered template application and the information needed to undo it later.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context as _, Result, ensure};
use mandara_config::app_themes::AppThemesConfig;
use mandara_theme::templates::custom::{
    Command, CustomColor, MAX_TEMPLATE_BYTES, Renderer, Template,
};
use mandara_theme::templates::{Ledger, install_gtk_stylesheet};
use mandara_theme::{Color, MandaraPalette};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{catalog, manifest::Manifest, paths::Locations, process};

/// Context owned by one settled theme job, never by a frame or a hidden view.
pub struct Theme {
    pub palette: MandaraPalette,
    pub other: MandaraPalette,
    pub font_family: String,
    pub image: PathBuf,
    /// Run every template again, also those with nothing changed: asked for
    /// by hand, when an app or what a setup command wrote may be gone.
    pub refresh: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Undo {
    directory: PathBuf,
    command: Option<Command>,
    #[serde(default)]
    compositor: Option<super::compositor::Driver>,
    #[serde(default)]
    browser: bool,
    environment: Vec<(String, String)>,
    /// What the last finished update was made from ([`entry_signature`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Applied {
    entries: BTreeMap<String, Undo>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Report {
    pub files: Vec<PathBuf>,
    pub errors: BTreeMap<String, String>,
    pub skipped: Vec<String>,
}

pub(crate) use super::file_io::read_text;

pub(super) fn protected_revisions(locations: &Locations) -> Result<Vec<PathBuf>> {
    if !super::file_io::present(&locations.applied())? {
        return Ok(Vec::new());
    }
    let applied: Applied = serde_json::from_str(&read_text(&locations.applied())?)?;
    Ok(applied
        .entries
        .into_values()
        .map(|entry| entry.directory)
        .collect())
}

fn store_applied(path: &Path,applied: &Applied) -> Result<()> {
    let bytes = serde_json::to_vec(applied)?;
    ensure!(bytes.len() <= MAX_TEMPLATE_BYTES,"applied app theme record is too large");
    mandara_config::store::write_atomic(path,&bytes)
}

fn renderer(
    theme: &Theme,
    colors: &BTreeMap<String, CustomColor>,
    base: &Path,
) -> Result<Renderer> {
    let mut render = Renderer::new(&theme.palette, &theme.other, colors)?;
    render.set("config_dir", base.to_string_lossy().as_ref());
    render.set(
        "config_file",
        base.join("template.toml").to_string_lossy().as_ref(),
    );
    render.set("image", theme.image.to_string_lossy().as_ref());
    render.set_font_family(&theme.font_family);
    Ok(render)
}

fn hash_bytes(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn hash_command(hash: &mut Sha256, command: Option<&Command>) {
    match command {
        Some(command) => {
            hash.update([1u8]);
            hash_bytes(hash, command.shell.as_bytes());
            hash.update((command.environment.len() as u64).to_le_bytes());
            for (key, value) in &command.environment {
                hash_bytes(hash, key.as_bytes());
                hash_bytes(hash, value.as_bytes());
            }
        }
        None => hash.update([0u8]),
    }
}

/// What setup commands may depend on without naming it: the whole theme they
/// can ask for, and this run of the shell, since what some of them set (X
/// resources, colors sent to running apps) is gone after a new login.
fn hook_context(process: &str, theme: &Theme, colors: &BTreeMap<String, CustomColor>) -> String {
    let mut hash = Sha256::new();
    hash_bytes(&mut hash, process.as_bytes());
    hash_bytes(&mut hash, format!("{:?}", (&theme.palette, &theme.other, colors)).as_bytes());
    hash_bytes(&mut hash, theme.font_family.as_bytes());
    hash_bytes(&mut hash, theme.image.as_os_str().as_encoded_bytes());
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// This process, unlike any earlier one with its number.
static PROCESS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("{} {:?}", std::process::id(), std::time::SystemTime::now()));

fn entry_signature(
    context: &str,
    base: &Path,
    category: &str,
    gtk_extension: Option<&str>,
    outputs: &[PathBuf],
    body: &str,
    post_action: &str,
    hooks: bool,
    pre_hook: Option<&Command>,
    post_hook: Option<&Command>,
    undo_hook: Option<&Command>,
) -> String {
    let mut hash = Sha256::new();
    if pre_hook.is_some() || post_hook.is_some() {
        hash_bytes(&mut hash, context.as_bytes());
    }
    hash_bytes(&mut hash, base.as_os_str().as_encoded_bytes());
    hash_bytes(&mut hash, category.as_bytes());
    hash_bytes(&mut hash, gtk_extension.unwrap_or_default().as_bytes());
    hash.update((outputs.len() as u64).to_le_bytes());
    for path in outputs {
        hash_bytes(&mut hash, path.as_os_str().as_encoded_bytes());
    }
    hash_bytes(&mut hash, body.as_bytes());
    hash_bytes(&mut hash, post_action.as_bytes());
    hash.update([u8::from(hooks)]);
    hash_command(&mut hash, pre_hook);
    hash_command(&mut hash, post_hook);
    hash_command(&mut hash, undo_hook);
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn run_command(
    command: &Command,
    base: &Path,
    environment: &[(String, String)],
    cancel: &AtomicBool,
) -> Result<()> {
    process::run(command, base, environment, cancel, process::TIMEOUT)?;
    Ok(())
}

fn dynamic(
    source: &str,
    render: &Renderer,
    base: &Path,
    locations: &Locations,
    cancel: &AtomicBool,
) -> Result<Vec<PathBuf>> {
    let text = process::run(
        &render.render_command(source)?,
        base,
        &locations.environment(),
        cancel,
        process::TIMEOUT,
    )?;
    let paths = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| locations.resolve(base, Path::new(line)))
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        paths.len() <= 32,
        "dynamic template returned too many paths"
    );
    Ok(paths)
}

fn closest(spec: &Template, render: &Renderer) -> Result<String> {
    if spec.compare_to.is_empty() || spec.colors_to_compare.is_empty() {
        return Ok(String::new());
    }
    let target = Color::from_hex(render.render(&spec.compare_to)?.trim())?;
    let mut nearest: Option<(&str, f32)> = None;
    for (name, hex) in &spec.colors_to_compare {
        let distance = mandara_theme::color::delta_e_ok(target, Color::from_hex(hex)?);
        if nearest.is_none_or(|(_, previous)| distance < previous) {
            nearest = Some((name, distance));
        }
    }
    Ok(nearest.map_or_else(String::new, |(name, _)| name.to_string()))
}

struct Package {
    root: PathBuf,
    manifest: Manifest,
    category: String,
    _lease: Option<std::sync::Arc<std::fs::File>>,
}

/// The installed copy of an enabled catalog template, once its files and
/// commands were approved. An approved built-in template whose files are not
/// here (the config came from another machine, or its state folder was
/// cleared) is unpacked again from Mandara itself; the approval covers its
/// exact content, so a changed one still needs a new review.
fn reviewed(config: &AppThemesConfig, id: &str, locations: &Locations, cancel: &AtomicBool) -> Result<catalog::Installed> {
    let root = locations.catalogs();
    ensure!(config.approved.contains_key(id), needs_review(id));
    if let Some((source, app)) = id.split_once(':')
        && let Some(source) = config.sources.iter().find(|entry| entry.id == source)
    {
        catalog::restore(source, app, &root, cancel)?;
    }
    let package = match catalog::installed(&root, id) {
        Err(error) if not_installed(&error) => anyhow::bail!(needs_review(id)),
        package => package?,
    };
    super::approval::Review::new(id, &package, locations)?.check(config).map_err(|_| anyhow::anyhow!(needs_review(id)))?;
    Ok(package)
}

/// Whether `error` only says that the template was never installed here.
fn not_installed(error: &anyhow::Error) -> bool {
    error.downcast_ref::<std::io::Error>().is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

/// What to do about a template switched on without an approval: naming it in
/// the config is not enough, since it writes files and may run commands.
fn needs_review(id: &str) -> String {
    format!("{} `mandara msg theme apps enable {id}`", super::approval::needs_review())
}

/// A caller serializes jobs. Superseding a job stops before its next entry;
/// a setup command already writing a config is allowed to finish.
pub fn sync(
    config: &AppThemesConfig,
    theme: &Theme,
    locations: &Locations,
    cancel: &AtomicBool,
    superseded: &dyn Fn() -> bool,
) -> Result<Report> {
    sync_as(&PROCESS, config, theme, locations, cancel, superseded)
}

fn sync_as(
    process: &str,
    config: &AppThemesConfig,
    theme: &Theme,
    locations: &Locations,
    cancel: &AtomicBool,
    superseded: &dyn Fn() -> bool,
) -> Result<Report> {
    config.validate()?;
    // With every imported entry off, startup has nothing to load or write.
    if !config.any_enabled() && !super::file_io::present(&locations.applied())? {
        return Ok(Report::default());
    }
    let mut report = Report::default();
    let mut post_hooks = super::post_hooks::Hooks::new(cancel);
    let mut ledger = Ledger::read(&locations.ledger())?;
    let mut applied = read_applied(locations)?;
    let mut pending_signatures = BTreeMap::new();
    let mut applied_dirty = false;
    let enabled = enabled_packages(config);
    let retired = applied
        .entries
        .keys()
        .filter(|id| {
            id.split_once('/')
                .is_some_and(|(package, _)| !enabled.contains(package))
        })
        .cloned()
        .collect();
    ApplyContext {
        locations,
        hooks: config.run_hooks,
        cancel,
        ledger: &mut ledger,
        report: &mut report,
        applied: &mut applied,
        post_hooks: &mut post_hooks,
        pending_signatures: &mut pending_signatures,
        applied_dirty: &mut applied_dirty,
    }
    .retire(retired, superseded);
    // Load one package at a time. Bodies for the rest of the catalog stay on disk.
    for package_id in enabled {
        if cancel.load(Ordering::Acquire) || superseded() {
            break;
        }
        let package = if package_id == "user" {
            Package {
                root: locations.config.join("mandara"),
                category: String::new(),
                _lease: None,
                manifest: Manifest {
                    templates: config
                        .user
                        .iter()
                        .filter(|(_, entry)| entry.enabled)
                        .map(|(id, entry)| (id.clone(), entry.clone()))
                        .collect(),
                    ..Default::default()
                },
            }
        } else {
            match reviewed(config, package_id, locations, cancel) {
                Ok(package) => Package { root: package.root, manifest: package.manifest, category: package.category, _lease: package.lease },
                Err(error) => {
                    report.errors.insert(package_id.into(), format!("{error:#}"));
                    continue;
                }
            }
        };
        let retired = applied
            .entries
            .keys()
            .filter(|id| {
                id.split_once('/').is_some_and(|(parent, id)| {
                    parent == package_id && !package.manifest.templates.contains_key(id)
                })
            })
            .cloned()
            .collect();
        ApplyContext {
            locations,
            hooks: config.run_hooks,
            cancel,
            ledger: &mut ledger,
            report: &mut report,
            applied: &mut applied,
            post_hooks: &mut post_hooks,
            pending_signatures: &mut pending_signatures,
            applied_dirty: &mut applied_dirty,
        }
        .retire(retired, superseded);
        let mut colors = package.manifest.config.custom_colors.clone();
        colors.extend(config.custom_colors.clone());
        let mut render = match renderer(theme, &colors, &package.root) {
            Ok(render) => render,
            Err(error) => {
                report
                    .errors
                    .insert(package_id.into(), format!("{error:#}"));
                continue;
            }
        };
        let mut entries: Vec<_> = package.manifest.templates.iter().collect();
        entries.sort_by_key(|(_, entry)| entry.index);
        let context = hook_context(process, theme, &colors);
        // The first step of this package that ran: the setup commands of the
        // steps ordered after it may read what it wrote.
        let mut ran: Option<i32> = None;
        for (id, spec) in entries {
            if cancel.load(Ordering::Acquire) || superseded() {
                break;
            }
            let owner = format!("{package_id}/{id}");
            // Compositor setup has its own validated writer; imported scripts
            // must never replace an owner's compositor configuration.
            let result = multiple_clients(&package.manifest, spec, &package.root, locations)
                .and_then(|gated| {
                    ApplyContext {
                        locations,
                        hooks: config.run_hooks,
                        cancel,
                        ledger: &mut ledger,
                        report: &mut report,
                        applied: &mut applied,
                        post_hooks: &mut post_hooks,
                        pending_signatures: &mut pending_signatures,
                        applied_dirty: &mut applied_dirty,
                    }
                    .entry(
                        &owner,
                        spec,
                        &mut render,
                        &package.root,
                        &package.category,
                        gated,
                        package._lease.clone(),
                        package_id != "user",
                        &context,
                        theme.refresh || ran.is_some_and(|first| first < spec.index),
                    )
                });
            ledger.store(&locations.ledger())?;
            match result {
                Ok(Step::Unchanged) => {}
                Ok(Step::Applied) => ran = ran.or(Some(spec.index)),
                Ok(Step::Skipped) => report.skipped.push(owner),
                Err(error) => {
                    ran = ran.or(Some(spec.index));
                    report.errors.insert(owner, format!("{error:#}"));
                }
            }
        }
    }
    post_hooks.barrier(&mut report);
    for (owner, signature) in pending_signatures {
        if !report.errors.contains_key(&owner)
            && let Some(entry) = applied.entries.get_mut(&owner)
            && entry.signature.as_deref() != Some(signature.as_str())
        {
            entry.signature = Some(signature);
            applied_dirty = true;
        }
    }
    ledger.store(&locations.ledger())?;
    if applied_dirty {
        store_applied(&locations.applied(), &applied)?;
    }
    report.errors.extend(ledger.take_errors());
    report.files.sort();
    report.files.dedup();
    Ok(report)
}

/// Undoes the applied entries of `templates` (ids as `theme apps disable`
/// takes them, `source:app`) that are no longer enabled, and writes nothing
/// else: every other entry stays exactly as it is, even one switched off
/// whose undo is still waiting, and entries still enabled keep their files
/// even if the palette changed since. `theme apps disable` uses it while
/// the App templates plugin is off, so a template can always be undone.
pub fn retire_disabled(
    config: &AppThemesConfig,
    templates: &[String],
    locations: &Locations,
    cancel: &AtomicBool,
    superseded: &dyn Fn() -> bool,
) -> Result<Report> {
    config.validate()?;
    let mut report = still_on(config, templates);
    if !super::file_io::present(&locations.applied())? {
        return Ok(report);
    }
    let mut applied = read_applied(locations)?;
    let enabled = enabled_packages(config);
    let retired: Vec<String> = applied
        .entries
        .keys()
        .filter(|id| {
            id.split_once('/').is_some_and(|(package, entry)| {
                templates.iter().any(|template| names(template, package, entry))
                    && (!enabled.contains(package) || (package == "user" && !config.user.get(entry).is_some_and(|template| template.enabled)))
            })
        })
        .cloned()
        .collect();
    // Nothing of these is applied any more: the records stay untouched.
    if retired.is_empty() {
        return Ok(report);
    }
    let mut post_hooks = super::post_hooks::Hooks::new(cancel);
    let mut ledger = Ledger::read(&locations.ledger())?;
    let mut pending_signatures = BTreeMap::new();
    let mut applied_dirty = false;
    ApplyContext {
        locations,
        hooks: config.run_hooks,
        cancel,
        ledger: &mut ledger,
        report: &mut report,
        applied: &mut applied,
        post_hooks: &mut post_hooks,
        pending_signatures: &mut pending_signatures,
        applied_dirty: &mut applied_dirty,
    }
    .retire(retired, superseded);
    post_hooks.barrier(&mut report);
    ledger.store(&locations.ledger())?;
    if applied_dirty {
        store_applied(&locations.applied(), &applied)?;
    }
    report.errors.extend(ledger.take_errors());
    report.files.sort();
    report.files.dedup();
    Ok(report)
}

/// Why a template named for undoing was left applied (translated where it
/// is shown).
pub const STILL_ON: &str = mandara_i18n::tk("It was switched back on, so it was not undone");

/// The templates of `templates` switched back on in `config` since they were
/// named for undoing, as errors ([`STILL_ON`]): they stay as they are, and
/// their callers hear so rather than a success.
pub fn still_on(config: &AppThemesConfig, templates: &[String]) -> Report {
    let mut report = Report::default();
    for template in templates.iter().filter(|template| switched_on(config, template)) {
        report.errors.insert(template.clone(), STILL_ON.into());
    }
    report
}

/// Whether template `template` (`source:app`) is switched on in `config`.
pub fn switched_on(config: &AppThemesConfig, template: &str) -> bool {
    match template.split_once(':') {
        Some(("user", app)) => config.user.get(app).is_some_and(|entry| entry.enabled),
        _ => config.enabled.iter().any(|enabled| enabled == template),
    }
}

/// Names, for [`retire_disabled`], every applied template that is switched
/// off: the undos a shell that stopped before finishing them (or one left
/// waiting while setup commands were off) still owes. Never a template id,
/// which is always `source:app`.
pub const EVERY_SWITCHED_OFF: &str = "*";

/// Whether `template` (`source:app`) names the applied entry `package/entry`:
/// one of your own templates is its own entry, a catalog template owns
/// every entry of its package, and [`EVERY_SWITCHED_OFF`] names them all.
fn names(template: &str, package: &str, entry: &str) -> bool {
    if template == EVERY_SWITCHED_OFF {
        return true;
    }
    match template.split_once(':') {
        Some(("user", app)) => package == "user" && entry == app,
        _ => package == template,
    }
}

/// Whether anything may be applied: the undo records exist (or can't be
/// told absent). A cheap check before any undo is owed.
pub fn may_have_applied(locations: &Locations) -> bool {
    !matches!(std::fs::symlink_metadata(locations.applied()), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// The undo records of what is applied at `path` (none yet: empty).
fn read_applied_at(path: &Path) -> Result<Applied> {
    match read_text(path) {
        Ok(text) => serde_json::from_str(&text).context("reading applied app themes"),
        Err(error) if super::file_io::absent(path, &error) => Ok(Applied::default()),
        Err(error) => Err(error),
    }
}

/// The undo records of what is applied (none yet: empty).
fn read_applied(locations: &Locations) -> Result<Applied> {
    read_applied_at(&locations.applied())
}

/// Read-only summary of one entry in `custom-app-themes.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppliedOwner {
    /// Owner id (`"user/<id>"` or `"<source>:<app>/<template>"`).
    pub owner: String,
    /// Whether the template committed a completion signature after running.
    pub completed: bool,
}

/// Read-only inspection of `custom-app-themes.json`: returns the owners
/// recorded in the file along with whether each committed a completion
/// signature, or an error when the record is damaged or a dangling symlink.
pub fn inspect_applied_owners(path: &Path) -> Result<Vec<AppliedOwner>> {
    Ok(read_applied_at(path)?
        .entries
        .into_iter()
        .map(|(owner, entry)| AppliedOwner {
            owner,
            completed: entry.signature.is_some(),
        })
        .collect())
}

/// The enabled packages: catalog ids, and `user` while one of your own
/// templates is on.
fn enabled_packages(config: &AppThemesConfig) -> BTreeSet<&str> {
    let mut enabled: BTreeSet<&str> = config.enabled.iter().map(String::as_str).collect();
    if config.user.values().any(|entry| entry.enabled) {
        enabled.insert("user");
    }
    enabled
}

struct ApplyContext<'a, 'cancel> {
    locations: &'a Locations,
    hooks: bool,
    cancel: &'a AtomicBool,
    ledger: &'a mut Ledger,
    report: &'a mut Report,
    applied: &'a mut Applied,
    post_hooks: &'a mut super::post_hooks::Hooks<'cancel>,
    pending_signatures: &'a mut BTreeMap<String, String>,
    applied_dirty: &'a mut bool,
}

/// What became of one template.
enum Step {
    Applied,
    /// As the last update left it: nothing ran.
    Unchanged,
    /// Its app isn't installed, or it has nothing to do.
    Skipped,
}

fn multiple_clients(
    manifest: &Manifest,
    spec: &Template,
    base: &Path,
    locations: &Locations,
) -> Result<bool> {
    if spec.input_path.as_os_str().is_empty() {
        return Ok(false);
    }
    let mut roots = BTreeSet::new();
    for entry in manifest
        .templates
        .values()
        .filter(|entry| entry.input_path == spec.input_path)
    {
        for output in entry.output_path.iter() {
            if let Some(root) = locations.client_root(&locations.resolve(base, output)?) {
                roots.insert(root);
            }
        }
    }
    Ok(roots.len() > 1)
}

/// Before an undo runs: one that stops halfway leaves nothing that counts as
/// set up, so switching the template on again sets it up again.
fn forget_signature(owner: &str, applied: &mut Applied, locations: &Locations) -> Result<()> {
    if applied.entries.get_mut(owner).is_some_and(|entry| entry.signature.take().is_some()) {
        store_applied(&locations.applied(), applied)?;
    }
    Ok(())
}

impl ApplyContext<'_, '_> {
    fn retire(&mut self, ids: Vec<String>, superseded: &dyn Fn() -> bool) {
        let Self {
            locations,
            hooks,
            cancel,
            ledger,
            report,
            applied,
            post_hooks,
            applied_dirty,
            ..
        } = self;
        if !ids.is_empty() { post_hooks.barrier(report); }
        for id in ids {
            if cancel.load(Ordering::Acquire) || superseded() {
                break;
            }
            if let Err(error) = forget_signature(&id, applied, locations) {
                report.errors.insert(id, format!("undo: {error:#}"));
                continue;
            }
            let undo = &applied.entries[&id];
            if let Some(target) = undo.compositor
                && let Err(error) = super::compositor::undo(&id,target,locations)
            {
                report
                    .errors
                    .insert(id, format!("undo compositor theme: {error:#}"));
                continue;
            }
            if undo.browser {
                match super::firefox::undo(&id, locations) {
                    Ok(files) => report.files.extend(files),
                    Err(error) => {
                        report
                            .errors
                            .insert(id, format!("undo browser CSS: {error:#}"));
                        continue;
                    }
                }
            }
            match super::post_action::undo(&id, locations) {
                Ok(files) => report.files.extend(files),
                Err(error) => {
                    report
                        .errors
                        .insert(id, format!("undo preferences: {error:#}"));
                    continue;
                }
            }
            if *hooks
                && let Some(command) = &undo.command
                && let Err(error) = process::run(
                    command,
                    &undo.directory,
                    &undo.environment,
                    cancel,
                    process::TIMEOUT,
                )
            {
                report.errors.insert(id, format!("undo: {error:#}"));
                continue;
            }
            let restored = ledger.take_back_checked(&id);
            let failed = !restored.errors.is_empty();
            report.files.extend(restored.files);
            report.errors.extend(restored.errors);
            if failed || ledger.has(&id) {
                report
                    .errors
                    .insert(id, "some app theme files could not be restored".into());
                continue;
            }
            if !*hooks && undo.command.is_some() {
                report.errors.insert(id, "undo command is pending while template commands are disabled".into());
                continue;
            }
            applied.entries.remove(&id);
            **applied_dirty = true;
        }
    }

    fn entry(
        &mut self,
        owner: &str,
        spec: &Template,
        render: &mut Renderer,
        base: &Path,
        category: &str,
        gated: bool,
        lease: Option<std::sync::Arc<std::fs::File>>,
        reviewed: bool,
        context: &str,
        again: bool,
    ) -> Result<Step> {
        let Self {
            locations,
            hooks,
            cancel,
            ledger,
            report,
            applied,
            post_hooks,
            pending_signatures,
            applied_dirty,
        } = self;
        let hooks = *hooks;
        let directory = spec
            .directory
            .as_ref()
            .map(|path| locations.resolve(base, path))
            .transpose()?;
        let base = directory.as_deref().unwrap_or(base);
        render.set("config_dir", base.to_string_lossy().as_ref());
        render.set(
            "config_file",
            base.join("template.toml").to_string_lossy().as_ref(),
        );
        let adapted = (category == "compositor")
            .then(|| super::compositor::prepare(owner, spec,locations))
            .transpose()?;
        let spec = adapted.as_ref().unwrap_or(spec);
        if let Some(required) = &spec.requires_path
            && !locations.resolve(base, required)?.exists()
        {
            // Set up afresh once the app is back.
            if let Some(entry) = applied.entries.get_mut(owner) {
                **applied_dirty |= entry.signature.take().is_some();
            }
            return Ok(Step::Skipped);
        }
        render.set("closest_color", closest(spec, render)?);
        let mode = render.render("{{ mode }}")?;
        let mut input = spec
            .input_path_modes
            .get(&mode)
            .unwrap_or(&spec.input_path)
            .clone();
        if !spec.input_path_dynamic.is_empty() {
            ensure!(hooks, "dynamic input requires template commands");
            if let Some(path) = dynamic(&spec.input_path_dynamic, render, base, locations, cancel)?
                .into_iter()
                .next()
            {
                input = path;
            }
        }
        let mut outputs = spec
            .output_path
            .iter()
            .map(|path| locations.resolve(base, path))
            .collect::<Result<Vec<_>>>()?;
        if !spec.output_path_dynamic.is_empty() {
            ensure!(hooks, "dynamic output requires template commands");
            outputs.extend(dynamic(
                &spec.output_path_dynamic,
                render,
                base,
                locations,
                cancel,
            )?);
        }
        outputs.sort();
        outputs.dedup();
        if gated && spec.requires_path.is_none() {
            outputs.retain(|path| locations.client_root(path).is_none_or(|root| root.exists()));
        }
        let hook_only = outputs.is_empty() && spec.gtk_extension.is_none();
        if hook_only && spec.pre_hook.is_empty() && spec.post_hook.is_empty() {
            return Ok(Step::Skipped);
        }
        let body = if hook_only {
            String::new()
        } else {
            match &spec.content {
                Some(content) => render.render(content)?,
                None => render.render(&read_text(&locations.resolve(base, &input)?)?)?,
            }
        };
        let environment = locations.environment();
        let pre_command = (hooks && !spec.pre_hook.is_empty())
            .then(|| render.render_command(&spec.pre_hook))
            .transpose()?;
        let post_command = (hooks && !spec.post_hook.is_empty())
            .then(|| render.render_command(&spec.post_hook))
            .transpose()?;
        let command = (hooks
            && (spec.post_action.is_empty() || owner.starts_with("user/"))
            && !spec.undo_hook.is_empty())
        .then(|| render.render_command(&spec.undo_hook))
        .transpose()?;
        let signature = entry_signature(
            context,
            base,
            category,
            spec.gtk_extension.as_deref(),
            &outputs,
            &body,
            &spec.post_action,
            hooks,
            pre_command.as_ref(),
            post_command.as_ref(),
            command.as_ref(),
        );
        let previously_synced = !again && applied.entries.get(owner).is_some_and(|previous| {
            previous.signature.as_deref() == Some(signature.as_str())
                && previous.environment == environment
        });
        let unchanged = category != "compositor"
            && spec.gtk_extension.is_none()
            && spec.post_action.is_empty()
            && previously_synced
            && outputs
                .iter()
                .all(|path| ledger.file_matches(owner, path, &body))
            && !ledger.has_extra_files(owner, &outputs);
        if unchanged {
            report.files.extend(outputs);
            return Ok(Step::Unchanged);
        }
        if hooks && let Some(previous) = applied.entries.get(owner) {
            let changed = previous.directory != base
                || previous.command != command;
            if changed && previous.command.is_some() {
                forget_signature(owner, applied, locations)?;
            }
            if changed && let Some(previous) = applied.entries.get(owner) && let Some(command) = &previous.command {
                post_hooks.barrier(report);
                process::run(command,&previous.directory,&previous.environment,cancel,process::TIMEOUT)
                    .context("undoing the previous template setup before an update")?;
            }
        }
        let next_undo = Undo {
            directory: base.to_path_buf(),
            command,
            compositor: (category == "compositor")
                .then(|| super::compositor::target(owner))
                .transpose()?,
            browser: spec.post_action == "firefox-theme",
            environment: environment.clone(),
            signature: None,
        };
        if hooks || !applied.entries.contains_key(owner) {
            if applied.entries.get(owner) != Some(&next_undo) {
                applied.entries.insert(owner.into(), next_undo);
                **applied_dirty = true;
            }
        } else if let Some(entry) = applied.entries.get_mut(owner) {
            **applied_dirty |= entry.signature.take().is_some();
        }
        // Before anything runs, with the undos already done: a shell that
        // stops here neither forgets this one nor repeats those.
        if **applied_dirty {
            store_applied(&locations.applied(), applied)?;
            **applied_dirty = false;
        }
        ledger.store(&locations.ledger())?;
        if let Some(pre) = &pre_command {
            run_command(pre, base, &environment, cancel)?;
        }
        let mut keep = outputs.clone();
        if category == "compositor" {
            let files =
                super::compositor::apply(owner, &body, locations, ledger, previously_synced)?;
            keep.extend(files.iter().cloned());
            report.files.extend(files);
        } else if let Some(extension) = &spec.gtk_extension {
            let version = match extension.as_str() {
                "gtk3" => "gtk-3.0",
                "gtk4" => "gtk-4.0",
                _ => anyhow::bail!("unknown GTK extension"),
            };
            let safe = owner.replace([':', '/'], "-");
            let flatpaks = mandara_theme::templates::gtk_flatpak_directories(&locations.home, version)?;
            let filename = format!("mandara-{safe}.css");
            for directory in std::iter::once(locations.config.join(version)).chain(flatpaks) {
                let paths = install_gtk_stylesheet(ledger, owner, &directory, &filename, &body)?;
                report.files.extend(paths.iter().cloned());
                keep.extend(paths);
            }
        } else {
            for path in &outputs {
                ledger.put_file(owner, path, &body)?;
                report.files.push(path.clone());
            }
        }
        ledger.store(&locations.ledger())?;
        if spec.post_action == "firefox-theme" {
            ensure!(
                outputs.len() == 1,
                "browser theme action needs one output file"
            );
            let files = super::firefox::apply(owner, &outputs[0], base, &mode, locations, ledger, reviewed)?;
            // The host manifest and settings remain managed alongside the
            // palette output until this entry is switched off.
            keep.extend(files.iter().cloned());
            report.files.extend(files);
            ledger.store(&locations.ledger())?;
        } else {
            super::post_action::run(&spec.post_action, owner, &outputs, locations)?;
        }
        if let Some(post) = post_command {
            if spec.hook_async {
                post_hooks.post(owner, post, base, &environment, lease, report);
            } else {
                post_hooks.barrier(report);
                run_command(&post, base, &environment, cancel)?;
            }
        }
        let retired = ledger.take_back_except_checked(owner, &keep);
        report.files.extend(retired.files);
        ensure!(retired.errors.is_empty(), "old app theme destinations could not be restored: {:?}", retired.errors);
        if spec.gtk_extension.is_none() && spec.post_action.is_empty() {
            pending_signatures.insert(owner.into(), signature);
        }
        Ok(Step::Applied)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use mandara_theme::templates::custom::Paths;

    pub(super) fn locations(root: &Path) -> Locations {
        Locations {
            home: root.into(),
            config: root.join("config"),
            data: root.join("data"),
            cache: root.join("cache"),
            state: root.join("state"),
        }
    }
    pub(in crate::app_themes) fn theme() -> Theme {
        Theme {
            palette: mandara_theme::engine::default_palette(true),
            other: mandara_theme::engine::default_palette(false),
            font_family: "Test font".into(),
            image: "/images/a 'b' $(false).png".into(),
            refresh: false,
        }
    }

    #[test]
    fn dangling_applied_records_block_exports_and_cache_pruning() {
        let root = tempfile::tempdir().unwrap(); let locations = locations(root.path());
        std::fs::create_dir_all(locations.applied().parent().unwrap()).unwrap();
        let target = root.path().join("missing-ownership");
        std::os::unix::fs::symlink(&target, locations.applied()).unwrap();
        assert!(protected_revisions(&locations).is_err());
        assert!(sync(&AppThemesConfig::default(), &theme(), &locations, &AtomicBool::new(false), &||false).is_err());
        assert_eq!(std::fs::read_link(locations.applied()).unwrap(), target);
        assert!(!target.exists());
    }

    /// theHamdiz/mandara#472: naming a template in the config by hand left
    /// it without files, and every theme change failed with "No such file or
    /// directory".
    #[test]
    fn a_template_enabled_by_hand_says_how_to_enable_it_and_an_approved_one_is_unpacked() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let id = "community:fcitx5";
        let mut config = AppThemesConfig { enabled: [id.to_string()].into(), run_hooks: false, ..Default::default() };
        let run = |config: &AppThemesConfig| sync(config, &theme(), &locations, &AtomicBool::new(false), &|| false).unwrap();
        let report = run(&config);
        assert!(report.errors[id].contains(&format!("mandara msg theme apps enable {id}")), "{:?}", report.errors);
        assert!(!locations.catalogs().join("community/fcitx5").exists() && report.files.is_empty(), "nothing is unpacked or written without an approval");
        // The approval the review hands out, on a machine without the files.
        let source = config.sources.iter().find(|source| source.id == "community").unwrap().clone();
        let package = catalog::restore(&source, "fcitx5", &locations.catalogs(), &AtomicBool::new(false)).unwrap().unwrap();
        let approval = super::super::approval::Review::new(id, &package, &locations).unwrap().fingerprint;
        drop(package);
        std::fs::remove_dir_all(locations.catalogs()).unwrap();
        config.approve(id, &approval).unwrap();
        let report = run(&config);
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let theme = locations.data.join("fcitx5/themes/noctalia/theme.conf");
        assert!(report.files.contains(&theme) && std::fs::read_to_string(&theme).unwrap().contains("[InputPanel]"));
        // Another approval (an older version of the template) needs a review.
        config.approved.insert(id.into(), "0".repeat(64));
        assert!(run(&config).errors[id].contains("mandara msg theme apps enable"));
    }

    #[test]
    fn retiring_only_undoes_the_disabled_template_and_writes_nothing_else() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let (off, stale, kept) = (locations.home.join("off.css"), locations.home.join("stale.css"), locations.home.join("kept.css"));
        std::fs::write(&off, "mine").unwrap();
        std::fs::write(&stale, "also mine").unwrap();
        let entry = |path: &Path| Template { enabled: true, content: Some("themed".into()), output_path: Paths::One(path.into()), ..Default::default() };
        let mut config = AppThemesConfig { user: [("off".into(), entry(&off)), ("stale".into(), entry(&stale)), ("kept".into(), entry(&kept))].into(), ..Default::default() };
        let cancel = AtomicBool::new(false);
        assert!(sync(&config, &theme(), &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&off).unwrap(), "themed");
        // `stale` was switched off too, but its undo is still waiting (an
        // interrupted or failed cleanup). `theme apps disable user:off`
        // with App templates off undoes `off` alone: `stale` keeps its
        // files and its undo record, and the template that changed is not
        // rewritten.
        config.user.get_mut("off").unwrap().enabled = false;
        config.user.get_mut("stale").unwrap().enabled = false;
        config.user.get_mut("kept").unwrap().content = Some("rethemed".into());
        let report = retire_disabled(&config, &["user:off".into()], &locations, &cancel, &|| false).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(std::fs::read_to_string(&off).unwrap(), "mine", "the named template is undone");
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "themed", "another switched-off template is left alone");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "themed", "nothing else is written");
        let applied = read_applied(&locations).unwrap();
        assert!(!applied.entries.contains_key("user/off"));
        assert!(applied.entries.contains_key("user/stale") && applied.entries.contains_key("user/kept"));
        // Naming a template still enabled undoes nothing, and says so.
        let report = retire_disabled(&config, &["user:kept".into()], &locations, &cancel, &|| false).unwrap();
        assert!(report.files.is_empty());
        assert_eq!(report.errors.get("user:kept").map(String::as_str), Some(STILL_ON));
        assert!(read_applied(&locations).unwrap().entries.contains_key("user/kept"));
        // Its own name undoes the waiting one.
        assert!(retire_disabled(&config, &["user:stale".into()], &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&stale).unwrap(), "also mine");
        // Naming one already undone, while another stays applied, rewrites
        // no record: a full disk can't fail an undo with nothing to undo.
        use std::os::unix::fs::MetadataExt as _;
        let inodes = || [locations.applied(), locations.ledger()].map(|file| std::fs::metadata(file).map(|m| m.ino()).ok());
        let before = inodes();
        assert!(before[0].is_some() && may_have_applied(&locations));
        assert!(retire_disabled(&config, &["user:off".into()], &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(inodes(), before, "the records are left as they are");
        // Every switched-off template owed an undo: none left, and one still
        // on keeps its files.
        let every = [EVERY_SWITCHED_OFF.to_string()];
        assert!(retire_disabled(&config, &every, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(inodes(), before);
        config.user.get_mut("kept").unwrap().enabled = false;
        assert!(retire_disabled(&config, &every, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert!(!kept.exists() && read_applied(&locations).unwrap().entries.is_empty(), "owed, so undone");
        // Nothing applied: nothing to do.
        let empty = tempfile::tempdir().unwrap();
        assert!(!may_have_applied(&super::tests::locations(empty.path())));
        assert!(retire_disabled(&config, &["user:off".into()], &super::tests::locations(empty.path()), &cancel, &|| false).unwrap().files.is_empty());
    }

    #[test]
    fn a_disabled_id_names_its_own_entries_only() {
        assert!(names("user:off", "user", "off"));
        assert!(!names("user:off", "user", "kept"));
        assert!(names("community:bat", "community:bat", "bat"));
        assert!(names("community:bat", "community:bat", "extra"), "a catalog template owns every entry of its package");
        assert!(!names("community:bat", "community:rofi", "bat"));
        assert!(!names("community:bat", "user", "bat"));
        assert!(!names("user:bat", "community:bat", "bat"));
        assert!(names(EVERY_SWITCHED_OFF, "community:bat", "bat") && names(EVERY_SWITCHED_OFF, "user", "bat"));
        assert!(!switched_on(&AppThemesConfig::default(), EVERY_SWITCHED_OFF), "never a template of its own");
    }

    #[test]
    fn a_failed_retirement_is_reported_and_keeps_its_undo_record() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let path = locations.home.join("old.css");
        std::fs::write(&path, "personal").unwrap();
        let mut config = AppThemesConfig { user: [("editor".into(), Template { enabled: true,
            content: Some("themed".into()), output_path: Paths::One(path.clone()), ..Default::default()
        })].into(), ..Default::default() };
        let cancel = AtomicBool::new(false);
        assert!(sync(&config, &theme(), &locations, &cancel, &||false).unwrap().errors.is_empty());
        let ledger = Ledger::read(&locations.ledger()).unwrap();
        let backup = ledger.files.values().next().unwrap().backup.as_ref().unwrap();
        std::fs::remove_file(backup).unwrap();
        config.user.get_mut("editor").unwrap().output_path = Paths::One(locations.home.join("new.css"));
        let report = sync(&config, &theme(), &locations, &cancel, &||false).unwrap();
        assert!(report.errors["user/editor"].contains("old app theme destinations"));
        assert!(Ledger::read(&locations.ledger()).unwrap().files.contains_key(path.to_str().unwrap()));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "themed");
    }

    #[test]
    fn disabled_commands_keep_pending_hook_only_cleanup_for_a_later_retry() {
        let root = tempfile::tempdir().unwrap();
        let locations = locations(root.path());
        let mut config = AppThemesConfig { user: [("hook".into(), Template {
            enabled: true, post_hook: "printf applied > \"$HOME/hook\"".into(), undo_hook: "rm \"$HOME/hook\"".into(), ..Default::default()
        })].into(), ..Default::default() };
        let cancel = AtomicBool::new(false);
        assert!(sync(&config, &theme(), &locations, &cancel, &||false).unwrap().errors.is_empty());
        config.user.clear();
        config.run_hooks = false;
        let report = sync(&config, &theme(), &locations, &cancel, &||false).unwrap();
        assert!(!report.errors.is_empty());
        assert!(locations.home.join("hook").exists());
        let applied: Applied = serde_json::from_str(&read_text(&locations.applied()).unwrap()).unwrap();
        assert!(applied.entries.contains_key("user/hook"));
        config.run_hooks = true;
        assert!(sync(&config, &theme(), &locations, &cancel, &||false).unwrap().errors.is_empty());
        assert!(!locations.home.join("hook").exists());
    }

    #[test]
    fn changed_interpolated_undo_values_retire_the_previous_setup() {
        let dir = tempfile::tempdir().unwrap(); let locations = locations(dir.path());
        std::fs::create_dir_all(locations.config.join("mandara")).unwrap();
        let mut config = AppThemesConfig { user: BTreeMap::from([("setup".into(), Template { enabled: true, post_hook: "touch {{ 'old-setup' }}".into(), undo_hook: "rm -f {{ 'old-setup' }}".into(), ..Default::default() })]), ..Default::default() };
        let cancel = AtomicBool::new(false); let palette = theme();
        assert!(sync(&config, &palette, &locations, &cancel, &||false).unwrap().errors.is_empty());
        let base = locations.config.join("mandara"); assert!(base.join("old-setup").exists());
        let setup = config.user.get_mut("setup").unwrap(); setup.post_hook = "touch {{ 'new-setup' }}".into(); setup.undo_hook = "rm -f {{ 'new-setup' }}".into();
        assert!(sync(&config, &palette, &locations, &cancel, &||false).unwrap().errors.is_empty());
        assert!(!base.join("old-setup").exists()); assert!(base.join("new-setup").exists());
        config.user.clear(); assert!(sync(&config, &palette, &locations, &cancel, &||false).unwrap().errors.is_empty()); assert!(!base.join("new-setup").exists());
    }

    #[test]
    fn template_updates_undo_old_setup_and_sync_hooks_wait_for_async_predecessors() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        std::fs::create_dir_all(locations.config.join("mandara")).unwrap();
        let mut config = AppThemesConfig { user:BTreeMap::from([
            ("first".into(),Template { enabled:true,index:0,post_hook:"printf old > \"$HOME/old\"".into(),undo_hook:"rm -f \"$HOME/old\"".into(),..Default::default() }),
            ("second".into(),Template { enabled:true,index:1,hook_async:false,post_hook:"test -f \"$HOME/old\"".into(),..Default::default() }),
        ]),..Default::default() };
        let cancel = AtomicBool::new(false);
        assert!(sync(&config,&theme(),&locations,&cancel,&||false).unwrap().errors.is_empty());
        config.user.remove("second");
        let first = config.user.get_mut("first").unwrap();
        first.post_hook = "printf new > \"$HOME/new\"".into();
        first.undo_hook = "rm -f \"$HOME/new\"".into();
        assert!(sync(&config,&theme(),&locations,&cancel,&||false).unwrap().errors.is_empty());
        assert!(!locations.home.join("old").exists());
        assert!(locations.home.join("new").exists());
        config.user.clear();
        assert!(sync(&config,&theme(),&locations,&cancel,&||false).unwrap().errors.is_empty());
        assert!(!locations.home.join("new").exists());
    }

    #[test]
    fn hook_only_templates_apply_and_undo_without_a_dummy_output_file() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        std::fs::create_dir_all(locations.config.join("mandara")).unwrap();
        let spec = Template {
            enabled: true,
            post_hook: "printf 'applied' > \"$HOME/hook\"".into(),
            undo_hook: "rm \"$HOME/hook\"".into(),
            ..Default::default()
        };
        let mut config = AppThemesConfig {
            user: BTreeMap::from([("hook".into(), spec)]),
            ..Default::default()
        };
        let cancelled = AtomicBool::new(false);
        let report = sync(&config, &theme(), &locations, &cancelled, &|| false).unwrap();
        assert!(
            report.files.is_empty() && report.errors.is_empty(),
            "{:?}",
            report.errors
        );
        assert!(locations.home.join("hook").is_file());
        config.user.clear();
        sync(&config, &theme(), &locations, &cancelled, &|| false).unwrap();
        assert!(!locations.home.join("hook").exists());
    }

    #[test]
    fn edits_modes_multiple_destinations_and_disable_restore_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let base = locations.config.join("mandara");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            base.join("app.css"),
            "{{ colors.primary.default.hex }} {{ image }}",
        )
        .unwrap();
        let original = locations.config.join("editor/theme.css");
        std::fs::create_dir_all(original.parent().unwrap()).unwrap();
        std::fs::write(&original, "user's theme").unwrap();
        let spec = Template {
            enabled: true,
            input_path: "app.css".into(),
            output_path: Paths::Many(vec![original.clone(), "~/second.css".into()]),
            ..Default::default()
        };
        let mut config = AppThemesConfig {
            user: BTreeMap::from([("editor".into(), spec)]),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let first = sync(&config, &theme(), &locations, &cancel, &|| false).unwrap();
        assert!(first.errors.is_empty(), "{:?}", first.errors);
        assert!(
            std::fs::read_to_string(&original)
                .unwrap()
                .contains("a 'b' $(false).png")
        );
        config.user.get_mut("editor").unwrap().output_path = Paths::One(original.clone());
        sync(&config, &theme(), &locations, &cancel, &|| false).unwrap();
        assert!(!dir.path().join("second.css").exists());
        config.user.clear();
        sync(&config, &theme(), &locations, &cancel, &|| false).unwrap();
        assert_eq!(std::fs::read_to_string(original).unwrap(), "user's theme");
    }

    #[test]
    fn dynamic_paths_hooks_and_gtk_extensions_are_applied_and_undone() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let base = locations.config.join("mandara");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            base.join("app.css"),
            "body { color: {{ colors.on_surface.default.hex }}; }",
        )
        .unwrap();
        let spec = Template {
            enabled: true,
            input_path: "app.css".into(),
            output_path_dynamic: "printf '%s/dynamic.css\\n' \"$HOME\"".into(),
            post_hook: "printf '%s' '{{ image }}' > \"$HOME/hook\"".into(),
            undo_hook: "rm \"$HOME/hook\"".into(),
            ..Default::default()
        };
        let gtk = Template {
            enabled: true,
            input_path: "app.css".into(),
            gtk_extension: Some("gtk3".into()),
            ..Default::default()
        };
        let mut config = AppThemesConfig {
            user: BTreeMap::from([("editor".into(), spec), ("gtk".into(), gtk)]),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let report = sync(&config, &theme(), &locations, &cancel, &|| false).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(dir.path().join("dynamic.css").is_file());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("hook")).unwrap(),
            theme().image.to_string_lossy()
        );
        assert!(
            std::fs::read_to_string(locations.config.join("gtk-3.0/gtk.css"))
                .unwrap()
                .contains("@import")
        );
        config.user.clear();
        assert!(
            sync(&config, &theme(), &locations, &cancel, &|| false)
                .unwrap()
                .errors
                .is_empty()
        );
        assert!(!dir.path().join("hook").exists() && !dir.path().join("dynamic.css").exists());
        assert!(!locations.config.join("gtk-3.0/gtk.css").exists());
    }

    #[test]
    fn unchanged_templates_skip_hooks_until_inputs_files_or_hook_state_change() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let output = locations.home.join("app.css");
        let counter = locations.home.join("runs");
        let mut config = AppThemesConfig {
            run_hooks: false,
            user: BTreeMap::from([(
                "icons".into(),
                Template {
                    enabled: true,
                    content: Some("color={{ colors.primary.default.hex }}".into()),
                    output_path: Paths::One(output.clone()),
                    post_hook: "printf x >> \"$HOME/runs\"".into(),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let current = theme();
        assert!(sync(&config, &current, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert!(!counter.exists());

        config.run_hooks = true;
        assert!(sync(&config, &current, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&counter).unwrap(), "x");

        let report = sync(&config, &current, &locations, &cancel, &|| false).unwrap();
        assert!(report.errors.is_empty() && report.files.contains(&output));
        assert_eq!(std::fs::read_to_string(&counter).unwrap(), "x");

        std::fs::remove_file(&output).unwrap();
        assert!(sync(&config, &current, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&counter).unwrap(), "xx");

        let mut other = theme();
        other.palette = mandara_theme::engine::default_palette(false);
        assert!(sync(&config, &other, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&counter).unwrap(), "xxx");

        config.user.get_mut("icons").unwrap().post_hook = "printf y >> \"$HOME/runs\"".into();
        assert!(sync(&config, &other, &locations, &cancel, &|| false).unwrap().errors.is_empty());
        assert_eq!(std::fs::read_to_string(&counter).unwrap(), "xxxy");
    }

    #[test]
    fn failed_async_post_hook_is_retried_on_next_sync() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let output = locations.home.join("app.css");
        let gate = locations.home.join("ready");
        let done = locations.home.join("done");
        let config = AppThemesConfig {
            run_hooks: true,
            user: BTreeMap::from([(
                "flaky".into(),
                Template {
                    enabled: true,
                    hook_async: true,
                    content: Some("theme".into()),
                    output_path: Paths::One(output),
                    post_hook: "test -f \"$HOME/ready\" && printf ok > \"$HOME/done\"".into(),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        let current = theme();
        let first = sync(&config, &current, &locations, &cancel, &|| false).unwrap();
        assert!(first.errors.contains_key("user/flaky"));
        assert!(!done.exists());

        std::fs::write(&gate, "go").unwrap();
        let second = sync(&config, &current, &locations, &cancel, &|| false).unwrap();
        assert!(second.errors.is_empty(), "{:?}", second.errors);
        assert_eq!(std::fs::read_to_string(&done).unwrap(), "ok");
    }

    #[test]
    fn compositor_templates_record_signatures_and_clear_them_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let current = theme();
        let hex = current.palette.primary.to_hex();
        let primary = locations.config.join("labwc/themerc-override");
        std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
        std::fs::write(&primary, format!("window.active.border.color: {hex}\n")).unwrap();

        let owner = "community:labwc/labwc";
        let cancel = AtomicBool::new(false);
        let mut ledger = Ledger::default();
        let mut applied = Applied::default();

        let run_once = |content: &str, ledger: &mut Ledger, applied: &mut Applied| -> (Result<Step>, Option<String>) {
            let mut render = renderer(&current, &BTreeMap::new(), dir.path()).unwrap();
            let mut report = Report::default();
            let mut post_hooks = super::super::post_hooks::Hooks::new(&cancel);
            let mut pending_signatures = BTreeMap::new();
            let mut applied_dirty = false;
            let spec = Template {
                enabled: true,
                content: Some(content.into()),
                ..Default::default()
            };
            let outcome = ApplyContext {
                locations: &locations,
                hooks: false,
                cancel: &cancel,
                ledger,
                report: &mut report,
                applied,
                post_hooks: &mut post_hooks,
                pending_signatures: &mut pending_signatures,
                applied_dirty: &mut applied_dirty,
            }
            .entry(owner, &spec, &mut render, dir.path(), "compositor", false, None, true, "", false);
            let recorded = pending_signatures.remove(owner);
            if outcome.is_ok()
                && let Some(sig) = &recorded
                && let Some(entry) = applied.entries.get_mut(owner)
            {
                entry.signature = Some(sig.clone());
            }
            (outcome, recorded)
        };

        let valid = "window.active.border.color: {{ colors.primary.default.hex }}\n";
        let (first, first_sig) = run_once(valid, &mut ledger, &mut applied);
        assert!(matches!(first, Ok(Step::Applied)));
        assert!(first_sig.is_some());
        assert_eq!(applied.entries[owner].signature, first_sig);

        let (second, second_sig) = run_once(valid, &mut ledger, &mut applied);
        assert!(matches!(second, Ok(Step::Applied)));
        assert_eq!(second_sig, first_sig);

        let (failed, failed_sig) = run_once("window.active.border.color: not-a-color\n", &mut ledger, &mut applied);
        assert!(failed.is_err());
        assert!(failed_sig.is_none());
        assert!(applied.entries[owner].signature.is_none());
    }

    /// One of the person's own templates, which writes `runs` as it is set up.
    fn counted(content: &str, output: &Path, letter: &str) -> Template {
        Template {
            enabled: true,
            content: Some(content.into()),
            output_path: Paths::One(output.into()),
            post_hook: format!("printf {letter} >> \"$HOME/runs\""),
            hook_async: false,
            ..Default::default()
        }
    }

    fn run_as(process: &str, config: &AppThemesConfig, theme: &Theme, locations: &Locations) -> String {
        let report = sync_as(process, config, theme, locations, &AtomicBool::new(false), &|| false).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        std::fs::read_to_string(locations.home.join("runs")).unwrap_or_default()
    }

    #[test]
    fn setup_commands_run_again_after_a_restart_for_a_new_theme_and_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let config = AppThemesConfig {
            run_hooks: true,
            user: BTreeMap::from([("app".into(), counted("no colors here", &locations.home.join("app.conf"), "x"))]),
            ..Default::default()
        };
        assert_eq!(run_as("first", &config, &theme(), &locations), "x");
        assert_eq!(run_as("first", &config, &theme(), &locations), "x");
        // What the command set for the session went with it.
        assert_eq!(run_as("second", &config, &theme(), &locations), "xx");
        assert_eq!(run_as("second", &config, &theme(), &locations), "xx");
        // The command may ask for colors its file doesn't name.
        let mut light = theme();
        std::mem::swap(&mut light.palette, &mut light.other);
        assert_eq!(run_as("second", &config, &light, &locations), "xxx");
        light.image = "/images/another.png".into();
        assert_eq!(run_as("second", &config, &light, &locations), "xxxx");
        assert_eq!(run_as("second", &config, &light, &locations), "xxxx");
        light.refresh = true;
        assert_eq!(run_as("second", &config, &light, &locations), "xxxxx");
    }

    #[test]
    fn steps_ordered_after_one_that_ran_run_too() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let first = counted("one", &locations.home.join("first.conf"), "a");
        // Only a command, which reads what the first step wrote.
        let last = Template { content: None, output_path: Paths::default(), index: 1, ..counted("", Path::new(""), "z") };
        let mut config = AppThemesConfig {
            run_hooks: true,
            user: BTreeMap::from([("first".into(), first), ("last".into(), last), ("other".into(), counted("other", &locations.home.join("other.conf"), "o"))]),
            ..Default::default()
        };
        assert_eq!(run_as("shell", &config, &theme(), &locations), "aoz");
        assert_eq!(run_as("shell", &config, &theme(), &locations), "aoz");
        config.user.get_mut("first").unwrap().content = Some("two".into());
        assert_eq!(run_as("shell", &config, &theme(), &locations), "aozaz", "the unrelated one is left alone");
    }

    #[test]
    fn a_template_is_set_up_again_once_its_app_is_back() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let app = locations.home.join("app");
        std::fs::create_dir(&app).unwrap();
        let spec = Template { requires_path: Some(app.clone()), ..counted("theme", &locations.home.join("app.conf"), "x") };
        let config = AppThemesConfig { run_hooks: true, user: BTreeMap::from([("app".into(), spec)]), ..Default::default() };
        assert_eq!(run_as("shell", &config, &theme(), &locations), "x");
        std::fs::remove_dir(&app).unwrap();
        assert_eq!(run_as("shell", &config, &theme(), &locations), "x");
        std::fs::create_dir(&app).unwrap();
        assert_eq!(run_as("shell", &config, &theme(), &locations), "xx");
    }

    #[test]
    fn a_template_whose_undo_stopped_halfway_is_set_up_again() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let spec = Template {
            content: None,
            output_path: Paths::default(),
            undo_hook: "rm -f \"$HOME/setup\"; false".into(),
            post_hook: "touch \"$HOME/setup\"".into(),
            ..counted("", Path::new(""), "x")
        };
        let mut config = AppThemesConfig { run_hooks: true, user: BTreeMap::from([("app".into(), spec)]), ..Default::default() };
        let sync = |config: &AppThemesConfig| sync_as("shell", config, &theme(), &locations, &AtomicBool::new(false), &|| false).unwrap();
        let setup = locations.home.join("setup");
        assert!(sync(&config).errors.is_empty() && setup.exists());
        config.user.get_mut("app").unwrap().enabled = false;
        assert!(sync(&config).errors.contains_key("user/app") && !setup.exists());
        config.user.get_mut("app").unwrap().enabled = true;
        assert!(sync(&config).errors.is_empty() && setup.exists());
    }

    /// The next template's record is as it was after a failure, so nothing of
    /// its own needs storing before its command runs.
    #[test]
    fn a_finished_undo_is_stored_before_the_next_command_runs() {
        let dir = tempfile::tempdir().unwrap();
        let locations = locations(dir.path());
        let mut next = counted("next", &locations.home.join("next.conf"), "n");
        next.post_hook = format!("cp '{}' \"$HOME/seen\" && test -f \"$HOME/ready\"", locations.applied().display());
        let mut config = AppThemesConfig {
            run_hooks: true,
            user: BTreeMap::from([("gone".into(), counted("gone", &locations.home.join("gone.conf"), "g")), ("next".into(), next)]),
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);
        assert!(sync(&config, &theme(), &locations, &cancel, &|| false).unwrap().errors.contains_key("user/next"));
        config.user.get_mut("gone").unwrap().enabled = false;
        std::fs::write(locations.home.join("ready"), "").unwrap();
        assert!(sync(&config, &theme(), &locations, &cancel, &|| false).unwrap().errors.is_empty());
        let seen: Applied = serde_json::from_str(&std::fs::read_to_string(locations.home.join("seen")).unwrap()).unwrap();
        assert_eq!(seen.entries.keys().collect::<Vec<_>>(), ["user/next"]);
    }

    #[test]
    fn inspect_applied_owners_handles_missing_valid_damaged_and_dangling_records() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom-app-themes.json");
        assert!(inspect_applied_owners(&path).unwrap().is_empty());

        std::fs::write(
            &path,
            r#"{"entries":{"user/hook-done":{"directory":"/tmp","command":null,"environment":[],"signature":"abc"},"user/hook-failed":{"directory":"/tmp","command":null,"environment":[]}}}"#,
        )
        .unwrap();
        assert_eq!(
            inspect_applied_owners(&path).unwrap(),
            [
                AppliedOwner { owner: "user/hook-done".into(), completed: true },
                AppliedOwner { owner: "user/hook-failed".into(), completed: false },
            ]
        );

        std::fs::write(&path, "{not json").unwrap();
        assert!(inspect_applied_owners(&path).is_err());

        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), &path).unwrap();
        assert!(inspect_applied_owners(&path).is_err());
    }
}

#[cfg(test)]
mod retirement_tests {
    use super::*;
    #[test]
    fn a_shared_recovery_failure_keeps_the_applied_undo_record() {
        let root = tempfile::tempdir().unwrap();
        let locations = super::tests::locations(root.path());
        let path = root.path().join("pending-theme");
        std::fs::write(&path, "newer personal edit").unwrap();
        let mut ledger: Ledger = serde_json::from_value(serde_json::json!({"pending":{
            "operation":"Apply", "path":path, "next":{"app":"unrelated","hash":"0000000000000000"},
            "previous":null,"original":{"device":0,"inode":0,"length":0,"seconds":0,"nanos":0},"moved":root.path().join("missing-backup")
        }})).unwrap();
        let owner = "user/example";
        let mut applied = Applied::default();
        applied.entries.insert(owner.into(), Undo { directory: root.path().into(), command:None, compositor:None,browser:false,environment:Vec::new(), signature: None });
        let mut report = Report::default();
        let cancel = AtomicBool::new(false);
        let mut post_hooks = super::super::post_hooks::Hooks::new(&cancel);
        let mut pending_signatures = BTreeMap::new();
        let mut applied_dirty = false;
        ApplyContext { locations:&locations,hooks:false,cancel:&cancel,ledger:&mut ledger,report:&mut report,applied:&mut applied,post_hooks:&mut post_hooks,pending_signatures:&mut pending_signatures,applied_dirty:&mut applied_dirty }.retire(vec![owner.into()], &|| false);
        assert!(!report.errors.is_empty());
        assert!(applied.entries.contains_key(owner));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "newer personal edit");
    }
}
