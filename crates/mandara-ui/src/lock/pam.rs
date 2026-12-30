//! Password checks through the system's PAM stack.
//!
//! libpam is a system library (like libc): it is loaded at runtime with
//! `dlopen("libpam.so.0")` and driven through a tiny hand-written binding of
//! the calls a screen locker needs (`pam_start`, `pam_authenticate`,
//! `pam_setcred`, `pam_end`) — no build-time headers, no extra crate, and
//! the shell still starts on a machine without PAM.
//!
//! The account stack (`pam_acct_mgmt`) is deliberately not consulted: you
//! are already logged in, and the password proves who you are, which is all
//! a lock screen needs (swaylock and hyprlock do the same). A service file
//! without `account` lines falls back to PAM's `other` service, `pam_deny`
//! on most distributions, so checking it refused every correct password.
//!
//! The service is `/etc/pam.d/mandara-lock` when installed (see
//! `packaging/pam/mandara-lock`), else `login`, which every distribution
//! ships and which runs the normal `pam_unix` (+ `pam_faillock`) auth stack.
//!
//! Authentication runs on a worker thread ([`AuthWorker`]) so a slow PAM
//! module (fingerprint, LDAP, the deliberate `pam_unix` failure delay) never
//! stalls the lock screen's frames.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::sync::mpsc::{Receiver, SendError, Sender, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use mandara_i18n::{t, tf};
use zeroize::{Zeroize, Zeroizing};

/// Upper bound on PAM messages per attempt, stopping a buggy or looping PAM
/// module from running forever.
const MAX_CONVERSATION_MESSAGES: usize = 64;

/// A password or prompt answer on its way to the worker. [`Zeroizing`] wipes
/// the whole allocation when it is dropped, also when the worker thread unwinds.
pub type Secret = Zeroizing<String>;

pub const PAM_SUCCESS: c_int = 0;
pub const PAM_PROMPT_ECHO_OFF: c_int = 1;
pub const PAM_PROMPT_ECHO_ON: c_int = 2;
pub const PAM_ERROR_MSG: c_int = 3;
pub const PAM_TEXT_INFO: c_int = 4;
pub const PAM_BUF_ERR: c_int = 5;
pub const PAM_PERM_DENIED: c_int = 6;
pub const PAM_AUTH_ERR: c_int = 7;
pub const PAM_MAXTRIES: c_int = 11;
pub const PAM_NEW_AUTHTOK_REQD: c_int = 12;
pub const PAM_ACCT_EXPIRED: c_int = 13;
pub const PAM_CONV_ERR: c_int = 19;
pub const PAM_REFRESH_CRED: c_int = 0x0010;

/// `struct pam_message`.
#[repr(C)]
pub struct PamMessage {
    pub msg_style: c_int,
    pub msg: *const c_char,
}

/// `struct pam_response`.
#[repr(C)]
pub struct PamResponse {
    pub resp: *mut c_char,
    pub resp_retcode: c_int,
}

type ConvFn = unsafe extern "C" fn(c_int, *mut *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int;

/// `struct pam_conv`.
#[repr(C)]
pub struct PamConv {
    pub conv: Option<ConvFn>,
    pub appdata_ptr: *mut c_void,
}

/// One message from a PAM module.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Prompt<'a> {
    /// Ask for a secret (password) — input not echoed.
    Secret(&'a str),
    /// Ask for visible input (user name, OTP on some setups).
    Visible(&'a str),
    Error(&'a str),
    Info(&'a str),
}

/// Answers PAM's questions. `Ok(None)` acknowledges a message, `Err(())`
/// aborts the conversation (PAM then fails with `PAM_CONV_ERR`).
pub trait Conversation {
    #[allow(clippy::result_unit_err, reason = "PAM's conversation has one failure, PAM_CONV_ERR; there is nothing to carry")]
    fn answer(&mut self, prompt: Prompt<'_>) -> Result<Option<Secret>, ()>;

    /// Whether this conversation starts with a pre-typed secret (password
    /// submission) rather than a passwordless biometric attempt.
    fn has_initial_secret(&self) -> bool {
        true
    }
}

/// Overwrites a secret's bytes before it is dropped.
pub fn wipe(s: &mut String) {
    s.zeroize();
}

pub fn clean_pam_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PamPrompt {
    pub secret: bool,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthEvent {
    Message { text: String, is_error: bool },
    Prompt(PamPrompt),
    Done(AuthResult),
}

/// Answers the first prompt with the password; collects module messages
/// (e.g. pam_faillock's "account locked" notice) for the UI. A second
/// prompt (OTP, new password) is not supported and fails the attempt.
pub struct PasswordConversation {
    password: Option<Secret>,
    started_with_secret: bool,
    /// `(text, is_error)`.
    pub messages: Vec<(String, bool)>,
}

impl PasswordConversation {
    pub fn new(password: &str) -> Self {
        Self { password: Some(Zeroizing::new(password.to_string())), started_with_secret: true, messages: Vec::new() }
    }
}

impl Conversation for PasswordConversation {
    fn has_initial_secret(&self) -> bool {
        self.started_with_secret
    }

    fn answer(&mut self, prompt: Prompt<'_>) -> Result<Option<Secret>, ()> {
        match prompt {
            Prompt::Secret(_) | Prompt::Visible(_) => self.password.take().map(Some).ok_or(()),
            Prompt::Error(m) => {
                let text = clean_pam_text(m);
                if !text.is_empty() {
                    self.messages.push((text, true));
                }
                Ok(None)
            }
            Prompt::Info(m) => {
                let text = clean_pam_text(m);
                if !text.is_empty() {
                    self.messages.push((text, false));
                }
                Ok(None)
            }
        }
    }
}

enum PromptReply {
    Answer(Secret),
    Cancel,
}

struct InteractiveConversation {
    attempt: u64,
    started_with_secret: bool,
    initial_secret: Option<Secret>,
    events: Sender<(u64, AuthEvent)>,
    replies: Receiver<PromptReply>,
    messages: Vec<(String, bool)>,
    seen_messages: usize,
}

impl InteractiveConversation {
    fn new(attempt: u64, initial_secret: Option<Secret>, events: Sender<(u64, AuthEvent)>, replies: Receiver<PromptReply>) -> Self {
        Self {
            attempt,
            started_with_secret: initial_secret.is_some(),
            initial_secret,
            events,
            replies,
            messages: Vec::new(),
            seen_messages: 0,
        }
    }

    fn take_messages(&mut self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.messages)
    }
}

impl Conversation for InteractiveConversation {
    fn has_initial_secret(&self) -> bool {
        self.started_with_secret
    }

    fn answer(&mut self, prompt: Prompt<'_>) -> Result<Option<Secret>, ()> {
        self.seen_messages += 1;
        if self.seen_messages > MAX_CONVERSATION_MESSAGES {
            self.initial_secret = None;
            self.messages.clear();
            return Err(());
        }
        match prompt {
            Prompt::Info(raw) | Prompt::Error(raw) => {
                let is_error = matches!(prompt, Prompt::Error(_));
                let text = clean_pam_text(raw);
                if !text.is_empty() {
                    self.messages.push((text.clone(), is_error));
                    if self.events.send((self.attempt, AuthEvent::Message { text, is_error })).is_err() {
                        self.initial_secret = None;
                        return Err(());
                    }
                }
                Ok(None)
            }
            Prompt::Secret(_) if self.initial_secret.is_some() => Ok(self.initial_secret.take()),
            Prompt::Secret(raw) | Prompt::Visible(raw) => {
                self.initial_secret = None;
                let secret = matches!(prompt, Prompt::Secret(_));
                let message = clean_pam_text(raw);
                if self.events.send((self.attempt, AuthEvent::Prompt(PamPrompt { secret, message }))).is_err() {
                    return Err(());
                }
                match self.replies.recv() {
                    Ok(PromptReply::Answer(answer)) => {
                        self.messages.clear();
                        Ok(Some(answer))
                    }
                    Ok(PromptReply::Cancel) | Err(_) => Err(()),
                }
            }
        }
    }
}

struct ResponseGuard {
    ptr: *mut PamResponse,
    filled: usize,
}

impl ResponseGuard {
    fn disarm(mut self) -> *mut PamResponse {
        let ptr = self.ptr;
        self.ptr = std::ptr::null_mut();
        self.filled = 0;
        ptr
    }
}

impl Drop for ResponseGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            // SAFETY: `ptr` was allocated with `calloc` in `conversation_trampoline`
            // and the first `filled` entries hold either null or `strdup` strings.
            unsafe { free_responses(self.ptr, self.filled) };
        }
    }
}

/// The C conversation callback. `appdata` points at a `&mut dyn
/// Conversation`. Responses are allocated with `calloc` / `strdup` because
/// PAM frees them with `free`.
///
/// # Safety
/// Called by libpam with a valid message array of `num_msg` entries, a
/// writable `resp` and the `appdata` installed by [`PamAuthenticator`].
pub unsafe extern "C" fn conversation_trampoline(num_msg: c_int, msg: *mut *const PamMessage, resp: *mut *mut PamResponse, appdata: *mut c_void) -> c_int {
    if !resp.is_null() {
        unsafe { *resp = std::ptr::null_mut() };
    }
    if num_msg <= 0 || msg.is_null() || resp.is_null() || appdata.is_null() {
        return PAM_CONV_ERR;
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: see the function contract.
        let conv = unsafe { &mut **(appdata as *mut &mut dyn Conversation) };
        let n = num_msg as usize;
        let replies = unsafe { libc::calloc(n, std::mem::size_of::<PamResponse>()) } as *mut PamResponse;
        if replies.is_null() {
            return PAM_BUF_ERR;
        }
        let mut guard = ResponseGuard { ptr: replies, filled: 0 };
        for i in 0..n {
            // Linux-PAM passes an array of pointers to messages.
            let msg_ptr = unsafe { *msg.add(i) };
            if msg_ptr.is_null() {
                return PAM_CONV_ERR;
            }
            let m = unsafe { &*msg_ptr };
            if !matches!(m.msg_style, PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON | PAM_ERROR_MSG | PAM_TEXT_INFO) {
                return PAM_CONV_ERR;
            }
            let text = if m.msg.is_null() { String::new() } else { unsafe { CStr::from_ptr(m.msg) }.to_string_lossy().into_owned() };
            let prompt = match m.msg_style {
                PAM_PROMPT_ECHO_OFF => Prompt::Secret(&text),
                PAM_PROMPT_ECHO_ON => Prompt::Visible(&text),
                PAM_ERROR_MSG => Prompt::Error(&text),
                PAM_TEXT_INFO => Prompt::Info(&text),
                _ => unreachable!(),
            };
            match conv.answer(prompt) {
                Ok(Some(answer)) => {
                    let c = match CString::new(answer.as_bytes()) {
                        Ok(c) => c,
                        Err(err) => {
                            let mut leaked = err.into_vec();
                            leaked.zeroize();
                            return PAM_CONV_ERR;
                        }
                    };
                    drop(answer);
                    let dup = unsafe { libc::strdup(c.as_ptr()) };
                    // Wipe our temporary copy too.
                    let mut bytes = c.into_bytes_with_nul();
                    bytes.zeroize();
                    if dup.is_null() {
                        return PAM_BUF_ERR;
                    }
                    unsafe { (*replies.add(i)).resp = dup };
                    guard.filled = i + 1;
                }
                Ok(None) => {}
                Err(()) => return PAM_CONV_ERR,
            }
        }
        unsafe { *resp = guard.disarm() };
        PAM_SUCCESS
    }));
    result.unwrap_or(PAM_CONV_ERR)
}

/// Frees the first `filled` responses (wiping them) and the array.
///
/// # Safety
/// `replies` must come from `calloc` for at least `filled` entries, with each
/// non-null `resp` pointer allocated by `strdup` / `malloc`.
unsafe fn free_responses(replies: *mut PamResponse, filled: usize) {
    for i in 0..filled {
        let r = unsafe { (*replies.add(i)).resp };
        if !r.is_null() {
            unsafe {
                let len = libc::strlen(r);
                for offset in 0..len {
                    std::ptr::write_volatile(r.add(offset), 0);
                }
                libc::free(r as *mut c_void);
            }
        }
    }
    unsafe { libc::free(replies as *mut c_void) };
}

// ─────────────────────────── libpam loading ───────────────────────────

type StartFn = unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *mut *mut c_void) -> c_int;
type StartConfdirFn = unsafe extern "C" fn(*const c_char, *const c_char, *const PamConv, *const c_char, *mut *mut c_void) -> c_int;
type HandleFn = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type StrErrorFn = unsafe extern "C" fn(*mut c_void, c_int) -> *const c_char;

struct LibPam {
    start: StartFn,
    /// Linux-PAM 1.4+.
    start_confdir: Option<StartConfdirFn>,
    authenticate: HandleFn,
    setcred: HandleFn,
    end: HandleFn,
    strerror: StrErrorFn,
}

// SAFETY: plain function pointers into a library that is never unloaded.
unsafe impl Send for LibPam {}
unsafe impl Sync for LibPam {}

fn libpam() -> Result<&'static LibPam, String> {
    static LIB: OnceLock<Result<LibPam, String>> = OnceLock::new();
    LIB.get_or_init(|| {
        // SAFETY: dlopen/dlsym with NUL-terminated names; the handle is kept
        // for the life of the process.
        unsafe {
            let handle = libc::dlopen(c"libpam.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL);
            if handle.is_null() {
                return Err(t("PAM is not available on this system (libpam.so.0 not found)").to_string());
            }
            let sym = |name: &CStr| -> Result<*mut c_void, String> {
                let p = libc::dlsym(handle, name.as_ptr());
                if p.is_null() { Err(format!("libpam lacks {}", name.to_string_lossy())) } else { Ok(p) }
            };
            Ok(LibPam {
                start: std::mem::transmute::<*mut c_void, StartFn>(sym(c"pam_start")?),
                start_confdir: sym(c"pam_start_confdir").ok().map(|p| std::mem::transmute::<*mut c_void, StartConfdirFn>(p)),
                authenticate: std::mem::transmute::<*mut c_void, HandleFn>(sym(c"pam_authenticate")?),
                setcred: std::mem::transmute::<*mut c_void, HandleFn>(sym(c"pam_setcred")?),
                end: std::mem::transmute::<*mut c_void, HandleFn>(sym(c"pam_end")?),
                strerror: std::mem::transmute::<*mut c_void, StrErrorFn>(sym(c"pam_strerror")?),
            })
        }
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// The PAM service to authenticate against.
///
/// Shares [`super::pam_inspect::PAM_DIRS`] with Studio's read-only inspector so
/// Linux (`/etc/pam.d`, `/usr/lib/pam.d`) and FreeBSD (`/etc/pam.d`,
/// `/usr/local/etc/pam.d`) always agree on whether `mandara-lock` is active.
pub fn pam_service(exists: impl Fn(&Path) -> bool) -> &'static str {
    if super::pam_inspect::PAM_DIRS
        .iter()
        .any(|dir| exists(&Path::new(dir).join(super::pam_inspect::LOCK_SERVICE)))
    {
        super::pam_inspect::LOCK_SERVICE
    } else {
        super::pam_inspect::FALLBACK_SERVICE
    }
}

// ─────────────────────────── authenticators ───────────────────────────

/// Result of one attempt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthResult {
    pub ok: bool,
    /// Short, translated reason on failure.
    pub error: Option<String>,
    /// Messages from PAM modules, `(text, is_error)`.
    pub messages: Vec<(String, bool)>,
}

pub trait Authenticator: Send {
    fn authenticate(&mut self, user: &str, conv: &mut dyn Conversation) -> AuthResult;
}

/// Real authentication through libpam.
pub struct PamAuthenticator {
    pub service: String,
    /// Read the service from this directory instead of `/etc/pam.d`
    /// (`pam_start_confdir`; tests only).
    pub confdir: Option<std::path::PathBuf>,
}

impl PamAuthenticator {
    pub fn system() -> Self {
        Self { service: pam_service(|p| p.exists()).to_string(), confdir: None }
    }
}

fn describe(code: c_int) -> String {
    match code {
        PAM_AUTH_ERR => t("Wrong password").to_string(),
        PAM_MAXTRIES => t("Too many attempts — try again later").to_string(),
        PAM_ACCT_EXPIRED => t("Your account has expired").to_string(),
        PAM_PERM_DENIED => t("Access denied").to_string(),
        PAM_CONV_ERR => t("Authentication could not continue").to_string(),
        _ => tf("Authentication failed (PAM error {code})", &[("code", &code)]),
    }
}

impl Authenticator for PamAuthenticator {
    fn authenticate(&mut self, user: &str, conv: &mut dyn Conversation) -> AuthResult {
        let lib = match libpam() {
            Ok(lib) => lib,
            Err(e) => return AuthResult { ok: false, error: Some(e), messages: Vec::new() },
        };
        let (Ok(service), Ok(user_c)) = (CString::new(self.service.as_str()), CString::new(user)) else {
            return AuthResult { ok: false, error: Some(t("Invalid user name").into()), messages: Vec::new() };
        };
        let mut dyn_conv: &mut dyn Conversation = conv;
        let pam_conv = PamConv { conv: Some(conversation_trampoline), appdata_ptr: &mut dyn_conv as *mut &mut dyn Conversation as *mut c_void };
        let mut handle: *mut c_void = std::ptr::null_mut();
        let confdir = match self.confdir.as_ref().map(|d| CString::new(d.as_os_str().as_encoded_bytes())) {
            Some(Ok(dir)) => Some(dir),
            Some(Err(_)) => return AuthResult { ok: false, error: Some("invalid PAM configuration directory".into()), messages: Vec::new() },
            None => None,
        };
        // SAFETY: valid C strings; `pam_conv` and `dyn_conv` outlive the handle
        // (pam_end is called below before they drop).
        let mut rc = match (&confdir, lib.start_confdir) {
            (Some(dir), Some(start_confdir)) => unsafe { start_confdir(service.as_ptr(), user_c.as_ptr(), &pam_conv, dir.as_ptr(), &mut handle) },
            (Some(_), None) => return AuthResult { ok: false, error: Some("libpam lacks pam_start_confdir".into()), messages: Vec::new() },
            (None, _) => unsafe { (lib.start)(service.as_ptr(), user_c.as_ptr(), &pam_conv, &mut handle) },
        };
        if rc != PAM_SUCCESS || handle.is_null() {
            return AuthResult { ok: false, error: Some(tf("Could not start PAM ({code})", &[("code", &rc)])), messages: Vec::new() };
        }
        rc = unsafe { (lib.authenticate)(handle, 0) };
        if rc == PAM_SUCCESS {
            // Refresh Kerberos tickets & co; failures are harmless.
            unsafe { (lib.setcred)(handle, PAM_REFRESH_CRED) };
        }
        let detail = if rc == PAM_SUCCESS {
            None
        } else {
            let s = unsafe { (lib.strerror)(handle, rc) };
            let raw = if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned() };
            tracing::info!("lock: PAM ({}) refused: {raw} ({rc})", self.service);
            Some(describe(rc))
        };
        unsafe { (lib.end)(handle, rc) };
        AuthResult { ok: rc == PAM_SUCCESS, error: detail, messages: Vec::new() }
    }
}

/// Scripted biometric preview outcome for `mandara lock --demo --demo-scan`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DemoScanMode {
    /// Stay in the scanning state until cancelled or timed out.
    Scan,
    /// Scan briefly, then succeed without a password.
    Match,
    /// Scan briefly, report a miss, then hand over to the demo password prompt.
    Miss,
}

type CancelSignal = Arc<(Mutex<bool>, Condvar)>;

/// Cancellation handle shared between [`super::LockScreen`] and
/// [`DemoAuthenticator`] so simulated biometric waits wake and exit
/// immediately on cancel or drop instead of sleeping out their full delay.
#[derive(Clone)]
pub(super) struct DemoCancel {
    current: Arc<Mutex<CancelSignal>>,
}

impl Default for DemoCancel {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoCancel {
    pub(super) fn new() -> Self {
        Self { current: Arc::new(Mutex::new(Arc::new((Mutex::new(false), Condvar::new())))) }
    }

    /// Atomically installs a fresh uncancelled signal for the next scan, then
    /// marks the previous signal cancelled and wakes any sleeping worker
    /// holding it. Pairs with [`AuthWorker::abandon`] so any subsequent worker
    /// snapshots the fresh signal.
    pub(super) fn cancel(&self) {
        let old = {
            let mut slot = self.current.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *slot, Arc::new((Mutex::new(false), Condvar::new())))
        };
        let mut cancelled = old.0.lock().unwrap_or_else(PoisonError::into_inner);
        *cancelled = true;
        old.1.notify_all();
    }

    /// Captures the active generation's signal for one worker instance.
    fn snapshot(&self) -> CancelSignal {
        Arc::clone(&self.current.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn wait_signal(signal: &CancelSignal, duration: Duration) -> bool {
    let mut cancelled = signal.0.lock().unwrap_or_else(PoisonError::into_inner);
    if *cancelled {
        return true;
    }
    if duration.is_zero() {
        return false;
    }
    let deadline = Instant::now() + duration;
    while !*cancelled {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (guard, timeout) = signal.1.wait_timeout(cancelled, remaining).unwrap_or_else(PoisonError::into_inner);
        cancelled = guard;
        if timeout.timed_out() {
            break;
        }
    }
    *cancelled
}

/// `mandara lock --demo`: accepts any non-empty password after a short,
/// realistic delay, and simulates a biometric scan when started without an
/// initial password. Never used for a real lock.
pub struct DemoAuthenticator {
    delay: Duration,
    scan_delay: Duration,
    scan: Option<DemoScanMode>,
    cancel: Option<CancelSignal>,
}

impl DemoAuthenticator {
    pub fn new(delay: Duration) -> Self {
        Self { delay, scan_delay: Duration::ZERO, scan: None, cancel: None }
    }

    /// Captures `cancel.snapshot()` synchronously at construction (on the UI
    /// thread inside [`AuthWorker::spawn_link`]); [`DemoCancel::cancel`] pairs
    /// with [`AuthWorker::abandon`] so any subsequent worker snapshots the
    /// fresh uncancelled signal.
    pub(super) fn with_scan(delay: Duration, scan_delay: Duration, scan: Option<DemoScanMode>, cancel: Option<&DemoCancel>) -> Self {
        Self { delay, scan_delay, scan, cancel: cancel.map(DemoCancel::snapshot) }
    }
}

impl Authenticator for DemoAuthenticator {
    fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
        if !conv.has_initial_secret() {
            let mode = self.scan.unwrap_or(DemoScanMode::Match);
            let cancelled = match &self.cancel {
                Some(signal) => wait_signal(signal, self.scan_delay),
                None => {
                    if !self.scan_delay.is_zero() {
                        std::thread::sleep(self.scan_delay);
                    }
                    false
                }
            };
            if cancelled {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            }
            match mode {
                DemoScanMode::Scan => {
                    return AuthResult {
                        ok: false,
                        error: Some(t("Couldn't verify. Enter your password.").into()),
                        messages: Vec::new(),
                    };
                }
                DemoScanMode::Match => {
                    return AuthResult { ok: true, error: None, messages: Vec::new() };
                }
                DemoScanMode::Miss => {
                    if conv.answer(Prompt::Error(t("Couldn't verify. Enter your password."))).is_err() {
                        return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
                    }
                }
            }
        }

        let answer = match conv.answer(Prompt::Secret("Password: ")) {
            Ok(answer) => answer,
            Err(()) => return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() },
        };
        if !self.delay.is_zero() {
            std::thread::sleep(self.delay);
        }
        if answer.as_deref().is_some_and(|password| !password.is_empty()) {
            AuthResult { ok: true, error: None, messages: Vec::new() }
        } else {
            AuthResult { ok: false, error: Some(t("Wrong password").into()), messages: Vec::new() }
        }
    }
}

// ───────────────────────────── the worker ─────────────────────────────

/// Builds the authenticator a worker thread runs; called again whenever a
/// worker has to be replaced.
type MakeAuthenticator = Box<dyn Fn() -> Box<dyn Authenticator> + Send + Sync>;

/// Where an attempt stands (see [`AuthWorker::poll`]).
#[derive(Debug, PartialEq, Eq)]
pub enum AuthPoll {
    /// No new event yet.
    Pending,
    /// A live message, follow-up prompt or final result from the active attempt.
    Event(AuthEvent),
    /// The worker ended without answering (its thread panicked): the attempt
    /// is lost and the next one needs a new worker.
    Lost,
}

struct AuthJob {
    attempt: u64,
    user: String,
    initial_secret: Option<Secret>,
    replies: Receiver<PromptReply>,
}

/// The channels and active-attempt state for one worker thread.
struct Link {
    jobs: Sender<AuthJob>,
    events: Receiver<(u64, AuthEvent)>,
    active_reply: Option<Sender<PromptReply>>,
    active_attempt: u64,
    awaiting_reply: bool,
    done: bool,
}

/// Runs attempts on a dedicated thread; events are polled from the UI loop.
///
/// The thread starts with the first attempt, so an idle lock screen holds
/// none and nothing can fail while the screen is going up. A worker is
/// replaced, never repaired: [`Self::abandon`] cancels any paused prompt and
/// drops the link to a stuck or dead one, and the next attempt starts a fresh
/// thread. An abandoned thread ends by itself once its PAM call returns; its
/// late events and answer go nowhere because its channels are dropped and each
/// attempt carries a unique id.
pub struct AuthWorker {
    make: MakeAuthenticator,
    link: Option<Link>,
    next_attempt: u64,
}

impl AuthWorker {
    /// A worker that runs the authenticators `make` builds.
    pub fn new(make: impl Fn() -> Box<dyn Authenticator> + Send + Sync + 'static) -> Self {
        Self { make: Box::new(make), link: None, next_attempt: 1 }
    }

    fn spawn_link(&self) -> std::io::Result<Link> {
        let (jobs, job_rx) = channel::<AuthJob>();
        let (event_tx, events) = channel::<(u64, AuthEvent)>();
        let mut auth = (self.make)();
        std::thread::Builder::new().name("mandara-lock-auth".into()).spawn(move || {
            while let Ok(job) = job_rx.recv() {
                let mut conv = InteractiveConversation::new(job.attempt, job.initial_secret, event_tx.clone(), job.replies);
                let mut result = auth.authenticate(&job.user, &mut conv);
                let mut messages = conv.take_messages();
                messages.extend(result.messages);
                result.messages = messages;
                drop(conv);
                if event_tx.send((job.attempt, AuthEvent::Done(result))).is_err() {
                    break;
                }
            }
        })?;
        Ok(Link { jobs, events, active_reply: None, active_attempt: 0, awaiting_reply: false, done: true })
    }

    /// Starts an attempt. Any initial secret is moved to the worker and wiped
    /// there (or here, when it cannot be handed over). A worker that ended
    /// since the last attempt is replaced once before giving up.
    pub fn start(&mut self, user: &str, initial_secret: Option<Secret>) -> std::io::Result<()> {
        if self.link.as_ref().is_some_and(|link| !link.done) {
            self.abandon();
        }
        let attempt = self.next_attempt;
        self.next_attempt += 1;
        let (reply_tx, reply_rx) = channel::<PromptReply>();
        let mut job = AuthJob { attempt, user: user.to_string(), initial_secret, replies: reply_rx };
        for _ in 0..2 {
            let mut link = match self.link.take() {
                Some(link) => link,
                None => self.spawn_link()?,
            };
            match link.jobs.send(job) {
                Ok(()) => {
                    link.active_reply = Some(reply_tx);
                    link.active_attempt = attempt;
                    link.awaiting_reply = false;
                    link.done = false;
                    self.link = Some(link);
                    return Ok(());
                }
                // The thread is gone: take the job back and start another.
                Err(SendError(back)) => job = back,
            }
        }
        Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the password check worker keeps ending"))
    }

    /// Starts an attempt with an already-typed password.
    pub fn submit(&mut self, user: &str, password: Secret) -> std::io::Result<()> {
        self.start(user, Some(password))
    }

    /// Starts an attempt with no pre-typed password (e.g. biometric or token check).
    pub fn start_passwordless(&mut self, user: &str) -> std::io::Result<()> {
        self.start(user, None)
    }

    /// Delivers the user's answer to the currently paused PAM prompt.
    pub fn respond(&mut self, answer: Secret) -> std::io::Result<()> {
        let Some(link) = &mut self.link else {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "no active authentication attempt"));
        };
        if link.done {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "authentication attempt already finished"));
        }
        if !link.awaiting_reply {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "no prompt waiting for an answer"));
        }
        let Some(reply_tx) = &link.active_reply else {
            return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "no prompt waiting for an answer"));
        };
        link.awaiting_reply = false;
        reply_tx
            .send(PromptReply::Answer(answer))
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "authentication worker disconnected"))
    }

    /// Where the running attempt stands.
    pub fn poll(&mut self) -> AuthPoll {
        let Some(link) = &mut self.link else { return AuthPoll::Pending };
        if link.done {
            return AuthPoll::Pending;
        }
        loop {
            match link.events.try_recv() {
                Ok((attempt, _)) if attempt != link.active_attempt => continue,
                Ok((_, AuthEvent::Done(result))) => {
                    link.done = true;
                    link.awaiting_reply = false;
                    link.active_reply = None;
                    return AuthPoll::Event(AuthEvent::Done(result));
                }
                Ok((_, AuthEvent::Prompt(prompt))) => {
                    link.awaiting_reply = true;
                    return AuthPoll::Event(AuthEvent::Prompt(prompt));
                }
                Ok((_, event)) => return AuthPoll::Event(event),
                Err(TryRecvError::Empty) => return AuthPoll::Pending,
                Err(TryRecvError::Disconnected) => {
                    link.done = true;
                    link.awaiting_reply = false;
                    link.active_reply = None;
                    return AuthPoll::Lost;
                }
            }
        }
    }

    /// Stops waiting for the running attempt (cancelled, timed out or lost).
    /// Any paused prompt is unblocked with `PAM_CONV_ERR`, and its late events
    /// or answer, if any ever come, are dropped with the old link.
    pub fn abandon(&mut self) {
        if let Some(mut link) = self.link.take()
            && let Some(reply_tx) = link.active_reply.take()
        {
            let _ = reply_tx.send(PromptReply::Cancel);
        }
    }
}

impl Drop for AuthWorker {
    fn drop(&mut self) {
        self.abandon();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Instant;

    /// Records prompts and answers from a script.
    struct Mock {
        answers: Vec<Result<Option<Secret>, ()>>,
        seen: Vec<String>,
    }

    impl Conversation for Mock {
        fn answer(&mut self, prompt: Prompt<'_>) -> Result<Option<Secret>, ()> {
            self.seen.push(format!("{prompt:?}"));
            self.answers.remove(0)
        }
    }

    fn call(conv: &mut dyn Conversation, messages: &[(c_int, &str)]) -> (c_int, Vec<Option<String>>) {
        let texts: Vec<CString> = messages.iter().map(|(_, m)| CString::new(*m).unwrap()).collect();
        let structs: Vec<PamMessage> = messages.iter().zip(&texts).map(|((style, _), text)| PamMessage { msg_style: *style, msg: text.as_ptr() }).collect();
        let mut ptrs: Vec<*const PamMessage> = structs.iter().map(|m| m as *const PamMessage).collect();
        let mut resp: *mut PamResponse = std::ptr::null_mut();
        let mut dyn_conv: &mut dyn Conversation = conv;
        let rc = unsafe {
            conversation_trampoline(messages.len() as c_int, ptrs.as_mut_ptr(), &mut resp, &mut dyn_conv as *mut &mut dyn Conversation as *mut c_void)
        };
        let mut out = Vec::new();
        if rc == PAM_SUCCESS {
            for i in 0..messages.len() {
                let r = unsafe { (*resp.add(i)).resp };
                out.push((!r.is_null()).then(|| unsafe { CStr::from_ptr(r) }.to_string_lossy().into_owned()));
            }
            unsafe { free_responses(resp, messages.len()) };
        } else {
            assert!(resp.is_null(), "no responses may leak on failure");
        }
        (rc, out)
    }

    fn secret(s: &str) -> Secret {
        Zeroizing::new(s.to_string())
    }

    #[test]
    fn trampoline_answers_prompts_and_acknowledges_messages() {
        let mut mock = Mock { answers: vec![Ok(None), Ok(Some(secret("hunter2")))], seen: Vec::new() };
        let (rc, out) = call(&mut mock, &[(PAM_TEXT_INFO, "Touch the key"), (PAM_PROMPT_ECHO_OFF, "Password: ")]);
        assert_eq!(rc, PAM_SUCCESS);
        assert_eq!(out, vec![None, Some("hunter2".into())]);
        assert_eq!(mock.seen, vec![r#"Info("Touch the key")"#, r#"Secret("Password: ")"#]);
    }

    #[test]
    fn trampoline_aborts_cleanly() {
        let mut mock = Mock { answers: vec![Ok(Some(secret("a"))), Err(())], seen: Vec::new() };
        let (rc, out) = call(&mut mock, &[(PAM_PROMPT_ECHO_ON, "login:"), (PAM_PROMPT_ECHO_OFF, "Password:")]);
        assert_eq!(rc, PAM_CONV_ERR);
        assert!(out.is_empty());
        let mut none = Mock { answers: vec![], seen: Vec::new() };
        let mut ptr: *mut PamResponse = std::ptr::null_mut();
        let mut dyn_conv: &mut dyn Conversation = &mut none;
        let rc = unsafe { conversation_trampoline(0, std::ptr::null_mut(), &mut ptr, &mut dyn_conv as *mut &mut dyn Conversation as *mut c_void) };
        assert_eq!(rc, PAM_CONV_ERR);
    }

    #[test]
    fn trampoline_rejects_interior_nul_without_panicking() {
        let mut mock = Mock { answers: vec![Ok(Some(secret("ab\0cd")))], seen: Vec::new() };
        let (rc, out) = call(&mut mock, &[(PAM_PROMPT_ECHO_OFF, "Password: ")]);
        assert_eq!(rc, PAM_CONV_ERR);
        assert!(out.is_empty());

        let mut batch = Mock { answers: vec![Ok(Some(secret("first-secret"))), Ok(Some(secret("bad\0code")))], seen: Vec::new() };
        let (rc, out) = call(&mut batch, &[(PAM_PROMPT_ECHO_OFF, "Password: "), (PAM_PROMPT_ECHO_ON, "Code: ")]);
        assert_eq!(rc, PAM_CONV_ERR);
        assert!(out.is_empty());
    }

    #[test]
    fn password_conversation_answers_once_and_keeps_messages() {
        let mut conv = PasswordConversation::new("s3cret");
        let (rc, out) = call(&mut conv, &[(PAM_ERROR_MSG, "The account is locked due to 3 failed logins.\n"), (PAM_PROMPT_ECHO_OFF, "Password: ")]);
        assert_eq!(rc, PAM_SUCCESS);
        assert_eq!(out[1].as_deref(), Some("s3cret"));
        assert_eq!(conv.messages, vec![("The account is locked due to 3 failed logins.".to_string(), true)]);
        // An OTP prompt after the password is not answerable.
        let (rc, _) = call(&mut conv, &[(PAM_PROMPT_ECHO_OFF, "Verification code: ")]);
        assert_eq!(rc, PAM_CONV_ERR);
    }

    #[test]
    fn service_prefers_the_mandara_file() {
        let etc = Path::new(crate::lock::pam_inspect::PAM_DIRS[0]).join(crate::lock::pam_inspect::LOCK_SERVICE);
        let vendor = Path::new(crate::lock::pam_inspect::PAM_DIRS[1]).join(crate::lock::pam_inspect::LOCK_SERVICE);
        assert_eq!(pam_service(|p| p == etc), "mandara-lock");
        assert_eq!(pam_service(|p| p == vendor), "mandara-lock");
        assert_eq!(pam_service(|_| false), "login");
    }

    #[test]
    fn wipe_zeroes_the_buffer() {
        let mut s = String::from("secret");
        let ptr = s.as_ptr();
        wipe(&mut s);
        assert!(s.is_empty());
        // The allocation is still ours; its bytes must be zero now.
        assert_eq!(unsafe { std::slice::from_raw_parts(ptr, 6) }, &[0u8; 6]);
    }

    struct Scripted(Vec<bool>);
    impl Authenticator for Scripted {
        fn authenticate(&mut self, user: &str, conv: &mut dyn Conversation) -> AuthResult {
            assert_eq!(user, "amira");
            let password = conv.answer(Prompt::Secret("Password: ")).unwrap().unwrap_or_default();
            let ok = self.0.remove(0);
            AuthResult { ok, error: (!ok).then(|| format!("bad {}", password.len())), messages: Vec::new() }
        }
    }

    /// Polls until the attempt is no longer pending.
    fn next_poll(worker: &mut AuthWorker) -> AuthPoll {
        let start = Instant::now();
        loop {
            match worker.poll() {
                AuthPoll::Pending => {}
                other => return other,
            }
            assert!(start.elapsed() < Duration::from_secs(5), "worker timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_done(worker: &mut AuthWorker) -> AuthResult {
        loop {
            match next_poll(worker) {
                AuthPoll::Event(AuthEvent::Done(result)) => return result,
                AuthPoll::Event(AuthEvent::Message { .. }) => continue,
                other => panic!("expected completion, got {other:?}"),
            }
        }
    }

    #[test]
    fn worker_runs_attempts_off_thread_in_order() {
        let script = std::sync::Mutex::new(Some(vec![false, true]));
        let mut worker = AuthWorker::new(move || Box::new(Scripted(script.lock().unwrap().take().expect("one worker"))));
        assert_eq!(worker.poll(), AuthPoll::Pending);
        worker.submit("amira", secret("wrong")).unwrap();
        assert_eq!(wait_done(&mut worker), AuthResult { ok: false, error: Some("bad 5".into()), messages: vec![] });
        worker.submit("amira", secret("right!")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn demo_accepts_any_password() {
        let mut worker = AuthWorker::new(|| Box::new(DemoAuthenticator::new(Duration::ZERO)));
        worker.submit("anyone", secret("x")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn demo_scan_match_unlocks_without_password_and_typed_passwords_bypass_scan() {
        let mut worker = AuthWorker::new(|| {
            Box::new(DemoAuthenticator::with_scan(Duration::ZERO, Duration::ZERO, Some(DemoScanMode::Match), None))
        });
        worker.start_passwordless("anyone").unwrap();
        assert!(wait_done(&mut worker).ok);

        // Password submissions carry an initial secret and run as normal password checks.
        worker.submit("anyone", secret("")).unwrap();
        assert!(!wait_done(&mut worker).ok);
        worker.submit("anyone", secret("typed")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn demo_scan_miss_emits_notice_hands_over_to_password_and_unlocks() {
        let mut worker = AuthWorker::new(|| {
            Box::new(DemoAuthenticator::with_scan(Duration::ZERO, Duration::ZERO, Some(DemoScanMode::Miss), None))
        });
        worker.start_passwordless("anyone").unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Message {
                text: t("Couldn't verify. Enter your password.").into(),
                is_error: true,
            })
        );
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: true, message: "Password:".into() }))
        );
        worker.respond(secret("pw")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn demo_cancel_wakes_sleeping_scan_worker_immediately() {
        let cancel = DemoCancel::new();
        let cancel_worker = cancel.clone();
        let mut worker = AuthWorker::new(move || {
            Box::new(DemoAuthenticator::with_scan(
                Duration::ZERO,
                Duration::from_secs(30),
                Some(DemoScanMode::Scan),
                Some(&cancel_worker),
            ))
        });
        let started = Instant::now();
        worker.start_passwordless("anyone").unwrap();
        cancel.cancel();
        let result = wait_done(&mut worker);
        assert!(!result.ok);
        assert!(started.elapsed() < Duration::from_secs(2), "cancelled demo scan must wake promptly");
    }

    #[test]
    fn demo_cancel_swaps_atomically_so_old_snapshot_wakes_and_fresh_snapshot_stays_uncancelled() {
        let cancel = DemoCancel::new();
        let old = cancel.snapshot();
        let sleeper = std::thread::spawn(move || wait_signal(&old, Duration::from_secs(30)));

        let started = Instant::now();
        cancel.cancel();
        let fresh = cancel.snapshot();

        assert!(sleeper.join().unwrap(), "old snapshot must wake as cancelled");
        assert!(started.elapsed() < Duration::from_secs(2), "old snapshot must wake immediately");
        assert!(!wait_signal(&fresh, Duration::ZERO), "fresh snapshot after cancel must start uncancelled");
    }

    #[test]
    fn has_initial_secret_reflects_construction_state_after_first_prompt() {
        let sample = format!("test-{}", std::process::id());
        let mut pw = PasswordConversation::new(&sample);
        assert!(pw.has_initial_secret());
        assert_eq!(pw.answer(Prompt::Secret("Password: ")).unwrap().as_deref().map(String::as_str), Some(sample.as_str()));
        assert!(pw.has_initial_secret(), "PasswordConversation keeps start state after consuming password");

        let (tx, _rx) = channel();
        let (_reply_tx, reply_rx) = channel();
        let mut interactive_pw = InteractiveConversation::new(1, Some(secret(&sample)), tx.clone(), reply_rx);
        assert!(interactive_pw.has_initial_secret());
        assert_eq!(
            interactive_pw.answer(Prompt::Secret("Password: ")).unwrap().as_deref().map(String::as_str),
            Some(sample.as_str())
        );
        assert!(interactive_pw.has_initial_secret(), "InteractiveConversation keeps start state after consuming initial_secret");

        let (_reply_tx2, reply_rx2) = channel();
        let interactive_bio = InteractiveConversation::new(2, None, tx, reply_rx2);
        assert!(!interactive_bio.has_initial_secret());
    }

    /// Answers `"boom"` with a panic, `"stuck"` by waiting for `release`,
    /// anything else with success.
    struct Faulty {
        release: Arc<AtomicBool>,
    }
    impl Authenticator for Faulty {
        fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
            let password = match conv.answer(Prompt::Secret("Password: ")) {
                Ok(Some(secret)) => secret,
                _ => return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() },
            };
            match password.as_str() {
                "boom" => panic!("PAM module crashed (expected in this test)"),
                "stuck" => {
                    while !self.release.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    AuthResult { ok: true, error: None, messages: Vec::new() }
                }
                _ => AuthResult { ok: password.as_str() == "fine", error: None, messages: Vec::new() },
            }
        }
    }

    fn faulty_worker() -> (AuthWorker, Arc<AtomicBool>) {
        let release = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&release);
        (AuthWorker::new(move || Box::new(Faulty { release: Arc::clone(&shared) })), release)
    }

    #[test]
    fn a_worker_that_panics_is_reported_lost_and_replaced() {
        let (mut worker, _release) = faulty_worker();
        worker.submit("amira", secret("boom")).unwrap();
        assert_eq!(next_poll(&mut worker), AuthPoll::Lost);
        // The dead worker is replaced by the next attempt, with or without
        // an explicit `abandon`.
        worker.submit("amira", secret("fine")).unwrap();
        assert!(wait_done(&mut worker).ok);
        worker.submit("amira", secret("boom")).unwrap();
        assert_eq!(next_poll(&mut worker), AuthPoll::Lost);
        worker.abandon();
        assert_eq!(worker.poll(), AuthPoll::Pending, "an abandoned attempt is no longer awaited");
        worker.submit("amira", secret("fine")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn submitting_to_a_worker_that_died_unnoticed_starts_a_new_one() {
        let (mut worker, _release) = faulty_worker();
        worker.submit("amira", secret("boom")).unwrap();
        // Let the thread die without polling its (missing) answer.
        std::thread::sleep(Duration::from_millis(100));
        worker.submit("amira", secret("fine")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn the_late_answer_of_an_abandoned_attempt_is_never_delivered() {
        let (mut worker, release) = faulty_worker();
        worker.submit("amira", secret("stuck")).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(worker.poll(), AuthPoll::Pending);
        worker.abandon();
        worker.submit("amira", secret("nope")).unwrap();
        // The new worker's answer, not the old one's, even once the old
        // attempt returns.
        release.store(true, Ordering::Release);
        assert_eq!(wait_done(&mut worker), AuthResult { ok: false, error: None, messages: vec![] });
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(worker.poll(), AuthPoll::Pending);
    }

    struct StreamingBiometric {
        gate: Arc<AtomicBool>,
        password_prompts: Arc<AtomicUsize>,
    }

    impl Authenticator for StreamingBiometric {
        fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
            if conv.answer(Prompt::Info("Look at the camera\n")).is_err() {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            }
            while !self.gate.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            if conv.answer(Prompt::Error("Face not recognized")).is_err() {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            }
            self.password_prompts.fetch_add(1, Ordering::AcqRel);
            match conv.answer(Prompt::Secret("Password: ")) {
                Ok(Some(pw)) if pw.as_str() == "open sesame" => AuthResult { ok: true, error: None, messages: Vec::new() },
                Ok(_) => AuthResult { ok: false, error: Some(describe(PAM_AUTH_ERR)), messages: Vec::new() },
                Err(()) => AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() },
            }
        }
    }

    #[test]
    fn worker_streams_live_messages_and_hands_over_to_password_prompt() {
        let gate = Arc::new(AtomicBool::new(false));
        let prompts = Arc::new(AtomicUsize::new(0));
        let g = Arc::clone(&gate);
        let p = Arc::clone(&prompts);
        let mut worker = AuthWorker::new(move || Box::new(StreamingBiometric { gate: Arc::clone(&g), password_prompts: Arc::clone(&p) }));

        worker.start_passwordless("amira").unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Message { text: "Look at the camera".into(), is_error: false })
        );
        assert_eq!(worker.poll(), AuthPoll::Pending);

        gate.store(true, Ordering::Release);
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Message { text: "Face not recognized".into(), is_error: true })
        );
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: true, message: "Password:".into() }))
        );
        assert_eq!(prompts.load(Ordering::Acquire), 1);

        worker.respond(secret("open sesame")).unwrap();
        let done = wait_done(&mut worker);
        assert!(done.ok);
        assert!(done.messages.is_empty());
    }

    struct MultiStepPam;

    impl Authenticator for MultiStepPam {
        fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
            let Ok(Some(first)) = conv.answer(Prompt::Secret("Password: ")) else {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            };
            if first.as_str() != "first-pw" {
                return AuthResult { ok: false, error: Some(describe(PAM_AUTH_ERR)), messages: Vec::new() };
            }
            let _ = conv.answer(Prompt::Info("Enter your authenticator code"));
            let Ok(Some(otp)) = conv.answer(Prompt::Visible("Verification code: ")) else {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            };
            if otp.as_str() != "654321" {
                return AuthResult { ok: false, error: Some(describe(PAM_AUTH_ERR)), messages: Vec::new() };
            }
            let Ok(Some(pin)) = conv.answer(Prompt::Secret("Hardware PIN: ")) else {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            };
            AuthResult { ok: pin.as_str() == "9999", error: Some(describe(PAM_AUTH_ERR)), messages: Vec::new() }
        }
    }

    #[test]
    fn worker_supports_multi_step_secret_and_visible_prompts() {
        let mut worker = AuthWorker::new(|| Box::new(MultiStepPam));
        worker.submit("amira", secret("first-pw")).unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Message { text: "Enter your authenticator code".into(), is_error: false })
        );
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: false, message: "Verification code:".into() }))
        );
        worker.respond(secret("654321")).unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: true, message: "Hardware PIN:".into() }))
        );
        worker.respond(secret("9999")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    struct VisibleFirstPam;

    impl Authenticator for VisibleFirstPam {
        fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
            let Ok(Some(code)) = conv.answer(Prompt::Visible("Challenge: ")) else {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            };
            let Ok(Some(pw)) = conv.answer(Prompt::Secret("Password: ")) else {
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            };
            AuthResult { ok: code.as_str() == "abc" && pw.as_str() == "real-pw", error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn visible_prompt_never_receives_pretyped_secret_and_clears_it() {
        let mut worker = AuthWorker::new(|| Box::new(VisibleFirstPam));
        worker.submit("amira", secret("pretyped-secret")).unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: false, message: "Challenge:".into() }))
        );
        worker.respond(secret("abc")).unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: true, message: "Password:".into() }))
        );
        worker.respond(secret("real-pw")).unwrap();
        assert!(wait_done(&mut worker).ok);
    }

    struct CancelDetectPam {
        cancelled: Arc<AtomicBool>,
    }

    impl Authenticator for CancelDetectPam {
        fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
            if conv.answer(Prompt::Secret("Password: ")).is_err() {
                self.cancelled.store(true, Ordering::Release);
                return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
            }
            AuthResult { ok: true, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn abandon_unblocks_paused_prompt_with_conv_err() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let mut worker = AuthWorker::new(move || Box::new(CancelDetectPam { cancelled: Arc::clone(&flag) }));
        worker.start_passwordless("amira").unwrap();
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: true, message: "Password:".into() }))
        );
        worker.abandon();
        let start = Instant::now();
        while !cancelled.load(Ordering::Acquire) {
            assert!(start.elapsed() < Duration::from_secs(2), "paused PAM conversation did not unblock on abandon");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    struct RunawayPam;

    impl Authenticator for RunawayPam {
        fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
            let _ = conv.answer(Prompt::Error("Earlier module notice"));
            for _ in 0..(MAX_CONVERSATION_MESSAGES + 10) {
                if conv.answer(Prompt::Info("still working")).is_err() {
                    return AuthResult { ok: false, error: Some(describe(PAM_CONV_ERR)), messages: Vec::new() };
                }
            }
            AuthResult { ok: true, error: None, messages: Vec::new() }
        }
    }

    #[test]
    fn runaway_pam_module_is_aborted_at_message_cap() {
        let mut worker = AuthWorker::new(|| Box::new(RunawayPam));
        worker.start_passwordless("amira").unwrap();
        let done = wait_done(&mut worker);
        assert!(!done.ok);
        assert_eq!(done.error.as_deref(), Some("Authentication could not continue"));
        assert!(done.messages.is_empty());
    }

    #[test]
    fn respond_fails_when_no_prompt_is_waiting() {
        let release = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&release);
        struct SlowPrompt(Arc<AtomicBool>);
        impl Authenticator for SlowPrompt {
            fn authenticate(&mut self, _user: &str, conv: &mut dyn Conversation) -> AuthResult {
                while !self.0.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let ok = conv.answer(Prompt::Secret("Password: ")).ok().flatten().is_some_and(|s| s.as_str() == "ok");
                AuthResult { ok, error: None, messages: Vec::new() }
            }
        }
        let mut worker = AuthWorker::new(move || Box::new(SlowPrompt(Arc::clone(&flag))));
        assert!(worker.respond(Zeroizing::new("early".into())).is_err());
        worker.start_passwordless("amira").unwrap();
        assert!(worker.respond(Zeroizing::new("too-early".into())).is_err());
        release.store(true, Ordering::Release);
        assert_eq!(
            next_poll(&mut worker),
            AuthPoll::Event(AuthEvent::Prompt(PamPrompt { secret: true, message: "Password:".into() }))
        );
        worker.respond(Zeroizing::new("ok".into())).unwrap();
        assert!(worker.respond(Zeroizing::new("duplicate".into())).is_err());
        assert!(wait_done(&mut worker).ok);
    }

    #[test]
    fn trampoline_rejects_unknown_style_null_entry_and_panic_cleanly() {
        struct PanicOnSecond(usize);
        impl Conversation for PanicOnSecond {
            fn answer(&mut self, _prompt: Prompt<'_>) -> Result<Option<Secret>, ()> {
                self.0 += 1;
                if self.0 == 1 {
                    Ok(Some(Zeroizing::new("secret-to-wipe".into())))
                } else {
                    panic!("boom on second prompt");
                }
            }
        }

        let sentinel = 0xdead_beefusize as *mut PamResponse;

        let mut mock = Mock { answers: vec![], seen: vec![] };
        let mut dyn_conv: &mut dyn Conversation = &mut mock;
        let appdata = &mut dyn_conv as *mut &mut dyn Conversation as *mut c_void;

        let binary_msg = PamMessage { msg_style: 7, msg: std::ptr::dangling::<c_char>() };
        let mut binary_ptrs = [&binary_msg as *const PamMessage];
        let mut resp = sentinel;
        let rc = unsafe { conversation_trampoline(1, binary_ptrs.as_mut_ptr(), &mut resp, appdata) };
        assert_eq!(rc, PAM_CONV_ERR);
        assert!(resp.is_null());

        let mut null_ptrs = [std::ptr::null::<PamMessage>()];
        let mut resp = sentinel;
        let rc = unsafe { conversation_trampoline(1, null_ptrs.as_mut_ptr(), &mut resp, appdata) };
        assert_eq!(rc, PAM_CONV_ERR);
        assert!(resp.is_null());

        let first = CString::new("First:").unwrap();
        let second = CString::new("Second:").unwrap();
        let m0 = PamMessage { msg_style: PAM_PROMPT_ECHO_OFF, msg: first.as_ptr() };
        let m1 = PamMessage { msg_style: PAM_PROMPT_ECHO_OFF, msg: second.as_ptr() };
        let mut ptrs = [&m0 as *const PamMessage, &m1 as *const PamMessage];
        let mut panicking = PanicOnSecond(0);
        let mut dyn_panic: &mut dyn Conversation = &mut panicking;
        let panic_data = &mut dyn_panic as *mut &mut dyn Conversation as *mut c_void;
        let mut resp = sentinel;
        let rc = unsafe { conversation_trampoline(2, ptrs.as_mut_ptr(), &mut resp, panic_data) };
        assert_eq!(rc, PAM_CONV_ERR);
        assert!(resp.is_null());
    }

    /// Runs the real libpam against service files in a scratch directory
    /// (`pam_start_confdir`), never `/etc/pam.d`. `None` when this libpam
    /// predates 1.4 or lacks the stock modules.
    fn real_pam(service: &str, files: &[(&str, &str)]) -> Option<AuthResult> {
        if libpam().ok()?.start_confdir.is_none() || !["/usr/lib/security", "/usr/lib64/security", "/lib/x86_64-linux-gnu/security", "/usr/lib/x86_64-linux-gnu/security", "/usr/lib/aarch64-linux-gnu/security"].iter().any(|d| Path::new(d).join("pam_permit.so").exists()) {
            eprintln!("skipped: no libpam with pam_start_confdir and pam_permit.so");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let mut conv = PasswordConversation::new("any password");
        Some(PamAuthenticator { service: service.into(), confdir: Some(dir.path().to_path_buf()) }.authenticate("nobody", &mut conv))
    }

    /// Issue #5: a service file with only `auth` lines (like the one 0.1.x
    /// packages shipped) must not fall through to `other`'s `pam_deny` and
    /// call a correct password wrong.
    #[test]
    fn an_auth_only_service_unlocks() {
        let files = [("mandara-lock", "auth required pam_permit.so\n"), ("other", "auth required pam_deny.so\naccount required pam_deny.so\n")];
        let Some(result) = real_pam("mandara-lock", &files) else { return };
        assert!(result.ok, "{result:?}");
    }

    #[test]
    fn login_service_fallback_works_when_mandara_lock_is_absent() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("login"), "auth required pam_permit.so\n").unwrap();
        let chosen = pam_service(|p| p.file_name().is_some_and(|name| dir.path().join(name).exists()));
        assert_eq!(chosen, "login");
        let Some(result) = real_pam(chosen, &[("login", "auth required pam_permit.so\n")]) else { return };
        assert!(result.ok, "{result:?}");
    }

    #[test]
    fn a_refusing_stack_reports_a_wrong_password() {
        let Some(result) = real_pam("mandara-lock", &[("mandara-lock", "auth required pam_deny.so\n")]) else { return };
        assert!(!result.ok);
        assert_eq!(result.error.as_deref(), Some("Wrong password"));
    }
}
