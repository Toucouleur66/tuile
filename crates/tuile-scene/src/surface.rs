// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the language surfaces call. The TypeScript package (WebAssembly in
//! a browser, a native addon in Node) and the Python package bind this one
//! function, so that each binding is a few lines of glue and none of them
//! decides anything: the reading, the refusal, the canonical form and the
//! digest are the model's.

use crate::{from_json, from_yaml};

/// A document accepted: its canonical form, digest and YAML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// RFC 8785 canonical JSON.
    pub canonical: String,
    /// `sha256:` and the hexadecimal SHA-256 of `canonical`.
    pub digest: String,
    pub yaml: String,
}

/// A document refused, flattened for a binding: the sentence, the node as a
/// JSON Pointer, and the refusal's name ([`crate::ErrorKind::code`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub message: String,
    pub path: String,
    pub code: &'static str,
}

/// Reads one document in `notation` (`"json"` or `"yaml"`), validates it and
/// digests it. A notation that is neither is refused at the root as
/// `unknown-notation`.
pub fn check(text: &str, notation: &str) -> Result<Checked, Refusal> {
    let read = match notation {
        "json" => from_json(text),
        "yaml" => from_yaml(text),
        other => {
            return Err(Refusal {
                message: format!("`{other}` is not a notation: \"json\" or \"yaml\""),
                path: String::new(),
                code: "unknown-notation",
            })
        }
    };
    let document = read.map_err(|error| Refusal {
        message: error.to_string(),
        path: error.path.pointer(),
        code: error.kind.code(),
    })?;
    Ok(Checked {
        canonical: document.to_canonical_json(),
        digest: document.digest().to_string(),
        yaml: document.to_yaml(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_is_checked_in_either_notation() {
        let json = check(r#"{"scene": 0, "look": {"contrast": 1.5}}"#, "json").unwrap();
        let yaml = check("scene: 0\nlook:\n  contrast: 1.5\n", "yaml").unwrap();
        assert_eq!(json, yaml);
        assert_eq!(json.canonical, r#"{"look":{"contrast":1.5},"scene":0}"#);
    }

    #[test]
    fn a_refusal_is_flattened_with_its_node_and_name() {
        let refusal = check("scene: 0\nlook:\n  contrast: 9\n", "yaml").unwrap_err();
        assert_eq!(refusal.path, "/look/contrast");
        assert_eq!(refusal.code, "out-of-range");
        assert!(refusal.message.starts_with("/look/contrast: "));
        assert_eq!(check("{}", "toml").unwrap_err().code, "unknown-notation");
    }
}
