//! Append-only audit ledger record construction and one-line JSON encoding.

use super::journal::PendingAdjustment;
use super::{Prediction, Refund, WagerSettlement};
use serde_json::{json, Map, Value};

pub enum AdjustmentAudit {
    Queued,
    Applied,
    Failed,
}

impl AdjustmentAudit {
    pub fn as_event(&self) -> &'static str {
        match self {
            AdjustmentAudit::Queued => "adjustment_queued",
            AdjustmentAudit::Applied => "adjustment_applied",
            AdjustmentAudit::Failed => "adjustment_failed",
        }
    }
}

/// Build a flat ledger record with `timestamp_ms`, `event` and (when relevant)
/// `prediction_id` at the top level.
pub fn ledger_entry(
    event: &str,
    prediction_id: &str,
    timestamp_ms: i64,
    fields: Value,
) -> Value {
    let mut obj = Map::new();
    obj.insert("timestamp_ms".to_string(), json!(timestamp_ms));
    if !prediction_id.is_empty() {
        obj.insert("prediction_id".to_string(), json!(prediction_id));
    }
    obj.insert("event".to_string(), json!(event));
    if let Value::Object(fields) = fields {
        for (key, value) in fields {
            obj.entry(key).or_insert(value);
        }
    }
    Value::Object(obj)
}

pub fn ledger_line(entry: &Value) -> String {
    serde_json::to_string(entry).unwrap_or_else(|_| "{}".to_string())
}

fn payouts_json(payouts: &[super::Payout]) -> Value {
    Value::Array(
        payouts
            .iter()
            .map(|p| json!({"user": p.user, "amount": p.amount}))
            .collect(),
    )
}

fn refunds_json(refunds: &[Refund]) -> Value {
    Value::Array(
        refunds
            .iter()
            .map(|r| json!({"user": r.user, "amount": r.amount}))
            .collect(),
    )
}

pub fn ledger_prediction_created(pred: &Prediction, timestamp_ms: i64) -> Value {
    ledger_entry(
        "prediction_created",
        &pred.id,
        timestamp_ms,
        json!({
            "prompt": pred.prompt,
            "options": pred.options,
            "min_wager": pred.min_wager,
            "max_wager": pred.max_wager,
            "fixed_wager": pred.fixed_wager,
            "fixed_amount": pred.fixed_amount,
            "vote_secs": pred.vote_secs,
            "expire_secs": pred.expire_secs,
            "multi": pred.multi,
            "hide_counts": pred.hide_counts,
            "origin_platform": pred.origin_platform,
            "origin_channel": pred.origin_channel,
            "origin_user": pred.origin_user,
        }),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn ledger_wager_vote(
    prediction_id: &str,
    user_uuid7: &str,
    option_indices: &[usize],
    stake_per_option: i32,
    total_debit: i32,
    double_down: bool,
    timestamp_ms: i64,
) -> Value {
    ledger_entry(
        "wager_vote",
        prediction_id,
        timestamp_ms,
        json!({
            "user_uuid7": user_uuid7,
            "option_indices": option_indices,
            "stake_per_option": stake_per_option,
            "total_debit": total_debit,
            "double_down": double_down,
        }),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn ledger_double_down(
    prediction_id: &str,
    user_uuid7: &str,
    old_amount: i32,
    new_amount: i32,
    extra_debit: i32,
    option_count: usize,
    timestamp_ms: i64,
) -> Value {
    ledger_entry(
        "double_down",
        prediction_id,
        timestamp_ms,
        json!({
            "user_uuid7": user_uuid7,
            "old_amount": old_amount,
            "new_amount": new_amount,
            "extra_debit": extra_debit,
            "option_count": option_count,
        }),
    )
}

pub fn ledger_prediction_closed(
    pred: &Prediction,
    settlement: &WagerSettlement,
    timestamp_ms: i64,
) -> Value {
    let winner_label = pred
        .options
        .get(settlement.winner_index)
        .cloned()
        .unwrap_or_default();
    ledger_entry(
        "prediction_closed",
        &pred.id,
        timestamp_ms,
        json!({
            "prompt": pred.prompt,
            "winner_index": settlement.winner_index,
            "winner_label": winner_label,
            "pot": settlement.pot,
            "winning_total": settlement.winning_total,
            "payouts": payouts_json(&settlement.payouts),
            "refunds": refunds_json(&settlement.refunds),
            "chains_created": settlement.chains_created,
            "chains_paid": settlement.chains_paid,
            "chains_forfeited": settlement.chains_forfeited,
        }),
    )
}

pub fn ledger_prediction_ended(
    prediction_id: &str,
    outcome: &str,
    refunds: &[Refund],
    timestamp_ms: i64,
) -> Value {
    ledger_entry(
        &format!("prediction_{outcome}"),
        prediction_id,
        timestamp_ms,
        json!({
            "outcome": outcome,
            "refunds": refunds_json(refunds),
        }),
    )
}

pub fn ledger_adjustment(
    audit: AdjustmentAudit,
    adjustment: &PendingAdjustment,
    error: Option<&str>,
    timestamp_ms: i64,
) -> Value {
    let mut fields = json!({
        "adjustment_id": adjustment.id,
        "uuid7": adjustment.uuid7,
        "delta": adjustment.delta,
        "reason": adjustment.reason,
        "attempts": adjustment.attempts,
        "failed": adjustment.failed,
    });
    if let Some(err) = error {
        if !err.trim().is_empty() {
            if let Some(obj) = fields.as_object_mut() {
                obj.insert("error".to_string(), json!(err));
            }
        }
    }
    ledger_entry(
        audit.as_event(),
        &adjustment.prediction_id,
        timestamp_ms,
        fields,
    )
}
