//! Opens files, folders and the Trash with the user's own apps, the way
//! [`mandara_config::open`] decides: a file with the app set for its type
//! (Studio → Applications → Defaults first), a folder and the Trash in the
//! file manager. [`show_in_folder`] selects a file in its folder, through
//! whichever file manager answers for the desktop. The app's own `Exec`
//! line is launched with the launcher's options (wrapper, terminal, systemd
//! scope); nothing goes through `xdg-open` or the desktop portal. The lookup
//! and the launch run off the UI thread, and a failure is posted as a
//! notification.

use std::path::{Path, PathBuf};

use gpui::App;
use mandara_config::open::{self, OpenEnv, OpenError, OpenPlan, OpenTarget};
use mandara_config::workflow::LaunchOptions;
use mandara_i18n::{t, tf};
use mandara_services::file_manager::ShowError;

use crate::state::config;

/// What to open.
enum Job {
    Path(PathBuf),
    Trash,
    /// The shelf, in a Files app that shows Mandara's.
    Shelf,
}

/// The Files app whose own shelf is Mandara's (`mandara_services::shelf`),
/// by its program, and that shelf's address there.
const SHELF_APP: &str = "skwir";
const SHELF_ADDRESS: &str = "shelf:";

/// Why opening failed: what (a file name, or "Trash") and why.
#[derive(Debug, PartialEq)]
struct Failure {
    what: String,
    why: String,
}

/// Opens a file with the app for its type, or a folder in the file
/// manager.
pub fn open_path(path: &Path, cx: &mut App) {
    let job = Job::Path(path.to_path_buf());
    start(cx, move |file_manager, options| run(&job, file_manager, options));
}

/// Opens the folder holding `path` with `path` selected, or just the
/// folder in the file manager when none can select it.
pub fn show_in_folder(path: &Path, cx: &mut App) {
    let path = path.to_path_buf();
    start(cx, move |file_manager, options| {
        let shown = mandara_services::runtime::block_on(mandara_services::file_manager::show_item(&path));
        match folder_to_open(&path, shown)? {
            Some(folder) => run(&Job::Path(folder.to_path_buf()), file_manager, options),
            None => Ok(()),
        }
    });
}

/// Opens the Trash in the file manager.
pub fn open_trash(cx: &mut App) {
    start(cx, |file_manager, options| run(&Job::Trash, file_manager, options));
}

/// Opens the shelf in the Files app ([`files_has_shelf`]).
pub fn open_shelf(cx: &mut App) {
    start(cx, |file_manager, options| run(&Job::Shelf, file_manager, options));
}

/// Whether folders open in a Files app that shows Mandara's shelf (it reads
/// the app lists off the UI thread).
pub fn files_has_shelf(cx: &mut App) -> gpui::Task<bool> {
    let file_manager = config(cx).read(cx).get().apps.file_manager.clone();
    cx.background_executor().spawn(async move { plan_shelf(&OpenEnv::system(crate::apps::application_dirs()), &file_manager).is_ok() })
}

fn plan_shelf(env: &OpenEnv, file_manager: &str) -> Result<OpenPlan, OpenError> {
    let plan = open::plan_path(env, Path::new("/"), file_manager, crate::apps::on_path)?;
    if plan.handler.program() != SHELF_APP {
        return Err(OpenError::NoFileManager);
    }
    Ok(OpenPlan { target: OpenTarget::Uri(SHELF_ADDRESS.into()), ..plan })
}

/// Runs `open` off the UI thread with the file manager and the launch
/// options set, and posts its failure.
fn start(cx: &mut App, open: impl FnOnce(&str, &LaunchOptions) -> Result<(), Failure> + Send + 'static) {
    let (file_manager, options) = {
        let cfg = config(cx).read(cx).get();
        (cfg.apps.file_manager.clone(), cfg.launch_options())
    };
    let task = cx.background_executor().spawn(async move { open(&file_manager, &options) });
    cx.spawn(async move |cx| {
        if let Err(failure) = task.await {
            tracing::warn!("opening {}: {}", failure.what, failure.why);
            cx.update(|cx| {
                crate::plugins::notifications::send(
                    cx,
                    mandara_services::NotificationCommand::Post { app: t("Mandara").into(), icon: "folder".into(), summary: tf("Can't open {file}", &[("file", &failure.what)]), body: failure.why },
                );
            });
        }
    })
    .detach();
}

/// Opens `path` as [`open_path`] does, on this thread, and says why it
/// didn't.
pub(crate) fn open_now(path: &Path, file_manager: &str, options: &LaunchOptions) -> Result<(), String> {
    run(&Job::Path(path.to_path_buf()), file_manager, options).map_err(|failure| tf("Can't open {file}", &[("file", &failure.what)]) + ": " + &failure.why)
}

/// Decides and launches (blocking: it reads the MIME and app lists).
fn run(job: &Job, file_manager: &str, options: &LaunchOptions) -> Result<(), Failure> {
    let env = OpenEnv::system(crate::apps::application_dirs());
    let (what, plan) = match job {
        Job::Path(path) => (name_of(path), open::plan_path(&env, path, file_manager, crate::apps::on_path)),
        Job::Trash => (t("Trash").to_string(), open::plan_trash(&env, file_manager, crate::apps::on_path, &open::trash_files_dir())),
        Job::Shelf => (t("Files").to_string(), plan_shelf(&env, file_manager)),
    };
    let fail = |why: String| Failure { what: what.clone(), why };
    let file = match job {
        Job::Path(path) => Some(path.as_path()),
        Job::Trash | Job::Shelf => None,
    };
    let plan = plan.map_err(|e| fail(reason(&e, file)))?;
    if let (Job::Trash, OpenTarget::Path(files)) = (job, &plan.target) {
        open::ensure_trash_files(files).map_err(|e| fail(tf("{path}: {error}", &[("path", &files.display()), ("error", &e)])))?;
    }
    crate::apps::launch_with(&app_for(&plan), None, options).map_err(fail)
}

/// The folder left to open once a file manager was asked to show `path`:
/// none when it did, the one holding `path` (`/` for itself) when nothing
/// was shown. One that has not answered may still show it, so that is
/// reported instead of opening a second window.
fn folder_to_open(path: &Path, shown: Result<(), ShowError>) -> Result<Option<&Path>, Failure> {
    match shown {
        Ok(()) => Ok(None),
        Err(ShowError::Refused(why)) => {
            tracing::debug!("no file manager shows files ({why}): opening the folder");
            Ok(Some(path.parent().unwrap_or(path)))
        }
        Err(ShowError::NoAnswer) => Err(Failure { what: name_of(path), why: t("timed out").to_string() }),
    }
}

/// What a failure calls `path`: its name.
fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The app `plan` launches, its `Exec` line filled with the target.
fn app_for(plan: &OpenPlan) -> crate::apps::App {
    let h = &plan.handler;
    let exec = match &plan.target {
        OpenTarget::Path(path) => crate::plugins::dock::model::exec_with_files(&h.exec, std::slice::from_ref(path)),
        OpenTarget::Uri(uri) => crate::plugins::dock::model::exec_with_uri(&h.exec, uri),
    };
    let id = if h.id.is_empty() { h.program() } else { h.stem() };
    crate::apps::App { id: id.to_string(), name: h.name.clone(), exec, terminal: h.terminal, ..Default::default() }
}

/// What the notification says when nothing can open it: the kind of file
/// by its extension (`.xlsx`), else its MIME type.
fn reason(e: &OpenError, file: Option<&Path>) -> String {
    match e {
        OpenError::NoApp { mime } => {
            let ext = file.and_then(Path::extension).map(|x| format!(".{}", x.to_string_lossy()));
            tf("No app opens {type} files — choose one in Studio → Applications → Defaults", &[("type", &ext.as_deref().unwrap_or(mime.as_str()))])
        }
        OpenError::NoFileManager => t("No file manager found — choose one in Studio → Applications").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_config::open::Handler;

    fn plan(id: &str, exec: &str, target: OpenTarget) -> OpenPlan {
        OpenPlan { handler: Handler { id: id.into(), name: "App".into(), exec: exec.into(), terminal: false }, target }
    }

    #[test]
    fn the_app_gets_its_own_exec_line_with_the_target() {
        let options = LaunchOptions::default();
        let argv = |p: &OpenPlan| {
            let app = app_for(p);
            crate::apps::launch_argv(&app.exec, app.terminal, &options)
        };
        let file = PathBuf::from("/home/u/Downloads/My notes.txt");
        let text = plan("org.gnome.TextEditor.desktop", "gnome-text-editor %U", OpenTarget::Path(file.clone()));
        assert_eq!(argv(&text), ["gnome-text-editor", "file:///home/u/Downloads/My%20notes.txt"]);
        assert_eq!(app_for(&text).id, "org.gnome.TextEditor");
        assert_eq!(argv(&plan("imv.desktop", "imv %F", OpenTarget::Path(file.clone()))), ["imv", "/home/u/Downloads/My notes.txt"]);
        assert_eq!(argv(&plan("dolphin.desktop", "dolphin %u", OpenTarget::Uri("trash:/".into()))), ["dolphin", "trash:/"]);
        assert_eq!(argv(&plan("nautilus.desktop", "nautilus --new-window %U", OpenTarget::Uri("trash:///".into()))), ["nautilus", "--new-window", "trash:///"]);
        let folder = PathBuf::from("/home/u/.local/share/Trash/files");
        assert_eq!(argv(&plan("com.system76.CosmicFiles.desktop", "cosmic-files %U", OpenTarget::Path(folder))), ["cosmic-files", "file:///home/u/.local/share/Trash/files"]);
        // A command from Studio → Applications → Preferred apps.
        let command = plan("", "yazi --cwd", OpenTarget::Path(file));
        assert_eq!(argv(&command), ["yazi", "--cwd", "/home/u/Downloads/My notes.txt"]);
        assert_eq!(app_for(&command).id, "yazi");
        // Terminal apps run in the terminal.
        let mut tui = plan("yazi.desktop", "yazi %u", OpenTarget::Path(PathBuf::from("/tmp")));
        tui.handler.terminal = true;
        let options = LaunchOptions { terminal: "foot".into(), ..LaunchOptions::default() };
        let app = app_for(&tui);
        assert_eq!(crate::apps::launch_argv(&app.exec, app.terminal, &options), ["foot", "-e", "yazi", "file:///tmp"]);
    }

    #[test]
    fn the_shelf_opens_only_in_a_files_app_that_shows_it() {
        let dir = tempfile::tempdir().unwrap();
        let env = OpenEnv { mimeapps: vec![], app_dirs: vec![dir.path().to_path_buf()], mime_dirs: vec![] };
        for (id, exec) in [("org.skwir.skwir.desktop", "/usr/bin/skwir %f"), ("nautilus.desktop", "nautilus --new-window %U")] {
            let entry = format!("[Desktop Entry]\nType=Application\nName=Files\nExec={exec}\nMimeType=inode/directory;\n");
            std::fs::write(dir.path().join(id), entry).unwrap();
        }
        let shelf = plan_shelf(&env, "org.skwir.skwir").unwrap();
        let app = app_for(&shelf);
        assert_eq!(crate::apps::launch_argv(&app.exec, app.terminal, &LaunchOptions::default()), ["/usr/bin/skwir", "shelf:"]);
        assert!(plan_shelf(&env, "nautilus").is_err());
    }

    #[test]
    fn the_folder_is_opened_only_when_nothing_was_shown() {
        let file = Path::new("/home/u/Downloads/My notes.txt");
        let refused = || Err(ShowError::Refused("no such service".into()));
        assert_eq!(folder_to_open(file, Ok(())), Ok(None));
        assert_eq!(folder_to_open(file, refused()), Ok(Some(Path::new("/home/u/Downloads"))));
        assert_eq!(folder_to_open(Path::new("/"), refused()), Ok(Some(Path::new("/"))));
        // It may still show the file: a second window is not opened.
        let late = folder_to_open(file, Err(ShowError::NoAnswer)).unwrap_err();
        assert_eq!(late.what, "My notes.txt");
    }

    #[test]
    fn failures_say_what_to_do() {
        let no_app = OpenError::NoApp { mime: "application/vnd.ms-excel".into() };
        assert!(reason(&no_app, Some(Path::new("/d/Budget.xlsx"))).starts_with("No app opens .xlsx files"));
        assert!(reason(&no_app, Some(Path::new("/d/LICENSE"))).contains("application/vnd.ms-excel"));
        assert!(reason(&OpenError::NoFileManager, None).contains("Studio"));
    }
}
