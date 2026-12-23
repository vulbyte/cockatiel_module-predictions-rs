//! JSON persistence helpers for open prediction state and double-down chains.

use super::{
    ClosedReason, DoubleDownChain, Prediction, PredictionStatus, Wager, DEFAULT_AUTO_EXPIRE_SECS,
    DEFAULT_MAX_WAGER, DEFAULT_MIN_WAGER, DEFAULT_VOTING_WINDOW_SECS,
};
use std::collections::HashMap;

pub fn prediction_to_json(pred: &Prediction) -> serde_json::Value {
    let wagers: serde_json::Map<String, serde_json::Value> = pred
        .wagers
        .iter()
        .map(|(user, w)| {
            (
                user.clone(),
                serde_json::json!({
                    "option_indices": w.option_indices,
                    "amount": w.amount,
                    "double_down": w.double_down,
                    "platform": w.platform,
                    "handle": w.handle,
                }),
            )
        })
        .collect();
    serde_json::json!({
        "id": pred.id,
        "prompt": pred.prompt,
        "options": pred.options,
        "status": match pred.status {
            PredictionStatus::Open => "open",
            PredictionStatus::Closed => "closed",
        },
        "winner_index": pred.winner_index,
        "closed_reason": match pred.closed_reason {
            ClosedReason::None => "none",
            ClosedReason::Resolved => "resolved",
            ClosedReason::Cancelled => "cancelled",
            ClosedReason::Expired => "expired",
        },
        "refunded": pred.refunded,
        "hide_counts": pred.hide_counts,
        "multi": pred.multi,
        "min_wager": pred.min_wager,
        "max_wager": pred.max_wager,
        "fixed_wager": pred.fixed_wager,
        "fixed_amount": pred.fixed_amount,
        "created_at_ms": pred.created_at_ms,
        "vote_secs": pred.vote_secs,
        "expire_secs": pred.expire_secs,
        "origin_platform": pred.origin_platform,
        "origin_channel": pred.origin_channel,
        "origin_user": pred.origin_user,
        "wagers": wagers,
        "revision": pred.revision,
        "max_streak": pred.max_streak,
        "cap_doubled_stake": pred.cap_doubled_stake,
    })
}

/// Deserialize an open prediction. Closed/malformed state yields None. Legacy
/// single-wager entries `{option_index, amount}` load as one-option
/// `option_indices` with `double_down = false`.
pub fn prediction_from_json(v: &serde_json::Value) -> Option<Prediction> {
    if v.get("status").and_then(|s| s.as_str()) != Some("open") {
        return None;
    }
    let id = v.get("id")?.as_str()?.to_string();
    let prompt = v
        .get("prompt")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let options: Vec<String> = v
        .get("options")?
        .as_array()?
        .iter()
        .filter_map(|o| o.as_str().map(String::from))
        .collect();
    if options.is_empty() {
        return None;
    }
    let hide_counts = v
        .get("hide_counts")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let multi = v.get("multi").and_then(|b| b.as_bool()).unwrap_or(false);
    let min_wager = v
        .get("min_wager")
        .and_then(|m| m.as_i64())
        .map(|m| (m as i32).max(1))
        .unwrap_or(DEFAULT_MIN_WAGER);
    let max_wager = v
        .get("max_wager")
        .and_then(|m| m.as_i64())
        .map(|m| (m as i32).max(min_wager))
        .unwrap_or(DEFAULT_MAX_WAGER.max(min_wager));
    let fixed_wager = v
        .get("fixed_wager")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let fixed_amount = v
        .get("fixed_amount")
        .and_then(|a| a.as_i64())
        .map(|a| (a as i32).max(min_wager))
        .unwrap_or(min_wager);
    let created_at_ms = v
        .get("created_at_ms")
        .and_then(|c| c.as_i64())
        .unwrap_or(0);
    let vote_secs = v
        .get("vote_secs")
        .and_then(|t| t.as_u64())
        .map(|t| t as u32)
        .filter(|&t| t > 0)
        .unwrap_or(DEFAULT_VOTING_WINDOW_SECS);
    let expire_secs = v
        .get("expire_secs")
        .and_then(|e| e.as_u64())
        .map(|e| e as u32)
        .filter(|&e| e > 0)
        .unwrap_or(DEFAULT_AUTO_EXPIRE_SECS);
    let revision = v
        .get("revision")
        .and_then(|r| r.as_u64())
        .map(|r| r as u32)
        .filter(|&r| r > 0)
        .unwrap_or(1);
    let origin_platform = v
        .get("origin_platform")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let origin_channel = v
        .get("origin_channel")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let origin_user = v
        .get("origin_user")
        .and_then(|s| s.as_str())
        .unwrap_or("")
        .to_string();
    let closed_reason = match v.get("closed_reason").and_then(|s| s.as_str()) {
        Some("resolved") => ClosedReason::Resolved,
        Some("cancelled") => ClosedReason::Cancelled,
        Some("expired") => ClosedReason::Expired,
        _ => ClosedReason::None,
    };
    let winner_index = v
        .get("winner_index")
        .and_then(|w| w.as_i64())
        .map(|w| w as i32)
        .unwrap_or(-1);
    let refunded = v
        .get("refunded")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);
    let max_streak = v
        .get("max_streak")
        .and_then(|m| m.as_u64())
        .map(|m| m.min(u32::MAX as u64) as u32)
        .unwrap_or(0);
    let cap_doubled_stake = v
        .get("cap_doubled_stake")
        .and_then(|b| b.as_bool())
        .unwrap_or(false);

    let mut pred = Prediction::new(
        id,
        prompt,
        options,
        hide_counts,
        multi,
        min_wager,
        max_wager,
        fixed_wager,
        fixed_amount,
        vote_secs,
        expire_secs,
        origin_platform,
        origin_channel,
        origin_user,
        created_at_ms,
    );
    pred.winner_index = winner_index;
    pred.closed_reason = closed_reason;
    pred.refunded = refunded;
    pred.revision = revision;
    pred.max_streak = max_streak;
    pred.cap_doubled_stake = cap_doubled_stake;

    if let Some(wagers) = v.get("wagers").and_then(|o| o.as_object()) {
        for (user, raw) in wagers {
            let Some(amount) = raw.get("amount").and_then(|a| a.as_i64()) else {
                continue;
            };
            let mut indices: Vec<usize> = if let Some(arr) =
                raw.get("option_indices").and_then(|o| o.as_array())
            {
                arr.iter()
                    .filter_map(|i| i.as_u64().map(|n| n as usize))
                    .filter(|&i| i < pred.options.len())
                    .collect()
            } else if let Some(opt) = raw.get("option_index").and_then(|o| o.as_u64()) {
                let opt = opt as usize;
                if opt < pred.options.len() {
                    vec![opt]
                } else {
                    Vec::new()
                }
            } else {
                continue;
            };
            indices.sort_unstable();
            indices.dedup();
            if indices.is_empty() || amount <= 0 {
                continue;
            }
            let double_down = raw
                .get("double_down")
                .and_then(|b| b.as_bool())
                .unwrap_or(false);
            let platform = raw
                .get("platform")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            let handle = raw
                .get("handle")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string();
            pred.wagers.insert(
                user.clone(),
                Wager {
                    option_indices: indices,
                    amount: i32::try_from(amount).unwrap_or(i32::MAX),
                    double_down,
                    platform,
                    handle,
                },
            );
        }
    }
    Some(pred)
}

pub fn chains_to_json(chains: &HashMap<String, DoubleDownChain>) -> serde_json::Value {
    let mut map = serde_json::Map::new();
    for (user, chain) in chains {
        map.insert(
            user.clone(),
            serde_json::json!({
                "held": chain.held,
                "streak": chain.streak,
            }),
        );
    }
    serde_json::Value::Object(map)
}

/// Malformed/non-object input yields an empty map; malformed entries skipped;
/// zero-held/zero-streak entries dropped.
pub fn chains_from_json(v: &serde_json::Value) -> HashMap<String, DoubleDownChain> {
    let mut out = HashMap::new();
    let Some(obj) = v.as_object() else {
        return out;
    };
    for (user, raw) in obj {
        let Some(held) = raw
            .get("held")
            .and_then(|h| h.as_i64())
            .map(|h| h.clamp(0, i32::MAX as i64) as i32)
        else {
            continue;
        };
        let Some(streak) = raw
            .get("streak")
            .and_then(|s| s.as_u64())
            .map(|s| s.min(u32::MAX as u64) as u32)
        else {
            continue;
        };
        if held == 0 && streak == 0 {
            continue;
        }
        out.insert(user.clone(), DoubleDownChain { held, streak });
    }
    out
}
