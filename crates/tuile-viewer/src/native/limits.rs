// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The process's limit on open files, which the tile store and a pool of
//! connections go through at start.
//!
//! A process started by the desktop — an icon, or a terminal opened from one —
//! gets a soft limit of 256 descriptors, where a login shell hands out
//! thousands. Every native front end of the viewer (the window, the headless
//! runner, the terminal) goes through here before it opens its store, so that
//! none of them meets the limit by itself.

/// The soft limit the viewer asks for.
pub(crate) const WANTED: u64 = 8192;

/// Raises this process's soft limit on open files as far as the system
/// allows, up to [`WANTED`]. The soft limit is the process's own to raise to
/// the hard one. Returns the limit in force afterwards; failing is worth a
/// line and not worth stopping for (a start that then runs out says so, see
/// [`explain`]).
#[cfg(unix)]
pub(crate) fn lift_the_open_file_limit() -> Option<u64> {
    match rlimit::increase_nofile_limit(WANTED) {
        Ok(limit) => Some(limit),
        Err(error) => {
            tracing::error!("could not raise the open-file limit: {error}");
            None
        }
    }
}

#[cfg(not(unix))]
pub(crate) fn lift_the_open_file_limit() -> Option<u64> {
    None
}

/// The soft limit now in force, if the system says.
#[cfg(any(feature = "offscreen", test))]
#[cfg(unix)]
fn current() -> Option<u64> {
    rlimit::Resource::NOFILE.get_soft().ok()
}

#[cfg(any(feature = "offscreen", test))]
#[cfg(not(unix))]
fn current() -> Option<u64> {
    None
}

/// A start's failure in words a person can act on: an "I/O error" that is
/// really too many open files says how many this shell allows, and what to
/// type.
#[cfg(any(feature = "offscreen", test))]
pub(crate) fn explain(why: &str) -> String {
    explained(why, current())
}

#[cfg(any(feature = "offscreen", test))]
fn explained(why: &str, limit: Option<u64>) -> String {
    let lower = why.to_ascii_lowercase();
    if !(lower.contains("too many open files") || lower.contains("os error 24")) {
        return why.to_owned();
    }
    let allows = limit.map_or_else(|| "too few".to_owned(), |n| n.to_string());
    format!(
        "{why}\nthe tile store needs more open files than this shell allows ({allows}): \
         raise the limit with `ulimit -n {WANTED}` in this shell, then start again"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_many_open_files_says_what_to_type() {
        let why = "native fetcher setup: I/O error => coding error, source: Too many open files (os error 24)";
        let said = explained(why, Some(256));
        assert!(said.starts_with(why), "{said}");
        assert!(said.contains("(256)"), "{said}");
        assert!(said.contains("ulimit -n 8192"), "{said}");
        // Any other failure is left as it is.
        assert_eq!(explained("no token", Some(256)), "no token");
    }

    /// What the child process of the two tests below does, started by a shell
    /// that lowered the limits for it alone: this test's own process never
    /// changes its limit.
    #[cfg(unix)]
    fn in_a_shell_that_allows_256(setting: &str, then: &str) -> std::process::Output {
        let exe = std::env::current_exe().expect("the test binary");
        let script = format!(r#"ulimit {setting} 256 && exec "$0" --exact {then} --nocapture"#);
        std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .arg(exe)
            .env("TUILE_LIMIT_CHILD", "1")
            .output()
            .expect("a shell")
    }

    #[cfg(unix)]
    fn opened(n: usize) -> usize {
        let files: Vec<_> = (0..n)
            .filter_map(|_| std::fs::File::open("/dev/null").ok())
            .collect();
        files.len()
    }

    /// Soft limit 256, hard limit untouched: the start raises it and then
    /// opens the thousand files that fail without.
    #[cfg(unix)]
    #[test]
    fn a_soft_limit_of_256_is_raised_before_the_store_opens() {
        let name = "native::limits::tests::a_soft_limit_of_256_is_raised_before_the_store_opens";
        if std::env::var_os("TUILE_LIMIT_CHILD").is_some() {
            assert_eq!(current(), Some(256), "the shell lowered the soft limit");
            assert!(opened(1000) < 1000, "256 files are not 1000");
            let after = lift_the_open_file_limit().expect("raised");
            assert!(after > 1000, "raised to {after}");
            assert_eq!(opened(1000), 1000);
            return;
        }
        let out = in_a_shell_that_allows_256("-S -n", name);
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    }

    /// Hard limit 256 too: nothing can be raised, and the failure says why
    /// and what to type.
    #[cfg(unix)]
    #[test]
    fn a_hard_limit_of_256_is_said_in_words() {
        let name = "native::limits::tests::a_hard_limit_of_256_is_said_in_words";
        if std::env::var_os("TUILE_LIMIT_CHILD").is_some() {
            lift_the_open_file_limit();
            assert_eq!(current(), Some(256));
            let said = explain("I/O error, source: Too many open files (os error 24)");
            assert!(
                said.contains("(256)") && said.contains("ulimit -n"),
                "{said}"
            );
            return;
        }
        let out = in_a_shell_that_allows_256("-n", name);
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
    }
}
