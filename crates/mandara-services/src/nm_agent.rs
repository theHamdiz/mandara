//! NetworkManager secret agent (`org.freedesktop.NetworkManager.SecretAgent`).
//!
//! NetworkManager asks a registered secret agent whenever a connection needs
//! a secret it does not hold: the password of a Wi-Fi network joined for the
//! first time, a password that stopped working, an 802.1X (enterprise)
//! password, a VPN password or a mobile-broadband PIN. Without an agent the
//! activation fails with `no-secrets`. Mandara registers one on the system
//! bus and forwards each question to the shell UI as a [`SecretEvent`]; the
//! dialog answers with a [`SecretReply`].
//!
//! Secrets NetworkManager owns (the default) are stored by NetworkManager
//! itself once the connection works. Agent-owned secrets (flag
//! `AGENT_OWNED`) live in the desktop keyring under the same attributes
//! nm-applet and GNOME use, so secrets they saved keep working.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use serde::Serialize;
use zbus::interface;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zeroize::Zeroizing;

use crate::nm_admin::Settings;

/// The object path NetworkManager calls agents at (fixed by its API).
pub const AGENT_PATH: &str = "/org/freedesktop/NetworkManager/SecretAgent";
const NM: &str = "org.freedesktop.NetworkManager";
const AGENT_MANAGER_PATH: &str = "/org/freedesktop/NetworkManager/AgentManager";
const AGENT_MANAGER_IFACE: &str = "org.freedesktop.NetworkManager.AgentManager";
/// How the agent identifies itself to NetworkManager (one per user session).
const IDENTIFIER: &str = "org.mandara.shell";
/// `NM_SECRET_AGENT_CAPABILITY_VPN_HINTS`: VPN secrets are asked by name
/// (the dialog asks for them) instead of through each plugin's auth dialog.
const CAPABILITY_VPN_HINTS: u32 = 0x1;
/// `NMSecretAgentGetSecretsFlags`.
const GET_ALLOW_INTERACTION: u32 = 0x1;
const GET_REQUEST_NEW: u32 = 0x2;
/// `NMSettingSecretFlags`.
const SECRET_AGENT_OWNED: u32 = 0x1;
const SECRET_NOT_SAVED: u32 = 0x2;
const SECRET_NOT_REQUIRED: u32 = 0x4;
/// A VPN hint that is a message for the user, not a secret name.
const VPN_MESSAGE_HINT: &str = "x-vpn-message:";
/// NetworkManager gives up on an agent after 120 s; answer (cancel) before.
pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(115);
/// How long to wait before registering again after a failed attempt.
const REREGISTER_AFTER: Duration = Duration::from_secs(30);
/// Events buffered for the UI.
const EVENT_QUEUE: usize = 16;
/// WPA passphrases: 8–63 printable ASCII characters, or 64 hex digits.
const PSK_MIN: usize = 8;
const PSK_MAX: usize = 63;
const PSK_HEX: usize = 64;
/// Keyring schema and attributes shared with nm-applet / GNOME Shell.
const KEYRING_SCHEMA: &str = "org.freedesktop.NetworkManager.Connection";

/// What a field holds, for its label and its check.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldKind {
    /// A WPA-PSK passphrase (8–63 characters or 64 hex digits).
    WifiPassword,
    /// A WEP key or passphrase.
    WepKey,
    Password,
    /// The password of a private key (802.1X TLS).
    KeyPassword,
    /// A VPN certificate's password.
    CertPassword,
    /// A SIM PIN.
    Pin,
    /// Any other secret, labelled with its NetworkManager name.
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SecretField {
    /// The NetworkManager key (`psk`, `password`, a VPN secret name).
    pub key: String,
    pub kind: FieldKind,
}

/// What kind of connection asks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SecretKind {
    Wifi { ssid: String },
    /// 802.1X: Wi-Fi enterprise or wired.
    Enterprise { identity: String },
    Vpn,
    Mobile,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SecretRequest {
    pub id: u64,
    /// The connection's name.
    pub connection: String,
    pub kind: SecretKind,
    pub fields: Vec<SecretField>,
    /// The last secret didn't work (NetworkManager asks for a new one).
    pub retry: bool,
    /// A message from the VPN plugin.
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum AgentStatus {
    Registered,
    Disabled,
    Unavailable(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretEvent {
    Status(AgentStatus),
    Request(SecretRequest),
    /// NetworkManager cancelled the request (or it timed out).
    Cancelled(u64),
}

/// The dialog's answer. Values are wiped when dropped (and never printed:
/// no `Debug`).
pub enum SecretReply {
    Values(u64, Vec<(String, Zeroizing<String>)>),
    Cancel(u64),
}

impl SecretReply {
    pub fn id(&self) -> u64 {
        match self {
            SecretReply::Values(id, _) | SecretReply::Cancel(id) => *id,
        }
    }
}

/// Whether `value` is acceptable for a field.
pub fn valid(kind: FieldKind, value: &str) -> bool {
    match kind {
        FieldKind::WifiPassword => {
            (value.len() == PSK_HEX && value.chars().all(|c| c.is_ascii_hexdigit()))
                || ((PSK_MIN..=PSK_MAX).contains(&value.len()) && value.chars().all(|c| c.is_ascii_graphic() || c == ' '))
        }
        _ => !value.is_empty(),
    }
}

/// The UI side: events in, replies out.
#[derive(Clone)]
pub struct SecretAgent {
    pub events: async_channel::Receiver<SecretEvent>,
    shared: Arc<Shared>,
}

impl SecretAgent {
    pub fn reply(&self, reply: SecretReply) {
        self.shared.answer(reply);
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.NetworkManager.SecretAgent")]
enum AgentError {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotAuthorized(String),
    UserCanceled(String),
    AgentCanceled(String),
    NoSecrets(String),
}

struct Pending {
    tx: async_channel::Sender<SecretReply>,
    connection_path: String,
    setting: String,
}

struct Shared {
    events: async_channel::Sender<SecretEvent>,
    pending: Mutex<HashMap<u64, Pending>>,
    next: AtomicU64,
}

/// How a [`Shared::ask`] ended.
enum Answer {
    Values(Vec<(String, Zeroizing<String>)>),
    UserCanceled,
    /// NetworkManager cancelled it, or nobody answered in time.
    Gone,
}

impl Shared {
    fn new(events: async_channel::Sender<SecretEvent>) -> Self {
        Self { events, pending: Mutex::new(HashMap::new()), next: AtomicU64::new(1) }
    }

    fn answer(&self, reply: SecretReply) {
        if let Some(p) = self.pending.lock().remove(&reply.id()) {
            let _ = p.tx.try_send(reply);
        }
    }

    /// Shows the request and waits for the user's answer (or the timeout,
    /// or NetworkManager's cancel).
    async fn ask(&self, mut request: SecretRequest, connection_path: &str, setting: &str, timeout: Duration) -> Answer {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        request.id = id;
        let (tx, rx) = async_channel::bounded(1);
        self.pending.lock().insert(id, Pending { tx, connection_path: connection_path.to_string(), setting: setting.to_string() });
        crate::actor::send_event(&self.events, SecretEvent::Request(request), "network secrets").await;
        let answer = futures::future::select(Box::pin(rx.recv()), Box::pin(async_io::Timer::after(timeout))).await;
        match answer {
            futures::future::Either::Left((Ok(SecretReply::Values(_, values)), _)) => Answer::Values(values),
            futures::future::Either::Left((Ok(SecretReply::Cancel(_)), _)) => Answer::UserCanceled,
            _ => {
                self.pending.lock().remove(&id);
                crate::actor::send_event(&self.events, SecretEvent::Cancelled(id), "network secrets").await;
                Answer::Gone
            }
        }
    }

    /// NetworkManager's `CancelGetSecrets`: drops the matching requests
    /// (their `ask` then ends as [`Answer::Gone`] and closes the dialog).
    fn cancel(&self, connection_path: &str, setting: &str) {
        self.pending.lock().retain(|_, p| p.connection_path != connection_path || p.setting != setting);
    }
}

// ── Reading the connection ───────────────────────────────────────────────

fn value<'a>(s: &'a Settings, setting: &str, key: &str) -> Option<&'a OwnedValue> {
    s.get(setting)?.get(key)
}

fn string(s: &Settings, setting: &str, key: &str) -> Option<String> {
    String::try_from(value(s, setting, key)?.try_clone().ok()?).ok()
}

fn u32_of(s: &Settings, setting: &str, key: &str) -> Option<u32> {
    u32::try_from(value(s, setting, key)?).ok()
}

/// An `a{ss}` property (`vpn.data`, `vpn.secrets`).
fn dict(s: &Settings, setting: &str, key: &str) -> HashMap<String, String> {
    value(s, setting, key).and_then(|v| HashMap::<String, String>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default()
}

fn strings(s: &Settings, setting: &str, key: &str) -> Vec<String> {
    value(s, setting, key).and_then(|v| Vec::<String>::try_from(v.try_clone().ok()?).ok()).unwrap_or_default()
}

fn ssid(s: &Settings) -> Option<String> {
    let bytes = Vec::<u8>::try_from(value(s, "802-11-wireless", "ssid")?.try_clone().ok()?).ok()?;
    Some(String::from_utf8_lossy(&bytes).trim_end_matches('\0').to_string())
}

/// A secret's flags: `<key>-flags` beside it, or in `vpn.data` for VPN secrets.
fn secret_flags(s: &Settings, setting: &str, key: &str) -> u32 {
    let name = format!("{key}-flags");
    if setting == "vpn" {
        dict(s, "vpn", "data").get(&name).and_then(|v| v.parse().ok()).unwrap_or(0)
    } else {
        u32_of(s, setting, &name).unwrap_or(0)
    }
}

fn kind_of(key: &str) -> FieldKind {
    match key {
        "psk" => FieldKind::WifiPassword,
        k if k.starts_with("wep-key") && k != "wep-key-type" => FieldKind::WepKey,
        "password" | "leap-password" | "pppoe-password" => FieldKind::Password,
        "private-key-password" | "phase2-private-key-password" => FieldKind::KeyPassword,
        "cert-pass" => FieldKind::CertPassword,
        "pin" => FieldKind::Pin,
        _ => FieldKind::Other,
    }
}

/// What to ask for: the fields, and a VPN plugin's message. `None` when the
/// setting has nothing the dialog can ask (NetworkManager then hears
/// `NoSecrets`).
fn plan(conn: &Settings, setting: &str, hints: &[String], request_new: bool) -> Option<(Vec<SecretField>, Option<String>)> {
    let field = |key: &str| SecretField { key: key.to_string(), kind: kind_of(key) };
    let message = hints.iter().find_map(|h| h.strip_prefix(VPN_MESSAGE_HINT)).map(str::to_string);
    let named: Vec<&String> = hints.iter().filter(|h| !h.starts_with(VPN_MESSAGE_HINT)).collect();
    let keys: Vec<String> = match setting {
        // WireGuard hints name nested peer keys the dialog can't return.
        "wireguard" => return None,
        _ if !named.is_empty() => named.into_iter().cloned().collect(),
        "802-11-wireless-security" => match string(conn, setting, "key-mgmt").as_deref() {
            Some("wpa-psk" | "sae") => vec!["psk".into()],
            Some("none") => vec![format!("wep-key{}", u32_of(conn, setting, "wep-tx-keyidx").unwrap_or(0))],
            Some("ieee8021x") if string(conn, setting, "auth-alg").as_deref() == Some("leap") => vec!["leap-password".into()],
            _ => return None,
        },
        "802-1x" => {
            let tls = strings(conn, setting, "eap").first().is_some_and(|m| m == "tls");
            vec![if tls { "private-key-password" } else { "password" }.into()]
        }
        "vpn" => {
            let saved = dict(conn, "vpn", "secrets");
            let mut keys: Vec<String> = dict(conn, "vpn", "data")
                .iter()
                .filter_map(|(k, v)| Some((k.strip_suffix("-flags")?, v.parse::<u32>().unwrap_or(0))))
                .filter(|(k, flags)| flags & SECRET_NOT_REQUIRED == 0 && (request_new || !saved.contains_key(*k)))
                .map(|(k, _)| k.to_string())
                .collect();
            keys.sort();
            keys
        }
        "gsm" | "cdma" | "pppoe" => vec!["password".into()],
        _ => return None,
    };
    let mut fields: Vec<SecretField> = keys.iter().map(|k| field(k)).collect();
    // SAE takes any length: only WPA-PSK has the 8–63 rule.
    if string(conn, setting, "key-mgmt").as_deref() == Some("sae") {
        fields.iter_mut().filter(|f| f.kind == FieldKind::WifiPassword).for_each(|f| f.kind = FieldKind::Password);
    }
    (!fields.is_empty()).then_some((fields, message))
}

fn describe(conn: &Settings, setting: &str) -> (String, SecretKind) {
    let name = string(conn, "connection", "id").unwrap_or_default();
    let kind = match setting {
        "802-11-wireless-security" => SecretKind::Wifi { ssid: ssid(conn).unwrap_or_else(|| name.clone()) },
        "802-1x" => SecretKind::Enterprise { identity: string(conn, "802-1x", "identity").unwrap_or_default() },
        "vpn" => SecretKind::Vpn,
        "gsm" | "cdma" => SecretKind::Mobile,
        _ => SecretKind::Other,
    };
    (name, kind)
}

fn owned(v: Value<'_>) -> OwnedValue {
    OwnedValue::try_from(v).expect("strings and string maps always convert")
}

/// The `GetSecrets` reply: `setting → key → value`, VPN secrets as the
/// `vpn.secrets` map.
fn secrets_reply(setting: &str, values: &[(String, Zeroizing<String>)]) -> Settings {
    let inner: HashMap<String, OwnedValue> = if setting == "vpn" {
        let map: HashMap<String, String> = values.iter().map(|(k, v)| (k.clone(), v.to_string())).collect();
        HashMap::from([("secrets".to_string(), owned(Value::from(map)))])
    } else {
        values.iter().map(|(k, v)| (k.clone(), owned(Value::from(v.as_str())))).collect()
    };
    HashMap::from([(setting.to_string(), inner)])
}

/// Agent-owned secrets a connection carries (for `SaveSecrets`), as
/// `(setting, key, value)`; secrets marked "not saved" are left out.
fn agent_owned(conn: &Settings) -> Vec<(String, String, Zeroizing<String>)> {
    let keep = |setting: &str, key: &str| {
        let f = secret_flags(conn, setting, key);
        f & SECRET_AGENT_OWNED != 0 && f & SECRET_NOT_SAVED == 0
    };
    let mut out = Vec::new();
    for (setting, props) in conn {
        if setting == "vpn" {
            for (k, v) in dict(conn, "vpn", "secrets") {
                if keep("vpn", &k) {
                    out.push(("vpn".to_string(), k, Zeroizing::new(v)));
                }
            }
            continue;
        }
        for key in props.keys().filter(|k| !k.ends_with("-flags") && props.contains_key(&format!("{k}-flags"))) {
            if keep(setting, key)
                && let Some(v) = string(conn, setting, key).filter(|v| !v.is_empty())
            {
                out.push((setting.clone(), key.clone(), Zeroizing::new(v)));
            }
        }
    }
    out
}

// ── The keyring (agent-owned secrets) ────────────────────────────────────

/// The default collection; `None` when there is no keyring, or it is
/// locked and `unlock` is false.
async fn collection(unlock: bool) -> Option<oo7::dbus::Collection> {
    let service = oo7::dbus::Service::new().await.ok()?;
    let collection = service.with_alias(oo7::dbus::Service::DEFAULT_COLLECTION).await.ok()??;
    if collection.is_locked().await.ok()? {
        if !unlock {
            return None;
        }
        collection.unlock(None).await.ok()?;
    }
    Some(collection)
}

fn item_attributes<'a>(uuid: &'a str, setting: &'a str, key: &'a str) -> [(&'static str, &'a str); 4] {
    [("xdg:schema", KEYRING_SCHEMA), ("connection-uuid", uuid), ("setting-name", setting), ("setting-key", key)]
}

/// Saved values for every field, or `None` if any is missing.
async fn keyring_lookup(uuid: &str, setting: &str, fields: &[SecretField]) -> Option<Vec<(String, Zeroizing<String>)>> {
    let collection = collection(false).await?;
    let mut out = Vec::with_capacity(fields.len());
    for f in fields {
        let items = collection.search_items(&item_attributes(uuid, setting, &f.key)).await.ok()?;
        let item = items.first()?;
        if item.is_locked().await.ok()? {
            return None;
        }
        let secret = item.secret().await.ok()?;
        out.push((f.key.clone(), Zeroizing::new(std::str::from_utf8(secret.as_bytes()).ok()?.to_string())));
    }
    Some(out)
}

async fn keyring_store(uuid: &str, name: &str, secrets: &[(String, String, Zeroizing<String>)]) {
    if secrets.is_empty() {
        return;
    }
    let Some(collection) = collection(true).await else {
        tracing::info!("network secrets: no keyring to keep agent-owned secrets in");
        return;
    };
    for (setting, key, value) in secrets {
        let label = format!("Network secret for {name}/{setting}/{key}");
        if let Err(e) = collection.create_item(&label, &item_attributes(uuid, setting, key), oo7::Secret::text(value.as_str()), true, None).await {
            tracing::warn!("network secrets: could not save {setting}.{key}: {e}");
        }
    }
}

async fn keyring_delete(uuid: &str) {
    let Some(collection) = collection(true).await else { return };
    let Ok(items) = collection.search_items(&[("xdg:schema", KEYRING_SCHEMA), ("connection-uuid", uuid)]).await else { return };
    for item in items {
        let _ = item.delete(None).await;
    }
}

// ── The D-Bus object ─────────────────────────────────────────────────────

struct Agent {
    shared: Arc<Shared>,
}

impl Agent {
    /// Refuses callers other than NetworkManager (or root).
    async fn check(conn: &zbus::Connection, header: &zbus::message::Header<'_>) -> Result<(), AgentError> {
        if crate::actor::caller_is(conn, header, NM).await { Ok(()) } else { Err(AgentError::NotAuthorized("only NetworkManager may call the agent".into())) }
    }
}

#[interface(name = "org.freedesktop.NetworkManager.SecretAgent")]
impl Agent {
    async fn get_secrets(
        &self,
        #[zbus(connection)] bus: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        connection: Settings,
        connection_path: OwnedObjectPath,
        setting_name: String,
        hints: Vec<String>,
        flags: u32,
    ) -> Result<Settings, AgentError> {
        Self::check(bus, &header).await?;
        let request_new = flags & GET_REQUEST_NEW != 0;
        let Some((fields, message)) = plan(&connection, &setting_name, &hints, request_new) else {
            return Err(AgentError::NoSecrets(format!("nothing to ask for {setting_name}")));
        };
        let uuid = string(&connection, "connection", "uuid").unwrap_or_default();
        let owned_by_agent = fields.iter().all(|f| secret_flags(&connection, &setting_name, &f.key) & SECRET_AGENT_OWNED != 0);
        if owned_by_agent
            && !request_new
            && let Some(values) = keyring_lookup(&uuid, &setting_name, &fields).await
        {
            return Ok(secrets_reply(&setting_name, &values));
        }
        if flags & GET_ALLOW_INTERACTION == 0 {
            return Err(AgentError::NoSecrets("no saved secrets and no interaction allowed".into()));
        }
        let (name, kind) = describe(&connection, &setting_name);
        let request = SecretRequest { id: 0, connection: name.clone(), kind, fields, retry: request_new, message };
        match self.shared.ask(request, connection_path.as_str(), &setting_name, ANSWER_TIMEOUT).await {
            Answer::Values(values) => {
                let keep: Vec<(String, String, Zeroizing<String>)> = values
                    .iter()
                    .filter(|(k, _)| {
                        let f = secret_flags(&connection, &setting_name, k);
                        f & SECRET_AGENT_OWNED != 0 && f & SECRET_NOT_SAVED == 0
                    })
                    .map(|(k, v)| (setting_name.clone(), k.clone(), v.clone()))
                    .collect();
                keyring_store(&uuid, &name, &keep).await;
                Ok(secrets_reply(&setting_name, &values))
            }
            Answer::UserCanceled => Err(AgentError::UserCanceled("cancelled by the user".into())),
            Answer::Gone => Err(AgentError::AgentCanceled("no answer".into())),
        }
    }

    async fn cancel_get_secrets(
        &self,
        #[zbus(connection)] bus: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        connection_path: OwnedObjectPath,
        setting_name: String,
    ) -> Result<(), AgentError> {
        Self::check(bus, &header).await?;
        self.shared.cancel(connection_path.as_str(), &setting_name);
        Ok(())
    }

    async fn save_secrets(&self, #[zbus(connection)] bus: &zbus::Connection, #[zbus(header)] header: zbus::message::Header<'_>, connection: Settings, _connection_path: OwnedObjectPath) -> Result<(), AgentError> {
        Self::check(bus, &header).await?;
        let uuid = string(&connection, "connection", "uuid").unwrap_or_default();
        let name = string(&connection, "connection", "id").unwrap_or_default();
        keyring_store(&uuid, &name, &agent_owned(&connection)).await;
        Ok(())
    }

    async fn delete_secrets(&self, #[zbus(connection)] bus: &zbus::Connection, #[zbus(header)] header: zbus::message::Header<'_>, connection: Settings, _connection_path: OwnedObjectPath) -> Result<(), AgentError> {
        Self::check(bus, &header).await?;
        if let Some(uuid) = string(&connection, "connection", "uuid") {
            keyring_delete(&uuid).await;
        }
        Ok(())
    }
}

/// Serves the agent for the life of the shell and (re-)registers it with
/// NetworkManager whenever NetworkManager appears on the bus (it forgets
/// agents when it restarts).
pub fn spawn_secret_agent(enabled: bool) -> SecretAgent {
    let (tx, events) = async_channel::bounded(EVENT_QUEUE);
    let shared = Arc::new(Shared::new(tx.clone()));
    let agent = SecretAgent { events, shared: shared.clone() };
    if !enabled {
        let _ = tx.try_send(SecretEvent::Status(AgentStatus::Disabled));
        return agent;
    }
    crate::runtime::spawn("network-secret-agent", async move {
        let conn = match serve(shared).await {
            Ok(conn) => conn,
            Err(e) => {
                tracing::info!("network: secret agent not served ({e})");
                crate::actor::send_event(&tx, SecretEvent::Status(AgentStatus::Unavailable(e)), "network secrets").await;
                return;
            }
        };
        let mut owners = crate::actor::owner_changes(&conn, NM).await.ok();
        let mut last: Option<AgentStatus> = None;
        loop {
            let status = match register(&conn).await {
                Ok(()) => {
                    tracing::info!("network: secret agent registered");
                    AgentStatus::Registered
                }
                Err(e) => {
                    tracing::info!("network: secret agent not registered ({e})");
                    AgentStatus::Unavailable(e)
                }
            };
            let registered = status == AgentStatus::Registered;
            if last.as_ref() != Some(&status) {
                last = Some(status.clone());
                crate::actor::send_event(&tx, SecretEvent::Status(status), "network secrets").await;
            }
            let retry = (!registered).then_some(REREGISTER_AFTER);
            match owners.as_mut() {
                Some(owners) => {
                    if !crate::actor::wait_for_owner(owners, retry).await {
                        return;
                    }
                }
                None => crate::runtime::sleep(REREGISTER_AFTER).await,
            }
        }
    });
    agent
}

async fn serve(shared: Arc<Shared>) -> Result<zbus::Connection, String> {
    let builder = zbus::connection::Builder::system().and_then(|b| b.serve_at(AGENT_PATH, Agent { shared })).map_err(|e| e.to_string())?;
    crate::runtime::connect(builder).await.map_err(|e| e.to_string())
}

async fn register(conn: &zbus::Connection) -> Result<(), String> {
    let manager = crate::actor::proxy(conn, NM, AGENT_MANAGER_PATH, AGENT_MANAGER_IFACE).await.map_err(|e| e.to_string())?;
    manager.call::<_, _, ()>("RegisterWithCapabilities", &(IDENTIFIER, CAPABILITY_VPN_HINTS)).await.map_err(|e| e.to_string())
}

/// A UI-only agent for `mandara msg network secrets-demo`: one fake
/// request, answers dropped.
pub fn demo_agent(request: SecretRequest) -> SecretAgent {
    let (tx, events) = async_channel::bounded(EVENT_QUEUE);
    let shared = Arc::new(Shared::new(tx.clone()));
    let _ = tx.try_send(SecretEvent::Request(request));
    SecretAgent { events, shared }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ov<'a>(v: impl Into<Value<'a>>) -> OwnedValue {
        OwnedValue::try_from(v.into()).unwrap()
    }

    fn conn(entries: &[(&str, &str, OwnedValue)]) -> Settings {
        let mut s = Settings::new();
        for (setting, key, v) in entries {
            s.entry(setting.to_string()).or_default().insert(key.to_string(), v.try_clone().unwrap());
        }
        s
    }

    fn keys(plan: Option<(Vec<SecretField>, Option<String>)>) -> Vec<(String, FieldKind)> {
        plan.map(|(f, _)| f.into_iter().map(|f| (f.key, f.kind)).collect()).unwrap_or_default()
    }

    #[test]
    fn wifi_asks_for_the_right_key() {
        let wsec = "802-11-wireless-security";
        let psk = conn(&[(wsec, "key-mgmt", ov("wpa-psk"))]);
        assert_eq!(keys(plan(&psk, wsec, &[], false)), [("psk".into(), FieldKind::WifiPassword)]);
        let sae = conn(&[(wsec, "key-mgmt", ov("sae"))]);
        assert_eq!(keys(plan(&sae, wsec, &[], false)), [("psk".into(), FieldKind::Password)], "WPA3 passwords have no length rule");
        let wep = conn(&[(wsec, "key-mgmt", ov("none")), (wsec, "wep-tx-keyidx", ov(2u32))]);
        assert_eq!(keys(plan(&wep, wsec, &[], false)), [("wep-key2".into(), FieldKind::WepKey)]);
        let leap = conn(&[(wsec, "key-mgmt", ov("ieee8021x")), (wsec, "auth-alg", ov("leap"))]);
        assert_eq!(keys(plan(&leap, wsec, &[], false)), [("leap-password".into(), FieldKind::Password)]);
        // OWE and enterprise have nothing to ask here.
        assert!(plan(&conn(&[(wsec, "key-mgmt", ov("owe"))]), wsec, &[], false).is_none());
        // NetworkManager's hints win.
        assert_eq!(keys(plan(&psk, wsec, &["wep-key0".into()], false)), [("wep-key0".into(), FieldKind::WepKey)]);
    }

    #[test]
    fn enterprise_vpn_and_mobile() {
        let peap = conn(&[("802-1x", "eap", ov(vec!["peap".to_string()]))]);
        assert_eq!(keys(plan(&peap, "802-1x", &[], false)), [("password".into(), FieldKind::Password)]);
        let tls = conn(&[("802-1x", "eap", ov(vec!["tls".to_string()]))]);
        assert_eq!(keys(plan(&tls, "802-1x", &[], false)), [("private-key-password".into(), FieldKind::KeyPassword)]);
        let data = HashMap::from([("password-flags".to_string(), "1".to_string()), ("cert-pass-flags".to_string(), "0".to_string()), ("proxy-password-flags".to_string(), "4".to_string()), ("remote".to_string(), "vpn.example".to_string())]);
        let saved = HashMap::from([("cert-pass".to_string(), "x".to_string())]);
        let vpn = conn(&[("vpn", "data", ov(data)), ("vpn", "secrets", ov(saved))]);
        assert_eq!(keys(plan(&vpn, "vpn", &[], false)), [("password".into(), FieldKind::Password)], "saved and optional secrets are skipped");
        assert_eq!(keys(plan(&vpn, "vpn", &[], true)), [("cert-pass".into(), FieldKind::CertPassword), ("password".into(), FieldKind::Password)]);
        let hinted = plan(&vpn, "vpn", &["x-vpn-message:Enter your token".into(), "otp".into()], false).unwrap();
        assert_eq!(hinted.1.as_deref(), Some("Enter your token"));
        assert_eq!(hinted.0, [SecretField { key: "otp".into(), kind: FieldKind::Other }]);
        assert_eq!(keys(plan(&Settings::new(), "gsm", &[], false)), [("password".into(), FieldKind::Password)]);
        assert!(plan(&Settings::new(), "wireguard", &["peers.abc.preshared-key".into()], false).is_none());
    }

    #[test]
    fn replies_and_agent_owned_secrets() {
        let values = vec![("psk".to_string(), Zeroizing::new("hunter22".to_string()))];
        let r = secrets_reply("802-11-wireless-security", &values);
        assert_eq!(string(&r, "802-11-wireless-security", "psk").as_deref(), Some("hunter22"));
        let r = secrets_reply("vpn", &values);
        assert_eq!(dict(&r, "vpn", "secrets").get("psk").map(String::as_str), Some("hunter22"));

        let wsec = "802-11-wireless-security";
        let c = conn(&[(wsec, "psk", ov("agentpass")), (wsec, "psk-flags", ov(1u32)), (wsec, "key-mgmt", ov("wpa-psk"))]);
        let owned = agent_owned(&c);
        assert_eq!(owned.len(), 1);
        assert_eq!((owned[0].0.as_str(), owned[0].1.as_str(), owned[0].2.as_str()), (wsec, "psk", "agentpass"));
        let not_saved = conn(&[(wsec, "psk", ov("x")), (wsec, "psk-flags", ov(3u32))]);
        assert!(agent_owned(&not_saved).is_empty());
        let system = conn(&[(wsec, "psk", ov("x")), (wsec, "psk-flags", ov(0u32))]);
        assert!(agent_owned(&system).is_empty());
    }

    #[test]
    fn passphrase_rules() {
        assert!(valid(FieldKind::WifiPassword, "12345678"));
        assert!(!valid(FieldKind::WifiPassword, "short"));
        assert!(!valid(FieldKind::WifiPassword, &"z".repeat(PSK_MAX + 1)));
        assert!(valid(FieldKind::WifiPassword, &"aB".repeat(PSK_HEX / 2)));
        assert!(!valid(FieldKind::WifiPassword, "pässword"));
        assert!(valid(FieldKind::Password, "x") && !valid(FieldKind::Pin, ""));
    }

    #[test]
    fn answers_route_by_id_and_cancels_end_requests() {
        let (tx, events) = async_channel::bounded(EVENT_QUEUE);
        let shared = Arc::new(Shared::new(tx));
        let request = SecretRequest { id: 0, connection: "Home".into(), kind: SecretKind::Wifi { ssid: "Home".into() }, fields: vec![], retry: false, message: None };
        let (s2, r2) = (shared.clone(), request.clone());
        let ask = std::thread::spawn(move || crate::runtime::block_on(s2.ask(r2, "/c/1", "802-11-wireless-security", ANSWER_TIMEOUT)));
        let SecretEvent::Request(req) = crate::runtime::block_on(events.recv()).unwrap() else { panic!("expected a request") };
        shared.answer(SecretReply::Cancel(req.id + 100));
        shared.answer(SecretReply::Values(req.id, vec![("psk".into(), Zeroizing::new("hunter22".into()))]));
        assert!(matches!(ask.join().unwrap(), Answer::Values(v) if v[0].1.as_str() == "hunter22"));

        // NetworkManager's cancel ends the matching request only.
        let (s3, r3) = (shared.clone(), request.clone());
        let ask = std::thread::spawn(move || crate::runtime::block_on(s3.ask(r3, "/c/2", "802-11-wireless-security", ANSWER_TIMEOUT)));
        let SecretEvent::Request(req) = crate::runtime::block_on(events.recv()).unwrap() else { panic!("expected a request") };
        shared.cancel("/c/2", "802-1x");
        assert_eq!(shared.pending.lock().len(), 1);
        shared.cancel("/c/2", "802-11-wireless-security");
        assert!(matches!(ask.join().unwrap(), Answer::Gone));
        assert_eq!(crate::runtime::block_on(events.recv()).unwrap(), SecretEvent::Cancelled(req.id));

        // The user's cancel is not NetworkManager's.
        let s4 = shared.clone();
        let ask = std::thread::spawn(move || crate::runtime::block_on(s4.ask(request, "/c/3", "vpn", ANSWER_TIMEOUT)));
        let SecretEvent::Request(req) = crate::runtime::block_on(events.recv()).unwrap() else { panic!("expected a request") };
        shared.answer(SecretReply::Cancel(req.id));
        assert!(matches!(ask.join().unwrap(), Answer::UserCanceled));
    }
}
