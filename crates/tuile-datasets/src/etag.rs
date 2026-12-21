// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Validators: what a reader sends back to say which revision it holds.

use tuile_catalogue::Revision;

/// The validator of a catalogue revision: a strong one, the digest of the
/// document's bytes in quotes. The same bytes are the same validator on every
/// instance and across restarts.
pub fn of(revision: &Revision) -> String {
    format!("\"{}\"", revision.digest)
}

/// Whether an `If-None-Match` header value names `etag`.
///
/// The weak comparison of RFC 9110 section 13.1.2: the weakness flag is
/// ignored on either side; `*` names anything; a list names what any of its
/// members names.
pub fn names(if_none_match: &str, etag: &str) -> bool {
    let held = opaque_tag(etag);
    if_none_match.split(',').any(|t| {
        let t = t.trim();
        t == "*" || opaque_tag(t) == held
    })
}

/// Whether an `If-Match` header value names `etag`.
///
/// The strong comparison of RFC 9110 section 13.1.1: a weak validator never
/// matches; `*` names any current document.
pub fn names_strongly(if_match: &str, etag: &str) -> bool {
    if_match.split(',').any(|t| {
        let t = t.trim();
        t == "*" || (!t.starts_with("W/") && t == etag)
    })
}

/// A validator without its weakness flag.
fn opaque_tag(validator: &str) -> &str {
    validator.strip_prefix("W/").unwrap_or(validator)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_validator_is_named_by_itself_weakly_by_a_list_and_by_a_star() {
        let etag = "\"abc\"";
        for sent in ["\"abc\"", "W/\"abc\"", "\"x\", W/\"abc\"", " * "] {
            assert!(names(sent, etag), "{sent}");
        }
        assert!(names("\"abc\"", "W/\"abc\""));
        for sent in ["\"abcd\"", "W/\"x\"", ""] {
            assert!(!names(sent, etag), "{sent}");
        }
    }

    #[test]
    fn if_match_is_compared_strongly() {
        let etag = "\"abc\"";
        for sent in ["\"abc\"", "\"x\", \"abc\"", "*"] {
            assert!(names_strongly(sent, etag), "{sent}");
        }
        for sent in ["W/\"abc\"", "\"abcd\"", ""] {
            assert!(!names_strongly(sent, etag), "{sent}");
        }
    }

    #[test]
    fn the_validator_is_the_digest_in_quotes() {
        let loaded = tuile_catalogue::Catalogue::read(b"schema_version = 1").expect("a document");
        let revision = loaded.catalogue.revision();
        assert_eq!(of(revision), format!("\"{}\"", revision.digest));
    }
}
