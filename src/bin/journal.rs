//! Durable pending-adjustment journal with retry/backoff and ledger hooks.

use super::state;
use super::wire::{send_query, EngineIdentity, WsWriteHalf};
use cockatiel_predictions::logic::{self, AdjustmentAudit, PendingAdjustment};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{info, warn};

type Write = Arc<AsyncMutex<WsWriteHalf>>;
type Identity = Arc<AsyncMutex<EngineIdentity>>;

pub(super) struct AdjustmentRequest {
    pub prediction_id: String,
    pub uuid7: String,
    pub delta: i32,
    pub reason: String,
}

impl AdjustmentRequest {
    pub fn new(prediction_id: &str, uuid7: &str, delta: i32, reason: &str) -> Self {
        Self {
            prediction_id: prediction_id.to_string(),
            uuid7: uuid7.to_string(),
            delta,
            reason: reason.to_string(),
        }
    }
}

pub(super) struct AdjustmentJournal {
    path: String,
    ledger_path: String,
    entries: Vec<PendingAdjustment>,
    next_attempt_ms: HashMap<String, i64>,
}

impl AdjustmentJournal {
    pub fn load(path: &str, ledger_path: &str) -> Self {
        let entries = state::load_adjustments(path);
        if !entries.is_empty() {
            info!(
                "[predictions] loaded {} pending score adjustment(s) from journal",
                entries.len()
            );
        }
        Self {
            path: path.to_string(),
            ledger_path: ledger_path.to_string(),
            entries,
            next_attempt_ms: HashMap::new(),
        }
    }

    pub fn record_ledger(&self, entry: serde_json::Value) {
        state::append_ledger(&self.ledger_path, &entry);
    }

    fn persist(&self) {
        state::save_adjustments(&self.path, &self.entries);
    }

    /// Persist every new entry (journal first, then ledger), then send each.
    /// Returns the assigned adjustment ids.
    pub async fn enqueue_batch(
        &mut self,
        write: &Write,
        identity: &Identity,
        requests: Vec<AdjustmentRequest>,
        now: i64,
    ) -> Vec<String> {
        let new_entries: Vec<PendingAdjustment> = requests
            .into_iter()
            .filter(|r| r.delta != 0 && !r.uuid7.is_empty())
            .map(|r| {
                PendingAdjustment::new(
                    logic::new_uuid7(),
                    r.prediction_id,
                    r.uuid7,
                    r.delta,
                    r.reason,
                    now,
                )
            })
            .collect();
        if new_entries.is_empty() {
            return Vec::new();
        }
        let ids: Vec<String> = new_entries.iter().map(|e| e.id.clone()).collect();
        self.entries.extend(new_entries.clone());
        self.persist();
        for adj in &new_entries {
            self.record_ledger(logic::ledger_adjustment(
                AdjustmentAudit::Queued,
                adj,
                None,
                now,
            ));
        }
        for adj in new_entries {
            self.send_attempt(write, identity, &adj.id, now).await;
        }
        ids
    }

    async fn send_attempt(&mut self, write: &Write, identity: &Identity, id: &str, now: i64) {
        let Some(idx) = self.entries.iter().position(|e| e.id == id) else {
            return;
        };
        if self.entries[idx].failed {
            return;
        }
        if self.entries[idx].attempts >= logic::MAX_ADJUSTMENT_ATTEMPTS {
            self.mark_failed(idx, "max attempts exhausted", now);
            return;
        }
        self.entries[idx].attempts = self.entries[idx].attempts.saturating_add(1);
        let attempts = self.entries[idx].attempts;
        let adj = self.entries[idx].clone();
        self.persist();
        self.next_attempt_ms.insert(
            adj.id.clone(),
            now.saturating_add(logic::retry_backoff_ms(attempts)),
        );
        let payload =
            logic::score_adjustment_payload(&adj.uuid7, adj.delta, &adj.reason).to_string();
        let query_id = logic::score_adjustment_query_id(&adj.id);
        send_query(write, identity, &query_id, payload).await;
        info!(
            "[predictions] score adjustment {} sent ({} {} for '{}', attempt {}/{})",
            adj.id,
            adj.delta,
            adj.uuid7,
            adj.reason,
            attempts,
            logic::MAX_ADJUSTMENT_ATTEMPTS
        );
    }

    fn mark_failed(&mut self, idx: usize, error: &str, now: i64) {
        if self.entries[idx].failed {
            return;
        }
        self.entries[idx].failed = true;
        let adj = self.entries[idx].clone();
        self.persist();
        self.record_ledger(logic::ledger_adjustment(
            AdjustmentAudit::Failed,
            &adj,
            Some(error),
            now,
        ));
        warn!(
            "[predictions] score adjustment {} permanently failed after {} attempt(s) ({} {} for '{}'): {}",
            adj.id,
            adj.attempts,
            adj.delta,
            adj.uuid7,
            adj.reason,
            error
        );
    }

    /// Handle a `DatabaseQueryResult` for an adjustment query id. Returns true
    /// when the query belonged to the journal (matched prefix), even if the
    /// entry was already removed or unknown.
    pub fn handle_query_result(
        &mut self,
        query_id: &str,
        success: bool,
        error: &str,
        now: i64,
    ) -> bool {
        let Some(id) = logic::parse_adjustment_query_id(query_id) else {
            return false;
        };
        let Some(idx) = self.entries.iter().position(|e| e.id == id) else {
            info!(
                "[predictions] adjustment result for unknown/already-cleared id '{}'",
                id
            );
            return true;
        };
        if success {
            let adj = self.entries.remove(idx);
            self.next_attempt_ms.remove(&adj.id);
            self.persist();
            self.record_ledger(logic::ledger_adjustment(
                AdjustmentAudit::Applied,
                &adj,
                None,
                now,
            ));
            info!(
                "[predictions] score adjustment {} applied ({} {} for '{}')",
                adj.id, adj.delta, adj.uuid7, adj.reason
            );
        } else {
            let adj = self.entries[idx].clone();
            warn!(
                "[predictions] score adjustment {} failed (attempt {}/{}): {}",
                adj.id,
                adj.attempts,
                logic::MAX_ADJUSTMENT_ATTEMPTS,
                error
            );
            if adj.attempts >= logic::MAX_ADJUSTMENT_ATTEMPTS {
                self.mark_failed(idx, if error.trim().is_empty() {
                    "score adjustment failed"
                } else {
                    error
                }, now);
            }
        }
        true
    }

    /// Replay all non-failed entries immediately (startup / reconnect), then
    /// mark any exhausted entries as failed.
    pub async fn replay_all(&mut self, write: &Write, identity: &Identity, now: i64) {
        let ids: Vec<String> = self
            .entries
            .iter()
            .filter(|e| !e.failed)
            .map(|e| e.id.clone())
            .collect();
        for id in ids {
            self.send_attempt(write, identity, &id, now).await;
        }
    }

    /// Retry entries whose exponential backoff has elapsed.
    pub async fn retry_due(&mut self, write: &Write, identity: &Identity, now: i64) {
        let next = &self.next_attempt_ms;
        let due: Vec<String> = self
            .entries
            .iter()
            .filter(|e| {
                !e.failed
                    && next.get(&e.id).copied().unwrap_or(0) <= now
                    && next.contains_key(&e.id)
            })
            .map(|e| e.id.clone())
            .collect();
        for id in due {
            self.send_attempt(write, identity, &id, now).await;
        }
    }
}
