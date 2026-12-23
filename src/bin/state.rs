use cockatiel_predictions::logic::{self, DoubleDownChain, PendingAdjustment, Prediction};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use tracing::warn;

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}/{rest}");
        }
    } else if path == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return home;
        }
    }
    path.to_string()
}

fn atomic_write(path: &str, data: &str, label: &str) {
    let expanded = expand_tilde(path);
    let target = PathBuf::from(&expanded);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let tmp = PathBuf::from(format!("{expanded}.tmp"));
    if let Err(e) = std::fs::write(&tmp, data) {
        warn!("[predictions] failed to write {label} temp file: {e}");
        return;
    }
    if let Err(e) = std::fs::rename(&tmp, &target) {
        // Windows cannot rename over an existing file; replace it.
        let _ = std::fs::remove_file(&target);
        if let Err(e2) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            warn!("[predictions] failed to persist {label} ({e} / {e2})");
        }
    }
}

/// Persist the active open prediction atomically, or remove the file on close.
pub(super) fn save_prediction_state(path: &str, pred: Option<&Prediction>) {
    match pred {
        Some(pred) => {
            let data = serde_json::to_string_pretty(&logic::prediction_to_json(pred)).unwrap();
            atomic_write(path, &data, "prediction state");
        }
        None => {
            let expanded = expand_tilde(path);
            if let Err(e) = std::fs::remove_file(expanded) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    warn!("[predictions] failed to remove prediction state: {e}");
                }
            }
        }
    }
}

pub(super) fn load_prediction_state(path: &str) -> Option<Prediction> {
    let expanded = expand_tilde(path);
    let data = std::fs::read_to_string(expanded).ok()?;
    let v: serde_json::Value = serde_json::from_str(&data).ok()?;
    logic::prediction_from_json(&v)
}

pub(super) fn save_double_down_state(
    path: &str,
    chains: &HashMap<String, DoubleDownChain>,
) {
    let data = serde_json::to_string_pretty(&logic::chains_to_json(chains)).unwrap();
    atomic_write(path, &data, "double-down state");
}

pub(super) fn load_double_down_state(path: &str) -> HashMap<String, DoubleDownChain> {
    let expanded = expand_tilde(path);
    let Ok(data) = std::fs::read_to_string(expanded) else {
        return HashMap::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&data) else {
        return HashMap::new();
    };
    logic::chains_from_json(&v)
}

pub(super) fn save_adjustments(path: &str, entries: &[PendingAdjustment]) {
    let data = serde_json::to_string_pretty(&logic::pending_adjustments_to_json(entries)).unwrap();
    atomic_write(path, &data, "adjustment journal");
}

pub(super) fn load_adjustments(path: &str) -> Vec<PendingAdjustment> {
    let expanded = expand_tilde(path);
    let Ok(data) = std::fs::read_to_string(expanded) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&data) else {
        warn!("[predictions] malformed adjustment journal ignored");
        return Vec::new();
    };
    logic::pending_adjustments_from_json(&v)
}

/// Best-effort append-one-JSON-line to the audit ledger. Failure is logged and
/// never interrupts gameplay.
pub(super) fn append_ledger(path: &str, entry: &serde_json::Value) {
    let expanded = expand_tilde(path);
    let target = PathBuf::from(&expanded);
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                warn!("[predictions] failed to create ledger directory: {e}");
                return;
            }
        }
    }
    let line = logic::ledger_line(entry);
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&target)
    {
        Ok(mut file) => {
            if let Err(e) = writeln!(file, "{line}") {
                warn!("[predictions] failed to append ledger record: {e}");
            }
        }
        Err(e) => warn!("[predictions] failed to open ledger for append: {e}"),
    }
}

/// Read every line of the append-only audit ledger (empty if missing/unreadable).
pub(super) fn read_ledger_lines(path: &str) -> Vec<String> {
    let expanded = expand_tilde(path);
    let Ok(data) = std::fs::read_to_string(expanded) else {
        return Vec::new();
    };
    data.lines().map(String::from).collect()
}
