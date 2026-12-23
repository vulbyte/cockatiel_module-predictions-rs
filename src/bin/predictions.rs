//! predictions — engine module binary for unified chat predictions.
//!
//! Registers `!prediction` and `!pred`, owns one open prediction in memory
//! (persisted across restarts), applies parimutuel payouts/refunds through
//! `userdb_adjust_score`, drives double-down chains, auto-expires predictions
//! on a 1s tick, and publishes generic `EventUpdate`/`EventSync` events for the
//! browser event window. All pure logic lives in the library crate.

mod config;
mod handlers;
mod journal;
mod state;
mod wire;

use cockatiel_client::{
    proto::container_for_module::Payload as ModulePayload,
    proto::*,
    CockatielClient,
};
use cockatiel_predictions::logic::{self, CreateDefaults, PredictionCommand};
use futures_util::StreamExt;
use prost::Message;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::tungstenite::protocol::Message as WsMessage;
use tracing::{info, warn};
use tracing_subscriber::FmtSubscriber;

use wire::{EngineIdentity, WsWriteHalf};

struct PendingScoreLookup {
    pending: logic::PendingWager,
    chat: ChatMessage,
}

async fn main_impl() -> Result<(), Box<dyn std::error::Error>> {
    let subscriber = FmtSubscriber::builder()
        .with_max_level(tracing::Level::INFO)
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();

    let settings = config::ensure_defaults();
    let client = CockatielClient::connect(config::CONFIG_PATH).await?;
    let (write, read) = client.stream.split();
    let write_shared: Arc<AsyncMutex<WsWriteHalf>> = Arc::new(AsyncMutex::new(write));
    info!(
        "predictions module connected as '{}'",
        client.config.module_name
    );
    let identity: Arc<AsyncMutex<EngineIdentity>> = Arc::new(AsyncMutex::new(EngineIdentity {
        auth: client.auth_token.clone(),
        instance: client.instance_uuid7.clone(),
        module: client.config.module_name.clone(),
    }));

    let settings_for_task = settings.clone();
    let write_for_task = Arc::clone(&write_shared);
    let identity_for_task = Arc::clone(&identity);

    tokio::spawn(async move {
        let mut read = read;
        let mut active: Option<logic::Prediction> =
            state::load_prediction_state(&settings_for_task.state_path);
        let mut chains = state::load_double_down_state(&settings_for_task.double_down_state_path);
        let mut journal = journal::AdjustmentJournal::load(
            &settings_for_task.adjustment_journal_path,
            &settings_for_task.ledger_path,
        );
        let mut pending_score: Option<PendingScoreLookup> = None;
        if let Some(pred) = &active {
            info!(
                "[predictions] restored open prediction '{}' ({} option(s))",
                pred.prompt,
                pred.options.len()
            );
            if pred.is_expired(state::now_ms()) {
                info!(
                    "[predictions] restored prediction '{}' is already expired — will refund on connect",
                    pred.prompt
                );
            }
        }

        'sessions: loop {
            // Fresh session (initial connect + every reconnect): register both
            // command aliases — the engine forgets commands on disconnect.
            wire::register_commands(&write_for_task, &identity_for_task).await;
            // Replay any unsettled adjustments from the durable journal on
            // startup/reconnect.
            journal
                .replay_all(&write_for_task, &identity_for_task, state::now_ms())
                .await;
            // An already-expired restored prediction closes/refunds immediately
            // once we have a live engine connection to send adjustments.
            handlers::expire_if_due(
                &write_for_task,
                &identity_for_task,
                &settings_for_task,
                &mut active,
                &mut journal,
            )
            .await;
            let sync_events = active
                .as_ref()
                .filter(|pred| pred.is_open())
                .map(|pred| vec![wire::event_update_for(pred)])
                .unwrap_or_default();
            wire::broadcast_event_sync(
                &write_for_task,
                &identity_for_task,
                sync_events,
            )
            .await;

            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut last_keepalive = tokio::time::Instant::now();

            loop {
                tokio::select! {
                    maybe_msg = read.next() => {
                        let Some(msg) = maybe_msg else { break };
                        let data = match msg {
                            Ok(WsMessage::Binary(d)) => d,
                            Ok(WsMessage::Close(_)) => {
                                info!("Engine closed connection");
                                break;
                            }
                            Ok(_) => continue,
                            Err(e) => {
                                warn!("Engine WebSocket error: {}", e);
                                break;
                            }
                        };
                        let Ok(container) = ContainerForModule::decode(data.as_ref()) else {
                            continue;
                        };
                        let id = identity_for_task.lock().await.clone();
                        match container.payload {
                            Some(ModulePayload::AuthVerify(_)) => {
                                let reply = ContainerForEngine {
                                    version: 3,
                                    auth_token: id.auth.clone(),
                                    module_name: id.module.clone(),
                                    module_instance_uuid7: id.instance.clone(),
                                    payload: Some(cockatiel_client::proto::container_for_engine::Payload::AuthVerify(AuthVerify {
                                        cur_auth: id.auth.clone(),
                                    })),
                                };
                                wire::send_container(&write_for_task, reply).await;
                            }
                            Some(ModulePayload::DatabaseQueryResult(res)) => {
                                if res.query_id == "prediction_get_score" {
                                    if let Some(PendingScoreLookup { pending, chat }) =
                                        pending_score.take()
                                    {
                                        match logic::pending_wager_score(
                                            &pending,
                                            res.success,
                                            &res.result_blob,
                                            &res.error,
                                        ) {
                                            Ok(score) => {
                                                handlers::finish_pending_wager(
                                                    &write_for_task,
                                                    &identity_for_task,
                                                    &settings_for_task,
                                                    &chat,
                                                    &pending,
                                                    score.score,
                                                    &mut active,
                                                    &chains,
                                                    &mut journal,
                                                )
                                                .await;
                                            }
                                            Err(err) => {
                                                let prefix = pending.action.rejection_prefix();
                                                let reply = format!(
                                                    "{prefix}: could not verify your score ({err}). Please try again."
                                                );
                                                wire::send_to_chat(
                                                    &write_for_task,
                                                    &identity_for_task,
                                                    &chat,
                                                    &reply,
                                                )
                                                .await;
                                                warn!(
                                                    "[predictions] score lookup failed for '{}': {}",
                                                    pending.uuid7, err
                                                );
                                            }
                                        }
                                    } else {
                                        warn!("[predictions] prediction_get_score result without a pending action");
                                    }
                                } else if journal.handle_query_result(
                                    &res.query_id,
                                    res.success,
                                    &res.error,
                                    state::now_ms(),
                                ) {
                                    // Handled by the durable adjustment journal.
                                } else if res.query_id == "userdb_adjust_score" && !res.success {
                                    warn!(
                                        "[predictions] userdb_adjust_score failed: {}",
                                        res.error
                                    );
                                }
                            }
                            Some(ModulePayload::MessagePreProcess(pre)) => {
                                let MessagePreProcess {
                                    message_uuid7: uuid,
                                    raw_message,
                                    audio,
                                    audio_type,
                                } = pre;
                                // Receipt ping: confirm delivery immediately so
                                // the engine doesn't resend.
                                if !uuid.is_empty() {
                                    let receipt = ContainerForEngine {
                                        version: 3,
                                        auth_token: id.auth.clone(),
                                        module_name: id.module.clone(),
                                        module_instance_uuid7: id.instance.clone(),
                                        payload: Some(cockatiel_client::proto::container_for_engine::Payload::MessageAck(MessageAck {
                                            message_uuid7: uuid.clone(),
                                        })),
                                    };
                                    wire::send_container(&write_for_task, receipt).await;
                                }
                                if let Some(chat) = &raw_message {
                                    if let Some(cmd) = &chat.command {
                                        if cmd.command_name == "prediction"
                                            || cmd.command_name == "pred"
                                            || cmd.command_name == "vote"
                                        {
                                            let flags: Vec<(String, String)> = cmd
                                                .command_flags
                                                .iter()
                                                .map(|f| (f.flag_name.clone(), f.value.clone()))
                                                .collect();
                                            let defaults = CreateDefaults {
                                                min_wager: settings_for_task.min_wager,
                                                max_wager: settings_for_task.max_wager,
                                                vote_secs: settings_for_task.voting_window_secs,
                                                expire_secs: settings_for_task.auto_expire_secs,
                                            };
                                            let shorthand = active
                                                .as_ref()
                                                .filter(|pred| pred.is_open())
                                                .and_then(|pred| {
                                                    logic::parse_label_vote_shorthand(
                                                        &cmd.raw_args,
                                                        &flags,
                                                        &pred.options,
                                                    )
                                                });
                                            let parsed = shorthand.unwrap_or_else(|| {
                                                logic::parse_prediction_command(
                                                    &cmd.raw_args,
                                                    &cmd.command_name,
                                                    &flags,
                                                    &defaults,
                                                )
                                            });
                                            match parsed {
                                                PredictionCommand::Create(spec) => {
                                                    handlers::handle_create(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        spec,
                                                        &mut active,
                                                        &mut journal,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::InvalidCreate(warning) => {
                                                    wire::send_system_message(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        chat,
                                                        &warning,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Vote {
                                                    option_indices,
                                                    amount,
                                                    double_down,
                                                } => {
                                                    if pending_score.is_some() {
                                                        wire::send_to_chat(
                                                            &write_for_task,
                                                            &identity_for_task,
                                                            chat,
                                                            "Vote rejected: a score check is already in progress — try again in a moment.",
                                                        )
                                                        .await;
                                                    } else if let Some(pending) =
                                                        handlers::begin_vote(
                                                            &write_for_task,
                                                            &identity_for_task,
                                                            &settings_for_task,
                                                            chat,
                                                            option_indices,
                                                            amount,
                                                            double_down,
                                                            &active,
                                                            &chains,
                                                        )
                                                        .await
                                                    {
                                                        pending_score = Some(PendingScoreLookup {
                                                            pending,
                                                            chat: chat.clone(),
                                                        });
                                                    }
                                                }
                                                PredictionCommand::VoteByLabel {
                                                    text,
                                                    amount,
                                                    double_down,
                                                } => {
                                                    if pending_score.is_some() {
                                                        wire::send_to_chat(
                                                            &write_for_task,
                                                            &identity_for_task,
                                                            chat,
                                                            "Vote rejected: a score check is already in progress — try again in a moment.",
                                                        )
                                                        .await;
                                                    } else if let Some(pending) =
                                                        handlers::begin_vote_by_label(
                                                            &write_for_task,
                                                            &identity_for_task,
                                                            &settings_for_task,
                                                            chat,
                                                            &text,
                                                            amount,
                                                            double_down,
                                                            &active,
                                                            &chains,
                                                        )
                                                        .await
                                                    {
                                                        pending_score = Some(PendingScoreLookup {
                                                            pending,
                                                            chat: chat.clone(),
                                                        });
                                                    }
                                                }
                                                PredictionCommand::DoubleDown => {
                                                    if pending_score.is_some() {
                                                        wire::send_to_chat(
                                                            &write_for_task,
                                                            &identity_for_task,
                                                            chat,
                                                            "Double down rejected: a score check is already in progress — try again in a moment.",
                                                        )
                                                        .await;
                                                    } else if let Some(pending) =
                                                        handlers::begin_double_down(
                                                            &write_for_task,
                                                            &identity_for_task,
                                                            &settings_for_task,
                                                            chat,
                                                            &active,
                                                            &chains,
                                                        )
                                                        .await
                                                    {
                                                        pending_score = Some(PendingScoreLookup {
                                                            pending,
                                                            chat: chat.clone(),
                                                        });
                                                    }
                                                }
                                                PredictionCommand::End { winner } => {
                                                    handlers::handle_close(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        winner,
                                                        &mut active,
                                                        &mut chains,
                                                        &mut journal,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Cancel => {
                                                    handlers::handle_cancel(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        &mut active,
                                                        &mut journal,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Delete => {
                                                    handlers::handle_delete(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        &mut active,
                                                        &mut journal,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Status => {
                                                    handlers::handle_status(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        chat,
                                                        &active,
                                                        &chains,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Help => {
                                                    handlers::handle_help(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        chat,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Chain => {
                                                    handlers::handle_chain(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        chat,
                                                        &chains,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::ForceExpire => {
                                                    handlers::handle_force_expire(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        &mut active,
                                                        &mut journal,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Wagers => {
                                                    handlers::handle_wagers(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        &active,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Chains => {
                                                    handlers::handle_chains(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        &chains,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::Ledger { count } => {
                                                    handlers::handle_ledger(
                                                        &write_for_task,
                                                        &identity_for_task,
                                                        &settings_for_task,
                                                        chat,
                                                        count,
                                                    )
                                                    .await;
                                                }
                                                PredictionCommand::None => {}
                                            }
                                        }
                                    }
                                }
                                // ALWAYS ack the pre-process stage: echo the raw
                                // ChatMessage back with the same message_uuid7.
                                let ack = ContainerForEngine {
                                    version: 3,
                                    auth_token: id.auth.clone(),
                                    module_name: id.module.clone(),
                                    module_instance_uuid7: id.instance.clone(),
                                    payload: Some(cockatiel_client::proto::container_for_engine::Payload::MessagePreProcess(MessagePreProcess {
                                        message_uuid7: uuid,
                                        raw_message,
                                        audio,
                                        audio_type,
                                    })),
                                };
                                wire::send_container(&write_for_task, ack).await;
                            }
                            Some(ModulePayload::MessageInProcess(process)) => {
                                if !process.message_uuid7.is_empty() {
                                    let receipt = ContainerForEngine {
                                        version: 3,
                                        auth_token: id.auth.clone(),
                                        module_name: id.module.clone(),
                                        module_instance_uuid7: id.instance.clone(),
                                        payload: Some(cockatiel_client::proto::container_for_engine::Payload::MessageAck(MessageAck {
                                            message_uuid7: process.message_uuid7.clone(),
                                        })),
                                    };
                                    wire::send_container(&write_for_task, receipt).await;
                                }
                                let ack = ContainerForEngine {
                                    version: 3,
                                    auth_token: id.auth.clone(),
                                    module_name: id.module.clone(),
                                    module_instance_uuid7: id.instance.clone(),
                                    payload: Some(cockatiel_client::proto::container_for_engine::Payload::MessageInProcess(MessageInProcess {
                                        message_uuid7: process.message_uuid7,
                                        raw_message: process.raw_message,
                                        processed_message: process.processed_message,
                                        abandon_message: process.abandon_message,
                                        audio: process.audio,
                                        audio_type: process.audio_type,
                                    })),
                                };
                                wire::send_container(&write_for_task, ack).await;
                            }
                            Some(ModulePayload::Shutdown(_)) => {
                                info!("Engine requested shutdown — exiting");
                                std::process::exit(0);
                            }
                            _ => {}
                        }
                    }
                    _ = ticker.tick() => {
                        handlers::expire_if_due(
                            &write_for_task,
                            &identity_for_task,
                            &settings_for_task,
                            &mut active,
                            &mut journal,
                        )
                        .await;
                        journal
                            .retry_due(
                                &write_for_task,
                                &identity_for_task,
                                state::now_ms(),
                            )
                            .await;
                        if last_keepalive.elapsed() >= Duration::from_secs(30) {
                            if let Some(pred) = active.as_ref().filter(|pred| pred.is_open()) {
                                wire::broadcast_prediction_event(
                                    &write_for_task,
                                    &identity_for_task,
                                    pred,
                                )
                                .await;
                            }
                            last_keepalive = tokio::time::Instant::now();
                        }
                    }
                }
            }

            // A score lookup from the dropped session can no longer complete.
            pending_score = None;
            info!("Engine disconnected — reconnecting...");
            let mut backoff = settings_for_task.reconnect_base_secs;
            loop {
                tokio::time::sleep(Duration::from_secs(backoff)).await;
                match CockatielClient::connect(config::CONFIG_PATH).await {
                    Ok(conn) => {
                        info!("Reconnected to engine");
                        let (w, r) = conn.stream.split();
                        *write_for_task.lock().await = w;
                        *identity_for_task.lock().await = EngineIdentity {
                            auth: conn.auth_token,
                            instance: conn.instance_uuid7,
                            module: conn.config.module_name,
                        };
                        read = r;
                        continue 'sessions;
                    }
                    Err(e) => {
                        warn!(
                            "Engine reconnect failed: {} — retrying in {}s",
                            e, backoff
                        );
                        backoff = (backoff * 2).min(settings_for_task.reconnect_max_secs);
                    }
                }
            }
        }
    });

    loop {
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    main_impl().await
}
