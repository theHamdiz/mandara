//! Login users from NSS (`/etc/passwd`, systemd-homed, ...) and their avatars.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::RenderImage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    /// GECOS full name, or the login name.
    pub display: String,
    pub uid: u32,
    pub home: PathBuf,
    pub shell: String,
}

impl User {
    /// One or two initials for the monogram avatar.
    pub fn initials(&self) -> String {
        let words: Vec<&str> = self.display.split_whitespace().collect();
        let mut out: String = match words.as_slice() {
            [] => String::new(),
            [one] => one.chars().take(1).collect(),
            [first, .., last] => first.chars().take(1).chain(last.chars().take(1)).collect(),
        };
        if out.is_empty() {
            out = self.name.chars().take(1).collect();
        }
        out.to_uppercase()
    }
}

/// `UID_MIN` / `UID_MAX` from `/etc/login.defs` (defaults 1000 / 60000).
pub fn uid_range(login_defs: &str) -> (u32, u32) {
    let mut range = (1000, 60000);
    for line in login_defs.lines() {
        let mut it = line.split_whitespace();
        match (it.next(), it.next().and_then(|v| v.parse().ok())) {
            (Some("UID_MIN"), Some(v)) => range.0 = v,
            (Some("UID_MAX"), Some(v)) => range.1 = v,
            _ => {}
        }
    }
    range
}

/// Whether `shell` is the stand-in systemd-homed reports (with `/` as home)
/// for a user whose home is not active yet, as on the first login after boot.
fn homed_fallback(shell: &str) -> bool {
    shell.trim().rsplit('/').next() == Some("systemd-home-fallback-shell")
}

/// Whether `shell` lets the user log in.
fn login_shell(shell: &str, shells: Option<&str>) -> bool {
    let shell = shell.trim();
    if shell.is_empty() {
        // An empty shell field means /bin/sh.
        return true;
    }
    let base = shell.rsplit('/').next().unwrap_or(shell);
    if matches!(base, "nologin" | "false" | "true" | "sync" | "halt" | "shutdown") {
        return false;
    }
    // It activates the home and runs the real shell, but is not in /etc/shells.
    if homed_fallback(shell) {
        return true;
    }
    match shells {
        Some(list) => list.lines().map(str::trim).any(|l| l == shell) || !list.lines().any(|l| l.trim().starts_with('/')),
        None => true,
    }
}

/// systemd-homed's uids: regular users above `login.defs`' `UID_MAX`.
const HOMED_UIDS: std::ops::RangeInclusive<u32> = 60001..=60513;

/// A login user from passwd fields: a regular uid (in `range` or
/// systemd-homed's) with a real login shell.
fn login_user(name: &str, uid: u32, gecos: &str, home: &str, shell: &str, range: (u32, u32), shells: Option<&str>) -> Option<User> {
    let regular = (range.0..=range.1).contains(&uid) || HOMED_UIDS.contains(&uid);
    if !regular || uid == 65534 || !login_shell(shell, shells) {
        return None;
    }
    let gecos = gecos.split(',').next().unwrap_or("").trim();
    Some(User {
        name: name.to_string(),
        display: if gecos.is_empty() { name.to_string() } else { gecos.to_string() },
        uid,
        home: PathBuf::from(home),
        shell: shell.to_string(),
    })
}

/// Sorted by uid, one entry per name (NSS lists a name once per source).
fn sorted(mut users: Vec<User>) -> Vec<User> {
    users.sort_by_key(|u| u.uid);
    users.dedup_by(|a, b| a.name == b.name);
    users
}

/// Parses passwd text into login users (regular uid, real login shell),
/// sorted by uid.
pub fn parse_passwd(passwd: &str, range: (u32, u32), shells: Option<&str>) -> Vec<User> {
    sorted(
        passwd
            .lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .filter_map(|line| {
                let f: Vec<&str> = line.split(':').collect();
                if f.len() < 7 {
                    return None;
                }
                login_user(f[0], f[2].parse().ok()?, f[4], f[5], f[6], range, shells)
            })
            .collect(),
    )
}

/// Copies a passwd entry's string field.
///
/// # Safety
/// `field` is null or a NUL-terminated string that outlives the call.
unsafe fn passwd_field(field: *const libc::c_char) -> String {
    if field.is_null() {
        return String::new();
    }
    // SAFETY: non-null, and NUL-terminated per the caller's contract.
    unsafe { std::ffi::CStr::from_ptr(field) }.to_string_lossy().into_owned()
}

/// [`login_user`] for an NSS passwd entry.
fn entry_user(pw: &libc::passwd, range: (u32, u32), shells: Option<&str>) -> Option<User> {
    // SAFETY: NSS fills an entry's fields with null or NUL-terminated
    // strings, valid until the next passwd call on this thread.
    let (name, gecos, home, shell) = unsafe { (passwd_field(pw.pw_name), passwd_field(pw.pw_gecos), passwd_field(pw.pw_dir), passwd_field(pw.pw_shell)) };
    login_user(&name, pw.pw_uid, &gecos, &home, &shell, range, shells)
}

/// Login users on this machine, through NSS: `/etc/passwd` and whatever
/// else nsswitch.conf lists (systemd-homed users exist only there).
pub fn list_users() -> Vec<User> {
    let range = uid_range(&std::fs::read_to_string("/etc/login.defs").unwrap_or_default());
    let shells = std::fs::read_to_string("/etc/shells").ok();
    let mut users: Vec<User> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // SAFETY: setpwent/getpwent/endpwent walk NSS's process-wide passwd
    // cursor, which only this call uses; each entry is copied before the
    // next getpwent overwrites its storage.
    unsafe {
        libc::setpwent();
        while let Some(pw) = libc::getpwent().as_ref() {
            if pw.pw_name.is_null() {
                continue;
            }
            // The first source in nsswitch.conf owns a name, as getpwnam
            // resolves it: record it before filtering, so a later entry with
            // the same name never stands in for an ineligible first one.
            if !seen.insert(std::ffi::CStr::from_ptr(pw.pw_name).to_bytes().to_vec()) {
                continue;
            }
            users.extend(entry_user(pw, range, shells.as_deref()));
        }
        libc::endpwent();
    }
    sorted(users)
}

/// `name`'s passwd entry through NSS, whether or not the user list has it
/// (it may still be loading, or the name was typed). `None` when there is
/// no such user or the account can't log in. Blocks on NSS: call it off the
/// UI thread.
pub fn user_named(name: &str) -> Option<User> {
    /// The largest buffer tried for one entry.
    const MAX_BUF: usize = 1 << 20;
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0 as libc::c_char; 1024];
    loop {
        // SAFETY: an all-zero `passwd` is valid (null pointers, zero ids).
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found = std::ptr::null_mut();
        // SAFETY: every pointer is valid for the call and `buf.len()` is its
        // size; getpwnam_r writes the strings into `buf` only.
        let rc = unsafe { libc::getpwnam_r(c_name.as_ptr(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut found) };
        if rc == libc::ERANGE && buf.len() < MAX_BUF {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() {
            return None;
        }
        return entry_user(&pw, (pw.pw_uid, pw.pw_uid), None);
    }
}

/// The current user (demo mode), from the passwd entry of our uid.
pub fn current_user() -> Option<User> {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    // SAFETY: getpwuid returns null or an entry in static storage, copied
    // by `entry_user` before any other passwd call.
    unsafe { libc::getpwuid(uid).as_ref() }.and_then(|pw| entry_user(pw, (uid, uid), None)).or_else(|| {
        let name = std::env::var("USER").ok()?;
        Some(User { display: name.clone(), name, uid, home: dirs::home_dir().unwrap_or_default(), shell: String::new() })
    })
}

/// Avatar candidates: AccountsService's `IconFile` (what Studio → Users
/// sets), its icon directory (world-readable on most systems, so it works
/// for the greeter user), then `~/.face`. An inactive systemd-homed user's
/// home is the stand-in `/`, so only AccountsService's pictures count.
pub fn avatar_paths(user: &User) -> Vec<PathBuf> {
    let mut paths = mandara_services::accounts::avatar_candidates(&user.name, &user.home);
    if homed_fallback(&user.shell) {
        let (face, face_icon) = (user.home.join(".face"), user.home.join(".face.icon"));
        paths.retain(|p| *p != face && *p != face_icon);
    }
    paths
}

/// The largest avatar file read. A user chooses what `~/.face` is, and the
/// login screen (a different user) reads it, so it is bounded: pictures this
/// large are not avatars.
const MAX_AVATAR_BYTES: u64 = 8 * 1024 * 1024;
/// The widest and tallest avatar picture decoded (pixels), so a small file
/// can't expand into an enormous image.
const MAX_AVATAR_SIDE: u32 = 4096;
/// The most memory one avatar decode may allocate: a full
/// [`MAX_AVATAR_SIDE`] square of 4-byte pixels, doubled for the decoder's
/// working copies.
const MAX_AVATAR_DECODE_BYTES: u64 = 2 * 4 * (MAX_AVATAR_SIDE as u64) * (MAX_AVATAR_SIDE as u64);

/// Loads, center-crops and downsizes the first readable avatar into a
/// square BGRA image of `size` pixels. Reads and decodes, which can take a
/// while on a large picture: call it off the UI thread.
pub fn load_avatar(user: &User, size: u32) -> Option<Arc<RenderImage>> {
    avatar_paths(user).into_iter().find_map(|p| decode_avatar(&p, size))
}

/// The bytes of the avatar file at `path`: a regular file of at most
/// [`MAX_AVATAR_BYTES`]. Opened without waiting (a FIFO named `~/.face`
/// would block the open forever) and checked after opening, so a link to
/// `/dev/zero` or a device is refused without being read.
fn read_avatar(path: &Path) -> Option<Vec<u8>> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_AVATAR_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    // One byte more than allowed: a file that grew after the check is refused.
    file.take(MAX_AVATAR_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= MAX_AVATAR_BYTES).then_some(bytes)
}

/// Decodes `bytes` within the avatar limits, crops it to a centred square
/// and resizes it to `size` pixels (BGRA).
fn decode_avatar_bytes(bytes: &[u8], size: u32) -> Option<Arc<RenderImage>> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_AVATAR_SIDE);
    limits.max_image_height = Some(MAX_AVATAR_SIDE);
    limits.max_alloc = Some(MAX_AVATAR_DECODE_BYTES);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let side = img.width().min(img.height());
    let cropped = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
    let mut rgba = cropped.resize_exact(size, size, image::imageops::FilterType::Lanczos3).to_rgba8();
    for px in rgba.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(rgba)])))
}

fn decode_avatar(path: &Path, size: u32) -> Option<Arc<RenderImage>> {
    decode_avatar_bytes(&read_avatar(path)?, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "\
root:x:0:0:root:/root:/bin/bash
bin:x:1:1::/:/usr/bin/nologin
greeter:x:964:964:greetd greeter user:/var/lib/greetd:/bin/bash
layla:x:1000:1000:Layla Nour,,,:/home/layla:/usr/bin/fish
guest:x:1001:1001::/home/guest:/bin/bash
svc:x:1002:1002:Service:/srv:/usr/sbin/nologin
locked:x:1003:1003::/home/locked:/bin/false
nobody:x:65534:65534:Nobody:/:/usr/bin/nologin
# comment:x:1004:1004::/:/bin/bash
broken line
";

    #[test]
    fn lists_real_login_users_only() {
        let users = parse_passwd(PASSWD, (1000, 60000), None);
        let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, vec!["layla", "guest"]);
        assert_eq!(users[0].display, "Layla Nour");
        assert_eq!(users[1].display, "guest");
        assert_eq!(users[0].home, PathBuf::from("/home/layla"));
    }

    #[test]
    fn respects_etc_shells_and_login_defs() {
        let shells = "# /etc/shells\n/bin/bash\n/usr/bin/bash\n";
        let users = parse_passwd(PASSWD, (1000, 60000), Some(shells));
        assert_eq!(users.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), vec!["guest"]);
        assert_eq!(uid_range("# defs\nUID_MIN\t\t\t 500\nUID_MAX 2000\n"), (500, 2000));
        assert_eq!(uid_range(""), (1000, 60000));
    }

    #[test]
    fn lists_systemd_homed_users_above_uid_max() {
        let passwd = "layla:x:60455:60455:Layla Nour:/home/layla:/usr/bin/fish\n\
                      ntpd-rs:x:63961:63961:Dynamic User:/:/usr/bin/nologin\n\
                      past:x:60514:60514::/home/past:/bin/bash\n";
        let users = parse_passwd(passwd, (1000, 60000), None);
        assert_eq!(users.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), vec!["layla"]);
        assert_eq!(users[0].display, "Layla Nour");
    }

    #[test]
    fn lists_inactive_systemd_homed_users() {
        // What NSS reports for a homed user before their home is activated.
        let passwd = "layla:x:60455:60455:Layla Nour:/:/usr/bin/systemd-home-fallback-shell\n";
        let users = parse_passwd(passwd, (1000, 60000), Some("/bin/bash\n/usr/bin/fish\n"));
        assert_eq!(users.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), vec!["layla"]);
        // `/` is the stand-in home: `/.face` is nobody's avatar.
        let paths = avatar_paths(&users[0]);
        assert!(!paths.is_empty(), "AccountsService's pictures stay");
        assert!(!paths.iter().any(|p| p == Path::new("/.face") || p == Path::new("/.face.icon")), "{paths:?}");
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgba8(width, height).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn an_ordinary_avatar_is_decoded_and_squared() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(".face");
        std::fs::write(&file, png(300, 200)).unwrap();
        let img = decode_avatar(&file, 64).expect("a normal picture loads");
        assert_eq!(img.size(0), gpui::size(gpui::DevicePixels(64), gpui::DevicePixels(64)));
    }

    #[test]
    fn avatars_that_are_not_small_regular_pictures_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        // Too many pixels for a tiny file (a decompression bomb's shape).
        let wide = dir.path().join("wide.png");
        std::fs::write(&wide, png(MAX_AVATAR_SIDE + 1, 1)).unwrap();
        assert!(decode_avatar(&wide, 64).is_none(), "wider than the limit");
        // Too large a file.
        let big = dir.path().join("big");
        let file = std::fs::File::create(&big).unwrap();
        file.set_len(MAX_AVATAR_BYTES + 1).unwrap();
        assert!(read_avatar(&big).is_none(), "over the size cap");
        // Not a picture, a device, a FIFO (opening it must not block).
        let text = dir.path().join("text");
        std::fs::write(&text, "not an image").unwrap();
        assert!(decode_avatar(&text, 64).is_none());
        assert!(read_avatar(Path::new("/dev/zero")).is_none(), "a device");
        let fifo = dir.path().join("fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: `c` is a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        assert!(read_avatar(&fifo).is_none(), "a FIFO");
        // A link to a regular file is how `~/.face` usually points at a picture.
        let target = dir.path().join("pic.png");
        std::fs::write(&target, png(8, 8)).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(decode_avatar(&link, 16).is_some());
        std::os::unix::fs::symlink("/dev/zero", dir.path().join("zero")).unwrap();
        assert!(read_avatar(&dir.path().join("zero")).is_none(), "a link to a device");
    }

    #[test]
    fn initials() {
        let u = |display: &str| User { name: "x".into(), display: display.into(), uid: 1000, home: PathBuf::new(), shell: String::new() };
        assert_eq!(u("Layla Nour").initials(), "LN");
        assert_eq!(u("layla").initials(), "L");
        assert_eq!(u("Ada King Lovelace").initials(), "AL");
        assert_eq!(u("").initials(), "X");
        assert_eq!(u("ليلى نور").initials(), "لن");
    }

    #[test]
    fn user_named_looks_up_unlisted_accounts() {
        assert!(user_named("no-such-user-mandara").is_none());
        assert!(user_named("bad\0name").is_none());
        let me = current_user().expect("the test runs as a user");
        if !me.shell.is_empty() {
            assert_eq!(user_named(&me.name).map(|u| (u.uid, u.shell)), Some((me.uid, me.shell)));
        }
    }
}
