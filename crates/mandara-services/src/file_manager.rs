//! Shows files in the desktop's file manager with them selected ("Show in
//! folder"), over `org.freedesktop.FileManager1`, which the common file
//! managers answer. The session bus starts one when none runs.

use std::path::Path;
use std::time::Duration;

const SERVICE: &str = "org.freedesktop.FileManager1";
const OBJECT: &str = "/org/freedesktop/FileManager1";

/// How long a file manager may take to answer: long enough for one the bus
/// starts from a slow drive, short enough that a stuck one is reported
/// while the person still waits for it.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// Why a file was not shown.
#[derive(Debug, PartialEq, Eq)]
pub enum ShowError {
    /// No file manager answers on the session bus, or it refused: nothing
    /// was shown.
    Refused(String),
    /// It was asked and has not answered in time. It may still show the
    /// file, so opening the folder another way could open it twice.
    NoAnswer,
}

/// Opens the folder holding `path` with `path` selected.
pub async fn show_item(path: &Path) -> Result<(), ShowError> {
    let refused = |e: zbus::Error| ShowError::Refused(e.to_string());
    let conn = crate::runtime::session().await.map_err(refused)?;
    // The second argument is the startup id, on Wayland an activation
    // token. Mandara asks the compositor for none, so a file manager that
    // already runs may show the file without coming to the front.
    let body = (vec![uri(path)], "");
    let call = conn.call_method(Some(SERVICE), OBJECT, Some(SERVICE), "ShowItems", &body);
    match crate::runtime::timeout(ANSWER_TIMEOUT, call).await {
        Some(answer) => answer.map(|_| ()).map_err(refused),
        None => Err(ShowError::NoAnswer),
    }
}

/// `path` as a `file://` address, byte for byte: a name may hold `#`, `?`,
/// `%`, spaces, or bytes that are not UTF-8.
fn uri(path: &Path) -> String {
    format!("file://{}", crate::app_uninstall::percent_encode(path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt as _;

    #[test]
    fn addresses_keep_every_byte_of_a_name() {
        assert_eq!(uri(Path::new("/home/u/My notes #1?.txt")), "file:///home/u/My%20notes%20%231%3F.txt");
        assert_eq!(uri(Path::new("/d/100%")), "file:///d/100%25");
        let latin1 = Path::new(std::ffi::OsStr::from_bytes(b"/d/\xe9t\xe9"));
        assert_eq!(uri(latin1), "file:///d/%E9t%E9");
    }
}
