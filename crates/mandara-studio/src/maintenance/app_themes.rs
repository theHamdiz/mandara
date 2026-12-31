//! Diagnose exported app themes without mutating the ownership ledger.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use mandara_i18n::{t, tn};
use mandara_theme::templates::Ledger;

use super::{Health, Roots, config_in};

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
    // `kvantum.link` is a symlink pointing at the exported Kvantum theme
    // directory; require both a symlink and a live target directory so
    // dangling links and regular-file replacements do not satisfy the check.
    if let Some(kvantum) = &ledger.kvantum
        && std::fs::symlink_metadata(&kvantum.link).is_ok_and(|m| m.file_type().is_symlink())
        && kvantum.link.is_dir()
    {
        out.insert(kvantum.link.clone());
    }
    out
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
    // Hook-only user templates write no files to cache/ or app-themes.toml and
    // record themselves only in custom-app-themes.json. Exclude owners already
    // present in the file/block ledger so deleting a file-writing template's
    // output still triggers a warning.
    let applied_hook_only = applied_owners
        .iter()
        .filter(|owner| !ledger.has(owner))
        .count();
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
        for config in [
            "[integrations]\ncon = true\n",
            "[integrations.app_themes]\nenabled = [\"official:btop\"]\n",
        ] {
            let (dir, roots) = sandbox();
            write(&roots.config_file(), config);
            assert!(
                matches!(check(&roots), Health::Warn(_)),
                "enabled integration with no files warns"
            );

            let exported = dir.path().join("external/con/themes/mandara");
            let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
            ledger.put_file("con", &exported, "background = #111111\n").unwrap();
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
    fn hook_only_user_templates_clear_warning_without_masking_deleted_file_templates() {
        let (_dir, roots) = sandbox();
        write(
            &roots.config_file(),
            "[integrations.app_themes.user.my-hook]\nenabled = true\npost_hook = \"true\"\n",
        );
        assert!(matches!(check(&roots), Health::Warn(_)));

        // Recorded in custom-app-themes.json with no file ledger entries.
        write(
            &roots.app_themes_applied(),
            r#"{"entries":{"user/my-hook":{"directory":"/tmp","command":null,"environment":[]}}}"#,
        );
        assert_eq!(
            check(&roots),
            Health::Ok("1 app theme template applied".into())
        );

        // A file-writing template present in both custom-app-themes.json and
        // app-themes.toml must still warn when its exported file is deleted.
        let (dir2, roots2) = sandbox();
        write(
            &roots2.config_file(),
            "[integrations.app_themes]\nenabled = [\"official:btop\"]\n",
        );
        let exported = dir2.path().join("external/btop/mandara.theme");
        let mut ledger = Ledger::read(&roots2.app_themes_ledger()).unwrap();
        ledger.put_file("official:btop", &exported, "theme").unwrap();
        ledger.store(&roots2.app_themes_ledger()).unwrap();
        write(
            &roots2.app_themes_applied(),
            r#"{"entries":{"official:btop":{"directory":"/tmp","command":null,"environment":[]}}}"#,
        );
        assert_eq!(check(&roots2), Health::Ok("1 app theme file exported".into()));
        std::fs::remove_file(&exported).unwrap();
        assert!(
            matches!(check(&roots2), Health::Warn(_)),
            "deleting a file-writing template output must warn even while custom-app-themes.json keeps its undo record"
        );
    }

    #[test]
    fn shared_and_legacy_block_entries_deduplicate_and_require_files_on_disk() {
        let (dir, roots) = sandbox();
        write(&roots.config_file(), "[integrations]\ngtk4 = true\n");
        let css = dir.path().join("external/gtk-4.0/gtk.css");
        let legacy = dir.path().join("external/fuzzel/fuzzel.ini");
        write(&legacy, "[main]\n");

        let mut ledger = Ledger::read(&roots.app_themes_ledger()).unwrap();
        ledger
            .put_block("one", &css, &["@import 'one.css';"], Placement::AfterImports)
            .unwrap();
        ledger
            .put_block("two", &css, &["@import 'two.css';"], Placement::AfterImports)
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
            "\n[blocks.{:?}]\napp = \"fuzzel\"\nlines = [\"include=mandara.ini\"]\n",
            legacy.to_string_lossy()
        ));
        std::fs::write(roots.app_themes_ledger(), raw).unwrap();
        assert_eq!(check(&roots), Health::Ok("2 app theme files exported".into()));

        std::fs::remove_file(&css).unwrap();
        std::fs::remove_file(&legacy).unwrap();
        assert!(matches!(check(&roots), Health::Warn(_)));
    }

    #[test]
    fn kvantum_symlink_counts_only_while_target_dir_exists() {
        let (dir, roots) = sandbox();
        write(
            &roots.config_file(),
            "[integrations]\nkvantum = true\nkvantum_apply = true\n",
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
        assert_eq!(check(&roots), Health::Ok("1 app theme file exported".into()));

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

    #[test]
    fn cache_files_handle_singular_plural_symlinks_cycles_and_ledger_combination() {
        let (dir, roots) = sandbox();
        write(&roots.config_file(), "[integrations]\nfirefox = true\n");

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
        let f1 = roots.themes().join("firefox/colors.json");
        write(&f1, "{}");
        match check(&roots) {
            Health::Ok(detail) => assert!(
                detail.starts_with("1 theme file in "),
                "single cache file should use singular grammar: {detail}"
            ),
            other => panic!("expected Ok, got {other:?}"),
        }

        let f2 = roots.themes().join("kvantum/Mandara/Mandara.svg");
        write(&f2, "<svg/>");
        match check(&roots) {
            Health::Ok(detail) => assert!(
                detail.starts_with("2 theme files in "),
                "cache-only keeps folder wording: {detail}"
            ),
            other => panic!("expected Ok, got {other:?}"),
        }

        // A valid file symlink inside themes/ pointing to an external ledger
        // target is deduplicated rather than double-counted.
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
