use cockatiel_predictions::logic;
use serde_json::{json, Value};

pub(super) const CONFIG_PATH: &str = "config.json";
const DEFAULT_ENGINE_IP: &str = "127.0.0.1";
const DEFAULT_ENGINE_PORT: u16 = 9734;
const DEFAULT_MODULE_NAME: &str = "predictions";
const DEFAULT_CREATOR_ROLE: &str = "mod";
const DEFAULT_REQUIRED_ROLE: &str = "user";
const DEFAULT_ADMIN_ROLE: &str = "admin";
const DEFAULT_MAX_STREAK: u32 = 0;
const DEFAULT_CAP_DOUBLED_STAKE: bool = false;
const DEFAULT_MIN_RANK: f32 = 0.3;
const DEFAULT_CHAT_VOTING_ENABLED: bool = true;
const DEFAULT_MIN_WAGER: i32 = 100;
const DEFAULT_MAX_WAGER: i32 = 10000;
const DEFAULT_VOTING_WINDOW_SECS: u32 = 180;
const DEFAULT_AUTO_EXPIRE_SECS: u32 = 86400;
const DEFAULT_STATE_PATH: &str = "~/.cockatiel/predictions/prediction_state.json";
const DEFAULT_DOUBLE_DOWN_STATE_PATH: &str =
    "~/.cockatiel/predictions/double_down_state.json";
const DEFAULT_ADJUSTMENT_JOURNAL_PATH: &str =
    "~/.cockatiel/predictions/pending_adjustments.json";
const DEFAULT_LEDGER_PATH: &str = "~/.cockatiel/predictions/ledger.jsonl";
const DEFAULT_RECONNECT_BASE_SECS: u64 = 1;
const DEFAULT_RECONNECT_MAX_SECS: u64 = 30;

#[derive(Debug, Clone)]
pub(super) struct ModuleSettings {
    pub creator_role: String,
    pub admin_role: String,
    pub required_role: String,
    pub min_rank: f32,
    pub min_rep: Option<i32>,
    pub chat_voting_enabled: bool,
    pub min_wager: i32,
    pub max_wager: i32,
    pub voting_window_secs: u32,
    pub auto_expire_secs: u32,
    pub max_streak: u32,
    pub cap_doubled_stake: bool,
    pub state_path: String,
    pub double_down_state_path: String,
    pub adjustment_journal_path: String,
    pub ledger_path: String,
    pub reconnect_base_secs: u64,
    pub reconnect_max_secs: u64,
}

fn json_f32(v: Option<&Value>) -> Option<f32> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return s.trim().parse::<f32>().ok();
    }
    if v.is_number() {
        return v.to_string().parse::<f32>().ok();
    }
    None
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Load config.json, backfill missing keys with defaults while preserving every
/// existing value, and return the runtime settings.
pub(super) fn ensure_defaults() -> ModuleSettings {
    let root_read: Option<Value> = std::fs::read_to_string(CONFIG_PATH)
        .ok()
        .and_then(|data| serde_json::from_str(&data).ok());
    let mut root = root_read.unwrap_or_else(|| json!({}));
    if !root.is_object() {
        root = json!({});
    }

    let top_ip = non_empty_str(root.get("ip")).unwrap_or_else(|| DEFAULT_ENGINE_IP.to_string());
    let top_port = root
        .get("port")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_ENGINE_PORT as u64) as u16;

    let ms_read = root
        .get("module_specific")
        .and_then(|m| m.as_object())
        .cloned()
        .unwrap_or_default();
    let get = |key: &str| ms_read.get(key);

    let engine_ip = non_empty_str(get("engine_ip")).unwrap_or(top_ip);
    let engine_port = get("engine_port")
        .and_then(|v| v.as_u64())
        .unwrap_or(top_port as u64) as u16;
    let creator_role =
        non_empty_str(get("creator_role")).unwrap_or_else(|| DEFAULT_CREATOR_ROLE.to_string());
    let admin_role =
        non_empty_str(get("admin_role")).unwrap_or_else(|| DEFAULT_ADMIN_ROLE.to_string());
    let required_role =
        non_empty_str(get("required_role")).unwrap_or_else(|| DEFAULT_REQUIRED_ROLE.to_string());
    let min_rank = json_f32(get("min_rank"))
        .filter(|v| v.is_finite())
        .unwrap_or(DEFAULT_MIN_RANK);
    let min_rep = get("min_rep")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32);
    let chat_voting_enabled = get("chat_voting_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(DEFAULT_CHAT_VOTING_ENABLED);
    let min_wager = get("min_wager")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_MIN_WAGER);
    let max_wager = get("max_wager")
        .and_then(|v| v.as_i64())
        .map(|v| v as i32)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_MAX_WAGER)
        .max(min_wager);
    let voting_window_secs = get("voting_window_secs")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_VOTING_WINDOW_SECS);
    let auto_expire_secs = get("auto_expire_secs")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_AUTO_EXPIRE_SECS);
    let max_streak = get("max_streak")
        .and_then(|v| v.as_u64())
        .map(|v| v.min(u32::MAX as u64) as u32)
        .unwrap_or(DEFAULT_MAX_STREAK);
    let cap_doubled_stake = get("cap_doubled_stake")
        .and_then(|v| v.as_bool())
        .unwrap_or(DEFAULT_CAP_DOUBLED_STAKE);
    let state_path = non_empty_str(get("state_path"))
        .unwrap_or_else(|| DEFAULT_STATE_PATH.to_string());
    let double_down_state_path = non_empty_str(get("double_down_state_path"))
        .unwrap_or_else(|| DEFAULT_DOUBLE_DOWN_STATE_PATH.to_string());
    let adjustment_journal_path = non_empty_str(get("adjustment_journal_path"))
        .unwrap_or_else(|| DEFAULT_ADJUSTMENT_JOURNAL_PATH.to_string());
    let ledger_path = non_empty_str(get("ledger_path"))
        .unwrap_or_else(|| DEFAULT_LEDGER_PATH.to_string());
    let reconnect_base_secs = get("reconnect_base_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_RECONNECT_BASE_SECS)
        .max(1);
    let reconnect_max_secs = get("reconnect_max_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(DEFAULT_RECONNECT_MAX_SECS)
        .max(reconnect_base_secs);
    let wager_exponent = json_f32(get("wager_exponent"))
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(logic::DEFAULT_WAGER_EXPONENT);

    if let Some(obj) = root.as_object_mut() {
        obj.entry("ip".to_string())
            .or_insert_with(|| json!(engine_ip));
        obj.entry("port".to_string())
            .or_insert_with(|| json!(engine_port));
        obj.entry("module_name".to_string())
            .or_insert_with(|| json!(DEFAULT_MODULE_NAME));
        obj.entry("position".to_string()).or_insert_with(|| json!(1));
        obj.entry("priority".to_string()).or_insert_with(|| json!(100));
        let ms = obj
            .entry("module_specific".to_string())
            .or_insert_with(|| json!({}));
        if let Some(ms) = ms.as_object_mut() {
            ms.entry("engine_ip".to_string())
                .or_insert_with(|| json!(engine_ip));
            ms.entry("engine_port".to_string())
                .or_insert_with(|| json!(engine_port));
            ms.entry("creator_role".to_string())
                .or_insert_with(|| json!(creator_role));
            ms.entry("admin_role".to_string())
                .or_insert_with(|| json!(admin_role));
            ms.entry("required_role".to_string())
                .or_insert_with(|| json!(required_role));
            ms.entry("min_rank".to_string())
                .or_insert_with(|| json!(min_rank));
            ms.entry("min_rep".to_string())
                .or_insert(Value::Null);
            ms.entry("chat_voting_enabled".to_string())
                .or_insert_with(|| json!(chat_voting_enabled));
            ms.entry("min_wager".to_string())
                .or_insert_with(|| json!(min_wager));
            ms.entry("max_wager".to_string())
                .or_insert_with(|| json!(max_wager));
            ms.entry("voting_window_secs".to_string())
                .or_insert_with(|| json!(voting_window_secs));
            ms.entry("auto_expire_secs".to_string())
                .or_insert_with(|| json!(auto_expire_secs));
            ms.entry("max_streak".to_string()).or_insert(Value::Null);
            ms.entry("cap_doubled_stake".to_string())
                .or_insert_with(|| json!(cap_doubled_stake));
            ms.entry("state_path".to_string())
                .or_insert_with(|| json!(state_path));
            ms.entry("double_down_state_path".to_string())
                .or_insert_with(|| json!(double_down_state_path));
            ms.entry("adjustment_journal_path".to_string())
                .or_insert_with(|| json!(adjustment_journal_path));
            ms.entry("ledger_path".to_string())
                .or_insert_with(|| json!(ledger_path));
            ms.entry("reconnect_base_secs".to_string())
                .or_insert_with(|| json!(reconnect_base_secs));
            ms.entry("reconnect_max_secs".to_string())
                .or_insert_with(|| json!(reconnect_max_secs));
            ms.entry("wager_exponent".to_string())
                .or_insert_with(|| json!(wager_exponent));
        }
        if let Ok(data) = serde_json::to_string_pretty(&root) {
            if let Err(e) = std::fs::write(CONFIG_PATH, data) {
                tracing::warn!("[predictions] failed to write config.json defaults: {e}");
            }
        }
    }

    ModuleSettings {
        creator_role,
        admin_role,
        required_role,
        min_rank,
        min_rep,
        chat_voting_enabled,
        min_wager,
        max_wager,
        voting_window_secs,
        auto_expire_secs,
        max_streak,
        cap_doubled_stake,
        state_path,
        double_down_state_path,
        adjustment_journal_path,
        ledger_path,
        reconnect_base_secs,
        reconnect_max_secs,
    }
}
