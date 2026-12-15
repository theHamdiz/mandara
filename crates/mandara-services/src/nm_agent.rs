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

    /// The same agent (request ids are only unique per agent: a demo's
    /// ids overlap the real agent's).
    pub fn same(&self, other: &SecretAgent) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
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
    InvalidConnection(String),
    Failed(String),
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
    /// Keyring writes run one at a time, in the order they were scheduled:
    /// this is the end of the latest one, which the next waits for. Every
    /// write runs, so an older value never lands after a newer one, a delete
    /// always follows the saves before it, and a save of some fields never
    /// drops others.
    last_write: Mutex<Option<futures::channel::oneshot::Receiver<()>>>,
}

/// A keyring write's place in line ([`Shared::schedule`]).
struct Turn {
    after: Option<futures::channel::oneshot::Receiver<()>>,
    /// Dropped when the write ends.
    _done: futures::channel::oneshot::Sender<()>,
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
        Self { events, pending: Mutex::new(HashMap::new()), next: AtomicU64::new(1), last_write: Mutex::new(None) }
    }

    /// Claims the next keyring write. Writes run strictly in the order they
    /// were scheduled, whatever order they are awaited in.
    fn schedule(&self) -> Turn {
        let (done, next) = futures::channel::oneshot::channel();
        let after = self.last_write.lock().replace(next);
        Turn { after, _done: done }
    }

    /// Runs a write in its turn.
    async fn persist<F: Future<Output = Result<(), String>>>(&self, turn: Turn, write: impl FnOnce() -> F) -> Result<(), String> {
        if let Some(after) = turn.after {
            // Err: the earlier write ended without signalling: still its end.
            let _ = after.await;
        }
        write().await
        // `turn._done` drops here, letting the next write run.
    }

    fn answer(&self, reply: SecretReply) {
        if let Some(p) = self.pending.lock().remove(&reply.id()) {
            let _ = p.tx.try_send(reply);
        }
    }

    /// Starts a request: from here on NetworkManager's `CancelGetSecrets`
    /// finds it, even while the keyring is still being read. Every request
    /// gets a fresh id; the ticket forgets it when dropped.
    fn begin(&self, connection_path: &str, setting: &str) -> Ticket<'_> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = async_channel::bounded(1);
        self.pending.lock().insert(id, Pending { tx, connection_path: connection_path.to_string(), setting: setting.to_string() });
        Ticket { shared: self, id, rx }
    }

    /// Whether the request is still wanted (not cancelled by NetworkManager).
    fn is_pending(&self, id: u64) -> bool {
        self.pending.lock().contains_key(&id)
    }

    /// Shows the request and waits for the user's answer (or the timeout,
    /// or NetworkManager's cancel). A request cancelled before it was shown
    /// is never shown.
    async fn ask(&self, ticket: Ticket<'_>, mut request: SecretRequest, timeout: Duration) -> Answer {
        let id = ticket.id;
        if !self.is_pending(id) {
            return Answer::Gone;
        }
        request.id = id;
        crate::actor::send_event(&self.events, SecretEvent::Request(request), "network secrets").await;
        let answer = futures::future::select(Box::pin(ticket.rx.recv()), Box::pin(async_io::Timer::after(timeout))).await;
        match answer {
            futures::future::Either::Left((Ok(SecretReply::Values(_, values)), _)) => Answer::Values(values),
            futures::future::Either::Left((Ok(SecretReply::Cancel(_)), _)) => Answer::UserCanceled,
            _ => {
                crate::actor::send_event(&self.events, SecretEvent::Cancelled(id), "network secrets").await;
                Answer::Gone
            }
        }
    }

    /// NetworkManager's `CancelGetSecrets`: drops the matching requests
    /// (their `ask` then ends as [`Answer::Gone`] and closes the dialog, or
    /// never shows it).
    fn cancel(&self, connection_path: &str, setting: &str) {
        self.pending.lock().retain(|_, p| p.connection_path != connection_path || p.setting != setting);
    }
}

/// One `GetSecrets` call's place in [`Shared::pending`].
struct Ticket<'a> {
    shared: &'a Shared,
    id: u64,
    rx: async_channel::Receiver<SecretReply>,
}

/// Why [`Ticket::bounded`] stopped waiting.
#[derive(Debug, PartialEq, Eq)]
enum Stopped {
    Deadline,
    Cancelled,
}

impl Ticket<'_> {
    /// Awaits `work` unless the request's deadline passes or NetworkManager
    /// cancels it first (cancelling drops the request's sender, which ends
    /// `rx`; no answer arrives before the dialog is shown).
    async fn bounded<T>(&self, deadline: std::time::Instant, work: impl Future<Output = T>) -> Result<T, Stopped> {
        use futures::FutureExt as _;
        futures::select_biased! {
            done = std::pin::pin!(work.fuse()) => Ok(done),
            _ = std::pin::pin!(self.rx.recv().fuse()) => Err(Stopped::Cancelled),
            _ = std::pin::pin!(async_io::Timer::at(deadline).fuse()) => Err(Stopped::Deadline),
        }
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        self.shared.pending.lock().remove(&self.id);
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
/// The property holding a secret's flags: `<key>-flags`, except the four
/// WEP key slots, which share `wep-key-flags`.
fn flags_property(setting: &str, key: &str) -> String {
    if setting == "802-11-wireless-security" && matches!(key, "wep-key0" | "wep-key1" | "wep-key2" | "wep-key3") {
        "wep-key-flags".to_string()
    } else {
        format!("{key}-flags")
    }
}

fn secret_flags(s: &Settings, setting: &str, key: &str) -> u32 {
    let name = flags_property(setting, key);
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

/// The secret NetworkManager needs for the connection's first EAP method
/// (its `need_secrets` per method): a SIM PIN, a private-key password for
/// TLS (inner TLS for PEAP / TTLS), else the password. `None` for methods
/// without a secret to type.
fn eap_secret(conn: &Settings) -> Option<&'static str> {
    let phase2_tls = || ["phase2-auth", "phase2-autheap"].iter().any(|k| string(conn, "802-1x", k).as_deref() == Some("tls"));
    match strings(conn, "802-1x", "eap").first().map(String::as_str) {
        Some("tls") => Some("private-key-password"),
        Some("sim" | "aka" | "aka'") => Some("pin"),
        Some("peap" | "ttls") if phase2_tls() => Some("phase2-private-key-password"),
        Some("peap" | "ttls" | "fast" | "leap" | "md5" | "pwd" | "gtc" | "mschapv2" | "otp") | None => Some("password"),
        Some(_) => None,
    }
}

/// OpenVPN's service name in `vpn.service-type`.
const OPENVPN_SERVICE: &str = "org.freedesktop.NetworkManager.openvpn";
/// What marks an encrypted PEM private key (traditional and PKCS#8).
const PEM_ENCRYPTED: &str = "ENCRYPTED";

/// The secrets a VPN plugin needs by its own rules, for profiles that
/// carry no `*-flags` for them (an imported `.ovpn` with an encrypted key
/// and no `auth-user-pass`). Only OpenVPN's rules are known; other plugins
/// rely on flags and hints. `key_encrypted` comes from [`key_encrypted`].
fn vpn_contract(service: &str, data: &HashMap<String, String>, key_encrypted: bool) -> Vec<String> {
    let get = |k: &str| data.get(k).map(String::as_str).unwrap_or_default();
    if service != OPENVPN_SERVICE {
        return Vec::new();
    }
    let mut keys = Vec::new();
    let kind = data.get("connection-type").map(String::as_str).unwrap_or("tls");
    if matches!(kind, "password" | "password-tls") {
        keys.push("password".to_string());
    }
    if key_encrypted {
        keys.push("cert-pass".to_string());
    }
    if get("proxy-type") == "http" && !get("http-proxy-username").is_empty() {
        keys.push("http-proxy-password".to_string());
    }
    keys
}

/// The private key file of an OpenVPN profile that may need a password
/// (TLS modes), if any.
fn openvpn_key(conn: &Settings, setting: &str) -> Option<String> {
    if setting != "vpn" || string(conn, "vpn", "service-type").as_deref() != Some(OPENVPN_SERVICE) {
        return None;
    }
    let data = dict(conn, "vpn", "data");
    let kind = data.get("connection-type").map(String::as_str).unwrap_or("tls");
    let key = data.get("key").filter(|k| !k.is_empty())?;
    matches!(kind, "tls" | "password-tls").then(|| key.clone())
}

/// The most of a key file read to find its PEM header.
const KEY_HEAD_BYTES: u64 = 64 * 1024;
/// How long reading a key file may take (a stalled mount); past it the key
/// counts as unencrypted, and the request goes on.
const KEY_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether the key file is an encrypted PEM key. Read on the blocking pool,
/// bounded in size and time, so a stalled filesystem never holds the
/// service runtime or the request past its deadline.
async fn key_encrypted(path: String, limit: Duration) -> bool {
    use std::io::Read as _;
    let read = crate::runtime::unblock(move || {
        let mut head = Vec::new();
        std::fs::File::open(&path).and_then(|f| f.take(KEY_HEAD_BYTES).read_to_end(&mut head)).is_ok_and(|_| String::from_utf8_lossy(&head).contains(PEM_ENCRYPTED))
    });
    match futures::future::select(Box::pin(read), Box::pin(async_io::Timer::after(limit))).await {
        futures::future::Either::Left((encrypted, _)) => encrypted,
        futures::future::Either::Right(_) => {
            tracing::warn!("network secrets: reading the VPN key took too long; not asking for its password");
            false
        }
    }
}

/// What to ask for: the fields, and a VPN plugin's message. `None` when the
/// setting has nothing the dialog can ask (NetworkManager then hears
/// `NoSecrets`).
fn plan(conn: &Settings, setting: &str, hints: &[String], request_new: bool, key_encrypted: bool) -> Option<(Vec<SecretField>, Option<String>)> {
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
        "802-1x" => vec![eap_secret(conn)?.into()],
        "vpn" => {
            let data = dict(conn, "vpn", "data");
            let saved = dict(conn, "vpn", "secrets");
            let flagged = data.keys().filter_map(|k| k.strip_suffix("-flags")).map(str::to_string);
            let mut keys: Vec<String> = flagged.chain(vpn_contract(&string(conn, "vpn", "service-type").unwrap_or_default(), &data, key_encrypted)).collect();
            keys.sort();
            keys.dedup();
            keys.retain(|k| secret_flags(conn, "vpn", k) & SECRET_NOT_REQUIRED == 0 && (request_new || !saved.contains_key(k)));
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
        for key in props.keys().filter(|k| !k.ends_with("-flags") && props.contains_key(&flags_property(setting, k))) {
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

/// The default collection. Fails when there is no keyring, or it is locked
/// and `unlock` is false.
async fn collection(unlock: bool) -> Result<oo7::dbus::Collection, String> {
    let service = oo7::dbus::Service::new().await.map_err(|e| e.to_string())?;
    let collection = service.with_alias(oo7::dbus::Service::DEFAULT_COLLECTION).await.map_err(|e| e.to_string())?.ok_or("there is no default keyring")?;
    if collection.is_locked().await.map_err(|e| e.to_string())? {
        if !unlock {
            return Err("the keyring is locked".into());
        }
        collection.unlock(None).await.map_err(|e| e.to_string())?;
    }
    Ok(collection)
}

fn item_attributes<'a>(uuid: &'a str, setting: &'a str, key: &'a str) -> [(&'static str, &'a str); 4] {
    [("xdg:schema", KEYRING_SCHEMA), ("connection-uuid", uuid), ("setting-name", setting), ("setting-key", key)]
}

/// Saved values for every field, or `None` if any is missing.
async fn keyring_lookup(uuid: &str, setting: &str, fields: &[SecretField]) -> Option<Vec<(String, Zeroizing<String>)>> {
    let collection = collection(false).await.ok()?;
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

/// Saves every secret it can (each replaces its own item, so a retry
/// finishes the rest) and reports the first failure.
async fn keyring_store(uuid: &str, name: &str, secrets: &[(String, String, Zeroizing<String>)]) -> Result<(), String> {
    if secrets.is_empty() {
        return Ok(());
    }
    let collection = collection(true).await?;
    let mut first_error = None;
    for (setting, key, value) in secrets {
        let label = format!("Network secret for {name}/{setting}/{key}");
        if let Err(e) = collection.create_item(&label, &item_attributes(uuid, setting, key), oo7::Secret::text(value.as_str()), true, None).await {
            first_error.get_or_insert(format!("could not save {setting}.{key}: {e}"));
        }
    }
    first_error.map_or(Ok(()), Err)
}

/// Deletes every item it can (a retry finds only what is left) and reports
/// the first failure.
async fn keyring_delete(uuid: &str) -> Result<(), String> {
    let collection = collection(true).await?;
    let items = collection.search_items(&[("xdg:schema", KEYRING_SCHEMA), ("connection-uuid", uuid)]).await.map_err(|e| e.to_string())?;
    let mut first_error = None;
    for item in items {
        if let Err(e) = item.delete(None).await {
            first_error.get_or_insert(e.to_string());
        }
    }
    first_error.map_or(Ok(()), Err)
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
        // Registered before any waiting (the key file, the keyring), so
        // NetworkManager's cancel finds it; all of it counts against one
        // deadline.
        let deadline = std::time::Instant::now() + ANSWER_TIMEOUT;
        let ticket = self.shared.begin(connection_path.as_str(), &setting_name);
        let gone = |why: Stopped| {
            AgentError::AgentCanceled(match why {
                Stopped::Cancelled => "cancelled by NetworkManager".into(),
                Stopped::Deadline => "no answer in time".into(),
            })
        };
        if !self.shared.is_pending(ticket.id) {
            return Err(gone(Stopped::Cancelled));
        }
        let key_encrypted = match openvpn_key(&connection, &setting_name) {
            Some(path) => ticket.bounded(deadline, key_encrypted(path, KEY_READ_TIMEOUT)).await.map_err(gone)?,
            None => false,
        };
        let Some((fields, message)) = plan(&connection, &setting_name, &hints, request_new, key_encrypted) else {
            return Err(AgentError::NoSecrets(format!("nothing to ask for {setting_name}")));
        };
        let uuid = string(&connection, "connection", "uuid").unwrap_or_default();
        let owned_by_agent = fields.iter().all(|f| secret_flags(&connection, &setting_name, &f.key) & SECRET_AGENT_OWNED != 0);
        if owned_by_agent
            && !request_new
            && let Some(values) = ticket.bounded(deadline, keyring_lookup(&uuid, &setting_name, &fields)).await.map_err(gone)?
        {
            return Ok(secrets_reply(&setting_name, &values));
        }
        // REQUEST_NEW implies interaction (NetworkManager's flag contract).
        if flags & (GET_ALLOW_INTERACTION | GET_REQUEST_NEW) == 0 {
            return Err(AgentError::NoSecrets("no saved secrets and no interaction allowed".into()));
        }
        let (name, kind) = describe(&connection, &setting_name);
        let request = SecretRequest { id: 0, connection: name.clone(), kind, fields, retry: request_new, message };
        match self.shared.ask(ticket, request, deadline.saturating_duration_since(std::time::Instant::now())).await {
            Answer::Values(values) => {
                let keep: Vec<(String, String, Zeroizing<String>)> = values
                    .iter()
                    .filter(|(k, _)| {
                        let f = secret_flags(&connection, &setting_name, k);
                        f & SECRET_AGENT_OWNED != 0 && f & SECRET_NOT_SAVED == 0
                    })
                    .map(|(k, v)| (setting_name.clone(), k.clone(), v.clone()))
                    .collect();
                // Saving may wait on a keyring unlock prompt: never let it
                // hold NetworkManager's answer past its deadline. Its turn is
                // taken now, so a later SaveSecrets / DeleteSecrets lands
                // after it.
                if !keep.is_empty() {
                    let (shared, turn) = (self.shared.clone(), self.shared.schedule());
                    crate::runtime::spawn("network-secret-save", async move {
                        if let Err(e) = shared.persist(turn, || keyring_store(&uuid, &name, &keep)).await {
                            tracing::warn!("network secrets: not kept in the keyring ({e})");
                        }
                    });
                }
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
        let secrets = agent_owned(&connection);
        let turn = self.shared.schedule();
        self.shared.persist(turn, || keyring_store(&uuid, &name, &secrets)).await.map_err(AgentError::Failed)
    }

    async fn delete_secrets(&self, #[zbus(connection)] bus: &zbus::Connection, #[zbus(header)] header: zbus::message::Header<'_>, connection: Settings, _connection_path: OwnedObjectPath) -> Result<(), AgentError> {
        Self::check(bus, &header).await?;
        let uuid = string(&connection, "connection", "uuid").ok_or_else(|| AgentError::InvalidConnection("the connection has no UUID".into()))?;
        let turn = self.shared.schedule();
        self.shared.persist(turn, || keyring_delete(&uuid)).await.map_err(AgentError::Failed)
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
            let mut registered = status == AgentStatus::Registered;
            publish(&tx, &mut last, status).await;
            let Some(owners) = owners.as_mut() else {
                crate::runtime::sleep(REREGISTER_AFTER).await;
                continue;
            };
            // Wait for NetworkManager to (re)appear, or the retry timer while
            // not registered; its disappearance is published at once.
            loop {
                match next_owner_change(owners, (!registered).then_some(REREGISTER_AFTER)).await {
                    OwnerChange::Appeared => break,
                    OwnerChange::Vanished => {
                        registered = false;
                        publish(&tx, &mut last, AgentStatus::Unavailable("NetworkManager is not running".into())).await;
                    }
                    OwnerChange::Ended => return,
                }
            }
        }
    });
    agent
}

/// Sends `status` to the UI when it changed.
async fn publish(tx: &async_channel::Sender<SecretEvent>, last: &mut Option<AgentStatus>, status: AgentStatus) {
    if last.as_ref() != Some(&status) {
        *last = Some(status.clone());
        crate::actor::send_event(tx, SecretEvent::Status(status), "network secrets").await;
    }
}

enum OwnerChange {
    /// NetworkManager appeared (or the retry timer fired).
    Appeared,
    Vanished,
    /// The name-owner stream ended: no more changes will come.
    Ended,
}

async fn next_owner_change<S: futures::Stream<Item = bool> + Unpin>(owners: &mut S, retry: Option<Duration>) -> OwnerChange {
    use futures::{FutureExt, StreamExt as _};
    let change = owners.next().map(|c| match c {
        Some(true) => OwnerChange::Appeared,
        Some(false) => OwnerChange::Vanished,
        None => OwnerChange::Ended,
    });
    match retry {
        Some(retry) => futures::select! {
            c = change.fuse() => c,
            _ = FutureExt::fuse(async_io::Timer::after(retry)) => OwnerChange::Appeared,
        },
        None => change.await,
    }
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
        assert_eq!(keys(plan(&psk, wsec, &[], false, false)), [("psk".into(), FieldKind::WifiPassword)]);
        let sae = conn(&[(wsec, "key-mgmt", ov("sae"))]);
        assert_eq!(keys(plan(&sae, wsec, &[], false, false)), [("psk".into(), FieldKind::Password)], "WPA3 passwords have no length rule");
        let wep = conn(&[(wsec, "key-mgmt", ov("none")), (wsec, "wep-tx-keyidx", ov(2u32))]);
        assert_eq!(keys(plan(&wep, wsec, &[], false, false)), [("wep-key2".into(), FieldKind::WepKey)]);
        let leap = conn(&[(wsec, "key-mgmt", ov("ieee8021x")), (wsec, "auth-alg", ov("leap"))]);
        assert_eq!(keys(plan(&leap, wsec, &[], false, false)), [("leap-password".into(), FieldKind::Password)]);
        // OWE and enterprise have nothing to ask here.
        assert!(plan(&conn(&[(wsec, "key-mgmt", ov("owe"))]), wsec, &[], false, false).is_none());
        // NetworkManager's hints win.
        assert_eq!(keys(plan(&psk, wsec, &["wep-key0".into()], false, false)), [("wep-key0".into(), FieldKind::WepKey)]);
    }

    #[test]
    fn enterprise_vpn_and_mobile() {
        let peap = conn(&[("802-1x", "eap", ov(vec!["peap".to_string()]))]);
        assert_eq!(keys(plan(&peap, "802-1x", &[], false, false)), [("password".into(), FieldKind::Password)]);
        let tls = conn(&[("802-1x", "eap", ov(vec!["tls".to_string()]))]);
        assert_eq!(keys(plan(&tls, "802-1x", &[], false, false)), [("private-key-password".into(), FieldKind::KeyPassword)]);
        let sim = conn(&[("802-1x", "eap", ov(vec!["sim".to_string()]))]);
        assert_eq!(keys(plan(&sim, "802-1x", &[], false, false)), [("pin".into(), FieldKind::Pin)], "EAP-SIM needs the PIN");
        let inner_tls = conn(&[("802-1x", "eap", ov(vec!["ttls".to_string()])), ("802-1x", "phase2-autheap", ov("tls"))]);
        assert_eq!(keys(plan(&inner_tls, "802-1x", &[], false, false)), [("phase2-private-key-password".into(), FieldKind::KeyPassword)]);

        // An imported .ovpn with an encrypted key and no flags still asks.
        let dir = tempfile::tempdir().unwrap();
        let key = dir.path().join("client.key");
        std::fs::write(&key, "-----BEGIN ENCRYPTED PRIVATE KEY-----\n").unwrap();
        let data = HashMap::from([("connection-type".to_string(), "tls".to_string()), ("key".to_string(), key.display().to_string())]);
        let ovpn = conn(&[("vpn", "service-type", ov(OPENVPN_SERVICE)), ("vpn", "data", ov(data.clone()))]);
        let path = openvpn_key(&ovpn, "vpn").expect("TLS mode with a key file");
        let encrypted = crate::runtime::block_on(key_encrypted(path.clone(), KEY_READ_TIMEOUT));
        assert_eq!(keys(plan(&ovpn, "vpn", &[], false, encrypted)), [("cert-pass".into(), FieldKind::CertPassword)]);
        std::fs::write(&key, "-----BEGIN PRIVATE KEY-----\n").unwrap();
        let encrypted = crate::runtime::block_on(key_encrypted(path, KEY_READ_TIMEOUT));
        assert!(plan(&ovpn, "vpn", &[], false, encrypted).is_none(), "a plain key needs nothing");
        assert!(!crate::runtime::block_on(key_encrypted(dir.path().join("missing").display().to_string(), KEY_READ_TIMEOUT)));
        assert_eq!(openvpn_key(&ovpn, "802-1x"), None);
        let mut both = data;
        both.insert("connection-type".into(), "password-tls".into());
        let ovpn = conn(&[("vpn", "service-type", ov(OPENVPN_SERVICE)), ("vpn", "data", ov(both))]);
        assert_eq!(keys(plan(&ovpn, "vpn", &[], false, false)), [("password".into(), FieldKind::Password)]);
        let data = HashMap::from([("password-flags".to_string(), "1".to_string()), ("cert-pass-flags".to_string(), "0".to_string()), ("proxy-password-flags".to_string(), "4".to_string()), ("remote".to_string(), "vpn.example".to_string())]);
        let saved = HashMap::from([("cert-pass".to_string(), "x".to_string())]);
        let vpn = conn(&[("vpn", "data", ov(data)), ("vpn", "secrets", ov(saved))]);
        assert_eq!(keys(plan(&vpn, "vpn", &[], false, false)), [("password".into(), FieldKind::Password)], "saved and optional secrets are skipped");
        assert_eq!(keys(plan(&vpn, "vpn", &[], true, false)), [("cert-pass".into(), FieldKind::CertPassword), ("password".into(), FieldKind::Password)]);
        let hinted = plan(&vpn, "vpn", &["x-vpn-message:Enter your token".into(), "otp".into()], false, false).unwrap();
        assert_eq!(hinted.1.as_deref(), Some("Enter your token"));
        assert_eq!(hinted.0, [SecretField { key: "otp".into(), kind: FieldKind::Other }]);
        assert_eq!(keys(plan(&Settings::new(), "gsm", &[], false, false)), [("password".into(), FieldKind::Password)]);
        assert!(plan(&Settings::new(), "wireguard", &["peers.abc.preshared-key".into()], false, false).is_none());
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

        // The four WEP slots share one flags property.
        let wep = conn(&[(wsec, "wep-key2", ov("abcde")), (wsec, "wep-key-flags", ov(1u32)), (wsec, "key-mgmt", ov("none"))]);
        assert_eq!(secret_flags(&wep, wsec, "wep-key2"), SECRET_AGENT_OWNED);
        let owned = agent_owned(&wep);
        assert_eq!(owned.iter().map(|(_, k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(), [("wep-key2", "abcde")]);
        let wep_not_saved = conn(&[(wsec, "wep-key0", ov("abcde")), (wsec, "wep-key-flags", ov(3u32))]);
        assert!(agent_owned(&wep_not_saved).is_empty());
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
        let ask = std::thread::spawn(move || crate::runtime::block_on(s2.ask(s2.begin("/c/1", "802-11-wireless-security"), r2, ANSWER_TIMEOUT)));
        let SecretEvent::Request(req) = crate::runtime::block_on(events.recv()).unwrap() else { panic!("expected a request") };
        shared.answer(SecretReply::Cancel(req.id + 100));
        shared.answer(SecretReply::Values(req.id, vec![("psk".into(), Zeroizing::new("hunter22".into()))]));
        assert!(matches!(ask.join().unwrap(), Answer::Values(v) if v[0].1.as_str() == "hunter22"));

        // NetworkManager's cancel ends the matching request only.
        let (s3, r3) = (shared.clone(), request.clone());
        let ask = std::thread::spawn(move || crate::runtime::block_on(s3.ask(s3.begin("/c/2", "802-11-wireless-security"), r3, ANSWER_TIMEOUT)));
        let SecretEvent::Request(req) = crate::runtime::block_on(events.recv()).unwrap() else { panic!("expected a request") };
        shared.cancel("/c/2", "802-1x");
        assert_eq!(shared.pending.lock().len(), 1);
        shared.cancel("/c/2", "802-11-wireless-security");
        assert!(matches!(ask.join().unwrap(), Answer::Gone));
        assert_eq!(crate::runtime::block_on(events.recv()).unwrap(), SecretEvent::Cancelled(req.id));

        // The user's cancel is not NetworkManager's.
        let s4 = shared.clone();
        let ask = std::thread::spawn(move || crate::runtime::block_on(s4.ask(s4.begin("/c/3", "vpn"), request, ANSWER_TIMEOUT)));
        let SecretEvent::Request(req) = crate::runtime::block_on(events.recv()).unwrap() else { panic!("expected a request") };
        shared.answer(SecretReply::Cancel(req.id));
        assert!(matches!(ask.join().unwrap(), Answer::UserCanceled));
        assert!(shared.pending.lock().is_empty(), "finished requests leave nothing behind");
    }

    /// Keyring writes run in the order they were scheduled, whatever order
    /// their tasks run in, and none is dropped.
    #[test]
    fn keyring_writes_keep_their_order() {
        let (tx, _events) = async_channel::bounded(EVENT_QUEUE);
        let shared = Shared::new(tx);
        let log = Mutex::new(Vec::new());
        let write = |what: &'static str| {
            let log = &log;
            move || async move {
                log.lock().push(what);
                Ok(())
            }
        };
        // GetSecrets' background save (cert-pass and password), a retry's
        // save of the password alone, then DeleteSecrets, awaited in reverse:
        // all run, in order, so nothing deleted comes back and cert-pass is
        // not lost to the narrower save.
        let (both, password, delete) = (shared.schedule(), shared.schedule(), shared.schedule());
        let ((d, p), b) = crate::runtime::block_on(futures::future::join(
            futures::future::join(shared.persist(delete, write("delete")), shared.persist(password, write("password"))),
            shared.persist(both, write("cert-pass+password")),
        ));
        assert!(d.is_ok() && p.is_ok() && b.is_ok());
        assert_eq!(*log.lock(), ["cert-pass+password", "password", "delete"]);
    }

    /// The lookup before the dialog gives up at the request's deadline and
    /// on NetworkManager's cancel.
    #[test]
    fn waits_before_the_dialog_are_bounded() {
        let (tx, _events) = async_channel::bounded(EVENT_QUEUE);
        let shared = Shared::new(tx);
        let ticket = shared.begin("/c/1", "vpn");
        let soon = std::time::Instant::now() + Duration::from_millis(20);
        assert_eq!(crate::runtime::block_on(ticket.bounded(soon, futures::future::pending::<()>())), Err(Stopped::Deadline));
        assert_eq!(crate::runtime::block_on(ticket.bounded(soon, async { 7 })), Ok(7), "ready work still finishes");
        shared.cancel("/c/1", "vpn");
        let later = std::time::Instant::now() + ANSWER_TIMEOUT;
        assert_eq!(crate::runtime::block_on(ticket.bounded(later, futures::future::pending::<()>())), Err(Stopped::Cancelled));
    }

    /// A cancel that lands while the keyring is read (before the dialog)
    /// keeps the dialog from ever showing; the next request is new.
    #[test]
    fn cancelled_before_shown_is_never_shown() {
        let (tx, events) = async_channel::bounded(EVENT_QUEUE);
        let shared = Shared::new(tx);
        let request = SecretRequest { id: 0, connection: "Home".into(), kind: SecretKind::Wifi { ssid: "Home".into() }, fields: vec![], retry: false, message: None };
        let ticket = shared.begin("/c/1", "802-11-wireless-security");
        let first = ticket.id;
        shared.cancel("/c/1", "802-11-wireless-security");
        assert!(matches!(crate::runtime::block_on(shared.ask(ticket, request, ANSWER_TIMEOUT)), Answer::Gone));
        assert!(events.try_recv().is_err(), "nothing reached the UI");
        let again = shared.begin("/c/1", "802-11-wireless-security");
        assert_ne!(again.id, first);
        drop(again);
        assert!(shared.pending.lock().is_empty());
    }
}
