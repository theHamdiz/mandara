//! Diagnose exported app themes without mutating the ownership ledger.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mandara_config::IntegrationsConfig;
use mandara_i18n::{t, tn};
use mandara_services::app_themes::apply::AppliedOwner;
use mandara_theme::templates::{KVANTUM_THEME, Ledger, custom::Template, kvantum_dir};

use super::{Health, Roots, config_in};

/// Whether `app` (a ledger `app` tag or `custom-app-themes.json` owner id)
/// belongs to an integration currently enabled in `integrations`.
fn owner_enabled(integrations: &IntegrationsConfig, app: &str) -> bool {
    match app {
        "cava" => integrations.cava,
        "tmux" => integrations.tmux,
        "zellij" => integrations.zellij,
        "spicetify" => integrations.spicetify,
        "ghostty" => integrations.ghostty,
        "con" => integrations.con,
        "gtk" => integrations.gtk4,
        "qt" => integrations.qt6,
        "zed" => integrations.zed,
        "fuzzel" => integrations.fuzzel,
        "btop" => integrations.btop,
        "kitty" => integrations.kitty,
        "wezterm" => integrations.wezterm,
        "helix" => integrations.helix,
        "neovim" => integrations.neovim,
        "vesktop" => integrations.vesktop,
        "kde" => integrations.kde,
        _ => match app.split_once('/') {
            Some(("user", id)) => integrations
                .app_themes
                .user
                .get(id)
                .is_some_and(|template| template.enabled),
            Some((package, _)) => integrations
                .app_themes
                .enabled
                .iter()
                .any(|enabled| enabled == package),
            None => integrations
                .app_themes
                .enabled
                .iter()
                .any(|enabled| enabled == app),
        },
    }
}

/// Whether an enabled template of yours has never been set up, or didn't
/// finish the last time. One that waits for an app (`requires_path`) may
/// have been skipped, and one without files or hooks does nothing.
fn unfinished(owner: &str, template: &Template, ledger: &Ledger, applied: &[AppliedOwner]) -> bool {
    let writes = template.output_path.iter().next().is_some() || template.gtk_extension.is_some();
    let hooks = !template.pre_hook.is_empty() || !template.post_hook.is_empty();
    if !template.enabled || template.requires_path.is_some() || !(writes || hooks) {
        return false;
    }
    let record = applied.iter().find(|entry| entry.owner == owner);
    if template.gtk_extension.is_some() || !template.post_action.is_empty() {
        // These never note that they finished.
        return record.is_none() && !ledger.has(owner);
    }
    !record.is_some_and(|entry| entry.completed)
}

/// Whether exporting again would write `app`'s missing file at `path`.
/// Templates that wait for their app are skipped once its folder is gone;
/// the built-in themes and your other templates make the folder anew.
fn comes_back(integrations: &IntegrationsConfig, app: &str, path: &Path) -> bool {
    let waits = match app.split_once('/') {
        Some(("user", id)) => integrations.app_themes.user.get(id).is_some_and(|t| t.requires_path.is_some()),
        Some(_) => true,
        None => false,
    };
    !waits || path.parent().is_some_and(Path::is_dir)
}

/// Regular files under `dir`, recursing into real subdirectories (such as
/// `kvantum/Mandara/` and `firefox/`) without following directory symlinks.
fn collect_cache_files(dir: &Path, out: &mut BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            collect_cache_files(&path, out);
        } else if ft.is_file() || (ft.is_symlink() && path.is_file()) {
            out.insert(std::fs::canonicalize(&path).unwrap_or(path));
        }
    }
}

fn kvantum_link_live(ledger: &Ledger) -> Option<&PathBuf> {
    // `kvantum.link` is a symlink pointing at the exported Kvantum theme
    // directory; require both a symlink and a live target directory so
    // dangling links and regular-file replacements do not satisfy the check.
    ledger.kvantum.as_ref().and_then(|kvantum| {
        (std::fs::symlink_metadata(&kvantum.link).is_ok_and(|m| m.file_type().is_symlink())
            && kvantum.link.is_dir())
        .then_some(&kvantum.link)
    })
}

/// Deduplicated on-disk targets recorded in `ledger` that currently exist.
fn collect_ledger_targets(ledger: &Ledger) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    for key in ledger.files.keys() {
        let path = Path::new(key);
        if path.is_file() {
            out.insert(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        }
    }
    for (key, block) in &ledger.blocks {
        let path = block.path.as_deref().unwrap_or_else(|| Path::new(key));
        if path.is_file() {
            out.insert(std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        }
    }
    if let Some(link) = kvantum_link_live(ledger) {
        out.insert(link.clone());
    }
    out
}

/// Whether `ledger` currently holds at least one live on-disk file or block
/// belonging to `app`.
fn ledger_has_live_app(ledger: &Ledger, app: &str) -> bool {
    ledger
        .files
        .iter()
        .any(|(key, entry)| entry.app == app && Path::new(key).is_file())
        || ledger.blocks.iter().any(|(key, block)| {
            block.app == app
                && block
                    .path
                    .as_deref()
                    .unwrap_or_else(|| Path::new(key))
                    .is_file()
        })
}

/// Whether any enabled integration or active recorded output is missing or
/// failed to finish applying.
fn has_missing_active_output(
    integrations: &IntegrationsConfig,
    cache_dir: &Path,
    config_home: &Path,
    ledger: &Ledger,
    applied_owners: &[AppliedOwner],
) -> bool {
    // Any recorded file or import block for an enabled app/template that was
    // deleted from disk needs a re-export even if other apps are still intact.
    let gone = |app: &str, path: &Path| {
        owner_enabled(integrations, app) && !path.is_file() && comes_back(integrations, app, path)
    };
    if ledger.files.iter().any(|(key, entry)| gone(&entry.app, Path::new(key)))
        || ledger.blocks.iter().any(|(key, block)| gone(&block.app, block.path.as_deref().unwrap_or_else(|| Path::new(key))))
    {
        return true;
    }
    // A link that was already there with the theme selected is left alone and
    // not recorded, so without a record a link to our theme is what counts.
    let kvantum_live = match &ledger.kvantum {
        Some(_) => kvantum_link_live(ledger).is_some(),
        None => {
            let link = config_home.join("Kvantum").join(KVANTUM_THEME);
            std::fs::read_link(&link).is_ok()
                && link.canonicalize().is_ok_and(|to| kvantum_dir(cache_dir).canonicalize().is_ok_and(|theme| to == theme))
        }
    };
    if integrations.kvantum && integrations.kvantum_apply && !kvantum_live {
        return true;
    }

    // Expected cache outputs for enabled built-in cache-writing integrations
    // (mirroring `mandara_theme::templates::{sync_checked, sync_apps_checked}`).
    let expected_cache = [
        (integrations.kvantum, "kvantum/Mandara/Mandara.kvconfig"),
        (integrations.kvantum, "kvantum/Mandara/Mandara.svg"),
        (integrations.gtk4, "gtk.css"),
        (integrations.fuzzel, "fuzzel.ini"),
        (integrations.kitty, "kitty.conf"),
        (integrations.foot, "foot.ini"),
        (integrations.alacritty, "alacritty.toml"),
        (integrations.firefox, "firefox/colors.json"),
        (integrations.firefox, "firefox/userChrome.css"),
    ];
    if expected_cache
        .iter()
        .any(|(enabled, rel)| *enabled && !cache_dir.join(rel).is_file())
    {
        return true;
    }

    // Enabled built-in ledger-backed integrations always write at least one
    // file or import block into `ledger` when exported. Not Fuzzel: lines that
    // were already in its config stay the user's and aren't recorded, so its
    // cached file above is the proof.
    let expected_ledger_apps = [
        (integrations.cava, "cava"),
        (integrations.tmux, "tmux"),
        (integrations.zellij, "zellij"),
        (integrations.spicetify, "spicetify"),
        (integrations.ghostty, "ghostty"),
        (integrations.con, "con"),
        (integrations.gtk4, "gtk"),
        (integrations.qt6, "qt"),
        (integrations.zed, "zed"),
        (integrations.btop, "btop"),
        (integrations.kitty, "kitty"),
        (integrations.wezterm, "wezterm"),
        (integrations.helix, "helix"),
        (integrations.neovim, "neovim"),
        (integrations.vesktop, "vesktop"),
        (integrations.kde, "kde"),
    ];
    if expected_ledger_apps
        .iter()
        .any(|(enabled, app)| *enabled && !ledger_has_live_app(ledger, app))
    {
        return true;
    }

    integrations
        .app_themes
        .user
        .iter()
        .any(|(id, template)| unfinished(&format!("user/{id}"), template, ledger, applied_owners))
}

/// Finished templates that leave no file behind: those that only run hooks.
fn completed_without_files(integrations: &IntegrationsConfig, ledger: &Ledger, applied_owners: &[AppliedOwner]) -> usize {
    applied_owners
        .iter()
        .filter(|entry| entry.completed && !ledger.has(&entry.owner) && owner_enabled(integrations, &entry.owner))
        .count()
}

pub(super) fn check(roots: &Roots) -> Health {
    let cfg = config_in(roots);
    if !mandara_ui::plugins::app_templates::on(&cfg.plugins) {
        return Health::Ok(
            t("The App templates plugin is off, so Mandara writes no app themes").into(),
        );
    }

    // While the plugin is on, even turning the last app off still opens both
    // ownership records to take back files/hooks, so report damaged or
    // fail-closed records before checking `any_app()`.
    let ledger_path = roots.app_themes_ledger();
    let ledger = match Ledger::inspect(&ledger_path) {
        Ok(ledger) => ledger,
        Err(e) => return Health::Broken(format!("{}: {e}", ledger_path.display())),
    };
    match ledger.pending_error(&ledger_path) {
        Ok(Some(err)) => return Health::Broken(err),
        Ok(None) => {}
        Err(e) => return Health::Broken(format!("{}: {e}", ledger_path.display())),
    }
    let applied_path = roots.app_themes_applied();
    let applied_owners =
        match mandara_services::app_themes::apply::inspect_applied_owners(&applied_path) {
            Ok(owners) => owners,
            Err(e) => return Health::Broken(format!("{}: {e:#}", applied_path.display())),
        };

    if !cfg.integrations.any_app() {
        return Health::Ok(t("No apps are set to follow Mandara's palette yet").into());
    }

    let cache_dir = roots.themes();
    let config_home = roots.config.parent().unwrap_or(&roots.config);
    if has_missing_active_output(&cfg.integrations, &cache_dir, config_home, &ledger, &applied_owners) {
        return Health::Warn(
            t("Not exported yet — Ghostty, GTK, Qt, Zed and btop follow Mandara once exported")
                .into(),
        );
    }

    let mut cache_files = BTreeSet::new();
    collect_cache_files(&cache_dir, &mut cache_files);
    let ledger_targets = collect_ledger_targets(&ledger);
    if ledger_targets.is_empty() && !cache_files.is_empty() {
        let n = cache_files.len();
        return Health::Ok(tn(
            "1 theme file in {folder}",
            "{n} theme files in {folder}",
            n,
            &[("n", &n), ("folder", &cache_dir.display())],
        ));
    }
    let total = cache_files.union(&ledger_targets).count();
    if total > 0 {
        return Health::Ok(tn(
            "1 app theme file exported",
            "{n} app theme files exported",
            total,
            &[("n", &total)],
        ));
    }
    let applied_hook_only = completed_without_files(&cfg.integrations, &ledger, &applied_owners);
    if applied_hook_only > 0 {
        return Health::Ok(tn(
            "1 app theme template applied",
            "{n} app theme templates applied",
            applied_hook_only,
            &[("n", &applied_hook_only)],
        ));
    }
    Health::Warn(
        t("Not exported yet — Ghostty, GTK, Qt, Zed and btop follow Mandara once exported").into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maintenance::tests::{sandbox, write};
    use mandara_theme::templates::Placement;

    #[test]
    fn plugin_off_or_removed_is_ok_without_exports() {
        for field in ["disabled", "removed"] {
            let (_dir, roots) = sandbox();
            write(
                &roots.config_file(),
                &format!(
                    "[plugins]\n{field} = [\"app-templates\"]\n\n[integrations]\ncon = true\n"
                ),
            );
            let health = check(&roots);
            assert!(health.is_ok(), "{field}: {health:?}");
            assert!(
                health.detail().contains("App templates"),
                "{field}: {}",
                health.detail()
            );
        }
    }

    #[test]
    fn default_compositor_borders_or_orphan_kvantum_apply_is_ok() {
        let (_dir, roots) = sandbox();
        assert!(check(&roots).is_ok(), "fresh defaults have no apps enabled");

        write(
            &roots.config_file(),
            "[integrations]\ncompositor_borders = true\n",
        );
        let health = check(&roots);
        assert!(
            health.is_ok(),
            "compositor borders alone are not app themes: {health:?}"
        );

        // `kvantum_apply` without `kvantum` writes nothing and must not warn.
        write(&roots.config_file(), "[integrations]\nkvantum_apply = true\n");
        let health = check(&roots);
        assert_eq!(
            health,
            Health::Ok("No apps are set to follow Mandara's palette yet".into())
        );
    }

    #[test]
    fn ledger_only_builtin_and_catalog_templates_are_counted_and_detect_deletions() {
        for (config, app) in [
            ("[integrations]\ncon = true\n", "con"),
            (
                "[integrations.app_themes]\nenabled = [\"official:btop\"]\n",
                "official:btop/btop",
            ),
        ] {
            let (dir, roots) = sandbox();
            write(&roots.config_file(), config);
            assert!(
                matches!(check(&roots), Health::Warn(_)),
                "enabled integration with no files warns"
            );

            let exported = dir.path().join("external/theme/mandara");
            let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
            ledger
                .put_file(app, &exported, "background = #111111\n")
                .unwrap();
            ledger.store(&roots.app_themes_ledger()).unwrap();
            let health = check(&roots);
            assert_eq!(
                health,
                Health::Ok("1 app theme file exported".into()),
                "ledger target clears warning even when cache dir is empty"
            );

            std::fs::remove_file(&exported).unwrap();
            assert!(
                matches!(check(&roots), Health::Warn(_)),
                "deleted ledger target warns again so Re-export can restore it"
            );
        }
    }

    #[test]
    fn partial_missing_active_output_warns_even_when_other_outputs_or_cache_remain() {
        // Two ledger-only apps enabled: deleting only one must warn.
        let (dir, roots) = sandbox();
        write(
            &roots.config_file(),
            "[integrations]\ncon = true\nghostty = true\n",
        );
        let con_file = dir.path().join("external/con/themes/mandara");
        let ghostty_file = dir.path().join("external/ghostty/themes/mandara");
        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger.put_file("con", &con_file, "con").unwrap();
        ledger.put_file("ghostty", &ghostty_file, "ghostty").unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        assert_eq!(check(&roots), Health::Ok("2 app theme files exported".into()));

        std::fs::remove_file(&con_file).unwrap();
        assert!(
            matches!(check(&roots), Health::Warn(_)),
            "deleting one of two active ledger files must warn"
        );

        // Cache + ledger integration (`kitty`): a surviving cache copy must
        // not mask a deleted installed file.
        let (dir2, roots2) = sandbox();
        write(&roots2.config_file(), "[integrations]\nkitty = true\n");
        let cache_copy = roots2.themes().join("kitty.conf");
        let installed = dir2.path().join("external/kitty/themes/mandara.conf");
        write(&cache_copy, "foreground #ffffff\n");
        let mut ledger2 = Ledger::read(&roots2.app_themes_ledger()).unwrap();
        ledger2
            .put_file("kitty", &installed, "foreground #ffffff\n")
            .unwrap();
        ledger2.store(&roots2.app_themes_ledger()).unwrap();
        assert_eq!(
            check(&roots2),
            Health::Ok("2 app theme files exported".into())
        );

        std::fs::remove_file(&installed).unwrap();
        assert!(
            matches!(check(&roots2), Health::Warn(_)),
            "retained cache copy must not hide a missing installed ledger file"
        );

        // Enabling a second app that has never been exported yet must warn.
        let (dir3, roots3) = sandbox();
        write(
            &roots3.config_file(),
            "[integrations]\ncon = true\nghostty = true\n",
        );
        let ghostty_only = dir3.path().join("external/ghostty/themes/mandara");
        let mut ledger3 = Ledger::read(&roots3.app_themes_ledger()).unwrap();
        ledger3.put_file("ghostty", &ghostty_only, "ghostty").unwrap();
        ledger3.store(&roots3.app_themes_ledger()).unwrap();
        assert!(
            matches!(check(&roots3), Health::Warn(_)),
            "newly enabled unexported app must warn even while another app is exported"
        );
    }

    #[test]
    fn hook_only_user_templates_require_completion_signature_and_do_not_mask_deleted_files() {
        let (_dir, roots) = sandbox();
        write(
            &roots.config_file(),
            "[integrations.app_themes.user.my-hook]\nenabled = true\npost_hook = \"false\"\nhook_async = false\n",
        );
        assert!(matches!(check(&roots), Health::Warn(_)));

        // A failed hook writes an undo record with no completion signature:
        // must remain Attention so Re-export stays available.
        write(
            &roots.app_themes_applied(),
            r#"{"entries":{"user/my-hook":{"directory":"/tmp","command":null,"environment":[]}}}"#,
        );
        assert!(
            matches!(check(&roots), Health::Warn(_)),
            "undo record without completion signature must not pass as applied"
        );

        // Once the hook succeeds, a completion signature is committed -> OK.
        write(
            &roots.app_themes_applied(),
            r#"{"entries":{"user/my-hook":{"directory":"/tmp","command":null,"environment":[],"signature":"deadbeef"}}}"#,
        );
        assert_eq!(
            check(&roots),
            Health::Ok("1 app theme template applied".into())
        );

        // A file-writing template present in both custom-app-themes.json (even
        // with a signature) and app-themes.toml must still warn when its
        // exported file is deleted.
        let (dir2, roots2) = sandbox();
        write(
            &roots2.config_file(),
            "[integrations.app_themes]\nenabled = [\"official:btop\"]\n",
        );
        let exported = dir2.path().join("external/btop/mandara.theme");
        let mut ledger = Ledger::read(&roots2.app_themes_ledger()).unwrap();
        ledger.put_file("official:btop/btop", &exported, "theme").unwrap();
        ledger.store(&roots2.app_themes_ledger()).unwrap();
        write(
            &roots2.app_themes_applied(),
            r#"{"entries":{"official:btop/btop":{"directory":"/tmp","command":null,"environment":[],"signature":"deadbeef"}}}"#,
        );
        assert_eq!(check(&roots2), Health::Ok("1 app theme file exported".into()));
        std::fs::remove_file(&exported).unwrap();
        assert!(
            matches!(check(&roots2), Health::Warn(_)),
            "deleting a file-writing template output must warn even while custom-app-themes.json keeps its undo record"
        );

        // A post-action template (e.g. pywalfox) that legitimately stores
        // `signature: null` alongside its ledger-tracked file stays OK while
        // its file exists.
        let (dir3, roots3) = sandbox();
        write(
            &roots3.config_file(),
            "[integrations.app_themes]\nenabled = [\"community:pywalfox\"]\n",
        );
        let pywal = dir3.path().join("external/wal/colors.json");
        let mut ledger3 = Ledger::read(&roots3.app_themes_ledger()).unwrap();
        ledger3
            .put_file("community:pywalfox/pywalfox", &pywal, "{}")
            .unwrap();
        ledger3.store(&roots3.app_themes_ledger()).unwrap();
        write(
            &roots3.app_themes_applied(),
            r#"{"entries":{"community:pywalfox/pywalfox":{"directory":"/tmp","command":null,"environment":[]}}}"#,
        );
        assert_eq!(check(&roots3), Health::Ok("1 app theme file exported".into()));
    }

    #[test]
    fn shared_and_legacy_block_entries_deduplicate_and_require_files_on_disk() {
        let (dir, roots) = sandbox();
        write(
            &roots.config_file(),
            "[integrations.app_themes]\nenabled = [\"official:one\", \"official:two\"]\n",
        );
        let css = dir.path().join("external/gtk-4.0/gtk.css");
        let legacy = dir.path().join("external/fuzzel/fuzzel.ini");
        write(&legacy, "[main]\n");

        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger
            .put_block(
                "official:one/a",
                &css,
                &["@import 'one.css';"],
                Placement::AfterImports,
            )
            .unwrap();
        ledger
            .put_block(
                "official:two/b",
                &css,
                &["@import 'two.css';"],
                Placement::AfterImports,
            )
            .unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        assert_eq!(ledger.blocks.len(), 2);
        assert_eq!(
            check(&roots),
            Health::Ok("1 app theme file exported".into()),
            "two blocks sharing one file count once"
        );

        // Legacy block entry with `path` omitted uses its map key as the path.
        let mut raw = std::fs::read_to_string(roots.app_themes_ledger()).unwrap();
        raw.push_str(&format!(
            "\n[blocks.{:?}]\napp = \"official:two/legacy\"\nlines = [\"include=mandara.ini\"]\n",
            legacy.to_string_lossy()
        ));
        std::fs::write(roots.app_themes_ledger(), raw).unwrap();
        assert_eq!(check(&roots), Health::Ok("2 app theme files exported".into()));

        std::fs::remove_file(&css).unwrap();
        assert!(
            matches!(check(&roots), Health::Warn(_)),
            "deleting one of two active block target files must warn"
        );
    }

    #[test]
    fn kvantum_symlink_counts_only_while_target_dir_exists() {
        let (dir, roots) = sandbox();
        write(
            &roots.config_file(),
            "[integrations]\nkvantum = true\nkvantum_apply = true\n",
        );
        write(
            &roots.themes().join("kvantum/Mandara/Mandara.kvconfig"),
            "[General]\n",
        );
        write(
            &roots.themes().join("kvantum/Mandara/Mandara.svg"),
            "<svg/>\n",
        );
        let target = dir.path().join("external/kvantum-target");
        let link = dir.path().join("external/Kvantum/Mandara");
        let kvconfig = dir.path().join("external/Kvantum/kvantum.kvconfig");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger.record_kvantum(&link, &target, &kvconfig).unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        assert_eq!(check(&roots), Health::Ok("3 app theme files exported".into()));

        // Replacing the symlink with a regular file must not count.
        std::fs::remove_file(&link).unwrap();
        write(&link, "not a directory symlink");
        assert!(matches!(check(&roots), Health::Warn(_)));

        // Restoring the symlink and deleting its target makes it dangling -> Warn.
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        std::fs::remove_dir_all(&target).unwrap();
        assert!(
            matches!(check(&roots), Health::Warn(_)),
            "dangling Kvantum symlink must not satisfy the check"
        );
    }

    /// Lines or a link that were there first are never recorded: exporting
    /// again would change nothing, so they mustn't ask for it.
    #[test]
    fn setups_made_by_hand_are_not_reported_as_missing() {
        let (_dir, roots) = sandbox();
        write(&roots.config_file(), "[integrations]\nfuzzel = true\n");
        assert!(matches!(check(&roots), Health::Warn(_)));
        write(&roots.themes().join("fuzzel.ini"), "[colors]\n");
        assert!(check(&roots).is_ok());

        let (_dir, roots) = sandbox();
        write(&roots.config_file(), "[integrations]\nkvantum = true\nkvantum_apply = true\n");
        let theme = roots.themes().join("kvantum/Mandara");
        write(&theme.join("Mandara.kvconfig"), "[General]\n");
        write(&theme.join("Mandara.svg"), "<svg/>\n");
        assert!(matches!(check(&roots), Health::Warn(_)), "not linked yet");
        let link = roots.config.parent().unwrap().join("Kvantum/Mandara");
        std::fs::create_dir_all(&link).unwrap();
        assert!(matches!(check(&roots), Health::Warn(_)), "a folder of the same name isn't our theme");
        std::fs::remove_dir(&link).unwrap();
        std::os::unix::fs::symlink(roots.themes(), &link).unwrap();
        assert!(matches!(check(&roots), Health::Warn(_)), "nor is a link elsewhere");
        for to in [theme.clone(), Path::new("../../cache/mandara/themes/kvantum/Mandara").into()] {
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(&to, &link).unwrap();
            assert!(check(&roots).is_ok(), "{}", to.display());
        }
    }

    /// Your own templates count once their update finished, whatever else is
    /// exported; ones that may be skipped or do nothing never ask for one.
    #[test]
    fn your_templates_are_judged_by_whether_they_finished() {
        let (dir, roots) = sandbox();
        let output = dir.path().join("external/mine.conf");
        write(&roots.themes().join("foot.ini"), "[colors]\n");
        let config = |template: &str| write(&roots.config_file(), &format!("[integrations]\nfoot = true\n[integrations.app_themes.user.mine]\nenabled = true\n{template}\n"));
        let applied = |signature: &str| write(&roots.app_themes_applied(), &format!(r#"{{"entries":{{"user/mine":{{"directory":"/tmp","command":null,"environment":[],"signature":{signature}}}}}}}"#));

        // Never exported, though Foot is.
        let writes = format!("content = \"x\"\noutput_path = {output:?}\npost_hook = \"false\"");
        config(&writes);
        assert!(matches!(check(&roots), Health::Warn(_)));
        // Its file is there, but the hook after it failed.
        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger.put_file("user/mine", &output, "x").unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        applied("null");
        assert!(matches!(check(&roots), Health::Warn(_)));
        applied("\"done\"");
        assert!(check(&roots).is_ok());

        // Finished, and its command named no file.
        std::fs::remove_file(roots.app_themes_ledger()).unwrap();
        config("content = \"x\"\noutput_path_dynamic = \"true\"\npost_hook = \"true\"");
        assert!(check(&roots).is_ok());
        // Waiting for its app, it may have been skipped.
        std::fs::remove_file(roots.app_themes_applied()).unwrap();
        config(&format!("{writes}\nrequires_path = \"/nowhere/app\""));
        assert!(check(&roots).is_ok());
        // Nothing to write or run.
        config("content = \"x\"");
        assert!(check(&roots).is_ok());
    }

    /// An app that is gone took its theme along: its template is skipped, so
    /// exporting again wouldn't bring the file back.
    #[test]
    fn a_removed_app_does_not_ask_for_its_theme() {
        let (dir, roots) = sandbox();
        write(&roots.config_file(), "[integrations]\nfoot = true\n[integrations.app_themes]\nenabled = [\"official:btop\"]\n");
        write(&roots.themes().join("foot.ini"), "[colors]\n");
        let theme = dir.path().join("external/btop/mandara.theme");
        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger.put_file("official:btop/btop", &theme, "x").unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        std::fs::remove_file(&theme).unwrap();
        assert!(matches!(check(&roots), Health::Warn(_)), "only the file is gone");
        std::fs::remove_dir(theme.parent().unwrap()).unwrap();
        assert!(check(&roots).is_ok());
    }

    #[test]
    fn cache_files_handle_singular_plural_symlinks_cycles_and_ledger_combination() {
        let (dir, roots) = sandbox();
        write(&roots.config_file(), "[integrations]\nfoot = true\n");

        // An empty subdirectory, a dangling file symlink, and a directory
        // symlink cycle under themes/ do not count and never loop.
        std::fs::create_dir_all(roots.themes().join("firefox")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("missing-cache-target"),
            roots.themes().join("dangling.css"),
        )
        .unwrap();
        std::os::unix::fs::symlink(roots.themes(), roots.themes().join("loop")).unwrap();
        assert!(matches!(check(&roots), Health::Warn(_)));

        // Singular cache-only count uses singular grammar.
        let f1 = roots.themes().join("foot.ini");
        write(&f1, "[colors]\n");
        match check(&roots) {
            Health::Ok(detail) => assert!(
                detail.starts_with("1 theme file in "),
                "single cache file should use singular grammar: {detail}"
            ),
            other => panic!("expected Ok, got {other:?}"),
        }

        // Two cache files (`firefox` writes both colors.json and userChrome.css).
        write(&roots.config_file(), "[integrations]\nfirefox = true\n");
        std::fs::remove_file(&f1).unwrap();
        let ff1 = roots.themes().join("firefox/colors.json");
        let ff2 = roots.themes().join("firefox/userChrome.css");
        write(&ff1, "{}");
        assert!(
            matches!(check(&roots), Health::Warn(_)),
            "firefox requires both colors.json and userChrome.css"
        );
        write(&ff2, "/* css */");
        match check(&roots) {
            Health::Ok(detail) => assert!(
                detail.starts_with("2 theme files in "),
                "cache-only keeps folder wording: {detail}"
            ),
            other => panic!("expected Ok, got {other:?}"),
        }

        // A valid file symlink inside themes/ pointing to an external ledger
        // target is deduplicated rather than double-counted.
        write(
            &roots.config_file(),
            "[integrations]\nfirefox = true\nghostty = true\n",
        );
        let external = dir.path().join("external/ghostty/mandara");
        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger.put_file("ghostty", &external, "background = #000000\n").unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        std::os::unix::fs::symlink(&external, roots.themes().join("ghostty-link")).unwrap();
        assert_eq!(check(&roots), Health::Ok("3 app theme files exported".into()));

        // A ledger entry written inside themes/ is also deduplicated.
        let overlap = roots.themes().join("overlap.css");
        ledger.put_file("custom", &overlap, "body {}\n").unwrap();
        ledger.store(&roots.app_themes_ledger()).unwrap();
        assert_eq!(check(&roots), Health::Ok("4 app theme files exported".into()));
    }

    #[test]
    fn damaged_dangling_or_fail_closed_records_report_broken_even_when_apps_are_off() {
        let (dir, roots) = sandbox();
        // Default config has no apps enabled, yet the plugin is on: a damaged
        // ledger or applied record would block take-back and must surface Broken.
        let ledger_path = roots.app_themes_ledger();
        write(&ledger_path, "not = [toml");
        match check(&roots) {
            Health::Broken(detail) => assert!(
                detail.contains(&ledger_path.display().to_string()),
                "{detail}"
            ),
            other => panic!("expected Broken for malformed ledger, got {other:?}"),
        }

        std::fs::remove_file(&ledger_path).unwrap();
        std::os::unix::fs::symlink(dir.path().join("missing"), &ledger_path).unwrap();
        assert!(matches!(check(&roots), Health::Broken(_)));
        std::fs::remove_file(&ledger_path).unwrap();

        // Damaged custom-app-themes.json also reports Broken.
        let applied_path = roots.app_themes_applied();
        write(&applied_path, "{invalid json");
        match check(&roots) {
            Health::Broken(detail) => assert!(
                detail.contains(&applied_path.display().to_string()),
                "{detail}"
            ),
            other => panic!("expected Broken for malformed applied record, got {other:?}"),
        }
        std::fs::remove_file(&applied_path).unwrap();

        // A fail-closed pending Apply journal in app-themes.toml reports Broken
        // without rewriting the ledger on disk.
        write(&roots.config_file(), "[integrations]\ncon = true\n");
        let target = dir.path().join("external/con/mandara");
        write(&target, "changed after interruption");
        let missing_backup = dir.path().join("external/con/mandara.mandara-backup");
        let fail_closed = format!(
            "[pending]\noperation = \"Apply\"\npath = {:?}\nmoved = {:?}\n\n[pending.next]\napp = \"con\"\nhash = \"0000000000000000\"\nbackup = {:?}\n\n[pending.original]\ndevice = 0\ninode = 0\nlength = 1\nseconds = 0\nnanos = 0\n",
            target.to_string_lossy(),
            missing_backup.to_string_lossy(),
            missing_backup.to_string_lossy(),
        );
        write(&ledger_path, &fail_closed);
        match check(&roots) {
            Health::Broken(detail) => assert!(
                detail.contains(&ledger_path.display().to_string()),
                "{detail}"
            ),
            other => panic!("expected Broken for fail-closed pending journal, got {other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(&ledger_path).unwrap(),
            fail_closed,
            "check must never mutate a pending journal on disk"
        );
    }
}
