// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! An author's camera module, found for a page's film as a machine finds
//! it: by its digest, in the host's own stores first, then in the page's
//! private files, then at the address the scene gives — its bytes checked
//! against the digest wherever they come from, and a copy kept in the
//! private files, so a reload fetches nothing again. Run in the sandbox the
//! window and the farm run it in (`tuile_module`, wasmi).

use std::sync::Arc;

use tuile_film::Hosted;
use tuile_module::store::Content;
use tuile_module::{ModuleStore, Modules};

use crate::kept::OpfsKept;

/// Where the page keeps the modules it found.
pub const MODULES: &str = "tuile-modules";

/// The modules a page's film looks in: `stores`, the page's own, then the
/// scene's address, fetched by the browser.
pub async fn page_modules(stores: &[Arc<dyn ModuleStore>]) -> Result<Modules, String> {
    let mut modules = Modules::default();
    for store in stores {
        modules = modules.with_store(store.clone());
    }
    let kept = OpfsKept::open(MODULES).await?;
    Ok(modules
        .with_store(Arc::new(Content(Arc::new(kept))))
        .fetching_by(Arc::new(tuile_web::WebFetcher)))
}

/// `hosted`, and the runner of `document`'s camera module when it is one
/// and `hosted` has no implementation of its own under its digest, found
/// in `stores`, the page's own, or at its address.
pub async fn hosted_with_modules(
    document: &tuile_scene::Document,
    hosted: Hosted,
    stores: &[Arc<dyn ModuleStore>],
) -> Result<Hosted, String> {
    let scene = document.compile();
    if scene.signal_wanted().is_none() {
        return Ok(hosted);
    }
    let modules = page_modules(stores).await?;
    let signals = modules
        .signals(&scene, hosted.signals.clone())
        .await
        .map_err(|e| format!("the scene's camera module: {e}"))?;
    Ok(Hosted {
        extensions: hosted.extensions,
        signals,
    })
}
