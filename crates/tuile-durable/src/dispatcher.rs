// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A production dispatched unit by unit, made durable: each unit an
//! activity of the engine, run by the production's executor.

use std::sync::Arc;

use async_trait::async_trait;
use tuile_farm::produce::{Dispatcher, Film as Made, ProduceError};

use crate::{produce, Engine, Error, Film, Many, Unjoined};

#[async_trait]
impl Film for Dispatcher {
    type Made = Made;

    async fn join(&self) -> Result<Made, Unjoined> {
        Dispatcher::join(self).await.map_err(|e| match e {
            ProduceError::Missing { missing, .. } => Unjoined::Missing(missing),
            e => Unjoined::Failed(e.to_string()),
        })
    }
}

/// The film of `dispatcher`'s order, durably: the chunks still to make found
/// in its store, each unit run by its executor, every one that ends written
/// to the history `engine` names.
pub async fn produce_dispatched(
    dispatcher: Arc<Dispatcher>,
    engine: &Engine<'_>,
) -> Result<Made, Error> {
    let (lanes, _) = dispatcher
        .left()
        .await
        .map_err(|e: ProduceError| Error::Failed(e.to_string()))?;
    let order = dispatcher.order();
    let many = Many {
        bakes: order.bakes,
        renders: order.renders,
        tries: order.tries,
        recoveries: order.recoveries,
    };
    let frames = order.frames;
    produce(dispatcher, lanes, frames, many, engine).await
}
