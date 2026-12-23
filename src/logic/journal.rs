//! Durable score-adjustment journal entries, retry policy and authoritative
//! score lookup helpers.

use serde_json::{json, Value};

pub const MAX_ADJUSTMENT_ATTEMPTS: u32 = 10;
pub const RETRY_BASE_MS: i64 = 2_000;
pub const RETRY_MAX_MS: i64 = 300_000;

/// One queued `userdb_adjust_score` call persisted until the engine confirms it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAdjustment {
    pub id: String,
    pub prediction_id: String,
    pub uuid7: String,
    pub delta: i32,
    pub reason: String,
    pub created_at_ms: i64,
    pub attempts: u32,
    pub failed: bool,
}

impl PendingAdjustment {
    pub fn new(
        id: String,
        prediction_id: String,
        uuid7: String,
        delta: i32,
        reason: String,
        created_at_ms: i64,
    ) -> Self {
        Self {
            id,
            prediction_id,
            uuid7,
            delta,
            reason,
            created_at_ms,
            attempts: 0,
            failed: false,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "prediction_id": self.prediction_id,
            "uuid7": self.uuid7,
            "delta": self.delta,
            "reason": self.reason,
            "created_at_ms": self.created_at_ms,
            "attempts": self.attempts,
            "failed": self.failed,
        })
    }

    pub fn from_json(v: &Value) -> Option<Self> {
        let id = v.get("id")?.as_str()?.trim();
        if id.is_empty() {
            return None;
        }
        let uuid7 = v.get("uuid7")?.as_str()?.trim();
        if uuid7.is_empty() {
            return None;
        }
        let delta = v.get("delta")?.as_i64()?;
        let delta = delta.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        Some(Self {
            id: id.to_string(),
            prediction_id: v
                .get("prediction_id")
                .and_then(|p| p.as_str())
                .unwrap_or("")
                .to_string(),
            uuid7: uuid7.to_string(),
            delta,
            reason: v
                .get("reason")
                .and_then(|r| r.as_str())
                .unwrap_or("userdb_adjust_score")
                .to_string(),
            created_at_ms: v.get("created_at_ms").and_then(|t| t.as_i64()).unwrap_or(0),
            attempts: v
                .get("attempts")
                .and_then(|a| a.as_u64())
                .map(|a| a.min(u32::MAX as u64) as u32)
                .unwrap_or(0),
            failed: v.get("failed").and_then(|f| f.as_bool()).unwrap_or(false),
        })
    }
}

pub fn pending_adjustments_to_json(entries: &[PendingAdjustment]) -> Value {
    Value::Array(entries.iter().map(PendingAdjustment::to_json).collect())
}

/// Tolerant loader: malformed entries are skipped; a non-array yields empty.
pub fn pending_adjustments_from_json(v: &Value) -> Vec<PendingAdjustment> {
    let Some(arr) = v.as_array() else {
        return Vec::new();
    };
    let mut out: Vec<PendingAdjustment> = Vec::new();
    for raw in arr {
        let Some(entry) = PendingAdjustment::from_json(raw) else {
            continue;
        };
        if out.iter().any(|existing| existing.id == entry.id) {
            continue;
        }
        out.push(entry);
    }
    out
}

/// Exponential retry delay after `attempts` failed/in-flight attempts, capped.
pub fn retry_backoff_ms(attempts: u32) -> i64 {
    if attempts <= 1 {
        return RETRY_BASE_MS;
    }
    let shift = (attempts - 1).min(16);
    let delay = RETRY_BASE_MS.saturating_mul(1i64 << shift);
    delay.min(RETRY_MAX_MS)
}

/// The `userdb_adjust_score` payload. `multiplier: false` is always explicit so
/// prediction payouts/refunds/debits get the exact delta, never the stream
/// streak/activity multiplier.
pub fn score_adjustment_payload(uuid7: &str, delta: i32, reason: &str) -> Value {
    json!({
        "uuid7": uuid7,
        "delta": delta,
        "reason": reason,
        "multiplier": false,
    })
}

pub fn score_adjustment_query_id(adjustment_id: &str) -> String {
    format!("userdb_adjust_score:{adjustment_id}")
}

/// Extract the journal entry id from a suffixed adjustment query id. The plain
/// unsuffixed query id is not a journal correlation id.
pub fn parse_adjustment_query_id(query_id: &str) -> Option<&str> {
    let suffix = query_id.strip_prefix("userdb_adjust_score:")?;
    if suffix.is_empty() {
        None
    } else {
        Some(suffix)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoreResult {
    pub uuid7: String,
    pub score: i32,
}

/// Parse `{ "uuid7": "...", "score": <int> }` from a `prediction_get_score`
/// result blob.
pub fn parse_score_result(blob: &[u8]) -> Result<ScoreResult, String> {
    let v: Value =
        serde_json::from_slice(blob).map_err(|e| format!("invalid score result: {e}"))?;
    let uuid7 = v
        .get("uuid7")
        .and_then(|u| u.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if uuid7.is_empty() {
        return Err("score result is missing uuid7".to_string());
    }
    let raw_score = v
        .get("score")
        .and_then(|s| s.as_i64())
        .ok_or_else(|| "score result is missing score".to_string())?;
    Ok(ScoreResult {
        uuid7,
        score: raw_score.clamp(i32::MIN as i64, i32::MAX as i64) as i32,
    })
}

/// The command waiting on a `prediction_get_score` result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingWager {
    pub prediction_id: String,
    pub uuid7: String,
    pub action: PendingWagerAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingWagerAction {
    Vote {
        option_indices: Vec<usize>,
        amount: Option<i32>,
        double_down: bool,
    },
    DoubleDown,
}

impl PendingWagerAction {
    pub fn rejection_prefix(&self) -> &'static str {
        match self {
            PendingWagerAction::Vote { .. } => "Vote rejected",
            PendingWagerAction::DoubleDown => "Double down rejected",
        }
    }
}

impl PendingWager {
    pub fn vote(
        prediction_id: String,
        uuid7: String,
        option_indices: Vec<usize>,
        amount: Option<i32>,
        double_down: bool,
    ) -> Self {
        Self {
            prediction_id,
            uuid7,
            action: PendingWagerAction::Vote {
                option_indices,
                amount,
                double_down,
            },
        }
    }

    pub fn double_down(prediction_id: String, uuid7: String) -> Self {
        Self {
            prediction_id,
            uuid7,
            action: PendingWagerAction::DoubleDown,
        }
    }
}

/// Correlate a `prediction_get_score` response with its pending action. Fails
/// closed on query failure, malformed data, or a uuid mismatch.
pub fn pending_wager_score(
    pending: &PendingWager,
    success: bool,
    blob: &[u8],
    error: &str,
) -> Result<ScoreResult, String> {
    if !success {
        let trimmed = error.trim();
        return Err(if trimmed.is_empty() {
            "score lookup failed".to_string()
        } else {
            trimmed.to_string()
        });
    }
    let result = parse_score_result(blob)?;
    if result.uuid7 != pending.uuid7 {
        return Err("score lookup returned a different user".to_string());
    }
    Ok(result)
}
