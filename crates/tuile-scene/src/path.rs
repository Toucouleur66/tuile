// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where a node stands in a document: the path every refusal names.
//!
//! Written as a JSON Pointer (RFC 6901): `/atmosphere/physical/medium/aerosol/turbidity`,
//! `/time/at`, `/look/contrast/keys/2/1`. The same path in either notation,
//! because both notations are one tree.

use std::fmt;

/// One step down a document: a key of a map or an index into a list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Segment {
    Key(String),
    Index(usize),
}

/// A node's place in a document, from its root.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Path(Vec<Segment>);

impl Path {
    /// The document itself.
    pub fn root() -> Self {
        Self(Vec::new())
    }

    /// The node under `key` of this map.
    pub fn key(&self, key: &str) -> Self {
        let mut segments = self.0.clone();
        segments.push(Segment::Key(key.to_owned()));
        Self(segments)
    }

    /// The node at `index` of this list.
    pub fn index(&self, index: usize) -> Self {
        let mut segments = self.0.clone();
        segments.push(Segment::Index(index));
        Self(segments)
    }

    /// Its steps, from the root.
    pub fn segments(&self) -> &[Segment] {
        &self.0
    }

    /// Whether this is the document itself.
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// The path as a JSON Pointer (RFC 6901): empty for the root, `~` and
    /// `/` in a key escaped as `~0` and `~1`.
    pub fn pointer(&self) -> String {
        let mut text = String::new();
        for segment in &self.0 {
            text.push('/');
            match segment {
                Segment::Key(key) => text.push_str(&key.replace('~', "~0").replace('/', "~1")),
                Segment::Index(index) => text.push_str(&index.to_string()),
            }
        }
        text
    }
}

impl fmt::Display for Path {
    /// The JSON Pointer, or `(the document)` for the root, whose pointer is
    /// empty.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_root() {
            f.write_str("(the document)")
        } else {
            f.write_str(&self.pointer())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_a_json_pointer() {
        let p = Path::root()
            .key("look")
            .key("contrast")
            .key("keys")
            .index(2);
        assert_eq!(p.pointer(), "/look/contrast/keys/2");
        assert_eq!(p.to_string(), "/look/contrast/keys/2");
        assert_eq!(Path::root().pointer(), "");
        assert_eq!(Path::root().to_string(), "(the document)");
    }

    #[test]
    fn tilde_and_slash_in_a_key_are_escaped() {
        assert_eq!(Path::root().key("a/b~c").pointer(), "/a~1b~0c");
    }
}
