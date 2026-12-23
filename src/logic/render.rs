//! Generic engine event rendering (pure; the binary maps this to EventUpdate).

use super::{
    double_down_credit, ClosedReason, DoubleDownChain, Prediction, PredictionStatus,
    DEFAULT_LEDGER_TAIL, MAX_LEDGER_LINE_CHARS, MAX_LEDGER_TAIL,
};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderState {
    Active,
    Resolved,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedEvent {
    pub event_id: String,
    pub revision: u32,
    pub state: RenderState,
    pub priority: i32,
    pub title: String,
    pub markdown: String,
    pub blocks_json: String,
    pub removed: bool,
}

/// Render a prediction onto the generic engine event schema (pure/testable).
pub fn render_prediction_event(pred: &Prediction, revision: u32) -> RenderedEvent {
    let is_open = pred.status == PredictionStatus::Open;
    let resolved = pred.closed_reason == ClosedReason::Resolved && pred.winner_index >= 0;
    let state = if is_open {
        RenderState::Active
    } else if resolved {
        RenderState::Resolved
    } else {
        RenderState::Closed
    };
    let priority = if is_open { 10 } else { 5 };
    let hide = is_open && pred.hide_counts;
    let counts = pred.option_counts();
    let total = pred.total_counts();
    let mut lines = Vec::new();
    for (i, option) in pred.options.iter().enumerate() {
        let count = if hide {
            "?".to_string()
        } else {
            counts.get(i).copied().unwrap_or(0).to_string()
        };
        lines.push(format!("{}. {}: {}", i + 1, option, count));
    }
    if is_open {
        if hide {
            lines.push("Total votes: hidden".to_string());
        } else {
            lines.push(format!("Total votes: {total}"));
        }
    } else {
        match pred.closed_reason {
            ClosedReason::Resolved if pred.winner_index >= 0 => {
                let winner = usize::try_from(pred.winner_index)
                    .ok()
                    .and_then(|i| pred.options.get(i))
                    .cloned()
                    .unwrap_or_default();
                lines.push(format!("Winner: {winner}"));
                if pred.refunded {
                    lines.push("No winning wagers — all wagers refunded.".to_string());
                } else {
                    lines.push("Winners paid out (parimutuel).".to_string());
                }
            }
            ClosedReason::Cancelled => {
                lines.push("Cancelled — all wagers refunded.".to_string());
            }
            ClosedReason::Expired => {
                lines.push("Expired — all wagers refunded.".to_string());
            }
            _ => {
                lines.push("Closed with no winner — all wagers refunded.".to_string());
            }
        }
        lines.push(format!("Total votes: {total}"));
    }
    if pred.fixed_wager {
        lines.push(format!("Fixed wager: {}", pred.fixed_amount));
    } else {
        lines.push(format!(
            "Wager min: {}, max: {}",
            pred.min_wager, pred.max_wager
        ));
    }
    if pred.multi {
        lines.push("Multiple choices allowed (same stake per option).".to_string());
    }
    lines.push("Double down available with `-dd`.".to_string());

    let legacy_block = if pred.options.len() == 2 {
        if hide {
            serde_json::json!({
                "type": "bar",
                "hidden": true,
            })
        } else {
            let segments: Vec<serde_json::Value> = pred
                .options
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    serde_json::json!({
                        "label": label,
                        "value": counts.get(i).copied().unwrap_or(0),
                    })
                })
                .collect();
            serde_json::json!({
                "type": "bar",
                "segments": segments,
                "total": total,
            })
        }
    } else {
        let items: Vec<serde_json::Value> = pred
            .options
            .iter()
            .enumerate()
            .map(|(i, label)| {
                serde_json::json!({
                    "label": label,
                    "value": counts.get(i).copied().unwrap_or(0),
                })
            })
            .collect();
        serde_json::json!({
            "type": "bar_list",
            "hidden": hide,
            "items": items,
            "total": total,
        })
    };

    let prediction_options: Vec<serde_json::Value> = pred
        .options
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let value = if hide {
                serde_json::Value::Null
            } else {
                serde_json::json!(counts.get(i).copied().unwrap_or(0))
            };
            serde_json::json!({
                "label": label,
                "value": value,
            })
        })
        .collect();
    let closed_reason = match pred.closed_reason {
        ClosedReason::Resolved => "resolved",
        ClosedReason::Cancelled => "cancelled",
        ClosedReason::Expired => "expired",
        ClosedReason::None => "none",
    };
    let prediction_block = serde_json::json!({
        "type": "prediction",
        "options": prediction_options,
        "total": if hide { serde_json::Value::Null } else { serde_json::json!(total) },
        "hidden": hide,
        "multi": pred.multi,
        "fixed_wager": pred.fixed_wager,
        "fixed_amount": if pred.fixed_wager { pred.fixed_amount } else { 0 },
        "min_wager": pred.min_wager,
        "max_wager": pred.max_wager,
        "created_at_ms": pred.created_at_ms,
        "vote_secs": pred.vote_secs,
        "expire_secs": pred.expire_secs,
        "vote_ends_at_ms": pred
            .created_at_ms
            .saturating_add(pred.vote_secs as i64 * 1000),
        "expires_at_ms": pred.expire_at_ms(),
        "winner_index": pred.winner_index,
        "status": if is_open { "open" } else { "closed" },
        "closed_reason": closed_reason,
        "refunded": pred.refunded,
        "double_down": true,
    });
    let blocks_json = serde_json::json!([legacy_block, prediction_block]).to_string();

    RenderedEvent {
        event_id: pred.id.clone(),
        revision,
        state,
        priority,
        title: pred.prompt.clone(),
        markdown: lines.join("\n"),
        blocks_json,
        removed: false,
    }
}

pub fn render_removed_event(event_id: &str, revision: u32) -> RenderedEvent {
    RenderedEvent {
        event_id: event_id.to_string(),
        revision,
        state: RenderState::Closed,
        priority: 0,
        title: String::new(),
        markdown: String::new(),
        blocks_json: "[]".to_string(),
        removed: true,
    }
}


fn format_duration_ms(ms: i64) -> String {
    let secs = ((ms.max(0) + 999) / 1000) as u64;
    if secs >= 3600 {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}s", secs)
    }
}

/// Concise chat help for `!prediction -help`.
pub fn render_help() -> String {
    [
        "Predictions help:",
        "- Create: !prediction <prompt> (or -c / -create <prompt>; use -c when the prompt starts with yes/no)",
        "  Options: -1 <label> ... -6 <label>; flags: -min <n>, -max <n>, -t <secs>, -expire <secs>, -f, -a <n>, -m, -h",
        "- Vote: !vote <option> [-a <n>] [-dd] (also !pred <option> while open)",
        "- Numeric vote: !prediction -1 -a 100, !prediction yes 100 (also no), multi: !prediction -1 -2 -a 100",
        "- Double down: !prediction -dd (with a vote, or standalone to double an existing wager)",
        "- Close: !prediction -end <winner> (also -close / -e <winner>)",
        "- Cancel: !prediction -cancel; Delete: !prediction -delete",
        "- Info: !prediction -status, -chain, -help",
        "- Admin: !prediction -force-expire (also -void), -wagers, -chains, -ledger [n]",
    ]
    .join("\n")
}

/// Render `!prediction -status`: active prediction summary, the user's wager
/// and their double-down chain if any (or just the chain when idle).
pub fn render_status(
    pred: Option<&Prediction>,
    user_uuid: &str,
    chain: Option<&DoubleDownChain>,
    now_ms: i64,
) -> String {
    let mut lines = Vec::new();
    match pred {
        None => lines.push("No active prediction.".to_string()),
        Some(pred) => {
            lines.push(format!("Prediction: {}", pred.prompt));
            let is_open = pred.status == PredictionStatus::Open;
            let hide = is_open && pred.hide_counts;
            let counts = pred.option_counts();
            for (i, label) in pred.options.iter().enumerate() {
                let count = if hide {
                    "?".to_string()
                } else {
                    counts.get(i).copied().unwrap_or(0).to_string()
                };
                lines.push(format!("{}. {}: {}", i + 1, label, count));
            }
            let status = match pred.status {
                PredictionStatus::Open => "open",
                PredictionStatus::Closed => match pred.closed_reason {
                    ClosedReason::Resolved => "closed (resolved)",
                    ClosedReason::Cancelled => "closed (cancelled)",
                    ClosedReason::Expired => "closed (expired)",
                    ClosedReason::None => "closed",
                },
            };
            lines.push(format!("Status: {status}."));
            if is_open {
                let voting_left = pred
                    .created_at_ms
                    .saturating_add(pred.vote_secs as i64 * 1000)
                    .saturating_sub(now_ms);
                if voting_left > 0 {
                    lines.push(format!(
                        "Voting closes in {}.",
                        format_duration_ms(voting_left)
                    ));
                } else {
                    lines.push("Voting closed.".to_string());
                }
                let expire_left = pred.expire_at_ms().saturating_sub(now_ms);
                if expire_left > 0 {
                    lines.push(format!("Expires in {}.", format_duration_ms(expire_left)));
                } else {
                    lines.push("Expired.".to_string());
                }
            }
            if let Some(wager) = pred.wagers.get(user_uuid) {
                let labels: Vec<&str> = wager
                    .option_indices
                    .iter()
                    .filter_map(|&i| pred.options.get(i).map(String::as_str))
                    .collect();
                let label = if labels.is_empty() {
                    "(none)".to_string()
                } else {
                    labels.join(", ")
                };
                let total = wager
                    .amount
                    .saturating_mul(wager.option_indices.len() as i32);
                let dd = if wager.double_down { " (double down)" } else { "" };
                lines.push(format!(
                    "Your wager: {} — {} per option ({} total){}.",
                    label, wager.amount, total, dd
                ));
            } else {
                lines.push("You have no wager on this prediction.".to_string());
            }
        }
    }
    if let Some(chain) = chain.filter(|c| c.held > 0 || c.streak > 0) {
        lines.push(format!(
            "Your double-down chain: held {}, streak {}.",
            chain.held, chain.streak
        ));
    }
    lines.join("\n")
}

/// Render `!prediction -chain`: the user's held chain and its effective payout
/// floor, or a no-chain message.
pub fn render_chain(chain: Option<&DoubleDownChain>, wager_exponent: f32) -> String {
    match chain.filter(|c| c.held > 0 || c.streak > 0) {
        None => "You have no held double-down chain.".to_string(),
        Some(chain) => {
            let payout = double_down_credit(chain.held, 0, chain.streak, wager_exponent);
            format!(
                "Your double-down chain: held {}, streak {} (effective payout floor {}).",
                chain.held, chain.streak, payout
            )
        }
    }
}

/// Shorten a user UUID for display in admin listings.
pub fn short_user_id(id: &str) -> String {
    if id.chars().count() <= 8 {
        id.to_string()
    } else {
        let prefix: String = id.chars().take(8).collect();
        format!("{prefix}…")
    }
}

/// Render `!prediction -wagers`: every wager on the active prediction.
pub fn render_wagers(pred: Option<&Prediction>) -> String {
    let Some(pred) = pred else {
        return "No active prediction.".to_string();
    };
    if pred.wagers.is_empty() {
        return "No wagers on the active prediction.".to_string();
    }
    let mut lines = vec![format!("Active wagers on \"{}\":", pred.prompt)];
    let mut users: Vec<&String> = pred.wagers.keys().collect();
    users.sort();
    for user in users {
        let Some(wager) = pred.wagers.get(user) else {
            continue;
        };
        let labels: Vec<&str> = wager
            .option_indices
            .iter()
            .filter_map(|&i| pred.options.get(i).map(String::as_str))
            .collect();
        let label = if labels.is_empty() {
            "(none)".to_string()
        } else {
            labels.join(", ")
        };
        let total = wager
            .amount
            .saturating_mul(wager.option_indices.len() as i32);
        let dd = if wager.double_down { " (double down)" } else { "" };
        lines.push(format!(
            "{} — {}: {} per option ({} total){}",
            short_user_id(user),
            label,
            wager.amount,
            total,
            dd
        ));
    }
    lines.join("\n")
}

/// Render `!prediction -chains`: every currently held double-down chain with
/// its effective payout using the supplied (freshly read) wager exponent.
pub fn render_chains(
    chains: &HashMap<String, DoubleDownChain>,
    wager_exponent: f32,
) -> String {
    let mut held: Vec<(&String, &DoubleDownChain)> = chains
        .iter()
        .filter(|(_, c)| c.held > 0 || c.streak > 0)
        .collect();
    if held.is_empty() {
        return "No held double-down chains.".to_string();
    }
    held.sort_by(|a, b| a.0.cmp(b.0));
    let mut lines = vec!["Held double-down chains:".to_string()];
    for (user, chain) in held {
        let payout = double_down_credit(chain.held, 0, chain.streak, wager_exponent);
        lines.push(format!(
            "{} — held {}, streak {} (effective payout floor {})",
            short_user_id(user),
            chain.held,
            chain.streak,
            payout
        ));
    }
    lines.join("\n")
}

/// Clamp a requested ledger line count: default 10, zero/absent -> default,
/// capped at 50.
pub fn clamp_ledger_count(requested: Option<u32>) -> usize {
    let n = requested.unwrap_or(DEFAULT_LEDGER_TAIL);
    let n = if n == 0 { DEFAULT_LEDGER_TAIL } else { n };
    n.min(MAX_LEDGER_TAIL) as usize
}

/// Truncate a ledger line on a char boundary so it fits safely in chat.
pub fn truncate_chat_line(line: &str) -> String {
    if line.chars().count() <= MAX_LEDGER_LINE_CHARS {
        return line.to_string();
    }
    let mut out: String = line
        .chars()
        .take(MAX_LEDGER_LINE_CHARS.saturating_sub(1))
        .collect();
    out.push('…');
    out
}

/// Render the tail of the ledger JSONL lines for chat.
pub fn render_ledger_tail(lines: &[String], requested: Option<u32>) -> String {
    let non_empty: Vec<&String> = lines.iter().filter(|l| !l.trim().is_empty()).collect();
    if non_empty.is_empty() {
        return "No ledger entries found.".to_string();
    }
    let n = clamp_ledger_count(requested);
    let start = non_empty.len().saturating_sub(n);
    let tail = &non_empty[start..];
    let mut out = vec![format!("Recent ledger entries (last {}):", tail.len())];
    for line in tail {
        out.push(truncate_chat_line(line.trim()));
    }
    out.join("\n")
}
