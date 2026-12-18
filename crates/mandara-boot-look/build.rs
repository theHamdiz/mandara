//! Link flags for the `mandara-boot-look` companion: the shell's own
//! (crates/mandara-app/build.rs), so both binaries load the same way.

#[path = "../mandara-app/build_support.rs"]
mod build_support;

fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../mandara-app/build_support.rs");
    println!("cargo:rerun-if-env-changed=RUSTC_WRAPPER");
    if build_support::packed_relocations(&os, &env, &arch, build_glibc()) {
        // RELR, as for the shell: only where the linked glibc's loader reads it.
        println!("cargo:rustc-link-arg-bins=-Wl,-z,pack-relative-relocs");
    }
    if os == "linux" && build_support::keep_text_sections(|key| std::env::var_os(key)) {
        println!("cargo:rustc-link-arg-bins={}", build_support::KEEP_TEXT_SECTION_PREFIX);
    }
}

/// (major, minor) of the glibc this build links against.
#[cfg(target_env = "gnu")]
fn build_glibc() -> Option<(u32, u32)> {
    // SAFETY: gnu_get_libc_version returns a static NUL-terminated string.
    let v = unsafe { std::ffi::CStr::from_ptr(libc::gnu_get_libc_version()) }.to_str().ok()?;
    let mut parts = v.split('.').map(|p| p.parse().ok());
    Some((parts.next()??, parts.next()??))
}

#[cfg(not(target_env = "gnu"))]
fn build_glibc() -> Option<(u32, u32)> {
    None
}
