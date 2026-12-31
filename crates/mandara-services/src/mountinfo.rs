//! `/proc/self/mountinfo` fields, shared by the backup tools (mount
//! identity), Boot look (finding the EFI system partition) and the shelves
//! (which drive a file is on).

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt as _;
use std::path::PathBuf;

/// Where every filesystem is mounted now. The kernel's own table: no drive
/// is asked, so one that hangs doesn't hold it.
pub fn points() -> std::io::Result<HashSet<PathBuf>> {
    Ok(points_in(&std::fs::read("/proc/self/mountinfo")?))
}

fn points_in(table: &[u8]) -> HashSet<PathBuf> {
    let point = |line: &[u8]| Some(PathBuf::from(OsString::from_vec(unescape_bytes(line.split(|b| *b == b' ').nth(4)?))));
    table.split(|b| *b == b'\n').filter_map(point).collect()
}

/// mountinfo escapes space, tab, newline and backslash as `\ooo`.
pub fn unescape(s: &str) -> String {
    String::from_utf8_lossy(&unescape_bytes(s.as_bytes())).into_owned()
}

fn unescape_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let n = b[i + 1..i + 4].iter().fold(0u8, |n, c| n.wrapping_mul(8).wrapping_add(c - b'0'));
            out.push(n);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal_escapes_are_decoded() {
        assert_eq!(unescape("/mnt/my\\040disk"), "/mnt/my disk");
        assert_eq!(unescape("/a\\011b\\134c\\040"), "/a\tb\\c ");
        assert_eq!(unescape("/plain\\0x"), "/plain\\0x", "not an escape: kept as is");
    }

    #[test]
    fn mount_points_are_read_whole() {
        let table = b"20 1 0:1 / / rw - btrfs /dev/sda1 rw\n21 20 0:2 / /mnt/my\\040disk\\303\\251 rw shared:2 - fuse x rw\n";
        assert_eq!(points_in(table), HashSet::from([PathBuf::from("/"), PathBuf::from("/mnt/my disk\u{e9}")]));
        assert!(points().unwrap().contains(std::path::Path::new("/")));
    }
}
