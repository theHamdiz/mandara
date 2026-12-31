// AI agents: follow the rules for plugin code in docs/performance.md.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const PATIENCE: Duration = Duration::from_secs(20);

/// Files on a drive that answers when it is told to.
struct Drive {
    begun: Arc<AtomicUsize>,
    /// Dropped, it answers.
    hangs: Option<async_channel::Sender<()>>,
    waits: async_channel::Receiver<()>,
}

impl Drive {
    fn new() -> Self {
        let (hangs, waits) = async_channel::bounded(1);
        Self { begun: Arc::default(), hangs: Some(hangs), waits }
    }

    /// Finds a file's name; one named `far…` waits for the drive.
    fn look(&self) -> impl Fn(&Path) -> String + Send + Sync + 'static {
        let (begun, waits) = (self.begun.clone(), self.waits.clone());
        move |path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name.starts_with("far") {
                begun.fetch_add(1, Ordering::AcqRel);
                let _ = waits.recv_blocking();
            }
            name
        }
    }
}

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|name| Path::new("/tmp").join(name)).collect()
}

fn some(names: &[Option<&str>]) -> Vec<Option<String>> {
    names.iter().map(|name| name.map(str::to_string)).collect()
}

fn reach(file: u64, call: u64) -> Reach {
    Reach::new(Patience { file: Duration::from_millis(file), call: Duration::from_millis(call) })
}

/// Waits for the threads given up on.
async fn ended(reach: &Reach) {
    let asked = Instant::now();
    while reach.held.iter().any(|held| !held.ended.is_closed()) {
        assert!(asked.elapsed() < PATIENCE, "they end");
        runtime::sleep(Duration::from_millis(5)).await;
    }
}

/// A file that hangs is given up, and those after it on other drives are
/// looked at all the same.
#[test]
fn a_file_that_hangs_holds_back_no_other() {
    let drive = Drive::new();
    let mut way = Way::new(At::default(), Vec::new()).unwrap();
    // `/proc` is always another mount than `/tmp`.
    way.mounts.insert("/tmp".into());
    assert!(way.reaches(Path::new("/tmp/far")) && way.reaches(Path::new("/proc/version")));
    assert_eq!(mount(&way.at), Path::new("/proc"));

    let mut reach = reach(300, 60_000);
    let mut files = paths(&["near", "far1"]);
    files.push("/proc/version".into());
    runtime::block_on(async {
        let found = reach.look(files.clone(), drive.look()).await;
        assert_eq!(found, some(&[Some("near"), None, Some("version")]));
        // While it hangs, nothing more on it is begun, nor waited for.
        files.extend((0..100).map(|n| PathBuf::from(format!("/tmp/far{n}"))));
        let found = reach.look(files.clone(), drive.look()).await;
        assert_eq!(found.iter().flatten().collect::<Vec<_>>(), ["version"]);
        assert_eq!(drive.begun.load(Ordering::Acquire), 1);
    });
}

/// What takes longer than a call may is answered in time, and once the drives
/// answer they are looked at again.
#[test]
fn a_call_ends_in_time_and_the_drive_is_asked_again_once_it_answers() {
    let mut drive = Drive::new();
    let mut hung = reach(60_000, 100);
    runtime::block_on(async {
        let asked = Instant::now();
        for _ in 0..MOST_HELD + 3 {
            assert_eq!(hung.look(paths(&["far", "near"]), drive.look()).await, some(&[None, None]));
        }
        assert!(asked.elapsed() < PATIENCE);
        assert_eq!(drive.begun.load(Ordering::Acquire), 1, "a file that may still answer isn't asked for twice");
        drive.hangs = None;
        ended(&hung).await;
        hung.patience.call = PATIENCE;
        assert_eq!(hung.look(paths(&["far", "near"]), drive.look()).await, some(&[Some("far"), Some("near")]));
        assert!(hung.held.is_empty());
        ended(&hung).await;
    });
}

/// A drive whose file is begun when a call has little time left holds one
/// thread, however often it is asked for, and other drives go on answering.
#[test]
fn a_drive_begun_late_holds_one_thread() {
    let drive = Drive::new();
    let mut reach = reach(300, 100);
    let files = vec![PathBuf::from("/proc/far"), PathBuf::from("/tmp/near")];
    runtime::block_on(async {
        assert_eq!(reach.look(files.clone(), drive.look()).await, some(&[None, None]));
        let asked = Instant::now();
        while reach.look(files.clone(), drive.look()).await != some(&[None, Some("near")]) {
            assert!(asked.elapsed() < PATIENCE, "the other drive answers");
        }
        for _ in 0..MOST_HELD + 3 {
            reach.look(files.clone(), drive.look()).await;
        }
        assert_eq!(drive.begun.load(Ordering::Acquire), 1);
    });
}

/// The way to a file goes through links; a drive that hangs is known behind
/// them, and what isn't there is no drive's.
#[test]
fn a_hung_mount_is_known_behind_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for folder in ["mount/deep", "home"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    std::os::unix::fs::symlink(root.join("mount"), root.join("home/link")).unwrap();
    std::os::unix::fs::symlink("../home/link/deep", root.join("home/far")).unwrap();
    std::os::unix::fs::symlink("round", root.join("home/round")).unwrap();
    let mut way = Way::new(At::default(), Vec::new()).unwrap();
    way.mounts.insert(root.join("mount"));
    let on = |way: &mut Way, path: &str| {
        way.last = None;
        assert!(way.reaches(&root.join(path)));
        mount(&way.at) == root.join("mount")
    };
    for (path, there) in [("home/a", false), ("home/link/a", true), ("home/far", true), ("home/link/../a", false), ("mount", true), ("home/round", false), ("gone/a", false), ("home/link/..", true)] {
        assert_eq!(on(&mut way, path), there, "{path}");
    }
    way.hung.push(root.join("mount"));
    way.last = None;
    for (path, reached) in [("home/a", true), ("home/far", false), ("home/b", true), ("home/link/a", false), ("home/link/b", false), ("mount/deep/..", false)] {
        assert_eq!(way.reaches(&root.join(path)), reached, "{path}");
    }
}
