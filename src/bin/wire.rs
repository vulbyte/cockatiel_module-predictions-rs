use cockatiel_client::{
    proto::container_for_engine::Payload as EnginePayload,
    proto::*,
};
use cockatiel_predictions::logic::{
    self, Prediction, RenderState, RenderedEvent, UserInfo,
};
use futures_util::SinkExt;
use prost::Message;
use std::sync::Arc;
use tokio::sync::Mutex as AsyncMutex;
use tokio_tungstenite::tungstenite::protocol::Message as WsMessage;
use tracing::info;

pub(super) type WsWriteHalf = futures_util::stream::SplitSink<
    tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    WsMessage,
>;

#[derive(Clone)]
pub(super) struct EngineIdentity {
    pub auth: String,
    pub instance: String,
    pub module: String,
}

pub(super) async fn send_container(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    container: ContainerForEngine,
) {
    let mut buf = Vec::new();
    if container.encode(&mut buf).is_ok() {
        let mut w = write_shared.lock().await;
        let _ = w.send(WsMessage::Binary(buf)).await;
    }
}

pub(super) async fn send_query(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    query_id: &str,
    sql: String,
) {
    let id = identity.lock().await.clone();
    let query = ContainerForEngine {
        version: 3,
        auth_token: id.auth,
        module_name: id.module,
        module_instance_uuid7: id.instance,
        payload: Some(EnginePayload::DatabaseQuery(DatabaseQuery {
            query_id: query_id.to_string(),
            sql,
            params: vec![],
        })),
    };
    send_container(write_shared, query).await;
}

fn rendered_to_event(r: &RenderedEvent) -> EventUpdate {
    let state = match r.state {
        RenderState::Active => EventState::Active,
        RenderState::Resolved => EventState::Resolved,
        RenderState::Closed => EventState::Closed,
    };
    EventUpdate {
        event_id: r.event_id.clone(),
        source: String::new(),
        source_instance_uuid7: String::new(),
        revision: r.revision,
        state: state as i32,
        priority: r.priority,
        title: r.title.clone(),
        markdown: r.markdown.clone(),
        blocks_json: r.blocks_json.clone(),
        schema_version: 1,
        removed: r.removed,
    }
}

pub(super) fn event_update_for(pred: &Prediction) -> EventUpdate {
    rendered_to_event(&logic::render_prediction_event(pred, pred.revision))
}

pub(super) async fn broadcast_event_update(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    update: &EventUpdate,
) {
    let id = identity.lock().await.clone();
    let container = ContainerForEngine {
        version: 3,
        auth_token: id.auth,
        module_name: id.module,
        module_instance_uuid7: id.instance,
        payload: Some(EnginePayload::EventUpdate(update.clone())),
    };
    send_container(write_shared, container).await;
}

pub(super) async fn broadcast_prediction_event(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    pred: &Prediction,
) {
    broadcast_event_update(write_shared, identity, &event_update_for(pred)).await;
}

pub(super) async fn broadcast_removed_event(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    event_id: &str,
    revision: u32,
) {
    let rendered = logic::render_removed_event(event_id, revision);
    broadcast_event_update(write_shared, identity, &rendered_to_event(&rendered)).await;
}

pub(super) async fn broadcast_event_sync(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    events: Vec<EventUpdate>,
) {
    let id = identity.lock().await.clone();
    let container = ContainerForEngine {
        version: 3,
        auth_token: id.auth,
        module_name: id.module,
        module_instance_uuid7: id.instance,
        payload: Some(EnginePayload::EventSync(EventSync { events })),
    };
    send_container(write_shared, container).await;
}

/// Send a message to the chat via SendToPlatforms (module authority 0 lets
/// this act on behalf of the chat actor).
pub(super) async fn send_to_chat(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    chat: &ChatMessage,
    msg: &str,
) {
    let actor_handle = chat
        .user_data
        .as_ref()
        .map(|u| u.username.clone())
        .unwrap_or_default();
    let id = identity.lock().await.clone();
    let send = SendToPlatforms {
        msg: msg.to_string(),
        level: 0,
        module_uuid7: id.instance.clone(),
        pid: String::new(),
        platform: chat.platform.clone(),
        actor_platform: chat.platform.clone(),
        actor_handle,
        actor_uuid7: chat.user_uuid7.clone(),
        channel_id: chat.channel_id.clone(),
        ..Default::default()
    };
    let container = ContainerForEngine {
        version: 3,
        auth_token: id.auth,
        module_name: id.module,
        module_instance_uuid7: id.instance,
        payload: Some(EnginePayload::SendToPlatforms(send)),
    };
    send_container(write_shared, container).await;
}

fn system_chat_message(chat: &ChatMessage, text: &str) -> ChatMessage {
    ChatMessage {
        platform: chat.platform.clone(),
        raw_data: Vec::new(),
        raw_message: text.to_string(),
        user_uuid7: String::new(),
        command: None,
        channel_id: chat.channel_id.clone(),
        user_data: Some(UserData {
            username: "System".to_string(),
            ..Default::default()
        }),
    }
}

/// Broadcast a system line to the platform and through the engine pipeline so
/// web-chat/term-chat displays show it too.
pub(super) async fn send_system_message(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
    chat: &ChatMessage,
    text: &str,
) {
    send_to_chat(write_shared, identity, chat, text).await;
    let id = identity.lock().await.clone();
    let container = ContainerForEngine {
        version: 3,
        auth_token: id.auth,
        module_name: id.module,
        module_instance_uuid7: id.instance,
        payload: Some(EnginePayload::MessagePreProcess(MessagePreProcess {
            message_uuid7: String::new(),
            raw_message: Some(system_chat_message(chat, text)),
            audio: Vec::new(),
            audio_type: String::new(),
        })),
    };
    send_container(write_shared, container).await;
}

/// The chat actor's platform role (projected from UserData).
pub(super) fn user_info(chat: &ChatMessage) -> Option<UserInfo> {
    chat.user_data.as_ref().map(|u| UserInfo {
        is_sponsor: u.is_sponsor,
        is_moderator: u.is_moderator,
        is_admin: u.is_admin,
        is_owner: u.is_owner,
    })
}

pub(super) fn role_ok(chat: &ChatMessage, creator_role: &str) -> bool {
    logic::role_gate(user_info(chat).as_ref(), creator_role)
}

/// Best-effort username for logs.
pub(super) fn handle(chat: &ChatMessage) -> &str {
    chat.user_data
        .as_ref()
        .map(|u| u.username.as_str())
        .unwrap_or("<unknown>")
}

pub(super) struct VoteStats {
    pub rank: f32,
    pub merits: i32,
    pub demerits: i32,
}

/// Read rank/merits/demerits from UserData styling CSS. Missing values default
/// to 0 (rep = merits - demerits = 0). Score is NOT read here: wagers use the
/// authoritative `prediction_get_score` query.
pub(super) fn vote_stats(chat: &ChatMessage) -> VoteStats {
    let css = chat
        .user_data
        .as_ref()
        .and_then(|u| u.styling.as_ref())
        .map(|s| &s.css_properties);
    let f32_prop = |key: &str| css.and_then(|c| logic::parse_css_f32(c, key));
    let i32_prop = |key: &str| css.and_then(|c| logic::parse_css_i32(c, key));
    VoteStats {
        rank: f32_prop("rank_value").unwrap_or(0.0),
        merits: i32_prop("merits").unwrap_or(0),
        demerits: i32_prop("demerits").unwrap_or(0),
    }
}

fn flag(name: &str, description: &str) -> Flag {
    Flag {
        flag_name: name.to_string(),
        flag_description: description.to_string(),
        limiting_type: 0,
        min_val: 0.0,
        max_val: 0.0,
        options: vec![],
        value: String::new(),
    }
}

fn prediction_flags() -> Vec<Flag> {
    let mut flags = vec![
        flag("c", "create: explicit create flag (use when the prompt starts with yes/no or a reserved word)"),
        flag("create", "create: alias of -c"),
        flag("p", "create: prediction prompt (-p <text>, multi-word recovered)"),
        flag("prompt", "create: alias of -p <text>"),
        flag("1", "option 1 label on create / vote for option 1"),
        flag("2", "option 2 label on create / vote for option 2"),
        flag("3", "option 3 label on create / vote for option 3"),
        flag("4", "option 4 label on create / vote for option 4"),
        flag("5", "option 5 label on create / vote for option 5"),
        flag("6", "option 6 label on create / vote for option 6"),
        flag("min", "create: minimum wager per option (-min <n>)"),
        flag("minimum", "create: alias of -min <n>"),
        flag("max", "create: maximum wager per option (-max <n>)"),
        flag("maximum", "create: alias of -max <n>"),
        flag("t", "create: voting window in seconds (-t <secs>)"),
        flag("expire", "create: auto-expire in seconds from creation (-expire <secs>)"),
        flag("f", "create: fixed-wager prediction (optional -a <n>, default min)"),
        flag("a", "amount per option on vote, or fixed stake with -f on create"),
        flag("m", "create: allow multiple selections per voter"),
        flag("h", "create: hide live counts while open"),
        flag("dd", "double down: on a vote (-dd) or standalone (!prediction -dd)"),
        flag("end", "close prediction with explicit winner (label or 1-based index)"),
        flag("close", "alias of -end"),
        flag("e", "alias of -end (e.g. -e -1)"),
        flag("cancel", "cancel prediction and refund all wagers"),
        flag("delete", "delete prediction, refund all wagers, remove its event"),
        flag("status", "show the active prediction, your wager and double-down chain"),
        flag("chain", "show your held double-down chain"),
        flag("help", "show prediction command help"),
        flag("force-expire", "admin: refund all wagers and close with no winner"),
        flag("void", "admin: alias of -force-expire"),
        flag("wagers", "admin: list active prediction wagers"),
        flag("chains", "admin: list held double-down chains"),
        flag("ledger", "admin: show the last n ledger entries (-ledger [n], default 10, max 50)"),
    ];
    flags.shrink_to_fit();
    flags
}

fn vote_flags() -> Vec<Flag> {
    vec![
        flag("a", "amount stake per option on vote"),
        flag("dd", "double down: double the per-option stake on this vote"),
    ]
}

/// Register `!prediction`, `!pred` (same unified command) and `!vote` (label
/// vote shorthand) with the engine. Called on every fresh session — the engine
/// forgets commands on disconnect.
pub(super) async fn register_commands(
    write_shared: &Arc<AsyncMutex<WsWriteHalf>>,
    identity: &Arc<AsyncMutex<EngineIdentity>>,
) {
    let id = identity.lock().await.clone();
    let description = "unified chat prediction — create (!prediction <prompt>, -c), wager (-1 -a <n>), double down (-dd), close (-end <winner>), cancel/delete, status/chain/help, admin force-expire/wagers/chains/ledger";
    let commands = vec![
        Command {
            command_name: "prediction".to_string(),
            command_flag: String::new(),
            command_description: description.to_string(),
            command_flags: prediction_flags(),
            raw_args: String::new(),
        },
        Command {
            command_name: "pred".to_string(),
            command_flag: String::new(),
            command_description: description.to_string(),
            command_flags: prediction_flags(),
            raw_args: String::new(),
        },
        Command {
            command_name: "vote".to_string(),
            command_flag: String::new(),
            command_description: "vote on the active prediction by option label/name or number (!vote <option> [-a <n>] [-dd]; yes/no/1..6/typo-tolerant label match)".to_string(),
            command_flags: vote_flags(),
            raw_args: String::new(),
        },
    ];
    let container = ContainerForEngine {
        version: 3,
        auth_token: id.auth,
        module_name: id.module,
        module_instance_uuid7: id.instance,
        payload: Some(EnginePayload::Commands(Commands {
            commands,
            alert_on_unknown_command: true,
        })),
    };
    send_container(write_shared, container).await;
    info!("registered !prediction, !pred and !vote commands");
}
