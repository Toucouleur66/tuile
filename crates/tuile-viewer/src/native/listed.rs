// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the connector's account holds, listed in the background and kept
//! for the next start.
//!
//! When the service's token is provided ([`TOKEN_VARIABLE`], read by its
//! name only), the application asks the connector for the account's assets
//! on a thread of its own, once per start, and keeps the answer as a
//! catalogue document in the cache directory
//! ([`tuile_cesium_ion::listing`]). Nothing waits for it: the globe draws
//! from what is already there. The next start reads the kept document and
//! lays it under the catalogues it already has, which win by id and by
//! asset number ([`Catalogue::over_listed`]). A listing that fails keeps the
//! last document; one that is refused is said in the log.
//!
//! The running session's lists are made once, at the start: a listing that
//! arrives later shows at the next one.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tuile_catalogue::Catalogue;
use tuile_cesium_ion::listing::{CONNECTOR, TOKEN_VARIABLE};
use tuile_cesium_ion::IonClient;
use tuile_native_fetchers::NativeHttp;

use crate::embed::Identity;

/// Where the listing of `identity`'s connector is kept.
pub(crate) fn kept_at(cache: &Path, identity: &Identity) -> PathBuf {
    cache
        .join(format!("{}-listings", identity.store))
        .join(format!("{CONNECTOR}.json"))
}

/// The kept listing, if there is one and it reads; its refusals logged.
pub(crate) fn kept(at: &Path) -> Option<Catalogue> {
    let bytes = std::fs::read(at).ok()?;
    match Catalogue::read(&bytes) {
        Ok(loaded) => {
            for refusal in &loaded.refusals {
                tracing::warn!("listed entry refused: {refusal}");
            }
            Some(loaded.catalogue)
        }
        Err(error) => {
            tracing::warn!("the kept listing {}: {error}", at.display());
            None
        }
    }
}

/// Writes `document` at `at` whole or not at all: a reader never meets
/// half a document.
pub(crate) fn keep(at: &Path, document: &serde_json::Value) -> std::io::Result<()> {
    if let Some(dir) = at.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let partial = at.with_extension("json.partial");
    std::fs::write(&partial, document.to_string())?;
    std::fs::rename(&partial, at)
}

/// Lists the account in the background and keeps the answer at `at`, when
/// the service's token is provided; nothing otherwise.
pub(crate) fn refresh(at: PathBuf, identity: &Identity) {
    let Some(token) = super::catalogued::provided(TOKEN_VARIABLE, identity) else {
        return;
    };
    let api = super::catalogued::api_for(identity);
    let spawned = std::thread::Builder::new()
        .name("connector-listing".to_owned())
        .spawn(move || {
            if let Err(why) = list_and_keep(&at, token, api) {
                tracing::warn!("the {CONNECTOR} listing: {why}");
            }
        });
    if let Err(error) = spawned {
        tracing::warn!("the {CONNECTOR} listing did not start: {error}");
    }
}

fn list_and_keep(at: &Path, token: String, api: Option<url::Url>) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let listed = runtime.block_on(async move {
        let http = Arc::new(NativeHttp::shared().await.map_err(|e| e.to_string())?);
        let client = IonClient::new(http, token);
        let client = match api {
            Some(api) => client.with_api_base(api),
            None => client,
        };
        client.listing().await.map_err(|e| e.to_string())
    })?;
    tracing::info!(
        assets = listed.assets.len(),
        skipped = ?listed.skipped,
        "{CONNECTOR} listing"
    );
    keep(at, &listed.document(TOKEN_VARIABLE)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kept document is read back whole at the next start, and a
    /// document that does not read is no listing.
    #[test]
    fn a_kept_listing_is_read_at_the_next_start() {
        let dir = tempfile::tempdir().expect("a directory");
        let at = kept_at(dir.path(), &Identity::default());
        assert!(kept(&at).is_none());
        let document = serde_json::json!({
            "schema_version": 1,
            "source": [{
                "id": "svc.7", "name": "Seven", "kind": "imagery",
                "reader": "connector", "connector": CONNECTOR, "asset": 7,
                "licence": "x", "attribution": "x",
                "credential": { "name": TOKEN_VARIABLE },
            }],
        });
        keep(&at, &document).expect("kept");
        let catalogue = kept(&at).expect("read back");
        assert_eq!(catalogue.get("svc.7").and_then(|s| s.asset()), Some(7));
        assert!(!at.with_extension("json.partial").exists());
        std::fs::write(&at, "not a catalogue").expect("write");
        assert!(kept(&at).is_none());
    }
}
