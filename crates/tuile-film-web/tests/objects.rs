// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The private file system read as a bucket, in a browser: what is put as
//! an artifact is listed, sized and read by range as an object.

#![cfg(target_arch = "wasm32")]

use tuile_film::artifacts::Artifacts;
use tuile_film_web::opfs::Opfs;
use tuile_repository::{Objects, RepoError};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

#[wasm_bindgen_test]
async fn artifacts_are_read_as_objects() {
    let under = format!("tuile-film-web/objects-{}", js_sys::Date::now());
    let store = Opfs::open(&under).await.expect("opened");
    let pack: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
    store
        .put("packs/scene/1-10.tuilepack", pack.clone())
        .await
        .expect("put");
    store
        .put("packs/scene/shared.json", b"{}".to_vec())
        .await
        .expect("put");
    store
        .put("films/one/parts/1-10.mp4", vec![9; 3])
        .await
        .expect("put");

    let listed = Objects::list(&store, "packs/scene/").await.expect("listed");
    let keys: Vec<(&str, u64)> = listed.iter().map(|e| (e.key.as_str(), e.size)).collect();
    assert_eq!(
        keys,
        [
            ("packs/scene/1-10.tuilepack", 10_000),
            ("packs/scene/shared.json", 2)
        ]
    );
    assert_eq!(
        Objects::list(&store, "packs/scene/1-")
            .await
            .expect("listed")
            .len(),
        1,
        "a prefix that is not a directory"
    );
    assert!(Objects::list(&store, "nothing/")
        .await
        .expect("listed")
        .is_empty());

    let top = store.browse("").await.expect("browsed");
    assert_eq!(top.dirs, ["films/", "packs/"]);
    assert!(top.files.is_empty());

    assert_eq!(
        store
            .size("packs/scene/1-10.tuilepack")
            .await
            .expect("sized"),
        10_000
    );
    assert_eq!(
        store
            .read("packs/scene/1-10.tuilepack", 4_000..4_100)
            .await
            .expect("read"),
        pack[4_000..4_100]
    );
    assert!(store
        .read("packs/scene/1-10.tuilepack", 9_990..10_001)
        .await
        .is_err());
    assert!(matches!(
        store.size("packs/scene/absent.tuilepack").await,
        Err(RepoError::NotFound(_))
    ));

    // Put again: another validator.
    let (_, before) = store.stat("packs/scene/shared.json").await.expect("stat");
    store
        .put("packs/scene/shared.json", b"{ }".to_vec())
        .await
        .expect("put again");
    let (size, after) = store.stat("packs/scene/shared.json").await.expect("stat");
    assert_eq!(size, 3);
    assert_ne!(before, after);
}
