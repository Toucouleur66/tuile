// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film's artifacts in the origin's private file system, in a browser:
//! what is put is found again, by this opening and by the next.

#![cfg(target_arch = "wasm32")]

use tuile_film::artifacts::{Artifacts, Keys};
use tuile_film::parts::Stretch;
use tuile_film_web::opfs::Opfs;
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

/// A directory of its own per run: an origin's files outlive the test.
fn under(what: &str) -> String {
    format!("tuile-film-web/{what}-{}", js_sys::Date::now())
}

#[wasm_bindgen_test]
async fn artifacts_put_in_the_private_file_system_are_found_again() {
    let under = under("artifacts");
    let store = Opfs::open(&under).await.expect("opened");
    let keys = Keys::new("packs/scene", "films/one");
    let part = Stretch { first: 1, last: 10 };

    assert_eq!(store.get(&keys.segment(part)).await, Ok(None));
    assert_eq!(store.exists(&keys.segment(part)).await, Ok(false));
    assert_eq!(store.list(&keys.parts()).await, Ok(Vec::new()));

    store
        .put(&keys.segment(part), vec![1; 1000])
        .await
        .expect("put");
    store
        .put(&keys.segment(part), vec![2, 3])
        .await
        .expect("replaced");
    store
        .put(&keys.receipt(part), b"{}".to_vec())
        .await
        .expect("put");
    store.put(&keys.pack(part), vec![4]).await.expect("put");

    assert_eq!(store.get(&keys.segment(part)).await, Ok(Some(vec![2, 3])));
    assert_eq!(store.exists(&keys.receipt(part)).await, Ok(true));
    assert_eq!(store.exists("films/one/parts").await, Ok(false));
    assert_eq!(
        store.list(&keys.parts()).await.expect("listed"),
        [keys.receipt(part), keys.segment(part)]
    );
    assert_eq!(
        store.list("").await.expect("listed").len(),
        3,
        "every key, at any depth"
    );

    // Opened again, as a page that reloaded would.
    let again = Opfs::open(&under).await.expect("opened again");
    assert_eq!(again.get(&keys.pack(part)).await, Ok(Some(vec![4])));
    assert!(again.put("", vec![]).await.is_err(), "an empty key");
    assert!(again.get("a/../b").await.is_err(), "a key that climbs");
}
