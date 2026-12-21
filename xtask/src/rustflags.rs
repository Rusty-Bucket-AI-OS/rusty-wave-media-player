//! Compiler flags for the builds xtask starts: ours are added to the ones the person building passed in, never put in their place
//! (a `--remap-path-prefix` of theirs has to reach rustc).
//!
//! Cargo reads flags from `CARGO_ENCODED_RUSTFLAGS` (separated by 0x1f) when that is set, even to nothing, and only otherwise from
//! `RUSTFLAGS` (separated by spaces). So ours go into whichever of the two cargo will read.
use std::process::Command;

/// The separator of `CARGO_ENCODED_RUSTFLAGS`.
const SEP: char = '\x1f';

/// The variable to set and its value, given the caller's two variables and our flags (as on a command line, separated by spaces).
fn merged(encoded: Option<&str>, plain: Option<&str>, ours: &str) -> (&'static str, String) {
    let ours = ours.split_whitespace();
    match encoded {
        Some(theirs) => {
            let all: Vec<&str> = theirs.split(SEP).filter(|f| !f.is_empty()).chain(ours).collect();
            ("CARGO_ENCODED_RUSTFLAGS", all.join("\x1f"))
        }
        None => {
            let all: Vec<&str> = plain.unwrap_or_default().split_whitespace().chain(ours).collect();
            ("RUSTFLAGS", all.join(" "))
        }
    }
}

/// Give `cmd` (a cargo build) our flags after the ones in this process's environment.
pub fn add(cmd: &mut Command, ours: &str) {
    let var = |name: &str| std::env::var(name).ok();
    let (name, value) = merged(var("CARGO_ENCODED_RUSTFLAGS").as_deref(), var("RUSTFLAGS").as_deref(), ours);
    cmd.env(name, value);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIMD: &str = "-C target-feature=+simd128";

    #[test]
    fn a_callers_plain_flags_stay_and_ours_follow() {
        // Regression: Rusty Bucket's --remap-path-prefix never reached rustc, so paths of the build machine were in the wasm.
        let (name, value) = merged(None, Some("--remap-path-prefix=/home/me=/src  -C debuginfo=0"), SIMD);
        assert_eq!(
            (name, value.as_str()),
            ("RUSTFLAGS", "--remap-path-prefix=/home/me=/src -C debuginfo=0 -C target-feature=+simd128")
        );
    }

    #[test]
    fn a_callers_encoded_flags_stay_and_ours_follow_in_the_same_variable() {
        // Cargo ignores RUSTFLAGS when the encoded form is set: ours must not go there. A flag with a space in it stays one flag.
        let theirs = "--remap-path-prefix=/home/my name=/src\x1f-C\x1fdebuginfo=0";
        let (name, value) = merged(Some(theirs), Some("--cfg ignored_by_cargo"), SIMD);
        assert_eq!(name, "CARGO_ENCODED_RUSTFLAGS");
        assert_eq!(
            value.split(SEP).collect::<Vec<_>>(),
            ["--remap-path-prefix=/home/my name=/src", "-C", "debuginfo=0", "-C", "target-feature=+simd128"]
        );
    }

    #[test]
    fn without_caller_flags_there_are_only_ours_and_none_stay_none() {
        assert_eq!(merged(None, None, SIMD), ("RUSTFLAGS", SIMD.to_string()));
        assert_eq!(merged(None, Some("-C debuginfo=0"), ""), ("RUSTFLAGS", "-C debuginfo=0".to_string()));
        // Set to nothing still means "the encoded form": cargo reads it and not RUSTFLAGS.
        assert_eq!(merged(Some(""), Some("--cfg x"), SIMD).1, "-C\x1ftarget-feature=+simd128");
        assert_eq!(merged(Some(""), None, ""), ("CARGO_ENCODED_RUSTFLAGS", String::new()));
    }
}
