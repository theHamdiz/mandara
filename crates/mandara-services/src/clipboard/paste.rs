//! What is copied now, read once when someone asks. The compositor tells only
//! the focused window about the clipboard; this asks it directly, as the
//! history does, so a panel that hasn't the keyboard sees it too.

use std::os::fd::AsFd;
use std::io::Read;
use std::time::Duration;

use wl_clipboard_rs::paste::{Error, Seat};
use wl_clipboard_rs::watch::{ClipboardEvent, ClipboardType, Watcher};

use super::{is_secret, watch};

/// How long the app that copied it may take.
const TIMEOUT: Duration = Duration::from_secs(2);

/// The copied text, at most `limit` bytes of it; `None` when what is copied
/// is no text, or a password manager's secret. Blocks.
pub fn text(limit: usize) -> Result<Option<String>, String> {
    let Some((bytes, _)) = read(text_type, limit)? else { return Ok(None) };
    Ok(Some(cut(&bytes, limit)))
}

/// The copied picture's file, of at most `limit` bytes; `None` as in
/// [`text()`]. Blocks.
pub fn image(limit: usize) -> Result<Option<Vec<u8>>, String> {
    match read(image_type, limit)? {
        Some((_, true)) => Err("the copied picture is too large".into()),
        Some((bytes, _)) => Ok(Some(bytes)),
        None => Ok(None),
    }
}

/// UTF-8 text, else the plain text the app offers.
fn text_type<'a>(types: &[&'a str]) -> Option<&'a str> {
    let first = |is: fn(&str) -> bool| types.iter().copied().find(|t| is(t));
    first(|t| t.eq_ignore_ascii_case("text/plain;charset=utf-8") || t == "UTF8_STRING").or_else(|| first(|t| t.starts_with("text/plain") || matches!(t, "STRING" | "TEXT")))
}

/// PNG, else another picture that can be read here, else whatever picture
/// the app offers first.
fn image_type<'a>(types: &[&'a str]) -> Option<&'a str> {
    let first = |is: fn(&str) -> bool| types.iter().copied().find(|t| is(t));
    first(|t| t == "image/png").or_else(|| first(|t| matches!(t, "image/jpeg" | "image/webp"))).or_else(|| first(|t| t.starts_with("image/") && !t.contains("svg")))
}

/// `bytes` as text of at most `limit` bytes, whole characters only.
fn cut(bytes: &[u8], limit: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    text[..text.floor_char_boundary(limit)].to_string()
}

/// The copied data in the type `pick` chooses, and whether there is more
/// than `limit` bytes of it. The types and the data are the same offer's:
/// what a password manager copies meanwhile is another one.
fn read(pick: impl for<'a> Fn(&[&'a str]) -> Option<&'a str>, limit: usize) -> Result<Option<(Vec<u8>, bool)>, String> {
    let mut watcher = match Watcher::new(ClipboardType::Regular, Seat::Unspecified) {
        Ok(watcher) => watcher,
        Err(Error::NoSeats) => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    // It knows what is copied now; cancelled, it doesn't wait for more.
    watcher.cancel_handle().cancel();
    let Some(ClipboardEvent::Changed { mime_types, mut offer, .. }) = watcher.next_event().map_err(|e| e.to_string())? else { return Ok(None) };
    let types: Vec<&str> = mime_types.iter().map(String::as_str).collect();
    if is_secret(&types) {
        return Ok(None);
    }
    let Some(mime) = pick(&types) else { return Ok(None) };
    let pipe = offer.receive(mime).map_err(|e| e.to_string())?;
    within(pipe, limit).map(Some)
}

fn within(pipe: impl Read + AsFd, limit: usize) -> Result<(Vec<u8>, bool), String> {
    let bytes = watch::read(pipe, TIMEOUT, limit).ok_or("the app it was copied from doesn't answer")?;
    let more = bytes.len() > limit;
    Ok((bytes, more))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_taken_as_png_when_there_is_one() {
        assert_eq!(image_type(&["text/html", "image/jpeg", "image/png"]), Some("image/png"));
        assert_eq!(image_type(&["image/svg+xml", "image/avif", "image/jpeg"]), Some("image/jpeg"), "one that can be read");
        assert_eq!(image_type(&["image/bmp"]), Some("image/bmp"));
        assert_eq!(image_type(&["image/svg+xml", "text/plain"]), None);
    }

    #[test]
    fn text_is_taken_as_utf_8_when_there_is_one() {
        assert_eq!(text_type(&["STRING", "text/html", "text/plain;charset=utf-8"]), Some("text/plain;charset=utf-8"));
        assert_eq!(text_type(&["text/html", "text/plain"]), Some("text/plain"));
        assert_eq!(text_type(&["text/html", "image/png"]), None);
    }

    #[test]
    fn long_text_ends_at_a_whole_character() {
        assert_eq!(cut("مرحبا".as_bytes(), 5), "مر");
        assert_eq!(cut(b"short", 64), "short");
    }

    #[test]
    fn an_app_that_never_finishes_is_given_up_on() {
        let (ours, theirs) = std::io::pipe().unwrap();
        let waiting = within(ours, 16);
        drop(theirs);
        assert!(waiting.is_err());
        let (ours, mut theirs) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut theirs, &[7; 20]).unwrap();
        drop(theirs);
        assert_eq!(within(ours, 16).unwrap(), (vec![7; 17], true));
    }
}
