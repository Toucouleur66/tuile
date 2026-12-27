// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a host was built with, and the use a scene makes of it.

use std::str::FromStr;
use std::sync::Arc;

use crate::{Extension, Params, Refusal, Used, Version};

/// The extensions a host was built with: what it hands an engine, whether or
/// not a scene uses them.
#[derive(Clone, Default)]
pub struct Offered(pub Vec<Arc<dyn Extension>>);

/// The version a scene was written for: a major, and the least minor it
/// takes where it names one. `1`, `1.2`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked {
    pub major: u32,
    pub minor: Option<u32>,
}

impl Asked {
    /// Whether a scene written for this plays with `version`.
    pub fn takes(&self, version: Version) -> bool {
        self.major == version.0 && self.minor.is_none_or(|least| version.1 >= least)
    }
}

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.major)?;
        self.minor.map_or(Ok(()), |minor| write!(f, ".{minor}"))
    }
}

impl FromStr for Asked {
    type Err = Refusal;

    fn from_str(text: &str) -> Result<Self, Refusal> {
        let wrong = || Refusal(format!("`{text}` is no version: write `1` or `1.2`"));
        let number = |part: &str| {
            let digits = part.bytes().all(|b| b.is_ascii_digit());
            digits
                .then(|| part.parse::<u32>().ok())
                .flatten()
                .ok_or_else(wrong)
        };
        let (major, minor) = match text.split_once('.') {
            Some((major, minor)) => (major, Some(minor)),
            None => (text, None),
        };
        Ok(Self {
            major: number(major)?,
            minor: minor.map(number).transpose()?,
        })
    }
}

impl Offered {
    /// Each held to the rules of its declaration, and no two of one
    /// identifier or one prefix.
    pub fn check(&self) -> Result<(), Refusal> {
        for (i, extension) in self.0.iter().enumerate() {
            let manifest = extension.manifest();
            manifest.check()?;
            let mut before = self.0[..i].iter().map(|other| other.manifest());
            if let Some(other) = before.find(|other| other.shares_a_name(manifest)) {
                return Err(manifest.clash(other));
            }
        }
        Ok(())
    }

    /// A use of the extension `id`, in a version that `version` takes, with
    /// the parameters `with`, held to its declaration. Refused with what the
    /// host has, for one it has not.
    pub fn used(&self, id: &str, version: Asked, with: Params) -> Result<Used, Refusal> {
        self.check()?;
        let Some(extension) = self.0.iter().find(|e| e.manifest().id == id) else {
            return Err(Refusal(format!(
                "extension `{id}` version {version} is not in this host, which has {self}"
            )));
        };
        let has = extension.manifest().version;
        if !version.takes(has) {
            return Err(Refusal(format!(
                "extension `{id}` is asked in version {version}, and this host has {has}"
            )));
        }
        let used = Used {
            extension: extension.clone(),
            with,
        };
        used.checked()
    }
}

/// Their names and versions.
impl std::fmt::Display for Offered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.0.is_empty() {
            return f.write_str("none");
        }
        let one = |e: &Arc<dyn Extension>| {
            let manifest = e.manifest();
            format!("`{}` {}", manifest.id, manifest.version)
        };
        f.write_str(&self.0.iter().map(one).collect::<Vec<_>>().join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::Spans;
    use crate::ParamValue;

    fn asked(text: &str) -> Asked {
        text.parse().expect("a version")
    }

    fn offered(extensions: Vec<Spans>) -> Offered {
        let shared = |e| Arc::new(e) as Arc<dyn Extension>;
        Offered(extensions.into_iter().map(shared).collect())
    }

    #[test]
    fn a_scene_asks_a_major_and_perhaps_a_minor() {
        for (text, version, taken) in [
            ("1", Version(1, 0, 0), true),
            ("1", Version(1, 9, 3), true),
            ("1", Version(2, 0, 0), false),
            ("1.2", Version(1, 2, 0), true),
            ("1.2", Version(1, 1, 9), false),
            ("1.2", Version(2, 2, 0), false),
        ] {
            assert_eq!(asked(text).takes(version), taken, "{text} of {version}");
            assert_eq!(asked(text).to_string(), text);
        }
        for wrong in ["", "v1", "+1", "1.", ".2", "1.2.3", "-1", "99999999999"] {
            let why = wrong.parse::<Asked>().expect_err(wrong);
            assert!(why.0.contains(wrong), "{why}");
        }
    }

    /// A use is made of what the host has, its left-out parameters at their
    /// defaults; the refusal of any other says what the host has.
    #[test]
    fn a_use_is_made_of_what_the_host_has() {
        let host = offered(vec![Spans::named("example.spans", "spans")]);
        let used = host.used("example.spans", asked("1"), Params::default());
        assert_eq!(used.expect("taken").with.number("width"), 2.0);
        let wide = Params::stated([("width", ParamValue::Number(-1.0))]);
        for (id, version, with, said) in [
            (
                "example.huts",
                "1",
                Params::default(),
                "`example.spans` 1.2.3",
            ),
            ("example.spans", "2", Params::default(), "1.2.3"),
            ("example.spans", "1.3", Params::default(), "1.3"),
            ("example.spans", "1", wide, "width"),
        ] {
            let used = host.used(id, asked(version), with);
            let why = used.err().expect(said).0;
            assert!(why.contains(id) && why.contains(said), "{why}");
        }
        let none = Offered::default().used("example.spans", asked("1"), Params::default());
        assert!(none.err().expect("none").0.contains("none"));
    }

    #[test]
    fn no_two_extensions_of_a_host_share_a_name() {
        let first = || Spans::named("example.spans", "spans");
        let apart = offered(vec![first(), Spans::named("example.huts", "huts")]);
        assert_eq!(apart.check(), Ok(()));
        for second in [first(), Spans::named("example.huts", "spans")] {
            let why = offered(vec![first(), second]).check().expect_err("shared");
            assert!(why.0.contains("example.spans"), "{why}");
        }
    }
}
