//! Launched apps as their own systemd user scopes: after spawning, the
//! process is moved into `app-mandara-<app>-<pid>.scope` with
//! `org.freedesktop.systemd1.Manager.StartTransientUnit` (what GNOME and
//! KDE do), so its resources are tracked per app and a shell restart never
//! takes it down.

use zbus::zvariant::Value;

const DEST: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
/// Longest app part of a unit name (unit names are capped at 255 bytes).
const MAX_APP_PART: usize = 64;

/// `app-mandara-<escaped app>-<pid>.scope`: only `[A-Za-z0-9:_.-]` survive,
/// everything else becomes `_` (systemd's unit-name alphabet; `\x` escapes
/// are legal but unreadable in `systemctl` listings).
pub fn scope_name(app: &str, pid: u32) -> String {
    let mut part: String = app.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.') { c } else { '_' }).collect();
    part.truncate(MAX_APP_PART);
    if part.is_empty() {
        part.push_str("app");
    }
    format!("app-mandara-{part}-{pid}.scope")
}

async fn start(app: &str, pid: u32, description: &str) -> zbus::Result<()> {
    let conn = crate::runtime::session().await?;
    let m = crate::actor::proxy(&conn, DEST, PATH, MANAGER).await?;
    let props: Vec<(&str, Value<'_>)> = vec![("PIDs", Value::from(vec![pid])), ("Description", Value::from(description)), ("CollectMode", Value::from("inactive-or-failed"))];
    let aux: Vec<(&str, Vec<(&str, Value<'_>)>)> = Vec::new();
    let _job: zbus::zvariant::OwnedObjectPath = m.call("StartTransientUnit", &(scope_name(app, pid), "fail", props, aux)).await?;
    Ok(())
}

/// The scope shared by apps launched while **Own systemd scope per app** is
/// off. It lives under the user manager's `app.slice`, outside any service
/// that runs Mandara, so stopping that service leaves the apps running.
pub const SHARED_SCOPE: &str = "app-mandara-launched.scope";

/// `cgroup.procs` of [`SHARED_SCOPE`].
#[cfg(target_os = "linux")]
pub fn shared_scope_procs() -> String {
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    format!("/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{SHARED_SCOPE}/cgroup.procs")
}

async fn share(pid: u32) -> zbus::Result<()> {
    let conn = crate::runtime::session().await?;
    let m = crate::actor::proxy(&conn, DEST, PATH, MANAGER).await?;
    let props: Vec<(&str, Value<'_>)> = vec![("PIDs", Value::from(vec![pid])), ("Description", Value::from("Apps launched by Mandara")), ("CollectMode", Value::from("inactive-or-failed"))];
    let aux: Vec<(&str, Vec<(&str, Value<'_>)>)> = Vec::new();
    let started: zbus::Result<zbus::zvariant::OwnedObjectPath> = m.call("StartTransientUnit", &(SHARED_SCOPE, "fail", props, aux)).await;
    if started.is_err() {
        // The shared scope already runs: add the process to it.
        m.call::<_, _, ()>("AttachProcessesToUnit", &(SHARED_SCOPE, "", vec![pid])).await?;
    }
    Ok(())
}

/// Moves `pid` into [`SHARED_SCOPE`], starting that scope if it isn't running.
pub fn move_into_shared_scope(pid: u32) -> Result<(), String> {
    crate::runtime::block_on(share(pid)).map_err(|e| e.to_string())
}

/// Moves `pid` into a fresh scope named after `app`.
pub fn move_into_scope(app: &str, pid: u32, description: &str) -> Result<String, String> {
    crate::runtime::block_on(start(app, pid, description)).map(|_| scope_name(app, pid)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_names_are_valid_units() {
        assert_eq!(scope_name("org.gnome.Nautilus", 42), "app-mandara-org.gnome.Nautilus-42.scope");
        assert_eq!(scope_name("my app/ü", 7), "app-mandara-my_app__-7.scope");
        assert_eq!(scope_name("", 1), "app-mandara-app-1.scope");
        assert!(scope_name(&"x".repeat(500), 1).len() < 100);
    }
}
