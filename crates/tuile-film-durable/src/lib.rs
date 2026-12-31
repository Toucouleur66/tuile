// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The durable engine as the produce command's driver ([`Durable`]): a
//! production dispatched unit by unit (`--dispatch`) whose `--history`
//! names a SQLite file is driven by the engine, every unit that ends
//! written to the history, so that the command asked again after its
//! process ended goes on from where the history stops — what ended is not
//! run again, what was under way is. Without `--history`, it is the
//! command's own driver.
//!
//! The production is named in the history by its film's prefix: one history
//! file holds many films. A host builds its own command with it:
//! `tuile_film_native::produce_command::main_with(&Durable)`.

use std::sync::Arc;
use std::time::Duration;

use tuile_durable::{produce_dispatched, Engine, Error};
use tuile_farm::produce::{Dispatcher, Film, ProduceError};
use tuile_film_native::produce_command::{Dispatched, Drive, Plain};

/// How long the engine waits on its queues before it looks again.
const POLL: Duration = Duration::from_millis(100);
/// How long a unit's claim holds once its process is gone: renewed while it
/// runs, so it bounds only how soon a unit of a dead process is run again.
const CLAIM: Duration = Duration::from_secs(60);

/// The durable engine, driving a dispatched production that has a history.
pub struct Durable;

#[async_trait::async_trait]
impl Drive for Durable {
    async fn drive(&self, d: Dispatched<'_>) -> Result<Film, ProduceError> {
        let Some(history) = d.history else {
            return Plain.drive(d).await;
        };
        let instance = d.film.clone();
        let dispatcher = Arc::new(Dispatcher::new(
            d.order.clone(),
            d.store,
            &d.packs,
            &d.film,
            d.executor,
            d.journal,
        ));
        let engine = Engine {
            history,
            instance: &instance,
            poll: POLL,
            claim: CLAIM,
        };
        produce_dispatched(dispatcher, &engine)
            .await
            .map_err(produce_error)
    }
}

/// The engine's word, as the command tells it and picks its exit code.
fn produce_error(e: Error) -> ProduceError {
    match e {
        Error::Stopped(why) => ProduceError::Stopped(why),
        // The farm's word has no room for the reasons, and its exit code
        // hangs on this variant: the parts' frames go in it, and what each
        // said is written out beside it.
        Error::Missing(missing) => {
            for part in &missing {
                tracing::error!("a part given up: {part}");
            }
            ProduceError::Missing {
                parts: missing.len(),
                missing: missing.iter().map(|part| part.frames).collect(),
            }
        }
        Error::History(why) => ProduceError::Film(format!("the history: {why}")),
        Error::Failed(why) => ProduceError::Film(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_farm::produce::Stretch;

    #[test]
    fn the_engine_s_word_keeps_its_exit_code() {
        let part = Stretch {
            first: 11,
            last: 20,
        };
        assert!(matches!(
            produce_error(Error::Stopped("STOP".into())),
            ProduceError::Stopped(_)
        ));
        let given_up = tuile_durable::GivenUp {
            frames: part,
            why: "the worker died as it started".into(),
        };
        match produce_error(Error::Missing(vec![given_up])) {
            ProduceError::Missing { missing, .. } => assert_eq!(missing, [part]),
            other => panic!("{other}"),
        }
        assert!(matches!(
            produce_error(Error::History("locked".into())),
            ProduceError::Film(_)
        ));
    }
}
