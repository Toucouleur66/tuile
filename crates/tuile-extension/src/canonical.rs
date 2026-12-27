// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The canonical form of a piece of data, and its digest: the scene
//! document's and a manifest's alike.
//!
//! **The canonical form** is the JSON Canonicalization Scheme (RFC 8785):
//! object keys sorted by their UTF-16 code units, no whitespace, strings
//! escaped as RFC 8785 says, and every number written as ECMAScript writes a
//! double: the shortest digits that read back to the same double, `1` for
//! one, `1e-7`, `1e+21`. It is taken on the data, not the text, so key order
//! and the spelling of a number (`1.10`, `1.1`) leave it unchanged.
//!
//! **The digest** is SHA-256 of the canonical form's UTF-8 bytes, written
//! `sha256:` and 64 lowercase hexadecimal digits.

use std::fmt;
use std::fmt::Write as _;

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// SHA-256 of a canonical form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Digest(pub [u8; 32]);

impl Digest {
    /// The digest of a canonical text.
    pub fn of_canonical(canonical: &str) -> Self {
        let hash = Sha256::digest(canonical.as_bytes());
        let mut bytes = [0u8; 32];
        for (byte, value) in bytes.iter_mut().zip(hash.iter()) {
            *byte = *value;
        }
        Self(bytes)
    }

    /// The digest of `data`'s JSON form: of plain data, whose every map is
    /// keyed by text.
    pub fn of(data: &impl Serialize) -> Self {
        Self::of_canonical(&canonical(&serde_json::json!(data)))
    }
}

impl fmt::Display for Digest {
    /// `sha256:` and 64 lowercase hexadecimal digits.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sha256:")?;
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// The canonical form (RFC 8785) of a tree.
pub fn canonical(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match n.as_f64() {
            Some(x) => write_number(x, out),
            None => out.push_str(&n.to_string()),
        },
        Value::String(s) => write_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            let mut keys: Vec<&String> = entries.keys().collect();
            keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                if let Some(item) = entries.get(key) {
                    write_canonical(item, out);
                }
            }
            out.push('}');
        }
    }
}

/// A double as ECMAScript's `Number.prototype.toString` writes it
/// (ECMA-262, Number::toString), which RFC 8785 adopts. `x` is finite: the
/// model holds no other.
pub fn write_number(x: f64, out: &mut String) {
    if x == 0.0 {
        // Both zeros are `0`.
        out.push('0');
        return;
    }
    if x < 0.0 {
        out.push('-');
    }
    // Rust writes the shortest digits that read back to the same double:
    // `d[.ddd]e±x`. ECMAScript's `k`, `n` and digits follow from them.
    let scientific = format!("{:e}", x.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let k = digits.len() as i64;
    let n = exponent + 1;
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        let (whole, fraction) = digits.split_at(n as usize);
        out.push_str(whole);
        out.push('.');
        out.push_str(fraction);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        let e = n - 1;
        let (first, rest) = digits.split_at(1);
        out.push_str(first);
        if !rest.is_empty() {
            out.push('.');
            out.push_str(rest);
        }
        out.push('e');
        out.push(if e >= 0 { '+' } else { '-' });
        let _ = write!(out, "{}", e.abs());
    }
}

/// A string as RFC 8785 writes it: `"` and `\` escaped, the controls as
/// `\b \t \n \f \r` or `\u00xx`, everything else as itself.
pub fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(x: f64) -> String {
        let mut out = String::new();
        write_number(x, &mut out);
        out
    }

    #[test]
    fn numbers_are_written_as_ecmascript_writes_them() {
        // RFC 8785, appendix B, and ECMA-262's examples.
        for (x, text) in [
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.0, "-1"),
            (0.1, "0.1"),
            (1.1, "1.1"),
            (100.0, "100"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (1e-6, "0.000001"),
            (1e-7, "1e-7"),
            (123456789.0, "123456789"),
            (1.5e-7, "1.5e-7"),
            (9007199254740992.0, "9007199254740992"),
            (295147905179352830000.0, "295147905179352830000"),
            (4.5, "4.5"),
            (0.002, "0.002"),
            (0.000001, "0.000001"),
            (333333333.3333332, "333333333.3333332"),
            (1e23, "1e+23"),
            (5e-324, "5e-324"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (13.558e-6, "0.000013558"),
        ] {
            assert_eq!(number(x), text, "{x:e}");
            assert_eq!(number(x).parse::<f64>().ok(), Some(x), "{x:e} reads back");
        }
    }

    #[test]
    fn keys_sort_by_utf16_code_units() {
        // RFC 8785 §3.2.3: by UTF-16 code units, not by code points or bytes.
        let value: Value = serde_json::json!({ "\u{e9}": 1, "z": 2, "\u{1f600}": 3, "a": 4 });
        assert_eq!(
            canonical(&value),
            "{\"a\":4,\"z\":2,\"\u{e9}\":1,\"\u{1f600}\":3}"
        );
    }

    #[test]
    fn strings_escape_as_the_scheme_says() {
        let value = Value::String("a\"b\\c\n\u{1}/\u{7f}é".to_owned());
        assert_eq!(canonical(&value), "\"a\\\"b\\\\c\\n\\u0001/\u{7f}é\"");
    }

    #[test]
    fn the_digest_is_sha256_of_the_canonical_text() {
        // SHA-256 of the empty string and of "abc" (FIPS 180-2's examples).
        assert_eq!(
            Digest::of_canonical("").to_string(),
            "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            Digest::of_canonical("abc").to_string(),
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
