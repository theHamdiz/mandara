//! Login users from `/etc/passwd` and their avatars.

use std::path::PathBuf;
use cpui::Bitmap;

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
    match shells {
        Some(list) => list.lines().map(str::trim).any(|l| l == shell) || !list.lines().any(|l| l.trim().starts_with('/')),
        None => true,
    }
}

/// Parses passwd text into login users (uid in range, real login shell),
/// sorted by uid.
pub fn parse_passwd(passwd: &str, range: (u32, u32), shells: Option<&str>) -> Vec<User> {
    let mut users: Vec<User> = passwd
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|line| {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() < 7 {
                return None;
            }
            let uid: u32 = f[2].parse().ok()?;
            if uid < range.0 || uid > range.1 || uid == 65534 {
                return None;
            }
            if !login_shell(f[6], shells) {
                return None;
            }
            let gecos = f[4].split(',').next().unwrap_or("").trim();
            Some(User {
                name: f[0].to_string(),
                display: if gecos.is_empty() { f[0].to_string() } else { gecos.to_string() },
                uid,
                home: PathBuf::from(f[5]),
                shell: f[6].to_string(),
            })
        })
        .collect();
    users.sort_by_key(|u| u.uid);
    users.dedup_by(|a, b| a.name == b.name);
    users
}

/// Login users on this machine.
pub fn list_users() -> Vec<User> {
    let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let range = uid_range(&std::fs::read_to_string("/etc/login.defs").unwrap_or_default());
    let shells = std::fs::read_to_string("/etc/shells").ok();
    parse_passwd(&passwd, range, shells.as_deref())
}

/// Loads the same AccountsService / `.face` avatar sources as the GPUI
/// greeter, bounding both file and decoded-image size before producing a CPUI
/// RGBA bitmap.
pub fn load_avatar(user: &User, size: u32) -> Option<Bitmap> {
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    const MAX_SIDE: u32 = 4096;
    mandara_services::accounts::avatar_candidates(&user.name, &user.home).into_iter().find_map(|path| {
        let meta = std::fs::metadata(&path).ok()?;
        if !meta.is_file() || meta.len() > MAX_BYTES { return None; }
        let bytes = std::fs::read(path).ok()?;
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        reader.limits(limits);
        let image = reader.decode().ok()?;
        let side = image.width().min(image.height());
        let rgba = image.crop_imm((image.width() - side) / 2, (image.height() - side) / 2, side, side)
            .resize_exact(size, size, image::imageops::FilterType::Lanczos3).to_rgba8().into_raw();
        Bitmap::from_rgba(size, size, rgba)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "\
root:x:0:0:root:/root:/bin/bash
nobody:x:65534:65534:nobody:/:/usr/sbin/nologin
ada:x:1000:1000:Ada Lovelace,ops:/home/ada:/usr/bin/zsh
service:x:999:999:svc:/srv:/usr/sbin/nologin
";

    #[test]
    fn parses_real_login_users_only() {
        let users = parse_passwd(PASSWD, uid_range("UID_MIN 1000\nUID_MAX 60000\n"), None);
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].name, "ada");
        assert_eq!(users[0].display, "Ada Lovelace");
    }
}

