// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A history the engine keeps in the process, written through to a store
//! that outlives it: the engine's queues, locks and events held in memory,
//! every change written to the store before the call that made it returns,
//! all of it read back when the history is opened again.
//!
//! One process (one page) holds a history at a time: the store is its
//! journal, not a database two runtimes share.
//!
//! What it keeps of the engine's contract is what a film's workflow uses:
//! orchestrations, sub-orchestrations, activities and timers, instance locks
//! and claims renewed while a step runs. Sessions, capability filtering, the
//! key-value state and the management interface are not kept.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use duroxide::providers::{
    DispatcherCapabilityFilter, ExecutionMetadata, OrchestrationItem, Provider, ProviderError,
    ScheduledActivityIdentifier, SessionFetchConfig, TagFilter, WorkItem,
};
use duroxide::{Event, EventKind, MaybeSend, MaybeSync, SystemStats};
use serde::{Deserialize, Serialize};

/// The store's tables.
pub const INSTANCES: &str = "instances";
pub const EVENTS: &str = "events";
pub const QUEUE: &str = "queue";
pub const LOCKS: &str = "locks";
pub const META: &str = "meta";
pub const TABLES: [&str; 5] = [INSTANCES, EVENTS, QUEUE, LOCKS, META];

const NEXT: &str = "next";

/// One change to the store, in the order it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Put {
        table: &'static str,
        key: String,
        value: String,
    },
    Delete {
        table: &'static str,
        key: String,
    },
}

/// Where the changes are written: a call of the engine returns once they
/// are kept.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Journal: MaybeSend + MaybeSync + 'static {
    async fn write(&self, changes: Vec<Change>) -> Result<(), String>;
}

/// No store: the history ends with the process.
pub struct Forget;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl Journal for Forget {
    async fn write(&self, _: Vec<Change>) -> Result<(), String> {
        Ok(())
    }
}

/// Every table's records, as the store gives them back.
pub type Records = HashMap<&'static str, Vec<(String, String)>>;

/// Milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    web_time::SystemTime::now()
        .duration_since(web_time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn after(delay: Duration) -> u64 {
    now_ms().saturating_add(delay.as_millis() as u64)
}

/// The instance a message for the orchestrator belongs to.
fn instance_of(item: &WorkItem) -> &str {
    match item {
        WorkItem::StartOrchestration { instance, .. }
        | WorkItem::ActivityExecute { instance, .. }
        | WorkItem::ActivityCompleted { instance, .. }
        | WorkItem::ActivityFailed { instance, .. }
        | WorkItem::TimerFired { instance, .. }
        | WorkItem::ExternalRaised { instance, .. }
        | WorkItem::CancelInstance { instance, .. }
        | WorkItem::ContinueAsNew { instance, .. }
        | WorkItem::QueueMessage { instance, .. } => instance,
        WorkItem::SubOrchCompleted {
            parent_instance, ..
        }
        | WorkItem::SubOrchFailed {
            parent_instance, ..
        } => parent_instance,
    }
}

/// A message in one of the two queues.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Queued {
    /// The worker's queue, or the orchestrator's.
    worker: bool,
    item: WorkItem,
    visible_at: u64,
    /// Its claim: the token and until when.
    lock: Option<(String, u64)>,
    attempts: u32,
}

impl Queued {
    fn available(&self, now: u64) -> bool {
        self.visible_at <= now && self.lock.as_ref().is_none_or(|(_, until)| *until <= now)
    }

    fn held_by(&self, token: &str) -> bool {
        self.lock.as_ref().is_some_and(|(held, _)| held == token)
    }
}

/// An orchestration instance, without its events.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Instance {
    name: String,
    version: String,
    current_execution: u64,
    custom_status: Option<String>,
    custom_status_version: u64,
}

fn event_key(instance: &str, execution: u64, event: u64) -> String {
    format!("{instance}\u{0}{execution:020}\u{0}{event:020}")
}

fn queue_key(id: u64) -> String {
    format!("{id:020}")
}

fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Everything the engine keeps, and the changes not yet written.
#[derive(Default)]
struct State {
    next: u64,
    /// Tells this process's lock tokens from those of one before it.
    nonce: String,
    instances: HashMap<String, Instance>,
    /// (instance, execution) → its events, in order.
    events: HashMap<(String, u64), Vec<Event>>,
    queue: BTreeMap<u64, Queued>,
    /// instance → (lock token, until when)
    locks: HashMap<String, (String, u64)>,
    changes: Vec<Change>,
}

impl State {
    fn load(records: Records, nonce: String) -> Result<Self, String> {
        let mut state = State {
            nonce,
            ..State::default()
        };
        let table = |name: &str| records.get(name).cloned().unwrap_or_default();
        let bad = |table: &str, e: serde_json::Error| format!("{table}: {e}");
        for (key, value) in table(META) {
            if key == NEXT {
                state.next = value.parse().map_err(|e| format!("{META}: {e}"))?;
            }
        }
        for (key, value) in table(INSTANCES) {
            let instance = serde_json::from_str(&value).map_err(|e| bad(INSTANCES, e))?;
            state.instances.insert(key, instance);
        }
        let mut events: Vec<(String, Event)> = table(EVENTS)
            .into_iter()
            .map(|(key, value)| {
                Ok((
                    key,
                    serde_json::from_str(&value).map_err(|e| bad(EVENTS, e))?,
                ))
            })
            .collect::<Result<_, String>>()?;
        events.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, event) in events {
            state
                .events
                .entry((event.instance_id.clone(), event.execution_id))
                .or_default()
                .push(event);
        }
        for (key, value) in table(QUEUE) {
            let id: u64 = key.parse().map_err(|e| format!("{QUEUE}: {e}"))?;
            state
                .queue
                .insert(id, serde_json::from_str(&value).map_err(|e| bad(QUEUE, e))?);
            state.next = state.next.max(id);
        }
        for (key, value) in table(LOCKS) {
            state.locks.insert(
                key,
                serde_json::from_str(&value).map_err(|e| bad(LOCKS, e))?,
            );
        }
        Ok(state)
    }

    fn id(&mut self) -> u64 {
        self.next += 1;
        self.changes.push(Change::Put {
            table: META,
            key: NEXT.into(),
            value: self.next.to_string(),
        });
        self.next
    }

    fn token(&mut self) -> String {
        let id = self.id();
        format!("{}-{id}", self.nonce)
    }

    fn put_queued(&mut self, id: u64) {
        if let Some(queued) = self.queue.get(&id) {
            let value = json(queued);
            self.changes.push(Change::Put {
                table: QUEUE,
                key: queue_key(id),
                value,
            });
        }
    }

    fn remove_queued(&mut self, id: u64) {
        self.queue.remove(&id);
        self.changes.push(Change::Delete {
            table: QUEUE,
            key: queue_key(id),
        });
    }

    fn put_instance(&mut self, name: &str) {
        if let Some(instance) = self.instances.get(name) {
            let value = json(instance);
            self.changes.push(Change::Put {
                table: INSTANCES,
                key: name.to_string(),
                value,
            });
        }
    }

    fn set_lock(&mut self, instance: &str, lock: Option<(String, u64)>) {
        match lock {
            Some(lock) => {
                self.changes.push(Change::Put {
                    table: LOCKS,
                    key: instance.to_string(),
                    value: json(&lock),
                });
                self.locks.insert(instance.to_string(), lock);
            }
            None => {
                self.locks.remove(instance);
                self.changes.push(Change::Delete {
                    table: LOCKS,
                    key: instance.to_string(),
                });
            }
        }
    }

    fn enqueue(&mut self, worker: bool, item: WorkItem, visible_at: u64) {
        let id = self.id();
        self.queue.insert(
            id,
            Queued {
                worker,
                item,
                visible_at,
                lock: None,
                attempts: 0,
            },
        );
        self.put_queued(id);
    }

    fn enqueue_orchestrator(&mut self, item: WorkItem, delay: Option<Duration>) {
        let visible_at = match &item {
            WorkItem::TimerFired { fire_at_ms, .. } => *fire_at_ms,
            _ => delay.map_or_else(now_ms, after),
        };
        self.enqueue(false, item, visible_at);
    }

    fn locked_instance(&self, token: &str) -> Option<String> {
        self.locks
            .iter()
            .find(|(_, (held, _))| held == token)
            .map(|(instance, _)| instance.clone())
    }

    fn held(&self, worker: bool, token: &str) -> Vec<u64> {
        self.queue
            .iter()
            .filter(|(_, q)| q.worker == worker && q.held_by(token))
            .map(|(id, _)| *id)
            .collect()
    }

    fn append(&mut self, instance: &str, execution: u64, events: Vec<Event>) {
        for event in &events {
            self.changes.push(Change::Put {
                table: EVENTS,
                key: event_key(instance, execution, event.event_id),
                value: json(event),
            });
        }
        self.events
            .entry((instance.to_string(), execution))
            .or_default()
            .extend(events);
    }

    fn history(&self, instance: &str, execution: u64) -> Vec<Event> {
        self.events
            .get(&(instance.to_string(), execution))
            .cloned()
            .unwrap_or_default()
    }

    fn fetch_orchestration(
        &mut self,
        lock_timeout: Duration,
    ) -> Option<(OrchestrationItem, String, u32)> {
        let now = now_ms();
        let free = |state: &State, instance: &str| {
            state
                .locks
                .get(instance)
                .is_none_or(|(_, until)| *until <= now)
        };
        let instance = self
            .queue
            .values()
            .filter(|q| !q.worker && q.available(now))
            .map(|q| instance_of(&q.item).to_string())
            .find(|instance| free(self, instance))?;
        let mine: Vec<u64> = self
            .queue
            .iter()
            .filter(|(_, q)| !q.worker && q.available(now) && instance_of(&q.item) == instance)
            .map(|(id, _)| *id)
            .collect();
        let messages: Vec<WorkItem> = mine.iter().map(|id| self.queue[id].item.clone()).collect();
        let (name, version, execution_id, history) = match self.instances.get(&instance) {
            Some(known) => (
                known.name.clone(),
                known.version.clone(),
                known.current_execution,
                self.history(&instance, known.current_execution),
            ),
            None => {
                let (name, version) = messages.iter().find_map(|item| match item {
                    WorkItem::StartOrchestration {
                        orchestration,
                        version,
                        ..
                    }
                    | WorkItem::ContinueAsNew {
                        orchestration,
                        version,
                        ..
                    } => Some((orchestration.clone(), version.clone())),
                    _ => None,
                })?;
                // Messages ahead of their start wait for it, unclaimed.
                (
                    name,
                    version.unwrap_or_else(|| "unknown".to_string()),
                    1,
                    Vec::new(),
                )
            }
        };
        let token = self.token();
        let until = after(lock_timeout);
        let mut attempts = 0;
        for id in &mine {
            let queued = self.queue.get_mut(id).expect("held message");
            queued.lock = Some((token.clone(), until));
            queued.attempts += 1;
            attempts = attempts.max(queued.attempts);
            self.put_queued(*id);
        }
        self.set_lock(&instance, Some((token.clone(), until)));
        let item = OrchestrationItem {
            instance,
            orchestration_name: name,
            execution_id,
            version,
            history,
            messages,
            history_error: None,
            kv_snapshot: HashMap::new(),
        };
        Some((item, token, attempts))
    }

    #[allow(clippy::too_many_arguments)]
    fn ack_orchestration(
        &mut self,
        token: &str,
        execution_id: u64,
        delta: Vec<Event>,
        worker_items: Vec<WorkItem>,
        orchestrator_items: Vec<WorkItem>,
        metadata: ExecutionMetadata,
        cancelled: Vec<ScheduledActivityIdentifier>,
    ) -> Result<(), ProviderError> {
        let instance = self
            .locked_instance(token)
            .ok_or_else(|| lost("ack_orchestration_item"))?;
        for id in self.held(false, token) {
            self.remove_queued(id);
        }
        let record = self.instances.entry(instance.clone()).or_default();
        if let Some(name) = metadata.orchestration_name {
            record.name = name;
        }
        if let Some(version) = metadata.orchestration_version {
            record.version = version;
        }
        record.current_execution = record.current_execution.max(execution_id);
        for event in &delta {
            if let EventKind::CustomStatusUpdated { status } = &event.kind {
                record.custom_status = status.clone();
                record.custom_status_version += 1;
            }
        }
        self.put_instance(&instance);
        self.append(&instance, execution_id, delta);
        let gone: Vec<u64> = self
            .queue
            .iter()
            .filter(|(_, q)| match &q.item {
                WorkItem::ActivityExecute {
                    instance,
                    execution_id,
                    id,
                    ..
                } => cancelled.iter().any(|c| {
                    &c.instance == instance
                        && c.execution_id == *execution_id
                        && c.activity_id == *id
                }),
                _ => false,
            })
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            self.remove_queued(id);
        }
        for item in worker_items {
            self.enqueue(true, item, now_ms());
        }
        for item in orchestrator_items {
            self.enqueue_orchestrator(item, None);
        }
        self.set_lock(&instance, None);
        Ok(())
    }

    fn abandon_orchestration(
        &mut self,
        token: &str,
        delay: Option<Duration>,
        ignore_attempt: bool,
    ) -> Result<(), ProviderError> {
        let instance = self
            .locked_instance(token)
            .ok_or_else(|| lost("abandon_orchestration_item"))?;
        for id in self.held(false, token) {
            let queued = self.queue.get_mut(&id).expect("held message");
            queued.lock = None;
            if ignore_attempt {
                queued.attempts = queued.attempts.saturating_sub(1);
            }
            if let Some(delay) = delay {
                queued.visible_at = after(delay);
            }
            self.put_queued(id);
        }
        self.set_lock(&instance, None);
        Ok(())
    }

    fn renew_orchestration(
        &mut self,
        token: &str,
        extend_for: Duration,
    ) -> Result<(), ProviderError> {
        let instance = self
            .locked_instance(token)
            .ok_or_else(|| lost("renew_orchestration_item_lock"))?;
        let until = after(extend_for);
        self.set_lock(&instance, Some((token.to_string(), until)));
        for id in self.held(false, token) {
            self.queue.get_mut(&id).expect("held message").lock = Some((token.to_string(), until));
            self.put_queued(id);
        }
        Ok(())
    }

    fn fetch_work(
        &mut self,
        lock_timeout: Duration,
        tags: &TagFilter,
    ) -> Option<(WorkItem, String, u32)> {
        let now = now_ms();
        let id = self
            .queue
            .iter()
            .find(|(_, q)| {
                let tag = match &q.item {
                    WorkItem::ActivityExecute { tag, .. } => tag.as_deref(),
                    _ => None,
                };
                q.worker && q.available(now) && tags.matches(tag)
            })
            .map(|(id, _)| *id)?;
        let token = self.token();
        let queued = self.queue.get_mut(&id).expect("found message");
        queued.lock = Some((token.clone(), after(lock_timeout)));
        queued.attempts += 1;
        let found = (queued.item.clone(), token, queued.attempts);
        self.put_queued(id);
        Some(found)
    }

    fn held_work(&self, token: &str, operation: &str) -> Result<u64, ProviderError> {
        self.held(true, token)
            .first()
            .copied()
            .ok_or_else(|| lost(operation))
    }

    fn ack_work(&mut self, token: &str, completion: Option<WorkItem>) -> Result<(), ProviderError> {
        let id = self.held_work(token, "ack_work_item")?;
        self.remove_queued(id);
        if let Some(item) = completion {
            self.enqueue_orchestrator(item, None);
        }
        Ok(())
    }

    fn renew_work(&mut self, token: &str, extend_for: Duration) -> Result<(), ProviderError> {
        let now = now_ms();
        let id = self.held_work(token, "renew_work_item_lock")?;
        let queued = self.queue.get_mut(&id).expect("held message");
        if queued.lock.as_ref().is_some_and(|(_, until)| *until <= now) {
            return Err(lost("renew_work_item_lock"));
        }
        queued.lock = Some((token.to_string(), after(extend_for)));
        self.put_queued(id);
        Ok(())
    }

    fn abandon_work(
        &mut self,
        token: &str,
        delay: Option<Duration>,
        ignore_attempt: bool,
    ) -> Result<(), ProviderError> {
        let id = self.held_work(token, "abandon_work_item")?;
        let queued = self.queue.get_mut(&id).expect("held message");
        queued.lock = None;
        if ignore_attempt {
            queued.attempts = queued.attempts.saturating_sub(1);
        }
        if let Some(delay) = delay {
            queued.visible_at = after(delay);
        }
        self.put_queued(id);
        Ok(())
    }
}

fn lost(operation: &str) -> ProviderError {
    ProviderError::permanent(operation, "lock token not found or expired")
}

/// The engine's history, held in memory and written through to `J`.
pub struct History<J> {
    state: Mutex<State>,
    journal: J,
    closed: AtomicBool,
}

/// A history that ends with the process: for tests, and for a film that
/// need not outlive it.
pub type MemoryHistory = History<Forget>;

impl MemoryHistory {
    /// An empty history, kept nowhere.
    pub fn new() -> Self {
        History {
            state: Mutex::new(State::default()),
            journal: Forget,
            closed: AtomicBool::new(false),
        }
    }
}

impl Default for MemoryHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl<J: Journal> History<J> {
    /// The history `records` hold, its changes written to `journal`; `nonce`
    /// tells this opening's claims from those of any before it.
    pub fn open(records: Records, nonce: String, journal: J) -> Result<Self, String> {
        Ok(History {
            state: Mutex::new(State::load(records, nonce)?),
            journal,
            closed: AtomicBool::new(false),
        })
    }

    /// Stops answering: every call of the engine fails from now on and
    /// nothing more is written, as if the process that held the history had
    /// ended. What was written stays, for the next opening to resume from.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
    }

    fn open_still(&self, operation: &str) -> Result<(), ProviderError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(ProviderError::permanent(operation, "the history is closed"));
        }
        Ok(())
    }

    /// Runs `change` on the state, then writes what it changed: the call
    /// returns once it is kept. The changes are taken under the lock, so
    /// they reach the journal in the order they were made.
    async fn changed<T>(
        &self,
        operation: &str,
        change: impl FnOnce(&mut State) -> T,
    ) -> Result<T, ProviderError> {
        self.open_still(operation)?;
        let (out, changes) = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            let out = change(&mut state);
            (out, std::mem::take(&mut state.changes))
        };
        if changes.is_empty() {
            return Ok(out);
        }
        let written = self.journal.write(changes);
        written
            .await
            .map_err(|why| ProviderError::retryable(operation, why))?;
        Ok(out)
    }

    fn look<T>(&self, at: impl FnOnce(&State) -> T) -> T {
        at(&self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl<J: Journal> Provider for History<J> {
    fn name(&self) -> &str {
        "tuile-history"
    }

    fn version(&self) -> &str {
        env!("CARGO_PKG_VERSION")
    }

    async fn fetch_orchestration_item(
        &self,
        lock_timeout: Duration,
        _poll_timeout: Duration,
        _filter: Option<&DispatcherCapabilityFilter>,
    ) -> Result<Option<(OrchestrationItem, String, u32)>, ProviderError> {
        self.changed("fetch_orchestration_item", |s| {
            s.fetch_orchestration(lock_timeout)
        })
        .await
    }

    async fn ack_orchestration_item(
        &self,
        lock_token: &str,
        execution_id: u64,
        history_delta: Vec<Event>,
        worker_items: Vec<WorkItem>,
        orchestrator_items: Vec<WorkItem>,
        metadata: ExecutionMetadata,
        cancelled_activities: Vec<ScheduledActivityIdentifier>,
    ) -> Result<(), ProviderError> {
        self.changed("ack_orchestration_item", |s| {
            s.ack_orchestration(
                lock_token,
                execution_id,
                history_delta,
                worker_items,
                orchestrator_items,
                metadata,
                cancelled_activities,
            )
        })
        .await?
    }

    async fn abandon_orchestration_item(
        &self,
        lock_token: &str,
        delay: Option<Duration>,
        ignore_attempt: bool,
    ) -> Result<(), ProviderError> {
        self.changed("abandon_orchestration_item", |s| {
            s.abandon_orchestration(lock_token, delay, ignore_attempt)
        })
        .await?
    }

    async fn read(&self, instance: &str) -> Result<Vec<Event>, ProviderError> {
        self.open_still("read")?;
        Ok(self.look(|s| {
            s.instances
                .get(instance)
                .map(|known| s.history(instance, known.current_execution))
                .unwrap_or_default()
        }))
    }

    async fn read_with_execution(
        &self,
        instance: &str,
        execution_id: u64,
    ) -> Result<Vec<Event>, ProviderError> {
        self.open_still("read_with_execution")?;
        Ok(self.look(|s| s.history(instance, execution_id)))
    }

    async fn append_with_execution(
        &self,
        instance: &str,
        execution_id: u64,
        new_events: Vec<Event>,
    ) -> Result<(), ProviderError> {
        self.changed("append_with_execution", |s| {
            let record = s.instances.entry(instance.to_string()).or_default();
            record.current_execution = record.current_execution.max(execution_id);
            s.put_instance(instance);
            s.append(instance, execution_id, new_events);
        })
        .await
    }

    async fn enqueue_for_worker(&self, item: WorkItem) -> Result<(), ProviderError> {
        self.changed("enqueue_for_worker", |s| s.enqueue(true, item, now_ms()))
            .await
    }

    async fn fetch_work_item(
        &self,
        lock_timeout: Duration,
        _poll_timeout: Duration,
        _session: Option<&SessionFetchConfig>,
        tag_filter: &TagFilter,
    ) -> Result<Option<(WorkItem, String, u32)>, ProviderError> {
        self.changed("fetch_work_item", |s| {
            s.fetch_work(lock_timeout, tag_filter)
        })
        .await
    }

    async fn ack_work_item(
        &self,
        token: &str,
        completion: Option<WorkItem>,
    ) -> Result<(), ProviderError> {
        self.changed("ack_work_item", |s| s.ack_work(token, completion))
            .await?
    }

    async fn renew_work_item_lock(
        &self,
        token: &str,
        extend_for: Duration,
    ) -> Result<(), ProviderError> {
        self.changed("renew_work_item_lock", |s| s.renew_work(token, extend_for))
            .await?
    }

    async fn renew_session_lock(
        &self,
        _owner_ids: &[&str],
        _extend_for: Duration,
        _idle_timeout: Duration,
    ) -> Result<usize, ProviderError> {
        Ok(0)
    }

    async fn cleanup_orphaned_sessions(
        &self,
        _idle_timeout: Duration,
    ) -> Result<usize, ProviderError> {
        Ok(0)
    }

    async fn abandon_work_item(
        &self,
        token: &str,
        delay: Option<Duration>,
        ignore_attempt: bool,
    ) -> Result<(), ProviderError> {
        self.changed("abandon_work_item", |s| {
            s.abandon_work(token, delay, ignore_attempt)
        })
        .await?
    }

    async fn renew_orchestration_item_lock(
        &self,
        token: &str,
        extend_for: Duration,
    ) -> Result<(), ProviderError> {
        self.changed("renew_orchestration_item_lock", |s| {
            s.renew_orchestration(token, extend_for)
        })
        .await?
    }

    async fn enqueue_for_orchestrator(
        &self,
        item: WorkItem,
        delay: Option<Duration>,
    ) -> Result<(), ProviderError> {
        self.changed("enqueue_for_orchestrator", |s| {
            s.enqueue_orchestrator(item, delay)
        })
        .await
    }

    async fn get_custom_status(
        &self,
        instance: &str,
        last_seen_version: u64,
    ) -> Result<Option<(Option<String>, u64)>, ProviderError> {
        self.open_still("get_custom_status")?;
        Ok(self.look(|s| {
            s.instances
                .get(instance)
                .filter(|known| known.custom_status_version > last_seen_version)
                .map(|known| (known.custom_status.clone(), known.custom_status_version))
        }))
    }

    async fn get_kv_value(
        &self,
        _instance: &str,
        _key: &str,
    ) -> Result<Option<String>, ProviderError> {
        Ok(None)
    }

    async fn get_kv_all_values(
        &self,
        _instance: &str,
    ) -> Result<HashMap<String, String>, ProviderError> {
        Ok(HashMap::new())
    }

    async fn get_instance_stats(
        &self,
        _instance: &str,
    ) -> Result<Option<SystemStats>, ProviderError> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A journal that keeps what it is given, as a store would.
    #[derive(Default)]
    struct Kept(Mutex<BTreeMap<(&'static str, String), String>>);

    #[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
    #[cfg_attr(not(target_arch = "wasm32"), async_trait)]
    impl Journal for std::sync::Arc<Kept> {
        async fn write(&self, changes: Vec<Change>) -> Result<(), String> {
            let mut kept = self.0.lock().unwrap();
            for change in changes {
                match change {
                    Change::Put { table, key, value } => {
                        kept.insert((table, key), value);
                    }
                    Change::Delete { table, key } => {
                        kept.remove(&(table, key));
                    }
                }
            }
            Ok(())
        }
    }

    impl Kept {
        fn records(&self) -> Records {
            let mut records = Records::new();
            for ((table, key), value) in self.0.lock().unwrap().iter() {
                records
                    .entry(*table)
                    .or_default()
                    .push((key.clone(), value.clone()));
            }
            records
        }
    }

    fn start(instance: &str) -> WorkItem {
        WorkItem::StartOrchestration {
            instance: instance.into(),
            orchestration: "film".into(),
            input: String::new(),
            version: None,
            parent_instance: None,
            parent_id: None,
            parent_execution_id: None,
            execution_id: 1,
        }
    }

    /// What one opening wrote, the next opening reads: the queue, the claims
    /// and the events, and tokens that never repeat one made before.
    #[test]
    fn a_history_opened_again_is_the_one_written() {
        futures_executor::block_on(async {
            let kept = std::sync::Arc::new(Kept::default());
            let first = History::open(Records::new(), "a".into(), kept.clone()).unwrap();
            first
                .enqueue_for_orchestrator(start("i"), None)
                .await
                .unwrap();
            first
                .enqueue_for_worker(WorkItem::ActivityExecute {
                    instance: "i".into(),
                    execution_id: 1,
                    id: 2,
                    name: "bake".into(),
                    input: String::new(),
                    session_id: None,
                    tag: None,
                })
                .await
                .unwrap();
            let (_, token, _) = first
                .fetch_work_item(
                    Duration::from_secs(60),
                    Duration::ZERO,
                    None,
                    &TagFilter::default(),
                )
                .await
                .unwrap()
                .expect("the activity");

            let second = History::open(kept.records(), "b".into(), kept.clone()).unwrap();
            // The claim outlives the process that took it, until it expires.
            assert!(second
                .fetch_work_item(
                    Duration::from_secs(60),
                    Duration::ZERO,
                    None,
                    &TagFilter::default()
                )
                .await
                .unwrap()
                .is_none());
            second.ack_work_item(&token, None).await.unwrap();
            let (item, token, attempts) = second
                .fetch_orchestration_item(Duration::from_secs(60), Duration::ZERO, None)
                .await
                .unwrap()
                .expect("the start");
            assert_eq!((item.instance.as_str(), attempts), ("i", 1));
            assert!(token.starts_with("b-"), "{token}");
            assert_eq!(kept.records()[LOCKS].len(), 1);
        });
    }
}
