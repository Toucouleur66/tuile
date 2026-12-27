// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A layer's document: what a client reads to know which tiles a layer
//! holds, kept in the bucket beside the layer.
//!
//! For a terrain layer it is its `layer.json`. The store does not read it:
//! it keeps the bytes and answers them. Whoever makes a layer whole in one
//! go writes it **last**, once every tile is published, so that a document
//! that is there names tiles that are there.

use bytes::Bytes;
use object_store::path::Path;
use object_store::{ObjectStore, ObjectStoreExt, PutPayload};

use crate::StoreError;

/// Where layer `layer`'s document is: outside every layer's own prefix.
pub fn document_key(layer: &str) -> String {
    format!("layers/{layer}/layer.json")
}

/// Layer `layer`'s document, or `None` when it has none.
pub async fn read(store: &dyn ObjectStore, layer: &str) -> Result<Option<Bytes>, StoreError> {
    match store.get(&Path::from(document_key(layer))).await {
        Ok(found) => Ok(Some(found.bytes().await?)),
        Err(object_store::Error::NotFound { .. }) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Writes layer `layer`'s document, in place of the one it had.
pub async fn write(
    store: &dyn ObjectStore,
    layer: &str,
    document: Bytes,
) -> Result<(), StoreError> {
    store
        .put(
            &Path::from(document_key(layer)),
            PutPayload::from_bytes(document),
        )
        .await?;
    Ok(())
}
