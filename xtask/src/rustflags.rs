//! Compiler flags for the builds xtask starts.
//!
//! Ours are added to the ones the person building passed in, never put in their place (a `--remap-path-prefix` of theirs has to reach
//! rustc). Release builds also get ours of that kind ([`release`]), so the files we hand out do not carry the build machine's paths: the
//! home folder's name, the cargo and rustup folders, the checkout.
//!
//! Cargo reads flags from `CARGO_ENCODED_RUSTFLAGS` (separated by 0x1f) when that is set, even to nothing, and only otherwise from
//! `RUSTFLAGS` (separated by spaces). We always answer in the encoded form, with the caller's flags from whichever of the two cargo would
//! have read: it is the one form in which a path with a space in it stays one flag.
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variable cargo reads first.
pub const VAR: &str = "CARGO_ENCODED_RUSTFLAGS";
/// Its separator.
const SEP: &str = "\x1f";

/// What the build machine's folders are called in the files we build.
const CHECKOUT_AS: &str = "/rusty-wave";
const CARGO_AS: &str = "/cargo";
const RUSTUP_AS: &str = "/rustup";

/// The value of [`VAR`]: the caller's flags (their two variables as given), then ours.
pub(crate) fn merged(encoded: Option<&str>, plain: Option<&str>, ours: &[String]) -> String {
    let theirs: Vec<&str> = match encoded {
        Some(e) => e.split(SEP).filter(|f| !f.is_empty()).collect(),
        None => plain.unwrap_or_default().split_whitespace().collect(),
    };
    theirs.into_iter().chain(ours.iter().map(String::as_str)).collect::<Vec<_>>().join(SEP)
}

/// The value of [`VAR`] for a build with our flags `ours` after the ones in this process's environment. For a build in a container,
/// which does not see this environment.
pub fn encoded(ours: &[String]) -> String {
    let var = |name: &str| std::env::var(name).ok();
    merged(var(VAR).as_deref(), var("RUSTFLAGS").as_deref(), ours)
}

/// Give `cmd` (a cargo build) the flags `ours` after the ones in this process's environment.
pub fn set(cmd: &mut Command, ours: &[String]) {
    cmd.env(VAR, encoded(ours));
}

/// Flags as on a command line, one by one. None of ours written that way has a space in it.
pub fn words(flags: &str) -> Vec<String> {
    flags.split_whitespace().map(str::to_string).collect()
}

/// The flags that give the three folders their neutral names. A later flag wins in rustc, so a cargo or rustup folder inside the
/// checkout keeps its own name.
pub fn remap(checkout: &Path, cargo_home: &Path, rustup_home: &Path) -> Vec<String> {
    [(checkout, CHECKOUT_AS), (cargo_home, CARGO_AS), (rustup_home, RUSTUP_AS)]
        .iter()
        .filter(|(from, _)| !from.as_os_str().is_empty())
        .map(|(from, to)| format!("--remap-path-prefix={}={to}", from.display()))
        .collect()
}

/// The checkout this xtask was built in.
fn checkout() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    dir.canonicalize().unwrap_or(dir)
}

/// Where cargo or rustup keeps its files: its variable, else its folder in the home folder (empty when there is neither).
fn tool_home(variable: &str, folder: &str) -> PathBuf {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var(variable)
        .or_else(|| Some(var("HOME").or_else(|| var("USERPROFILE"))?.join(folder)))
        .unwrap_or_default()
}

/// The flags of a release build: the build's own (`extra`, as on a command line), then the folder names (`remap`).
pub(crate) fn with_remap(extra: &str, remap: Vec<String>) -> Vec<String> {
    let mut flags = words(extra);
    flags.extend(remap);
    flags
}

/// The flags of a release build on this machine: `extra` (as on a command line), then the neutral folder names.
pub fn release(extra: &str) -> Vec<String> {
    with_remap(
        extra,
        remap(&checkout(), &tool_home("CARGO_HOME", ".cargo"), &tool_home("RUSTUP_HOME", ".rustup")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simd() -> Vec<String> {
        words("-C target-feature=+simd128")
    }

    fn split(value: &str) -> Vec<&str> {
        value.split(SEP).collect()
    }

    #[test]
    fn a_callers_plain_flags_stay_and_ours_follow() {
        // Regression: Rusty Bucket's --remap-path-prefix never reached rustc, so paths of the build machine were in the wasm.
        let value = merged(None, Some("--remap-path-prefix=/home/me=/src  -C debuginfo=0"), &simd());
        assert_eq!(
            split(&value),
            ["--remap-path-prefix=/home/me=/src", "-C", "debuginfo=0", "-C", "target-feature=+simd128"]
        );
    }

    #[test]
    fn a_callers_encoded_flags_stay_and_ours_follow() {
        // Cargo ignores RUSTFLAGS when the encoded form is set, so we do too. A flag with a space in it stays one flag.
        let theirs = "--remap-path-prefix=/home/my name=/src\x1f-C\x1fdebuginfo=0";
        let value = merged(Some(theirs), Some("--cfg ignored_by_cargo"), &simd());
        assert_eq!(
            split(&value),
            ["--remap-path-prefix=/home/my name=/src", "-C", "debuginfo=0", "-C", "target-feature=+simd128"]
        );
    }

    #[test]
    fn without_caller_flags_there_are_only_ours_and_none_stay_none() {
        assert_eq!(merged(None, None, &simd()), "-C\x1ftarget-feature=+simd128");
        assert_eq!(merged(None, Some("-C debuginfo=0"), &[]), "-C\x1fdebuginfo=0");
        // Set to nothing still means "the encoded form": RUSTFLAGS is not read.
        assert_eq!(merged(Some(""), Some("--cfg x"), &simd()), "-C\x1ftarget-feature=+simd128");
        assert_eq!(merged(Some(""), None, &[]), "");
    }

    #[test]
    fn a_release_build_names_the_three_folders_neutrally_after_the_callers_flags() {
        let ours = remap(
            Path::new("/home/my name/Repos/rusty-wave"),
            Path::new("/home/my name/.cargo"),
            Path::new("/home/my name/.rustup"),
        );
        assert_eq!(
            ours,
            [
                "--remap-path-prefix=/home/my name/Repos/rusty-wave=/rusty-wave",
                "--remap-path-prefix=/home/my name/.cargo=/cargo",
                "--remap-path-prefix=/home/my name/.rustup=/rustup",
            ]
        );
        // The caller's own mapping comes first and the spaces survive.
        let value = merged(None, Some("--remap-path-prefix=/opt/sdk=/sdk"), &ours);
        assert_eq!(split(&value).len(), 4);
        assert_eq!(split(&value)[0], "--remap-path-prefix=/opt/sdk=/sdk");
        assert_eq!(split(&value)[1..], ours[..]);
        // A folder that is not known is left out instead of mapping the empty prefix, which would match every path.
        assert_eq!(
            remap(Path::new("/src"), Path::new(""), Path::new("")),
            ["--remap-path-prefix=/src=/rusty-wave"]
        );
    }

    #[test]
    fn the_flags_of_this_machine_keep_the_extra_ones_first_and_cover_its_checkout() {
        let flags = release("-C target-feature=+simd128");
        let here = checkout();
        assert!(here.is_absolute() && here.join("xtask/src/rustflags.rs").exists(), "{}", here.display());
        assert_eq!(flags[..2], ["-C", "target-feature=+simd128"]);
        assert_eq!(flags[2], format!("--remap-path-prefix={}=/rusty-wave", here.display()));
        assert!(flags.iter().all(|f| !f.starts_with("--remap-path-prefix==")), "{flags:?}");
    }
}
