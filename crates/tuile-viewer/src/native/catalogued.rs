// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The host, with a catalogue's layers beside its own (`--catalogue`).
//!
//! The catalogue is read once, when the application starts, from a file or
//! a URL. No server of ours is needed: every entry is drawn from its
//! source's own endpoint. A server built on `tuile-server` that serves the
//! catalogue document is one more URL to read it from, the same document in
//! both cases. An entry the catalogue refuses
//! is named in the log and left out; the rest loads. Credentials are read by
//! the names the entries give, from the environment — never from the
//! catalogue, never logged.

use std::sync::Arc;

use tuile_catalogue::Catalogue;
use tuile_core::fetch::{Credential, TileFetcher};
use tuile_native_fetchers::NativeHttp;

use crate::catalogue::{CatalogueSources, Fetchers};
use crate::embed::{Identity, ImageryChoice, Sources, TerrainChoice, ViewerHost};

pub(crate) struct Catalogued {
    inner: Arc<dyn ViewerHost>,
    catalogue: Catalogue,
}

impl Catalogued {
    /// `inner` with the catalogue at `at` beside it; `inner` itself when
    /// none is named, or when it cannot be read (said on stderr: a host's
    /// own layers are still a globe).
    pub(crate) fn wrap(inner: Arc<dyn ViewerHost>, at: Option<&str>) -> Arc<dyn ViewerHost> {
        let Some(at) = at else {
            return inner;
        };
        match read(at) {
            Ok(catalogue) => Arc::new(Self { inner, catalogue }),
            Err(why) => {
                eprintln!("the catalogue {at}: {why}");
                inner
            }
        }
    }
}

/// The catalogue at `at`, a URL or a path; its refusals logged by entry and
/// field.
fn read(at: &str) -> Result<Catalogue, String> {
    let bytes = match url::Url::parse(at) {
        Ok(url) if url.scheme() != "file" => fetch(url)?,
        Ok(url) => std::fs::read(url.to_file_path().map_err(|()| "not a path".to_owned())?)
            .map_err(|e| e.to_string())?,
        Err(_) => std::fs::read(at).map_err(|e| e.to_string())?,
    };
    let loaded = Catalogue::read(&bytes).map_err(|e| e.to_string())?;
    for refusal in &loaded.refusals {
        tracing::warn!("catalogue entry refused: {refusal}");
    }
    let revision = loaded.catalogue.revision();
    tracing::info!(
        version = revision.version.as_deref().unwrap_or("-"),
        digest = %revision.digest,
        sources = loaded.catalogue.sources().len(),
        "catalogue read"
    );
    Ok(loaded.catalogue)
}

/// The document at `url`, on a runtime of its own: the application's is not
/// up yet.
fn fetch(url: url::Url) -> Result<Vec<u8>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let http = NativeHttp::shared().await.map_err(|e| e.to_string())?;
        http.fetch(&url)
            .await
            .map(|b| b.to_vec())
            .map_err(|e| e.to_string())
    })
}

/// A credential, by its name: the environment variable of that name. Not
/// the host's own token, which is read under the host's name and answers
/// for the host's sources only.
fn provided(name: &str) -> Option<String> {
    use crate::host::Host as _;
    crate::host::Machine
        .var(name)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

struct NativeFetchers(Arc<NativeHttp>);

impl Fetchers for NativeFetchers {
    fn plain(&self) -> Arc<dyn TileFetcher> {
        Arc::clone(&self.0) as Arc<dyn TileFetcher>
    }

    fn with(&self, credential: Credential) -> Arc<dyn TileFetcher> {
        Arc::new(self.0.with_credential(credential))
    }

    fn credential(&self, name: &str) -> Option<String> {
        provided(name)
    }
}

#[async_trait::async_trait]
impl ViewerHost for Catalogued {
    fn identity(&self) -> Identity {
        self.inner.identity()
    }

    fn terrain(&self) -> TerrainChoice {
        self.inner.terrain()
    }

    fn imagery(&self) -> Vec<ImageryChoice> {
        let mut layers = self.inner.imagery();
        layers.extend(crate::catalogue::layers(&self.catalogue, &|name| {
            provided(name).is_some()
        }));
        layers
    }

    fn tilesets(&self) -> Vec<crate::embed::TilesetChoice> {
        self.inner.tilesets()
    }

    async fn connect(&self) -> Result<Arc<dyn Sources>, String> {
        let base = self.inner.imagery().first().map(|layer| layer.asset);
        let inner = self.inner.connect().await.ok();
        let http = Arc::new(NativeHttp::shared().await.map_err(|e| e.to_string())?);
        Ok(Arc::new(CatalogueSources {
            inner,
            catalogue: self.catalogue.clone(),
            base,
            fetchers: Arc::new(NativeFetchers(http)),
        }))
    }
}
