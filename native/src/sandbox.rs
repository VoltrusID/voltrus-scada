//! The macOS App Sandbox, which the Mac App Store build runs in
//! (`native/scripts/build-mas.sh`; the direct download does not). The same
//! binary serves both, so this is asked at run time.
//!
//! What differs in it:
//! - a project folder outside the app's container opens again only through a
//!   security-scoped bookmark ([`bookmark`], [`resolve`]); the bundled server
//!   inherits the access the console has;
//! - no LaunchAgent can be written, so the local station's setup is not
//!   offered;
//! - the features sold through Voltrus Connect are left out, as an App Store
//!   app may sell them only through Apple (App Review 3.1.1).

use std::path::{Path, PathBuf};

/// Whether this process runs in the App Sandbox.
#[cfg(target_os = "macos")]
pub fn active() -> bool {
    static ACTIVE: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some());
    *ACTIVE
}

/// Only macOS has it.
#[cfg(not(target_os = "macos"))]
pub fn active() -> bool {
    false
}

/// A bookmark that opens `path` again after a restart of the app, as base64.
/// Call it while the app has access to `path` (it was just picked).
#[cfg(target_os = "macos")]
pub fn bookmark(path: &Path) -> Option<String> {
    use base64::Engine;
    use objc2_foundation::{NSString, NSURL, NSURLBookmarkCreationOptions};
    let url = NSURL::fileURLWithPath(&NSString::from_str(path.to_str()?));
    let data = url
        .bookmarkDataWithOptions_includingResourceValuesForKeys_relativeToURL_error(
            NSURLBookmarkCreationOptions::WithSecurityScope,
            None,
            None,
        )
        .inspect_err(|error| eprintln!("voltrus-native: sandbox: no bookmark: {error}"))
        .ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(data.to_vec()))
}

#[cfg(not(target_os = "macos"))]
pub fn bookmark(_: &Path) -> Option<String> {
    None
}

/// The folder of a [`bookmark`] (where it is now, if it was moved), with
/// access to it until the app quits. `None` when it is gone.
#[cfg(target_os = "macos")]
pub fn resolve(bookmark: &str) -> Option<PathBuf> {
    use base64::Engine;
    use objc2_foundation::{NSData, NSURL, NSURLBookmarkResolutionOptions};
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(bookmark)
        .ok()?;
    let url = unsafe {
        NSURL::URLByResolvingBookmarkData_options_relativeToURL_bookmarkDataIsStale_error(
            &NSData::with_bytes(&bytes),
            NSURLBookmarkResolutionOptions::WithSecurityScope,
            None,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    if !unsafe { url.startAccessingSecurityScopedResource() } {
        return None;
    }
    Some(PathBuf::from(url.path()?.to_string()))
}

#[cfg(not(target_os = "macos"))]
pub fn resolve(_: &str) -> Option<PathBuf> {
    None
}

/// Whether process `pid` runs the executable `exe`. `ps` cannot be started
/// in the sandbox; this can be asked there.
#[cfg(target_os = "macos")]
pub fn runs(pid: i32, exe: &Path) -> bool {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let Ok(length @ 1..) = usize::try_from(length) else {
        return false;
    };
    let path = PathBuf::from(String::from_utf8_lossy(&buffer[..length]).into_owned());
    let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    real(&path) == real(exe)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_known_by_its_executable() {
        let me = std::process::id() as i32;
        assert!(runs(me, &std::env::current_exe().unwrap()));
        assert!(!runs(me, Path::new("/bin/ls")));
        assert!(!runs(-1, Path::new("/bin/ls")));
    }

    #[test]
    fn a_broken_bookmark_opens_nothing() {
        assert_eq!(resolve("not base64!"), None);
        assert_eq!(resolve("AAAA"), None);
    }
}
