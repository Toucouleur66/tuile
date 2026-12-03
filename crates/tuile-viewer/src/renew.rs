// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A credential that runs out, renewed: [`Renewing`] is the globe's
//! (`tuile_planetary::renew`), shared with every host that draws a layer
//! from such a server. A desktop's and a phone's transport and issuer are
//! the native HTTP stack's (`tuile_native_fetchers::template`); a page's
//! are here.

#[cfg(target_arch = "wasm32")]
use async_trait::async_trait;
#[cfg(target_arch = "wasm32")]
use bytes::Bytes;
#[cfg(target_arch = "wasm32")]
use tuile_core::fetch::{Credential, FetchError, Fetched};
#[cfg(target_arch = "wasm32")]
use tuile_planetary::renew::{CredentialSource, FetchWith, Issued};
#[cfg(target_arch = "wasm32")]
use url::Url;

#[cfg(target_arch = "wasm32")]
pub(crate) use tuile_planetary::renew::Renewing;

/// A page's transport: the browser's `fetch`.
#[cfg(target_arch = "wasm32")]
pub(crate) struct WebTransport;

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl FetchWith for WebTransport {
    async fn fetch_with(
        &self,
        url: &Url,
        credential: &Credential,
    ) -> Result<Fetched<Bytes>, FetchError> {
        tuile_web::fetch_tile_with(url, credential).await
    }
}

/// A page's issuer: a JSON answer (a page cannot read another site's
/// cookies), sent under `header`.
#[cfg(target_arch = "wasm32")]
pub(crate) struct WebIssuer {
    pub url: Url,
    pub field: String,
    pub header: String,
}

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl CredentialSource for WebIssuer {
    async fn obtain(&self) -> Result<Issued, String> {
        let (value, lifetime) = tuile_web::issue_json(&self.url, &self.field).await?;
        Ok(Issued {
            credential: Credential::under(&self.header, &value),
            lifetime,
        })
    }
}
