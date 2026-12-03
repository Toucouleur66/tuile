// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film's substitute for its base imagery, named by a file in the
//! viewer's configuration vocabulary
//! (`docs/explorations/imagery-layer-substitution.md`, §5).
//!
//! The file is a viewer's `[[<section>.imagery]]` list, as it is: the layer
//! of the film's imagery asset names its substitute — another layer of the
//! list, a catalog asset or a tile server's URL template — and the rule's
//! numbers.
//!
//! ```toml
//! [[ion.imagery]]
//! key = "aerial"
//! asset = 2
//! substitute = "aerial-far"
//! substitute_gap = 1
//! substitute_hysteresis = 0
//!
//! [[ion.imagery]]
//! key = "aerial-far"
//! template = "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
//! max_level = 18
//! attribution = "© the pictures' owner"
//! token_url = "https://tiles.example/"
//! token_cookie = "Visit"
//! token_header = "X-Tile-Token"
//! ```
//!
//! **No token is read from it.** A film's file travels to the machines that
//! bake; a layer that takes a token names its issuer (`token_url`), and the
//! token it hands out is held in memory by the bake that asked for it —
//! never printed, never in a pack, a log or a receipt. A `token` anywhere
//! in the file is refused, by its key.
//!
//! Every other section and key a viewer's file may carry (`[start]`,
//! `[telemetry]`, a section's `api`) is not the film's, and is left alone.

use toml::{Table, Value};
use tuile_core::budget::{FallbackRule, FallbackSpec, LayerId};
use tuile_native_fetchers::template::{read_template_keys, TemplateLayer};

use crate::globe::SubstituteSource;

/// The longest file read: a few layers are a few hundred bytes.
const LONGEST_FILE: usize = 64 * 1024;

/// The keys a layer of the list may have: the viewer's.
const LAYER_KEYS: [&str; 15] = [
    "key",
    "name",
    "asset",
    "template",
    "scheme",
    "max_level",
    "token",
    "token_header",
    "token_url",
    "token_cookie",
    "token_field",
    "attribution",
    "substitute",
    "substitute_gap",
    "substitute_hysteresis",
];

/// The number a template substitute is asked for by: negative, never a
/// catalog's, as a viewer's file numbers its first template layer.
const TEMPLATE_ASSET: i64 = -1000;

/// A film's substitute imagery and its rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Substitute {
    pub source: SubstituteSource,
    /// The rule's `G`: levels below the frame's nearest imagery level.
    pub gap: u32,
    /// The rule's `H`: read and kept, and ignored by a bake, whose choice
    /// is a function of each frame alone.
    pub hysteresis: u32,
    /// The credit its pictures carry, as the file says it.
    pub attribution: Option<String>,
}

impl Substitute {
    /// The rule over the base imagery layer.
    pub fn rule(&self) -> FallbackRule {
        FallbackRule {
            gap: self.gap,
            hysteresis: self.hysteresis,
            ..FallbackRule::new(LayerId(0))
        }
    }

    /// The tile store's layer its tiles are kept in.
    pub fn store_layer(&self) -> String {
        self.source.namespace()
    }

    /// What a scene's name reads of it: its store layer — which is its
    /// source — and the rule's numbers.
    pub fn settings_line(&self) -> String {
        format!(
            "substitute={} gap={} hysteresis={}",
            self.store_layer(),
            self.gap,
            self.hysteresis
        )
    }

    /// The substitute `text`, the file called `file`, names for the layer
    /// of imagery asset `imagery`. An error names the file and the key,
    /// never a value.
    pub fn read(file: &str, text: &str, imagery: i64) -> Result<Self, String> {
        let fail = |(key, why): (String, String)| format!("{file}: {key}: {why}");
        if text.len() > LONGEST_FILE {
            return Err(format!("{file}: larger than 64 KiB: not a configuration"));
        }
        let table: Table = text.parse().map_err(|e: toml::de::Error| {
            // The line alone: the parser's message quotes the text.
            let line = e
                .span()
                .map(|span| text[..span.start.min(text.len())].lines().count().max(1));
            format!("{file}: line {}: not valid TOML", line.unwrap_or(1))
        })?;
        refuse_tokens(&table, "").map_err(fail)?;
        let layers = layers_of(&table).map_err(fail)?;
        let (at, base) = layers
            .iter()
            .find(|(_, layer)| asset_of(layer) == Some(imagery) && layer.contains_key("substitute"))
            .ok_or_else(|| {
                format!("{file}: no layer of imagery asset {imagery} names a substitute")
            })?;
        let of = text_of(base, "substitute", &|k| format!("{at}.{k}"))
            .map_err(fail)?
            .unwrap_or_default();
        let number = |key: &str, default: u32| -> Result<u32, String> {
            match base.get(key) {
                None => Ok(default),
                Some(Value::Integer(n)) => u32::try_from(*n).map_err(|_| {
                    fail((
                        format!("{at}.{key}"),
                        "must be a small positive number".into(),
                    ))
                }),
                Some(_) => Err(fail((format!("{at}.{key}"), "must be a number".into()))),
            }
        };
        let gap = number("substitute_gap", FallbackRule::GAP)?;
        let hysteresis = number("substitute_hysteresis", FallbackRule::HYSTERESIS)?;
        let (sub_at, sub) = layers
            .iter()
            .find(|(_, layer)| key_of(layer).as_deref() == Some(of.as_str()))
            .ok_or_else(|| {
                format!("{file}: {at}.substitute: names no layer of this list: {of:?}")
            })?;
        let substitute = Substitute {
            source: source_of(sub, sub_at, &of).map_err(fail)?,
            gap,
            hysteresis,
            attribution: text_of(sub, "attribution", &|k| format!("{sub_at}.{k}")).map_err(fail)?,
        };
        FallbackSpec::one(substitute.rule())
            .validate()
            .map_err(|e| fail((format!("{at}.substitute"), e.to_string())))?;
        Ok(substitute)
    }
}

/// Every `[[<section>.imagery]]` layer of the file, with where it is said.
fn layers_of(table: &Table) -> Result<Vec<(String, Table)>, (String, String)> {
    let mut out = Vec::new();
    for (section, value) in table {
        let Some(Value::Array(layers)) = value.as_table().and_then(|t| t.get("imagery")) else {
            continue;
        };
        for (i, layer) in layers.iter().enumerate() {
            let at = format!("{section}.imagery[{i}]");
            let Value::Table(layer) = layer else {
                return Err((at, "must be a table".into()));
            };
            if let Some(key) = layer.keys().find(|k| !LAYER_KEYS.contains(&k.as_str())) {
                return Err((format!("{at}.{key}"), "unknown key".into()));
            }
            out.push((at, layer.clone()));
        }
    }
    Ok(out)
}

/// Refuses a `token` anywhere in the file: a film reads none from a file.
fn refuse_tokens(table: &Table, at: &str) -> Result<(), (String, String)> {
    for (key, value) in table {
        let here = if at.is_empty() {
            key.clone()
        } else {
            format!("{at}.{key}")
        };
        if key == "token" {
            return Err((
                here,
                "a film reads no token from a file: name the layer's issuer (`token_url`)".into(),
            ));
        }
        match value {
            Value::Table(inner) => refuse_tokens(inner, &here)?,
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    if let Value::Table(inner) = item {
                        refuse_tokens(inner, &format!("{here}[{i}]"))?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn text_of(
    layer: &Table,
    key: &str,
    at: &dyn Fn(&str) -> String,
) -> Result<Option<String>, (String, String)> {
    match layer.get(key) {
        None => Ok(None),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
        Some(_) => Err((at(key), "must be a non-empty string".into())),
    }
}

fn key_of(layer: &Table) -> Option<String> {
    layer.get("key")?.as_str().map(|k| k.trim().to_owned())
}

fn asset_of(layer: &Table) -> Option<i64> {
    layer.get("asset")?.as_integer()
}

/// The source the layer `layer`, said at `at` under key `key`, is.
fn source_of(layer: &Table, at: &str, key: &str) -> Result<SubstituteSource, (String, String)> {
    let here = |k: &str| format!("{at}.{k}");
    let template = text_of(layer, "template", &here)?;
    match (asset_of(layer), template) {
        (Some(asset), None) if asset > 0 => Ok(SubstituteSource::Asset(asset)),
        (Some(_), None) => Err((here("asset"), "must be a positive asset number".into())),
        (None, Some(template)) => {
            tuile_core::raster::check_template("the template", &template).map_err(|_| {
                (
                    here("template"),
                    "must be an absolute URL naming {z}, {x} and {y}".to_owned(),
                )
            })?;
            let keys = read_template_keys(layer, &here, false)?;
            Ok(SubstituteSource::Template(TemplateLayer {
                key: key.to_owned(),
                asset: TEMPLATE_ASSET,
                template,
                geographic: keys.geographic,
                max_level: keys.max_level,
                token_header: keys.token_header,
                issuer: keys.issuer,
            }))
        }
        (Some(_), Some(_)) => Err((
            here("template"),
            "a layer has an `asset` or a `template`, not both".into(),
        )),
        (None, None) => Err((
            here("asset"),
            "missing: give an `asset` or a `template`".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_native_fetchers::template::TokenIssuer;
    use tuile_native_fetchers::IssuedAs;

    const FILE: &str = r#"
[[ion.imagery]]
key = "aerial"
name = "Aerial"
asset = 2
attribution = "the source's"
substitute = "aerial-far"
substitute_gap = 1
substitute_hysteresis = 0

[[ion.imagery]]
key = "satellite"
asset = 3954

[[ion.imagery]]
key = "aerial-far"
name = "Aerial, far levels"
template = "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
max_level = 18
attribution = "the pictures' owner"
token_url = "https://tiles.example/"
token_cookie = "Visit"
token_header = "X-Tile-Token"

[start]
lon = 3.0
"#;

    /// **A film reads the viewer's own layers**: the layer of its imagery
    /// names the substitute, a template with its issuer, and the rule's
    /// numbers; its store layer is the template's namespace, the one the
    /// viewer keeps the same tiles under.
    #[test]
    fn a_film_reads_its_substitute_from_the_viewers_layers() {
        let read = Substitute::read("film.tuile", FILE, 2).expect("read");
        assert_eq!((read.gap, read.hysteresis), (1, 0));
        assert_eq!(read.attribution.as_deref(), Some("the pictures' owner"));
        let SubstituteSource::Template(layer) = &read.source else {
            unreachable!("a template: {:?}", read.source);
        };
        assert_eq!(layer.max_level, Some(18));
        assert!(!layer.geographic);
        assert_eq!(layer.token_header.as_deref(), Some("X-Tile-Token"));
        assert_eq!(
            layer.issuer,
            Some(TokenIssuer {
                url: "https://tiles.example/".into(),
                answer: IssuedAs::Cookie("Visit".into()),
            })
        );
        assert_eq!(
            read.store_layer(),
            tuile_core::raster::template_namespace(
                "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
            )
        );
        assert!(read.store_layer().starts_with("imagery-template-"));
        assert_eq!(read.rule().layer, LayerId(0));
        assert_eq!(read.rule().gap, 1);
    }

    /// A catalog asset stands in as well, by its number.
    #[test]
    fn a_substitute_may_be_a_catalog_asset() {
        let text = r#"
[[ion.imagery]]
key = "aerial"
asset = 2
substitute = "coarse"

[[ion.imagery]]
key = "coarse"
asset = 3954
"#;
        let read = Substitute::read("f", text, 2).expect("read");
        assert_eq!(read.source, SubstituteSource::Asset(3954));
        assert_eq!(read.store_layer(), "asset-3954");
        assert_eq!(read.gap, FallbackRule::GAP);
    }

    /// **A film reads no token from a file**, wherever it is, and says so
    /// by its key and never its value; nor a file whose film imagery has
    /// no substitute, a substitute that is not in the list, or a rule out
    /// of bounds.
    #[test]
    fn a_film_s_file_is_refused_by_key_never_by_value() {
        let secret = "0123456789abcdef-a-token-value";
        let with_token = FILE.replace(
            "token_url = \"https://tiles.example/\"\ntoken_cookie = \"Visit\"\n",
            &format!("token = \"{secret}\"\n"),
        );
        let e = Substitute::read("f", &with_token, 2).expect_err("a token");
        assert!(e.contains("ion.imagery[2].token"), "{e}");
        assert!(!e.contains(secret), "{e}");
        let section_token = format!("[ion]\ntoken = \"{secret}\"\n{FILE}");
        let e = Substitute::read("f", &section_token, 2).expect_err("a token");
        assert!(e.contains("ion.token") && !e.contains(secret), "{e}");

        let e = Substitute::read("f", FILE, 3954).expect_err("no substitute");
        assert!(e.contains("3954"), "{e}");
        let e = Substitute::read(
            "f",
            &FILE.replace(
                "\"aerial-far\"\nsubstitute_gap",
                "\"nowhere\"\nsubstitute_gap",
            ),
            2,
        )
        .expect_err("not in the list");
        assert!(e.contains("nowhere"), "{e}");
        let e = Substitute::read(
            "f",
            &FILE.replace("substitute_gap = 1", "substitute_gap = 0"),
            2,
        )
        .expect_err("a gap of 0");
        assert!(e.contains("ion.imagery[0].substitute"), "{e}");
        let e = Substitute::read("f", &FILE.replace("max_level = 18", "max_level = 99"), 2)
            .expect_err("a level out of bounds");
        assert!(e.contains("ion.imagery[2].max_level"), "{e}");
    }
}
