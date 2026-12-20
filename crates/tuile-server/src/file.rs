// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A catalogue kept in a file, JSON or TOML.
//!
//! The file is read when the catalogue is opened and when it is asked to
//! [`reload`](FileCatalogue::reload); a request is answered from the
//! snapshot held, never from the file.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use tuile_datasets::{CatalogueRead, Conditional, Held, ReadError, Snapshot};

/// A catalogue file, held as a snapshot.
#[derive(Debug)]
pub struct FileCatalogue {
    path: PathBuf,
    held: Held,
}

impl FileCatalogue {
    /// Reads the file at `path`: a catalogue, or the reason it is none.
    pub async fn open(path: impl Into<PathBuf>) -> Result<Self, ReadError> {
        let path = path.into();
        let snapshot = read_snapshot(&path).await?;
        Ok(Self {
            path,
            held: Held::new(snapshot),
        })
    }

    /// Reads the file again. If it no longer reads, the snapshot held stays
    /// the one served and the reason is returned.
    pub async fn reload(&self) -> Result<(), ReadError> {
        let snapshot = read_snapshot(&self.path).await?;
        self.held.replace(snapshot);
        Ok(())
    }
}

async fn read_snapshot(path: &Path) -> Result<Snapshot, ReadError> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| ReadError::Unavailable(format!("{}: {e}", path.display())))?;
    Snapshot::read(Bytes::from(bytes))
        .map_err(|e| ReadError::Unavailable(format!("{}: {e}", path.display())))
}

#[async_trait]
impl CatalogueRead for FileCatalogue {
    async fn document(
        &self,
        if_none_match: Option<&str>,
    ) -> Result<Conditional<Arc<Snapshot>>, ReadError> {
        self.held.document(if_none_match).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = r#"schema_version = 1

[[source]]
id = "aerial"
name = "Aerial"
kind = "imagery"
reader = "tile-template"
template = "https://tiles.example.test/{z}/{x}/{y}.jpeg"
crs = 3857
licence = "CC-BY-4.0"
attribution = "Example survey"
"#;

    #[tokio::test]
    async fn a_file_is_read_whole_and_then_conditionally() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("catalogue.toml");
        std::fs::write(&path, ONE).expect("write");
        let catalogue = FileCatalogue::open(&path).await.expect("open");
        let Conditional::Modified(first) = catalogue.document(None).await.expect("read") else {
            unreachable!("nothing was held")
        };
        assert_eq!(first.bytes().as_ref(), ONE.as_bytes());
        let again = catalogue.document(Some(first.etag())).await.expect("read");
        assert!(matches!(again, Conditional::NotModified { .. }));
    }

    #[tokio::test]
    async fn a_file_changed_is_served_after_a_reload_and_not_before() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("catalogue.toml");
        std::fs::write(&path, ONE).expect("write");
        let catalogue = FileCatalogue::open(&path).await.expect("open");
        let before = catalogue.document(None).await.expect("read");
        std::fs::write(&path, format!("{ONE}\n# edited\n")).expect("write");
        let unread = catalogue.document(None).await.expect("read");
        assert_eq!(etag_of(&before), etag_of(&unread));
        catalogue.reload().await.expect("reload");
        let after = catalogue.document(None).await.expect("read");
        assert_ne!(etag_of(&before), etag_of(&after));
    }

    #[tokio::test]
    async fn a_file_that_is_no_catalogue_is_refused_and_the_held_one_stays() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("catalogue.toml");
        std::fs::write(&path, ONE).expect("write");
        let catalogue = FileCatalogue::open(&path).await.expect("open");
        std::fs::write(&path, "schema_version = 99").expect("write");
        assert!(catalogue.reload().await.is_err());
        let held = catalogue.document(None).await.expect("read");
        assert!(matches!(held, Conditional::Modified(s) if s.listed().count() == 1));
        assert!(FileCatalogue::open(dir.path().join("absent"))
            .await
            .is_err());
    }

    fn etag_of(read: &Conditional<Arc<Snapshot>>) -> String {
        match read {
            Conditional::Modified(s) => s.etag().to_owned(),
            Conditional::NotModified { etag } => etag.clone(),
        }
    }
}
