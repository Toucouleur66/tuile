// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! An imagery layer from a tile server, named by its URL template: what a
//! configuration file says of it, and its tiles over this crate's HTTP.
//!
//! One vocabulary for every host that reads such a layer — the viewer's
//! configuration file (`[[<section>.imagery]]`) and a film's substitute —
//! and one way to fetch it: with no credential, with a token given once, or
//! with one handed out by an issuer and renewed in memory
//! ([`tuile_planetary::renew::Renewing`]).
//!
//! ```toml
//! [[ion.imagery]]
//! key = "aerial-far"
//! template = "https://tiles.example/aerial-far/{z}/{x}/{y}.webp"
//! scheme = "webmercator"               # or "geographic"
//! max_level = 18
//! token_url = "https://tiles.example/"  # its answer carries the token…
//! token_cookie = "Visit"               # …in this cookie, or
//! # token_field = "token"              # …in this field of a JSON answer
//! token_header = "X-Tile-Token"
//! ```
//!
//! Nothing here prints a token: a [`Credential`] withholds its value from
//! `Debug`, and every problem names a key, never a value.

use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use toml::{Table, Value};
use tuile_core::fetch::{Credential, FetchError, Fetched};
use tuile_core::raster::{ImageryProvider, TemplateProvider, TilingScheme};
use tuile_planetary::renew::{CredentialSource, FetchWith, Issued, Renewing};
use url::Url;

use crate::{CredentialIssuer, IssuedAs, NativeHttp};

/// An imagery layer from a tile server, named by its URL template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateLayer {
    /// The layer's key in its list.
    pub key: String,
    /// The number it is asked for by: negative, never a catalog's.
    pub asset: i64,
    /// `https://…/{z}/{x}/{y}…`.
    pub template: String,
    /// On the geographic grid (two tiles at level 0) rather than
    /// web-mercator.
    pub geographic: bool,
    /// The deepest level it serves.
    pub max_level: Option<u32>,
    /// The header its credential goes in, when it takes one: the token is
    /// given apart (never in this value), or handed out by its issuer.
    pub token_header: Option<String>,
    /// Where its token is handed out, when it is not given once: asked for
    /// a fresh one before it runs out and when the server refuses it, and
    /// kept in memory only.
    pub issuer: Option<TokenIssuer>,
}

/// A template layer's token issuer: a URL whose answer carries the token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenIssuer {
    /// `https`, or `http` on this machine's loopback.
    pub url: String,
    pub answer: IssuedAs,
}

impl TemplateLayer {
    /// The grid its tiles are cut on.
    pub fn tiling(&self) -> TilingScheme {
        tuile_core::raster::template_tiling(self.geographic, self.max_level)
    }

    /// The store namespace its tiles are kept under: the template's.
    pub fn namespace(&self) -> String {
        tuile_core::raster::template_namespace(&self.template)
    }

    /// Its tiles over `http`: with the token its issuer hands out, renewed
    /// in memory; else with `token` under its header when it takes one;
    /// else with no credential. A layer that takes a token and has neither
    /// is refused, by its key.
    pub fn provider(
        &self,
        http: &NativeHttp,
        token: Option<&str>,
    ) -> Result<Arc<dyn ImageryProvider>, String> {
        if let (Some(issuer), Some(header)) = (&self.issuer, &self.token_header) {
            let url = Url::parse(&issuer.url).map_err(|e| e.to_string())?;
            let issuer =
                CredentialIssuer::new(url, issuer.answer.clone()).map_err(|e| e.to_string())?;
            let renewing = Renewing::new(
                http.clone(),
                IssuedUnder {
                    issuer,
                    header: header.clone(),
                },
            );
            return Ok(Arc::new(TemplateProvider::new(
                self.template.clone(),
                Arc::new(renewing),
                self.tiling(),
            )));
        }
        let Some(header) = &self.token_header else {
            return Ok(Arc::new(TemplateProvider::new(
                self.template.clone(),
                Arc::new(http.clone()),
                self.tiling(),
            )));
        };
        let token = token
            .ok_or_else(|| format!("the layer {:?} takes a token and none is given", self.key))?;
        let fetcher = http.with_credential(Credential::under(header, token));
        Ok(Arc::new(TemplateProvider::new(
            self.template.clone(),
            Arc::new(fetcher),
            self.tiling(),
        )))
    }
}

#[async_trait]
impl FetchWith for NativeHttp {
    async fn fetch_with(
        &self,
        url: &Url,
        credential: &Credential,
    ) -> Result<Fetched<Bytes>, FetchError> {
        self.fetch_tile_with(url, credential).await
    }
}

/// A native issuer's credential, sent under `header`.
pub struct IssuedUnder {
    pub issuer: CredentialIssuer,
    pub header: String,
}

#[async_trait]
impl CredentialSource for IssuedUnder {
    async fn obtain(&self) -> Result<Issued, String> {
        let (value, lifetime) = self.issuer.obtain().await?;
        Ok(Issued {
            credential: Credential::under(&self.header, &value),
            lifetime,
        })
    }
}

/// What was wrong, and where: a key's dotted path and why — never a value.
pub type Problem = (String, String);

/// A template layer's keys besides its key, its number and its token, read
/// from its table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateKeys {
    pub geographic: bool,
    pub max_level: Option<u32>,
    /// Its header: the one named, else [`Credential::AUTHORIZATION`] when
    /// it has a token or an issuer, else none.
    pub token_header: Option<String>,
    pub issuer: Option<TokenIssuer>,
}

/// Reads `scheme`, `max_level`, `token_header` and the issuer
/// (`token_url` with `token_cookie` or `token_field`) of a template layer's
/// table. `at` names a key where it was said; `has_token` says whether the
/// layer gives a `token` of its own — which an issuer may not stand beside.
pub fn read_template_keys(
    layer: &Table,
    at: &dyn Fn(&str) -> String,
    has_token: bool,
) -> Result<TemplateKeys, Problem> {
    let text = |key: &str| -> Result<Option<String>, Problem> {
        match layer.get(key) {
            None => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_owned())),
            Some(_) => Err((at(key), "must be a non-empty string".into())),
        }
    };
    let geographic = match text("scheme")?.as_deref() {
        None | Some("webmercator") => false,
        Some("geographic") => true,
        Some(_) => return Err((at("scheme"), "is \"webmercator\" or \"geographic\"".into())),
    };
    let max_level = match layer.get("max_level") {
        None => None,
        Some(Value::Integer(n)) if (0..=30).contains(n) => Some(*n as u32),
        Some(_) => return Err((at("max_level"), "must be a level from 0 to 30".into())),
    };
    let token_header = text("token_header")?;
    if let Some(header) = &token_header {
        let fine = header
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !fine {
            return Err((
                at("token_header"),
                "must be a header name: letters, digits and dashes".into(),
            ));
        }
    }
    let issuer = read_issuer(at, &text, has_token)?;
    let token_header = match (has_token || issuer.is_some(), token_header) {
        (_, Some(header)) => Some(header),
        (true, None) => Some(Credential::AUTHORIZATION.to_owned()),
        (false, None) => None,
    };
    Ok(TemplateKeys {
        geographic,
        max_level,
        token_header,
        issuer,
    })
}

/// A layer's `token_url` and its `token_cookie` or `token_field`, checked.
fn read_issuer(
    at: &dyn Fn(&str) -> String,
    text: &dyn Fn(&str) -> Result<Option<String>, Problem>,
    has_token: bool,
) -> Result<Option<TokenIssuer>, Problem> {
    let url = text("token_url")?;
    let (cookie, field) = (text("token_cookie")?, text("token_field")?);
    let Some(url) = url else {
        if cookie.is_some() {
            return Err((at("token_cookie"), "goes with a `token_url` only".into()));
        }
        if field.is_some() {
            return Err((at("token_field"), "goes with a `token_url` only".into()));
        }
        return Ok(None);
    };
    if has_token {
        return Err((
            at("token_url"),
            "a layer has a `token` or a `token_url`, not both".into(),
        ));
    }
    // Checked as an API base is: https, or http on the loopback; said
    // without the address.
    https_base(&url).map_err(|why| (at("token_url"), why))?;
    let answer = match (cookie, field) {
        (Some(name), None) => IssuedAs::Cookie(name),
        (None, Some(name)) => IssuedAs::Json(name),
        _ => {
            return Err((
                at("token_url"),
                "names its answer by a `token_cookie` or a `token_field`, one of them".into(),
            ))
        }
    };
    Ok(Some(TokenIssuer { url, answer }))
}

/// Refuses a `token` key anywhere in a file's `table`, in nested tables and
/// in tables of arrays: a file that travels to other machines (a film's
/// substitute) names a layer's issuer (`token_url`), never a token. The
/// problem names the key's path under `at`, never its value.
pub fn refuse_tokens(table: &Table, at: &str) -> Result<(), Problem> {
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

/// A service's base: `https`, ending in `/` so the service's paths are read
/// under it. `http` only for this machine's own loopback.
pub fn https_base(text: &str) -> Result<Url, String> {
    let mut url = Url::parse(text.trim()).map_err(|_| "is not a URL".to_owned())?;
    let local = matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err("must be an https:// URL".into());
    }
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() {
        return Err("must not carry a user, a password or a query".into());
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `token` is refused wherever it sits — at the top, in a table, in
    /// an array of tables — by its path, and never with its value.
    #[test]
    fn a_token_is_refused_wherever_it_sits_and_by_its_key() {
        let secret = "not-to-be-printed";
        for (text, path) in [
            (format!("token = \"{secret}\""), "token"),
            (format!("[ion]\ntoken = \"{secret}\""), "ion.token"),
            (
                format!("[[ion.imagery]]\nkey = \"a\"\n[[ion.imagery]]\nkey = \"b\"\ntoken = \"{secret}\""),
                "ion.imagery[1].token",
            ),
        ] {
            let table: Table = text.parse().expect("toml");
            let (at, why) = refuse_tokens(&table, "").expect_err(path);
            assert_eq!(at, path);
            assert!(!at.contains(secret) && !why.contains(secret), "{why}");
        }
        let clean: Table = "[[ion.imagery]]\nkey = \"a\"\ntoken_url = \"https://issuer.example/\""
            .parse()
            .expect("toml");
        assert_eq!(refuse_tokens(&clean, ""), Ok(()));
    }
}
