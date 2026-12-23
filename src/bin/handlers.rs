use super::config::ModuleSettings;
use super::journal::{AdjustmentJournal, AdjustmentRequest};
use super::state::{
    now_ms, read_ledger_lines, save_double_down_state, save_prediction_state,
};
use super::wire::{
    broadcast_prediction_event, broadcast_removed_event, handle, role_ok, send_query,
    send_system_message, send_to_chat, user_info, vote_stats, EngineIdentity, WsWriteHalf,
};
use cockatiel_client::proto::ChatMessage;
use cockatiel_predictions::logic::{
    self, CreateSpec, DoubleDownChain, PendingWager, PendingWagerAction, Prediction,
    PredictionStatus, Refund, WagerVoteError,
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;
use tracing::{info, warn};

type Write = Arc<AsyncMutex<WsWriteHalf>>;
type Identity = Arc<AsyncMutex<EngineIdentity>>;

/// Send a wager/double-down confirmation to the acting user.
// TODO(dm-notifications): per-user DM delivery is intentionally not implemented
// yet. Wagers persist the voter's platform + display handle at vote time so a
// future implementation can DM them directly; today notifications remain
// summary-only on-platform chat messages.
async fn notify_wager_user(
    write: &Write,
    identity: &Identity,
    chat: &ChatMessage,
    msg: &str,
) {
    send_system_message(write, identity, chat, msg).await;
}

fn chat_voting_rejection(enabled: bool) -> Option<&'static str> {
    if enabled {
        None
    } else {
        Some("chat voting is disabled.")
    }
}

fn refund_requests(
    prediction_id: &str,
    refunds: &[Refund],
    reason: &str,
) -> Vec<AdjustmentRequest> {
    refunds
        .iter()
        .map(|r| AdjustmentRequest::new(prediction_id, &r.user, r.amount, reason))
        .collect()
}

fn payout_requests(
    prediction_id: &str,
    payouts: &[logic::Payout],
    reason: &str,
) -> Vec<AdjustmentRequest> {
    payouts
        .iter()
        .map(|p| AdjustmentRequest::new(prediction_id, &p.user, p.amount, reason))
        .collect()
}

async fn send_score_lookup(write: &Write, identity: &Identity, uuid: &str) {
    let sql = serde_json::json!({ "uuid7": uuid }).to_string();
    send_query(write, identity, "prediction_get_score", sql).await;
}

pub(super) async fn handle_create(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    mut spec: CreateSpec,
    active: &mut Option<Prediction>,
    journal: &mut AdjustmentJournal,
) {
    if !role_ok(chat, &settings.creator_role) {
        info!(
            "[predictions] '{}' denied create (creator_role '{}')",
            handle(chat),
            settings.creator_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to create predictions.",
        )
        .await;
        return;
    }

    let now = now_ms();
    // Supersede an open prediction: refund every wager in full (doubled stakes
    // included), broadcast its closed/removed events and clear state. Chains
    // are untouched (treated as cancel).
    if let Some(mut old) = active.take() {
        let refunds = old.cancel();
        let requests = refund_requests(&old.id, &refunds, "prediction refund");
        journal
            .enqueue_batch(write, identity, requests, now)
            .await;
        journal.record_ledger(logic::ledger_prediction_ended(
            &old.id,
            "superseded",
            &refunds,
            now,
        ));
        save_prediction_state(&settings.state_path, None);
        broadcast_prediction_event(write, identity, &old).await;
        broadcast_removed_event(
            write,
            identity,
            &old.id,
            old.revision.saturating_add(1),
        )
        .await;
        info!(
            "[predictions] superseded open prediction '{}' — refunded {} wager(s)",
            old.prompt,
            refunds.len()
        );
    }

    let prompt_was_empty = spec.prompt.trim().is_empty();
    if prompt_was_empty {
        spec.prompt = "Prediction".to_string();
    }
    let mut pred = Prediction::from_spec(
        logic::new_uuid7(),
        &spec,
        chat.platform.clone(),
        chat.channel_id.clone(),
        chat.user_uuid7.clone(),
        now,
    );
    pred.max_streak = settings.max_streak;
    pred.cap_doubled_stake = settings.cap_doubled_stake;
    *active = Some(pred);
    let pred = active.as_ref().expect("just set");
    save_prediction_state(&settings.state_path, Some(pred));
    journal.record_ledger(logic::ledger_prediction_created(pred, now));
    broadcast_prediction_event(write, identity, pred).await;

    let mut msg = format!(
        "Prediction started: {} — options: {}.",
        pred.prompt,
        pred.options.join(" / ")
    );
    if pred.fixed_wager {
        msg.push_str(&format!(" Fixed wager: {} per option.", pred.fixed_amount));
    } else {
        msg.push_str(&format!(
            " Wagers: {}–{} per option.",
            pred.min_wager, pred.max_wager
        ));
    }
    msg.push_str(&format!(
        " Voting window: {}s. Expires in {}s.",
        pred.vote_secs, pred.expire_secs
    ));
    if pred.multi {
        msg.push_str(" Multiple choices allowed (same stake per option).");
    }
    if pred.hide_counts {
        msg.push_str(" Counts hidden while open.");
    }
    msg.push_str(" Double down available with -dd.");
    if prompt_was_empty {
        warn!("[predictions] empty prompt defaulted to 'Prediction'");
        msg.push_str(" (No prompt given — defaulted title.)");
    }
    send_system_message(write, identity, chat, &msg).await;
    info!(
        "[predictions] '{}' created prediction '{}' with {} option(s) (min {} max {} fixed {} multi {} hidden {})",
        handle(chat),
        pred.prompt,
        pred.options.len(),
        pred.min_wager,
        pred.max_wager,
        pred.fixed_wager,
        pred.multi,
        pred.hide_counts
    );
}

/// Validate the cheap pre-conditions for a vote, then request the actor's
/// authoritative score. The actual wager is applied in
/// [`finish_pending_wager`] once `prediction_get_score` returns.
#[allow(clippy::too_many_arguments)]
pub(super) async fn begin_vote(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    option_indices: Vec<usize>,
    amount: Option<i32>,
    double_down: bool,
    active: &Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
) -> Option<PendingWager> {
    if let Some(reply) = chat_voting_rejection(settings.chat_voting_enabled) {
        send_to_chat(write, identity, chat, reply).await;
        info!(
            "[predictions] '{}' vote rejected: chat voting disabled",
            handle(chat)
        );
        return None;
    }
    let Some(pred) = active.as_ref() else {
        info!(
            "[predictions] '{}' voted but no prediction is open",
            handle(chat)
        );
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: no prediction is open.",
        )
        .await;
        return None;
    };
    if pred.status != PredictionStatus::Open {
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: this prediction is closed.",
        )
        .await;
        return None;
    }
    if pred.voting_closed(now_ms()) {
        send_to_chat(
            write,
            identity,
            chat,
            "Voting has closed for this prediction.",
        )
        .await;
        info!(
            "[predictions] '{}' vote rejected: voting window closed",
            handle(chat)
        );
        return None;
    }
    let uuid = chat.user_uuid7.clone();
    if uuid.is_empty() {
        info!(
            "[predictions] '{}' vote rejected: no user_uuid7",
            handle(chat)
        );
        return None;
    }
    let chain_streak = chains.get(&uuid).map(|c| c.streak).unwrap_or(0);
    if double_down && pred.max_streak > 0 && chain_streak >= pred.max_streak {
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: double-down streak cap reached — vote without -dd to cash out your chain.",
        )
        .await;
        info!(
            "[predictions] '{}' vote rejected: double-down streak cap reached ({} >= {})",
            handle(chat),
            chain_streak,
            pred.max_streak
        );
        return None;
    }
    let stats = vote_stats(chat);
    if let Err(err) = logic::vote_gate(
        user_info(chat).as_ref(),
        stats.rank,
        stats.merits,
        stats.demerits,
        &settings.required_role,
        settings.min_rank,
        settings.min_rep,
    ) {
        send_to_chat(
            write,
            identity,
            chat,
            &format!("Vote rejected: {}.", err.message()),
        )
        .await;
        info!(
            "[predictions] '{}' vote rejected by gate: {:?}",
            handle(chat),
            err
        );
        return None;
    }
    let pending = PendingWager::vote(
        pred.id.clone(),
        uuid.clone(),
        option_indices,
        amount,
        double_down,
    );
    send_score_lookup(write, identity, &uuid).await;
    info!(
        "[predictions] '{}' vote score lookup requested for '{}'",
        handle(chat),
        pred.prompt
    );
    Some(pending)
}

/// Resolve a `!vote <text>` / `!pred <text>` label vote against the active
/// prediction's options and funnel it into the same authoritative vote flow.
#[allow(clippy::too_many_arguments)]
pub(super) async fn begin_vote_by_label(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    text: &str,
    amount: Option<i32>,
    double_down: bool,
    active: &Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
) -> Option<PendingWager> {
    if let Some(reply) = chat_voting_rejection(settings.chat_voting_enabled) {
        send_to_chat(write, identity, chat, reply).await;
        info!(
            "[predictions] '{}' vote rejected: chat voting disabled",
            handle(chat)
        );
        return None;
    }
    let Some(pred) = active.as_ref() else {
        info!(
            "[predictions] '{}' voted by label but no prediction is open",
            handle(chat)
        );
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: no prediction is open.",
        )
        .await;
        return None;
    };
    if pred.status != PredictionStatus::Open {
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: this prediction is closed.",
        )
        .await;
        return None;
    }
    if pred.voting_closed(now_ms()) {
        send_to_chat(
            write,
            identity,
            chat,
            "Voting has closed for this prediction.",
        )
        .await;
        info!(
            "[predictions] '{}' vote rejected: voting window closed",
            handle(chat)
        );
        return None;
    }
    let Some(index) = logic::best_option_match(&pred.options, text) else {
        let options = pred
            .options
            .iter()
            .enumerate()
            .map(|(i, label)| format!("{}. {}", i + 1, label))
            .collect::<Vec<_>>()
            .join(", ");
        let trimmed = text.trim();
        let reply = if trimmed.is_empty() {
            format!("Vote rejected: specify an option — options: {options}.")
        } else {
            format!(
                "Vote rejected: no option matches \"{trimmed}\" — options: {options}."
            )
        };
        send_to_chat(write, identity, chat, &reply).await;
        info!(
            "[predictions] '{}' label vote did not match an option: '{}'",
            handle(chat),
            trimmed
        );
        return None;
    };
    begin_vote(
        write,
        identity,
        settings,
        chat,
        vec![index],
        amount,
        double_down,
        active,
        chains,
    )
    .await
}

/// Validate the cheap pre-conditions for a standalone double-down, then request
/// the actor's authoritative score.
#[allow(clippy::too_many_arguments)]
pub(super) async fn begin_double_down(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    active: &Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
) -> Option<PendingWager> {
    if let Some(reply) = chat_voting_rejection(settings.chat_voting_enabled) {
        send_to_chat(write, identity, chat, reply).await;
        info!(
            "[predictions] '{}' double down rejected: chat voting disabled",
            handle(chat)
        );
        return None;
    }
    let Some(pred) = active.as_ref() else {
        info!(
            "[predictions] '{}' double down but no prediction is open",
            handle(chat)
        );
        send_to_chat(
            write,
            identity,
            chat,
            "Double down rejected: no prediction is open.",
        )
        .await;
        return None;
    };
    if pred.status != PredictionStatus::Open {
        send_to_chat(
            write,
            identity,
            chat,
            "Double down rejected: this prediction is closed.",
        )
        .await;
        return None;
    }
    if pred.voting_closed(now_ms()) {
        send_to_chat(
            write,
            identity,
            chat,
            "Voting has closed for this prediction.",
        )
        .await;
        info!(
            "[predictions] '{}' double down rejected: voting window closed",
            handle(chat)
        );
        return None;
    }
    let uuid = chat.user_uuid7.clone();
    if uuid.is_empty() {
        info!(
            "[predictions] '{}' double down rejected: no user_uuid7",
            handle(chat)
        );
        return None;
    }
    let chain_streak = chains.get(&uuid).map(|c| c.streak).unwrap_or(0);
    if pred.max_streak > 0 && chain_streak >= pred.max_streak {
        send_to_chat(
            write,
            identity,
            chat,
            "Double down rejected: double-down streak cap reached — vote without -dd to cash out your chain.",
        )
        .await;
        info!(
            "[predictions] '{}' double down rejected: streak cap reached ({} >= {})",
            handle(chat),
            chain_streak,
            pred.max_streak
        );
        return None;
    }
    let stats = vote_stats(chat);
    if let Err(err) = logic::vote_gate(
        user_info(chat).as_ref(),
        stats.rank,
        stats.merits,
        stats.demerits,
        &settings.required_role,
        settings.min_rank,
        settings.min_rep,
    ) {
        send_to_chat(
            write,
            identity,
            chat,
            &format!("Double down rejected: {}.", err.message()),
        )
        .await;
        info!(
            "[predictions] '{}' double down rejected by gate: {:?}",
            handle(chat),
            err
        );
        return None;
    }
    let pending = PendingWager::double_down(pred.id.clone(), uuid.clone());
    send_score_lookup(write, identity, &uuid).await;
    info!(
        "[predictions] '{}' double down score lookup requested for '{}'",
        handle(chat),
        pred.prompt
    );
    Some(pending)
}

/// Apply a pending vote/double-down with the authoritative score returned by
/// `prediction_get_score`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn finish_pending_wager(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    pending: &PendingWager,
    score: i32,
    active: &mut Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
    journal: &mut AdjustmentJournal,
) {
    match &pending.action {
        PendingWagerAction::Vote {
            option_indices,
            amount,
            double_down,
        } => {
            finish_vote(
                write,
                identity,
                settings,
                chat,
                pending,
                option_indices,
                *amount,
                *double_down,
                score,
                active,
                chains,
                journal,
            )
            .await;
        }
        PendingWagerAction::DoubleDown => {
            finish_double_down(
                write, identity, settings, chat, pending, score, active, chains, journal,
            )
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn finish_vote(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    pending: &PendingWager,
    option_indices: &[usize],
    amount: Option<i32>,
    double_down: bool,
    score: i32,
    active: &mut Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
    journal: &mut AdjustmentJournal,
) {
    let now = now_ms();
    let uuid = pending.uuid7.clone();
    let Some(pred) = active.as_mut() else {
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: no prediction is open.",
        )
        .await;
        return;
    };
    if pred.id != pending.prediction_id || pred.status != PredictionStatus::Open {
        send_to_chat(
            write,
            identity,
            chat,
            "Vote rejected: this prediction is closed.",
        )
        .await;
        return;
    }
    if pred.voting_closed(now) {
        send_to_chat(
            write,
            identity,
            chat,
            "Voting has closed for this prediction.",
        )
        .await;
        return;
    }
    let option_count = pred.options.len();
    let min_wager = pred.min_wager;
    let max_wager = pred.max_wager;
    let chain_streak = chains.get(&uuid).map(|c| c.streak).unwrap_or(0);
    match pred.cast_wager_vote_with_double_down(
        &uuid,
        option_indices,
        amount,
        double_down,
        now,
        score,
        chain_streak,
    ) {
        Ok(result) => {
            let voter_handle = chat
                .user_data
                .as_ref()
                .map(|u| u.username.clone())
                .unwrap_or_default();
            pred.set_wager_contact(&uuid, &chat.platform, &voter_handle);
            let stake = pred.wagers.get(&uuid).map(|w| w.amount).unwrap_or(0);
            let total = stake.saturating_mul(result.selected.len() as i32);
            let prediction_id = pred.id.clone();
            let prediction_prompt = pred.prompt.clone();
            journal
                .enqueue_batch(
                    write,
                    identity,
                    vec![AdjustmentRequest::new(
                        &prediction_id,
                        &uuid,
                        -total,
                        "prediction wager",
                    )],
                    now,
                )
                .await;
            journal.record_ledger(logic::ledger_wager_vote(
                &prediction_id,
                &uuid,
                &result.selected,
                stake,
                total,
                double_down,
                now,
            ));
            broadcast_prediction_event(write, identity, pred).await;
            save_prediction_state(&settings.state_path, Some(pred));
            let msg = logic::wager_vote_confirmation(pred, &result, stake, double_down);
            notify_wager_user(write, identity, chat, &msg).await;
            info!(
                "[predictions] '{}' wager on '{}' — {:?} (staked {} per option, {} total{})",
                handle(chat),
                prediction_prompt,
                result.selected,
                stake,
                total,
                if double_down { ", double down" } else { "" }
            );
        }
        Err(err) => {
            let msg = if matches!(err, WagerVoteError::Expired) {
                "Voting has closed for this prediction.".to_string()
            } else {
                format!(
                    "Vote rejected: {}.",
                    err.message(option_count, min_wager, max_wager)
                )
            };
            send_to_chat(write, identity, chat, &msg).await;
            info!(
                "[predictions] '{}' wager rejected on '{}': {:?}",
                handle(chat),
                pred.prompt,
                err
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn finish_double_down(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    pending: &PendingWager,
    score: i32,
    active: &mut Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
    journal: &mut AdjustmentJournal,
) {
    let now = now_ms();
    let uuid = pending.uuid7.clone();
    let Some(pred) = active.as_mut() else {
        send_to_chat(
            write,
            identity,
            chat,
            "Double down rejected: no prediction is open.",
        )
        .await;
        return;
    };
    if pred.id != pending.prediction_id || pred.status != PredictionStatus::Open {
        send_to_chat(
            write,
            identity,
            chat,
            "Double down rejected: this prediction is closed.",
        )
        .await;
        return;
    }
    if pred.voting_closed(now) {
        send_to_chat(
            write,
            identity,
            chat,
            "Voting has closed for this prediction.",
        )
        .await;
        return;
    }
    let option_count = pred.options.len();
    let min_wager = pred.min_wager;
    let max_wager = pred.max_wager;
    let chain_streak = chains.get(&uuid).map(|c| c.streak).unwrap_or(0);
    match pred.double_down_wager(&uuid, now, score, chain_streak) {
        Ok(extra) => {
            let wager = pred.wagers.get(&uuid).cloned();
            let prediction_id = pred.id.clone();
            let prediction_prompt = pred.prompt.clone();
            let option_count = wager
                .as_ref()
                .map(|w| w.option_indices.len())
                .unwrap_or(0);
            let old_amount = if option_count > 0 {
                extra / option_count as i32
            } else {
                0
            };
            let new_amount = wager.as_ref().map(|w| w.amount).unwrap_or(0);
            journal
                .enqueue_batch(
                    write,
                    identity,
                    vec![AdjustmentRequest::new(
                        &prediction_id,
                        &uuid,
                        -extra,
                        "prediction wager",
                    )],
                    now,
                )
                .await;
            journal.record_ledger(logic::ledger_double_down(
                &prediction_id,
                &uuid,
                old_amount,
                new_amount,
                extra,
                option_count,
                now,
            ));
            broadcast_prediction_event(write, identity, pred).await;
            save_prediction_state(&settings.state_path, Some(pred));
            if let Some(wager) = wager {
                let msg = logic::double_down_confirmation(pred, &wager, extra);
                notify_wager_user(write, identity, chat, &msg).await;
                info!(
                    "[predictions] '{}' doubled down on '{}' — {:?} (now {} per option, extra {} debited)",
                    handle(chat),
                    prediction_prompt,
                    wager.option_indices,
                    wager.amount,
                    extra
                );
            }
        }
        Err(err) => {
            let msg = if matches!(err, WagerVoteError::Expired) {
                "Voting has closed for this prediction.".to_string()
            } else {
                format!(
                    "Double down rejected: {}.",
                    err.message(option_count, min_wager, max_wager)
                )
            };
            send_to_chat(write, identity, chat, &msg).await;
            info!(
                "[predictions] '{}' double down rejected on '{}': {:?}",
                handle(chat),
                pred.prompt,
                err
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_close(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    winner_token: Option<String>,
    active: &mut Option<Prediction>,
    chains: &mut HashMap<String, DoubleDownChain>,
    journal: &mut AdjustmentJournal,
) {
    if !role_ok(chat, &settings.creator_role) {
        info!(
            "[predictions] '{}' denied close (creator_role '{}')",
            handle(chat),
            settings.creator_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to close predictions.",
        )
        .await;
        return;
    }
    if active.as_ref().is_none() {
        info!(
            "[predictions] '{}' tried to close a prediction but none is open",
            handle(chat)
        );
        send_system_message(write, identity, chat, "No prediction is open.").await;
        return;
    }
    let token = winner_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(token) = token else {
        send_system_message(
            write,
            identity,
            chat,
            "Prediction requires a winner — use !prediction -end <option> or cancel with !prediction -cancel.",
        )
        .await;
        info!(
            "[predictions] '{}' close rejected: no winner specified",
            handle(chat)
        );
        return;
    };
    let winner_idx = active
        .as_ref()
        .and_then(|pred| logic::resolve_winner(pred, token));
    let Some(winner_idx) = winner_idx else {
        send_system_message(
            write,
            identity,
            chat,
            &format!(
                "Unknown winner '{}' — use an option label or 1-based index; prediction remains open.",
                token
            ),
        )
        .await;
        info!(
            "[predictions] '{}' close rejected: unknown winner '{}'",
            handle(chat),
            token
        );
        return;
    };
    let Some(mut pred) = active.take() else {
        return;
    };
    let wager_exponent = logic::read_wager_exponent(super::config::CONFIG_PATH);
    let settlement = pred.resolve_with_chains(winner_idx, chains, wager_exponent);
    let now = now_ms();
    // Enqueue and persist all credit adjustments BEFORE saving/clearing chain
    // and prediction state so a crash cannot drop credits.
    let mut requests = payout_requests(&pred.id, &settlement.payouts, "prediction payout");
    requests.extend(refund_requests(
        &pred.id,
        &settlement.refunds,
        "prediction refund",
    ));
    journal
        .enqueue_batch(write, identity, requests, now)
        .await;
    journal.record_ledger(logic::ledger_prediction_closed(&pred, &settlement, now));
    if settlement.winning_total > 0 {
        save_double_down_state(&settings.double_down_state_path, chains);
    }
    save_prediction_state(&settings.state_path, None);
    broadcast_prediction_event(write, identity, &pred).await;

    let label = pred.options.get(winner_idx).cloned().unwrap_or_default();
    let msg = if settlement.winning_total == 0 {
        format!(
            "Prediction '{}' closed — no wagers on {}; refunded {} wager(s).",
            pred.prompt,
            label,
            settlement.refunds.len()
        )
    } else {
        let chain_notes = [
            (settlement.chains_created, "held"),
            (settlement.chains_paid, "paid"),
            (settlement.chains_forfeited, "forfeited"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} double-down chain(s) {what}"))
        .collect::<Vec<_>>();
        format!(
            "Prediction '{}' closed — winner: {} ({} of {} pot) — {} payout(s).{}",
            pred.prompt,
            label,
            settlement.winning_total,
            settlement.pot,
            settlement.payouts.len(),
            if chain_notes.is_empty() {
                String::new()
            } else {
                format!(" Double down: {}.", chain_notes.join(", "))
            }
        )
    };
    send_system_message(write, identity, chat, &msg).await;
    info!(
        "[predictions] '{}' closed prediction '{}' — winner {} (pot {}, payouts {}, refunds {}, dd chains created/paid/forfeited {}/{}/{})",
        handle(chat),
        pred.prompt,
        winner_idx,
        settlement.pot,
        settlement.payouts.len(),
        settlement.refunds.len(),
        settlement.chains_created,
        settlement.chains_paid,
        settlement.chains_forfeited
    );
}

pub(super) async fn handle_cancel(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    active: &mut Option<Prediction>,
    journal: &mut AdjustmentJournal,
) {
    if !role_ok(chat, &settings.creator_role) {
        info!(
            "[predictions] '{}' denied cancel (creator_role '{}')",
            handle(chat),
            settings.creator_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to cancel predictions.",
        )
        .await;
        return;
    }
    let Some(mut pred) = active.take() else {
        info!(
            "[predictions] '{}' tried to cancel a prediction but none is open",
            handle(chat)
        );
        send_system_message(write, identity, chat, "No prediction is open.").await;
        return;
    };
    let now = now_ms();
    let refunds = pred.cancel();
    let requests = refund_requests(&pred.id, &refunds, "prediction refund");
    journal
        .enqueue_batch(write, identity, requests, now)
        .await;
    journal.record_ledger(logic::ledger_prediction_ended(
        &pred.id,
        "cancelled",
        &refunds,
        now,
    ));
    save_prediction_state(&settings.state_path, None);
    broadcast_prediction_event(write, identity, &pred).await;
    send_system_message(
        write,
        identity,
        chat,
        "Prediction cancelled — all wagers refunded.",
    )
    .await;
    info!(
        "[predictions] '{}' cancelled prediction '{}' — {} wager(s) refunded",
        handle(chat),
        pred.prompt,
        refunds.len()
    );
}

pub(super) async fn handle_delete(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    active: &mut Option<Prediction>,
    journal: &mut AdjustmentJournal,
) {
    if !role_ok(chat, &settings.creator_role) {
        info!(
            "[predictions] '{}' denied delete (creator_role '{}')",
            handle(chat),
            settings.creator_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to delete predictions.",
        )
        .await;
        return;
    }
    let Some(mut pred) = active.take() else {
        info!(
            "[predictions] '{}' tried to delete a prediction but none is open",
            handle(chat)
        );
        send_system_message(write, identity, chat, "No prediction is open.").await;
        return;
    };
    let now = now_ms();
    let refunds = pred.cancel();
    let requests = refund_requests(&pred.id, &refunds, "prediction refund");
    journal
        .enqueue_batch(write, identity, requests, now)
        .await;
    journal.record_ledger(logic::ledger_prediction_ended(
        &pred.id,
        "deleted",
        &refunds,
        now,
    ));
    save_prediction_state(&settings.state_path, None);
    // Removal only: never broadcast a results-bearing closed event on delete.
    broadcast_removed_event(
        write,
        identity,
        &pred.id,
        pred.revision.saturating_add(1),
    )
    .await;
    let prompt = if pred.prompt.trim().is_empty() {
        "Prediction"
    } else {
        pred.prompt.as_str()
    };
    send_system_message(
        write,
        identity,
        chat,
        &format!("Prediction '{prompt}' deleted."),
    )
    .await;
    info!(
        "[predictions] '{}' deleted prediction '{}' — {} wager(s) refunded",
        handle(chat),
        pred.prompt,
        refunds.len()
    );
}

/// Background expiry check. When the active prediction is past its auto-expire
/// deadline, refund every wager in full, close with no winner, clear state,
/// broadcast the closed event, notify the origin chat and leave chains alone.
/// Returns true when a prediction was expired.
pub(super) async fn expire_if_due(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    active: &mut Option<Prediction>,
    journal: &mut AdjustmentJournal,
) -> bool {
    let due = active
        .as_ref()
        .is_some_and(|pred| pred.is_open() && pred.is_expired(now_ms()));
    if !due {
        return false;
    }
    let Some(mut pred) = active.take() else {
        return false;
    };
    let now = now_ms();
    let refunds = pred.expire();
    let requests = refund_requests(&pred.id, &refunds, "prediction refund");
    journal
        .enqueue_batch(write, identity, requests, now)
        .await;
    journal.record_ledger(logic::ledger_prediction_ended(
        &pred.id,
        "expired",
        &refunds,
        now,
    ));
    save_prediction_state(&settings.state_path, None);
    broadcast_prediction_event(write, identity, &pred).await;
    if !pred.origin_platform.is_empty() || !pred.origin_channel.is_empty() {
        let origin = ChatMessage {
            platform: pred.origin_platform.clone(),
            raw_data: Vec::new(),
            raw_message: String::new(),
            user_uuid7: pred.origin_user.clone(),
            command: None,
            channel_id: pred.origin_channel.clone(),
            user_data: None,
        };
        send_system_message(
            write,
            identity,
            &origin,
            "Prediction expired — all wagers refunded.",
        )
        .await;
    }
    info!(
        "[predictions] prediction '{}' auto-expired — {} wager(s) refunded",
        pred.prompt,
        refunds.len()
    );
    true
}

pub(super) async fn handle_force_expire(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    active: &mut Option<Prediction>,
    journal: &mut AdjustmentJournal,
) {
    if !role_ok(chat, &settings.admin_role) {
        info!(
            "[predictions] '{}' denied force-expire (admin_role '{}')",
            handle(chat),
            settings.admin_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to force-expire predictions.",
        )
        .await;
        return;
    }
    let Some(mut pred) = active.take() else {
        info!(
            "[predictions] '{}' tried to force-expire a prediction but none is open",
            handle(chat)
        );
        send_system_message(write, identity, chat, "No prediction is open.").await;
        return;
    };
    let now = now_ms();
    let refunds = pred.expire();
    let requests = refund_requests(&pred.id, &refunds, "prediction refund");
    journal
        .enqueue_batch(write, identity, requests, now)
        .await;
    journal.record_ledger(logic::ledger_prediction_ended(
        &pred.id,
        "force_expired",
        &refunds,
        now,
    ));
    save_prediction_state(&settings.state_path, None);
    broadcast_prediction_event(write, identity, &pred).await;
    send_system_message(
        write,
        identity,
        chat,
        "Prediction force-expired — all wagers refunded.",
    )
    .await;
    info!(
        "[predictions] '{}' force-expired prediction '{}' — {} wager(s) refunded",
        handle(chat),
        pred.prompt,
        refunds.len()
    );
}

pub(super) async fn handle_wagers(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    active: &Option<Prediction>,
) {
    if !role_ok(chat, &settings.admin_role) {
        info!(
            "[predictions] '{}' denied wagers listing (admin_role '{}')",
            handle(chat),
            settings.admin_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to view prediction wagers.",
        )
        .await;
        return;
    }
    let msg = logic::render_wagers(active.as_ref());
    send_system_message(write, identity, chat, &msg).await;
}

pub(super) async fn handle_chains(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    chains: &HashMap<String, DoubleDownChain>,
) {
    if !role_ok(chat, &settings.admin_role) {
        info!(
            "[predictions] '{}' denied chains listing (admin_role '{}')",
            handle(chat),
            settings.admin_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to view double-down chains.",
        )
        .await;
        return;
    }
    let wager_exponent = logic::read_wager_exponent(super::config::CONFIG_PATH);
    let msg = logic::render_chains(chains, wager_exponent);
    send_system_message(write, identity, chat, &msg).await;
}

pub(super) async fn handle_ledger(
    write: &Write,
    identity: &Identity,
    settings: &ModuleSettings,
    chat: &ChatMessage,
    count: Option<u32>,
) {
    if !role_ok(chat, &settings.admin_role) {
        info!(
            "[predictions] '{}' denied ledger listing (admin_role '{}')",
            handle(chat),
            settings.admin_role
        );
        send_system_message(
            write,
            identity,
            chat,
            "You do not have permission to view the prediction ledger.",
        )
        .await;
        return;
    }
    let lines = read_ledger_lines(&settings.ledger_path);
    let msg = logic::render_ledger_tail(&lines, count);
    send_system_message(write, identity, chat, &msg).await;
}

pub(super) async fn handle_help(
    write: &Write,
    identity: &Identity,
    chat: &ChatMessage,
) {
    send_system_message(write, identity, chat, &logic::render_help()).await;
}

pub(super) async fn handle_status(
    write: &Write,
    identity: &Identity,
    chat: &ChatMessage,
    active: &Option<Prediction>,
    chains: &HashMap<String, DoubleDownChain>,
) {
    let chain = chains.get(&chat.user_uuid7);
    let msg = logic::render_status(active.as_ref(), &chat.user_uuid7, chain, now_ms());
    send_system_message(write, identity, chat, &msg).await;
}

pub(super) async fn handle_chain(
    write: &Write,
    identity: &Identity,
    chat: &ChatMessage,
    chains: &HashMap<String, DoubleDownChain>,
) {
    let chain = chains.get(&chat.user_uuid7);
    let wager_exponent = logic::read_wager_exponent(super::config::CONFIG_PATH);
    let msg = logic::render_chain(chain, wager_exponent);
    send_system_message(write, identity, chat, &msg).await;
}
