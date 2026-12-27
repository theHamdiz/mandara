//! What makes a skwir release genuine, and what its `update.json` says
//! (skwir-org/skwir `docs/update-patches.md`, version 1, and its ADR-170).
//!
//! From 0.10.0, skwir signs each release's `SHA256SUMS` twice: with
//! Ed25519 ([`ED25519_SIG`]) and with SLH-DSA-SHA2-128s, FIPS 205, pure,
//! empty context ([`SLH_DSA_SIG`]), each in hex. A release is genuine only
//! when both verify against a key in [`RELEASE_KEYS`]. `SHA256SUMS` lists
//! every asset, `update.json` included, so the two signatures vouch for
//! everything downloaded after them. Releases up to [`LAST_UNSIGNED`] carry
//! neither and are checked against `SHA256SUMS` alone, as before.

use std::collections::BTreeMap;

use mandara_i18n::tf;
use serde::Deserialize;
use slh_dsa::{Sha2_128s, Signature, VerifyingKey};

use super::{NAME, PLATFORM};

/// The Ed25519 signature of `SHA256SUMS`.
pub const ED25519_SIG: &str = "SHA256SUMS.sig";
/// The SLH-DSA signature of `SHA256SUMS`.
pub const SLH_DSA_SIG: &str = "SHA256SUMS.slh-dsa-sha2-128s.sig";
/// What lists a release's archives and patch sets.
pub const MANIFEST: &str = "update.json";
/// skwir's last release published without signatures.
pub const LAST_UNSIGNED: &str = "0.9.3";
/// skwir's public keys, `<algorithm> <hex>` per line, as skwir publishes
/// them in `tools/release/release-keys.txt`.
pub const RELEASE_KEYS: &str = include_str!("release-keys.txt");
/// Largest signature file read: an SLH-DSA-SHA2-128s signature is 7,856
/// bytes, 15,712 in hex.
pub const MAX_SIG_BYTES: u64 = 64 << 10;
/// The format version of `update.json` this reader knows.
const SCHEMA: u32 = 1;

/// Keys by algorithm.
#[derive(Clone, Debug, Default)]
pub struct Keys {
    pub ed25519: Vec<mandara_delta::signing::PublicKey>,
    pub slh_dsa: Vec<Vec<u8>>,
}

impl Keys {
    /// The keys of a `release-keys.txt` listing; lines of another
    /// algorithm, comments and malformed lines are passed over.
    pub fn parse(listing: &str) -> Keys {
        let mut keys = Keys::default();
        for line in listing.lines().map(|l| l.split('#').next().unwrap_or_default().trim()) {
            let Some((algorithm, hex)) = line.split_once(char::is_whitespace) else { continue };
            let Some(bytes) = unhex(hex.trim()) else { continue };
            match algorithm {
                "ed25519" => keys.ed25519.extend(<[u8; mandara_delta::signing::PUBLIC_KEY_LEN]>::try_from(bytes.as_slice()).ok()),
                "slh-dsa-sha2-128s" => keys.slh_dsa.push(bytes),
                _ => {}
            }
        }
        keys
    }

    /// The keys this build trusts.
    pub fn shipped() -> Keys {
        Keys::parse(RELEASE_KEYS)
    }
}

/// Whether `version`'s release must carry both signatures. An unreadable
/// version must.
pub fn must_be_signed(version: &str) -> bool {
    let parse = |v: &str| semver::Version::parse(v.trim().trim_start_matches('v'));
    match (parse(version), parse(LAST_UNSIGNED)) {
        (Ok(v), Ok(last)) => v.cmp_precedence(&last).is_gt(),
        _ => true,
    }
}

/// `SHA256SUMS` of `version`'s release, accepted only when both signatures
/// verify, or, for a release up to [`LAST_UNSIGNED`], when it carries none.
/// A signature that is there must verify, whatever the version.
pub fn checked_sums(keys: &Keys, version: &str, sums: &[u8], ed25519: Option<&[u8]>, slh_dsa: Option<&[u8]>) -> Result<String, String> {
    let refused = || tf("skwir {version}'s signature doesn't match skwir's release key, so it wasn't installed", &[("version", &version)]);
    match (ed25519, slh_dsa) {
        (None, None) if !must_be_signed(version) => {}
        (Some(ed), Some(slh)) => {
            mandara_delta::signing::verify_with(&keys.ed25519, sums, ed).map_err(|_| refused())?;
            verify_slh_dsa(&keys.slh_dsa, sums, slh).ok_or_else(refused)?;
        }
        _ => return Err(tf("skwir {version} isn't signed, so it wasn't installed", &[("version", &version)])),
    }
    Ok(String::from_utf8_lossy(sums).into_owned())
}

/// `sig` (hex) over `data` by any of `keys` (pure SLH-DSA, empty context).
fn verify_slh_dsa(keys: &[Vec<u8>], data: &[u8], sig: &[u8]) -> Option<()> {
    let sig = unhex(std::str::from_utf8(sig).ok()?.trim())?;
    let sig = Signature::<Sha2_128s>::try_from(sig.as_slice()).ok()?;
    keys.iter().filter_map(|k| VerifyingKey::<Sha2_128s>::try_from(k.as_slice()).ok()).any(|k| k.try_verify_with_context(data, &[], &sig).is_ok()).then_some(())
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.len().is_multiple_of(2) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// A file a release lists, with its SHA-256 and size.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct FileRef {
    pub file: String,
    pub sha256: String,
    pub size: u64,
}

/// A patch set from an earlier release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Patch {
    pub from: String,
    /// The earlier release's `usr/bin/skwir`.
    pub from_sha256: String,
    pub file: String,
    pub sha256: String,
    pub size: u64,
    /// `tree`: a set of [`super::tree`]. Another is not applied.
    #[serde(default)]
    pub kind: String,
}

/// This system's entry of `update.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Target {
    /// The `.tar.gz`.
    pub archive: FileRef,
    /// Every compression of the same tarball, the smallest first.
    #[serde(default)]
    pub archives: Vec<FileRef>,
    #[serde(default)]
    pub patches: Vec<Patch>,
}

impl Target {
    /// The patch set from `installed`, when there is one Mandara applies.
    pub fn patch_from(&self, installed: &str) -> Option<&Patch> {
        let installed = installed.trim().trim_start_matches('v');
        self.patches.iter().find(|p| p.kind == "tree" && p.from.trim_start_matches('v') == installed)
    }

    /// The tarball to download: the smallest Mandara can unpack (`.tar.zst`
    /// or `.tar.gz`), else [`Target::archive`].
    pub fn best_archive(&self) -> &FileRef {
        self.archives.iter().filter(|a| crate::self_update::bundled::Compression::of(&a.file).is_some()).min_by_key(|a| a.size).unwrap_or(&self.archive)
    }
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    name: String,
    version: String,
    #[serde(default)]
    targets: BTreeMap<String, Target>,
}

/// `update.json` (already checked against `SHA256SUMS`): this system's
/// entry, when it is version 1 of the format, skwir's, of `version`, and
/// every SHA-256 in it is well formed.
pub fn parse(bytes: &[u8], version: &str) -> Result<Target, String> {
    let bad = |what: &str| tf("skwir's {file} can't be read ({what})", &[("file", &MANIFEST), ("what", &what)]);
    let schema = serde_json::from_slice::<serde_json::Value>(bytes).ok().and_then(|v| v.get("schema")?.as_u64());
    if schema.is_some_and(|s| s != u64::from(SCHEMA)) {
        return Err(bad("schema"));
    }
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|e| bad(&e.to_string()))?;
    if manifest.schema != SCHEMA || manifest.name != NAME || manifest.version.trim_start_matches('v') != version.trim_start_matches('v') {
        return Err(bad("release"));
    }
    let target = manifest.targets.get(PLATFORM).cloned().ok_or_else(|| tf("{app} has no release for this system yet", &[("app", &super::NAME)]))?;
    let hashes = std::iter::once(&target.archive.sha256).chain(target.archives.iter().map(|a| &a.sha256)).chain(target.patches.iter().flat_map(|p| [&p.sha256, &p.from_sha256]));
    if !hashes.into_iter().all(|h| h.len() == mandara_delta::SHA256_HEX_LEN && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))) {
        return Err(bad("sha256"));
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_hex_is_read() {
        assert_eq!(unhex("0aFf"), Some(vec![0x0a, 0xff]));
        for bad in ["+1", "0g", "é1", "abc", ""] {
            assert_eq!(unhex(bad), None, "{bad}");
        }
    }
    use slh_dsa::SigningKey;

    fn slh_key(seed: u8) -> SigningKey<Sha2_128s> {
        SigningKey::<Sha2_128s>::slh_keygen_internal(&[seed; 16], &[seed.wrapping_add(1); 16], &[seed.wrapping_add(2); 16])
    }

    fn slh_public(key: &SigningKey<Sha2_128s>) -> Vec<u8> {
        AsRef::<VerifyingKey<Sha2_128s>>::as_ref(key).to_bytes().as_slice().to_vec()
    }

    fn slh_sign(key: &SigningKey<Sha2_128s>, data: &[u8]) -> String {
        mandara_delta::hex(key.try_sign_with_context(data, &[], None).unwrap().to_bytes().as_slice())
    }

    /// Keys and signatures over `sums`, as a release would publish them.
    fn signed(sums: &[u8]) -> (Keys, String, String) {
        let (private, public) = mandara_delta::signing::sign::generate().unwrap();
        let slh = slh_key(7);
        let keys = Keys::parse(&format!("# test\ned25519 {public}\nslh-dsa-sha2-128s {}\n", mandara_delta::hex(&slh_public(&slh))));
        (keys, mandara_delta::signing::sign::sign(&private, sums).unwrap(), slh_sign(&slh, sums))
    }

    #[test]
    fn the_shipped_listing_holds_one_key_of_each_kind() {
        let keys = Keys::shipped();
        assert_eq!((keys.ed25519.len(), keys.slh_dsa.len()), (1, 1));
        assert_eq!(keys.slh_dsa[0].len(), 32, "SLH-DSA-SHA2-128s public keys are 32 bytes");
        assert!(VerifyingKey::<Sha2_128s>::try_from(keys.slh_dsa[0].as_slice()).is_ok());
    }

    #[test]
    fn signing_starts_after_0_9_3() {
        assert!(!must_be_signed("0.9.3") && !must_be_signed("v0.9.0") && !must_be_signed("0.1.0"));
        assert!(must_be_signed("0.10.0") && must_be_signed("v1.0.0") && must_be_signed("nonsense"));
    }

    #[test]
    fn a_release_is_genuine_only_when_both_signatures_verify() {
        let sums = b"abc  skwir-0.10.0-linux-x86_64.tar.gz\n";
        let (keys, ed, slh) = signed(sums);
        assert_eq!(checked_sums(&keys, "0.10.0", sums, Some(ed.as_bytes()), Some(slh.as_bytes())).unwrap().as_bytes(), sums);
        assert!(checked_sums(&keys, "0.10.0", sums, None, None).is_err(), "unsigned");
        assert!(checked_sums(&keys, "0.10.0", sums, Some(ed.as_bytes()), None).is_err(), "Ed25519 alone");
        assert!(checked_sums(&keys, "0.10.0", sums, None, Some(slh.as_bytes())).is_err(), "SLH-DSA alone");
        let other = b"abd  skwir-0.10.0-linux-x86_64.tar.gz\n";
        assert!(checked_sums(&keys, "0.10.0", other, Some(ed.as_bytes()), Some(slh.as_bytes())).is_err(), "another listing");
        let (_, ed_other, slh_other) = signed(sums);
        assert!(checked_sums(&keys, "0.10.0", sums, Some(ed_other.as_bytes()), Some(slh.as_bytes())).is_err(), "another Ed25519 key");
        let foreign = slh_sign(&slh_key(9), sums);
        assert!(checked_sums(&keys, "0.10.0", sums, Some(ed.as_bytes()), Some(foreign.as_bytes())).is_err(), "another SLH-DSA key");
        let _ = slh_other;
        assert!(checked_sums(&keys, "0.10.0", sums, Some(ed.as_bytes()), Some(b"zz")).is_err(), "malformed");
        let context = mandara_delta::hex(slh_key(7).try_sign_with_context(sums, b"ctx", None).unwrap().to_bytes().as_slice());
        assert!(checked_sums(&keys, "0.10.0", sums, Some(ed.as_bytes()), Some(context.as_bytes())).is_err(), "a context other than the empty one");
    }

    #[test]
    fn an_old_release_needs_no_signature_but_a_present_one_must_verify() {
        let sums = b"abc  skwir-0.9.3-linux-x86_64.tar.gz\n";
        let (keys, ed, slh) = signed(sums);
        assert!(checked_sums(&keys, "0.9.3", sums, None, None).is_ok());
        assert!(checked_sums(&keys, "0.9.3", sums, Some(ed.as_bytes()), Some(slh.as_bytes())).is_ok());
        assert!(checked_sums(&keys, "0.9.3", b"tampered", Some(ed.as_bytes()), Some(slh.as_bytes())).is_err());
        assert!(checked_sums(&keys, "0.9.3", sums, Some(ed.as_bytes()), None).is_err(), "one of two is refused");
    }

    fn manifest(version: &str, extra: &str) -> String {
        let h = "a".repeat(64);
        format!(
            r#"{{"schema":1,"name":"skwir","version":"{version}","future":true,"targets":{{"linux-x86_64":{{
              "archive":{{"file":"skwir-{version}-linux-x86_64.tar.gz","sha256":"{h}","size":300}},
              "archives":[{{"file":"skwir-{version}-linux-x86_64.tar.zst","sha256":"{h}","size":200}},{{"file":"skwir-{version}-linux-x86_64.tar.xz","sha256":"{h}","size":100}},{{"file":"skwir-{version}-linux-x86_64.tar.gz","sha256":"{h}","size":300}}],
              "binary":{{"path":"usr/bin/skwir","sha256":"{h}","size":50}},
              "patches":[{{"from":"0.9.3","from_sha256":"{h}","file":"skwir-0.9.3-to-{version}-linux-x86_64.patch.tar","sha256":"{h}","size":30,"kind":"tree"}},
                         {{"from":"0.9.2","from_sha256":"{h}","file":"x","sha256":"{h}","size":30,"kind":"file"}}]{extra}}}}}}}"#
        )
    }

    #[test]
    fn update_json_gives_the_smallest_archive_mandara_unpacks_and_tree_patches_only() {
        let target = parse(manifest("0.10.0", "").as_bytes(), "v0.10.0").unwrap();
        assert_eq!(target.best_archive().file, "skwir-0.10.0-linux-x86_64.tar.zst", ".tar.xz is smaller but not unpacked here");
        assert_eq!(target.patch_from("0.9.3").map(|p| p.size), Some(30));
        assert!(target.patch_from("v0.9.3").is_some());
        assert!(target.patch_from("0.9.2").is_none(), "a kind Mandara doesn't apply");
        assert!(target.patch_from("0.9.1").is_none());
        let plain = Target { archive: FileRef { file: "a.tar.gz".into(), ..Default::default() }, ..Default::default() };
        assert_eq!(plain.best_archive().file, "a.tar.gz");
    }

    #[test]
    fn update_json_is_refused_unless_it_is_version_1_of_skwir_for_this_release() {
        let ok = manifest("0.10.0", "");
        assert!(parse(ok.as_bytes(), "0.10.1").is_err(), "another release");
        assert!(parse(ok.replace(r#""schema":1"#, r#""schema":2"#).as_bytes(), "0.10.0").is_err());
        assert!(parse(ok.replace(r#""name":"skwir""#, r#""name":"other""#).as_bytes(), "0.10.0").is_err());
        assert!(parse(ok.replace("linux-x86_64\":", "linux-aarch64\":").as_bytes(), "0.10.0").is_err(), "no entry for this system");
        assert!(parse(ok.replacen(&"a".repeat(64), &"A".repeat(64), 1).as_bytes(), "0.10.0").is_err(), "uppercase hash");
        assert!(parse(ok.replacen(&"a".repeat(64), "abc", 1).as_bytes(), "0.10.0").is_err(), "short hash");
        assert!(parse(b"not json", "0.10.0").is_err());
    }
}
