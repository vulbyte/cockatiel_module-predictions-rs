//! `!prediction` / `!pred` command parsing and create validation.

use super::{
    DEFAULT_AUTO_EXPIRE_SECS, DEFAULT_MAX_WAGER, DEFAULT_MIN_WAGER, DEFAULT_VOTING_WINDOW_SECS,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreateDefaults {
    pub min_wager: i32,
    pub max_wager: i32,
    pub vote_secs: u32,
    pub expire_secs: u32,
}

impl Default for CreateDefaults {
    fn default() -> Self {
        Self {
            min_wager: DEFAULT_MIN_WAGER,
            max_wager: DEFAULT_MAX_WAGER,
            vote_secs: DEFAULT_VOTING_WINDOW_SECS,
            expire_secs: DEFAULT_AUTO_EXPIRE_SECS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateSpec {
    pub prompt: String,
    pub options: Vec<String>,
    pub hide_counts: bool,
    pub multi: bool,
    pub min_wager: i32,
    pub max_wager: i32,
    pub fixed_wager: bool,
    pub fixed_amount: i32,
    pub vote_secs: u32,
    pub expire_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PredictionCommand {
    Create(CreateSpec),
    /// A create-like invocation with invalid flags/values; the brain sends the
    /// warning to chat and does not start a prediction.
    InvalidCreate(String),
    Vote {
        option_indices: Vec<usize>,
        amount: Option<i32>,
        double_down: bool,
    },
    /// Vote on an option by label/text (`!vote <option>`, or `!pred <option>`
    /// shorthand while a prediction is open). Resolved against the active
    /// prediction's options by the handler.
    VoteByLabel {
        text: String,
        amount: Option<i32>,
        double_down: bool,
    },
    DoubleDown,
    End {
        winner: Option<String>,
    },
    Cancel,
    Delete,
    Status,
    Help,
    Chain,
    ForceExpire,
    Wagers,
    Chains,
    Ledger {
        count: Option<u32>,
    },
    None,
}

fn strip_dash(name: &str) -> &str {
    name.trim_start_matches('-')
}

fn flag_present(flags: &[(String, String)], name: &str) -> bool {
    flags
        .iter()
        .any(|(n, _)| strip_dash(n) == name)
}

fn flag_present_any(flags: &[(String, String)], names: &[&str]) -> bool {
    flags
        .iter()
        .any(|(n, _)| names.contains(&strip_dash(n)))
}

fn flag_value_alias<'a>(flags: &'a [(String, String)], names: &[&str]) -> Option<&'a str> {
    flags
        .iter()
        .find(|(n, _)| names.contains(&strip_dash(n)))
        .map(|(_, v)| v.as_str())
}

/// Split a raw token `-name` / `-name:value` into its flag name and optional
/// inline colon value. Non-flags and a bare `-` yield None.
fn split_flag_token(t: &str) -> Option<(&str, Option<&str>)> {
    let body = t.strip_prefix('-')?;
    if body.is_empty() {
        return None;
    }
    match body.split_once(':') {
        Some((name, val)) if !name.is_empty() => Some((name, Some(val))),
        _ => Some((body, None)),
    }
}

fn is_option_name(name: &str) -> bool {
    matches!(name, "1" | "2" | "3" | "4" | "5" | "6")
}

fn is_signed_int(s: &str) -> bool {
    let digits = s.strip_prefix('-').unwrap_or(s);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Whether a flag token consumes the following token as its value (mirrors
/// the engine parser's `-name value` behaviour).
fn flag_consumes_next(name: &str, next: Option<&str>) -> bool {
    let Some(next) = next else { return false };
    if next.starts_with('-') {
        return false;
    }
    match name {
        "h" | "m" | "w" | "f" | "dd" | "cancel" | "delete" | "c" | "create" => false,
        "e" | "end" | "close" | "status" | "help" | "chain" => false,
        "force-expire" | "void" | "wagers" | "chains" | "ledger" => false,
        "p" | "prompt" | "min" | "minimum" | "max" | "maximum" | "t" | "expire" | "a" => true,
        _ => is_option_name(name),
    }
}

fn raw_flag_value(tokens: &[&str], name: &str) -> Option<String> {
    for (i, t) in tokens.iter().enumerate() {
        if let Some((n, inline)) = split_flag_token(t) {
            if n == name {
                if let Some(v) = inline {
                    return Some(v.to_string());
                }
                if let Some(next) = tokens.get(i + 1) {
                    if !next.starts_with('-') {
                        return Some((*next).to_string());
                    }
                }
                return Some("true".to_string());
            }
        }
    }
    None
}

fn lookup_value(
    flags: &[(String, String)],
    tokens: &[&str],
    names: &[&str],
) -> Option<String> {
    if let Some(v) = flag_value_alias(flags, names) {
        return Some(v.to_string());
    }
    for name in names {
        if let Some(v) = raw_flag_value(tokens, strip_dash(name)) {
            return Some(v);
        }
    }
    None
}

/// Collect `-p`/`-prompt` text: inline value plus following non-flag words,
/// dropping later flags and their values.
fn collect_prompt_words(tokens: &[&str], prompt_idx: usize, inline: Option<&str>) -> String {
    let mut words: Vec<String> = Vec::new();
    if let Some(v) = inline {
        if !v.trim().is_empty() {
            words.push(v.trim().to_string());
        }
    }
    let mut i = prompt_idx + 1;
    while i < tokens.len() {
        let t = tokens[i];
        if let Some((name, val)) = split_flag_token(t) {
            if val.is_some() {
                i += 1;
                continue;
            }
            if flag_consumes_next(name, tokens.get(i + 1).copied()) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        words.push(t.to_string());
        i += 1;
    }
    words.join(" ").trim().to_string()
}

fn collect_positional_words(tokens: &[&str]) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i];
        if let Some((name, val)) = split_flag_token(t) {
            if val.is_some() {
                i += 1;
                continue;
            }
            if flag_consumes_next(name, tokens.get(i + 1).copied()) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        words.push(t.to_string());
        i += 1;
    }
    words
}

fn collect_positional_prompt(tokens: &[&str]) -> String {
    collect_positional_words(tokens)
        .join(" ")
        .trim()
        .to_string()
}

// ── fuzzy option matching ──────────────────────────────────────────────────

fn normalize_option_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            prev_space = false;
        } else if !prev_space && !out.is_empty() {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn yes_no_canonical(s: &str) -> Option<&'static str> {
    match s {
        "yes" | "y" | "true" | "yeah" | "yea" | "yep" | "yup" => Some("yes"),
        "no" | "n" | "false" | "nope" | "nah" => Some("no"),
        _ => None,
    }
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        cur[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            cur[j + 1] = (prev[j + 1] + 1)
                .min(cur[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

fn similarity(a: &str, b: &str) -> f32 {
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    let dist = levenshtein(a, b);
    1.0 - dist as f32 / max_len as f32
}

fn option_match_score(label_norm: &str, label_tokens: &[&str], query_norm: &str, query_tokens: &[&str]) -> Option<i32> {
    if label_norm == query_norm {
        return Some(1000);
    }
    if let Some(canon) = yes_no_canonical(query_norm) {
        if label_norm == canon {
            return Some(950);
        }
    }
    if let Some(canon) = yes_no_canonical(label_norm) {
        if query_norm == canon {
            return Some(950);
        }
    }
    let q_len = query_norm.chars().count();
    let l_len = label_norm.chars().count();
    if q_len == 0 || l_len == 0 {
        return None;
    }
    let mut best: Option<i32> = None;
    let mut bump = |score: i32| {
        best = Some(best.map_or(score, |b| b.max(score)));
    };
    if q_len >= 2 && (label_norm.starts_with(query_norm) || query_norm.starts_with(label_norm)) {
        let ratio = q_len.min(l_len) as f32 / q_len.max(l_len) as f32;
        bump(700 + (ratio * 100.0) as i32);
    }
    if q_len >= 3 && label_norm.contains(query_norm) {
        let ratio = q_len as f32 / l_len as f32;
        bump(600 + (ratio * 100.0) as i32);
    }
    if !query_tokens.is_empty() && !label_tokens.is_empty() {
        let shared = query_tokens
            .iter()
            .filter(|qt| label_tokens.iter().any(|lt| lt == *qt))
            .count();
        if shared > 0 {
            if shared == query_tokens.len() {
                bump(780);
            } else {
                let denom = query_tokens.len().max(label_tokens.len());
                bump(500 + (200 * shared / denom) as i32);
            }
        }
    }
    if q_len >= 3 {
        let whole = similarity(query_norm, label_norm);
        if whole >= 0.75 {
            bump(400 + (whole * 300.0) as i32);
        }
    }
    for qt in query_tokens {
        if qt.chars().count() < 3 {
            continue;
        }
        for lt in label_tokens {
            if lt.chars().count() < 3 {
                continue;
            }
            let sim = similarity(qt, lt);
            if sim >= 0.75 {
                bump(400 + (sim * 300.0) as i32);
            }
        }
    }
    best
}

/// Pick the option that best matches `query` (case/punctuation-insensitive).
///
/// Ordering: exact label match, numeric `1..6` (1-based, within range), then
/// yes/no synonyms, prefix/substring, token overlap and edit-distance
/// similarity. Scores below the threshold don't match; ties keep the lowest
/// option index.
pub fn best_option_match(options: &[String], query: &str) -> Option<usize> {
    const MIN_SCORE: i32 = 500;
    let query_norm = normalize_option_text(query);
    if query_norm.is_empty() || options.is_empty() {
        return None;
    }
    let normalized: Vec<String> = options.iter().map(|o| normalize_option_text(o)).collect();
    if let Some(idx) = normalized.iter().position(|l| l == &query_norm) {
        return Some(idx);
    }
    let trimmed = query.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(n) = trimmed.parse::<usize>() {
            if (1..=6).contains(&n) {
                return (n <= options.len()).then_some(n - 1);
            }
        }
        return None;
    }
    let query_tokens: Vec<&str> = query_norm.split(' ').filter(|s| !s.is_empty()).collect();
    let mut best: Option<(usize, i32)> = None;
    for (i, label_norm) in normalized.iter().enumerate() {
        let label_tokens: Vec<&str> = label_norm.split(' ').filter(|s| !s.is_empty()).collect();
        let Some(score) =
            option_match_score(label_norm, &label_tokens, &query_norm, &query_tokens)
        else {
            continue;
        };
        if score < MIN_SCORE {
            continue;
        }
        if best.is_none_or(|(_, best_score)| score > best_score) {
            best = Some((i, score));
        }
    }
    best.map(|(i, _)| i)
}

fn strip_prompt_quotes(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '\u{201c}' | '\u{201d}' | '\u{2018}' | '\u{2019}'
            )
        })
        .trim()
        .to_string()
}

fn find_prompt_flag<'a>(tokens: &'a [&'a str]) -> Option<(usize, Option<&'a str>)> {
    for (i, t) in tokens.iter().enumerate() {
        if let Some((name, inline)) = split_flag_token(t) {
            if name == "p" || name == "prompt" {
                return Some((i, inline));
            }
        }
    }
    None
}

fn extract_option_labels(tokens: &[&str], flags: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if let Some((name, inline)) = split_flag_token(tokens[i]) {
            if is_option_name(name) {
                if let Some(v) = inline {
                    let v = v.trim();
                    if !v.is_empty() {
                        out.push(v.to_string());
                    }
                } else if let Some(next) = tokens.get(i + 1) {
                    if !next.starts_with('-') {
                        let v = next.trim();
                        if !v.is_empty() {
                            out.push(v.to_string());
                        }
                        i += 1;
                    }
                }
                i += 1;
                continue;
            }
        }
        i += 1;
    }
    if out.is_empty() {
        for n in 1..=6 {
            let key = n.to_string();
            if let Some(v) = flag_value_alias(flags, &[&key]) {
                let v = v.trim();
                if !v.is_empty() && !v.eq_ignore_ascii_case("true") {
                    out.push(v.to_string());
                }
            }
        }
    }
    out
}

fn parse_i32_positive(v: &str, message: &str) -> Result<i32, String> {
    let v = v.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("true") {
        return Err(message.to_string());
    }
    let n = v.parse::<i32>().map_err(|_| message.to_string())?;
    if n <= 0 {
        return Err(message.to_string());
    }
    Ok(n)
}

fn parse_u32_positive(v: &str, message: &str) -> Result<u32, String> {
    let v = v.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("true") {
        return Err(message.to_string());
    }
    let n = v.parse::<u32>().map_err(|_| message.to_string())?;
    if n == 0 {
        return Err(message.to_string());
    }
    Ok(n)
}

fn parse_create_spec(
    tokens: &[&str],
    flags: &[(String, String)],
    defaults: &CreateDefaults,
) -> Result<CreateSpec, String> {
    let mut options = extract_option_labels(tokens, flags);
    if options.is_empty() {
        options = vec!["Yes".to_string(), "No".to_string()];
    }
    if options.len() < 2 {
        return Err(
            "A prediction needs at least 2 options — use -1 <label> and -2 <label> (up to 6)."
                .to_string(),
        );
    }
    if options.len() > 6 {
        return Err("A prediction supports at most 6 options.".to_string());
    }

    let prompt = strip_prompt_quotes(&match find_prompt_flag(tokens) {
        Some((idx, inline)) => collect_prompt_words(tokens, idx, inline),
        None => {
            let positional = collect_positional_prompt(tokens);
            if positional.is_empty() {
                lookup_value(flags, tokens, &["p", "prompt"])
                    .map(|s| strip_prompt_quotes(&s))
                    .unwrap_or_default()
            } else {
                positional
            }
        }
    });

    let hide_counts = flag_present(flags, "h")
        || tokens
            .iter()
            .any(|t| split_flag_token(t).is_some_and(|(n, _)| n == "h"));
    let multi = flag_present(flags, "m")
        || tokens
            .iter()
            .any(|t| split_flag_token(t).is_some_and(|(n, _)| n == "m"));
    let fixed_wager = flag_present(flags, "f")
        || tokens
            .iter()
            .any(|t| split_flag_token(t).is_some_and(|(n, _)| n == "f"));

    let min_wager = match lookup_value(flags, tokens, &["min", "minimum"]) {
        Some(v) => parse_i32_positive(&v, "Minimum wager must be a positive number.")?,
        None => defaults.min_wager.max(1),
    };
    let max_wager = match lookup_value(flags, tokens, &["max", "maximum"]) {
        Some(v) => parse_i32_positive(&v, "Maximum wager must be a positive number.")?,
        None => defaults.max_wager.max(min_wager),
    };
    if max_wager < min_wager {
        return Err(format!(
            "Maximum wager must be at least the minimum wager ({min_wager})."
        ));
    }
    let vote_secs = match lookup_value(flags, tokens, &["t"]) {
        Some(v) => parse_u32_positive(&v, "Vote window must be a positive number of seconds.")?,
        None => defaults.vote_secs.max(1),
    };
    let expire_secs = match lookup_value(flags, tokens, &["expire"]) {
        Some(v) => parse_u32_positive(&v, "Expiration must be a positive number of seconds.")?,
        None => defaults.expire_secs.max(1),
    };

    let a_raw = lookup_value(flags, tokens, &["a"]);
    let a = match a_raw {
        Some(v) => {
            let v = v.trim();
            if v.is_empty() || v.eq_ignore_ascii_case("true") {
                return Err("Fixed wager amount is required after -a.".to_string());
            }
            Some(
                v.parse::<i32>()
                    .map_err(|_| "Wager amount must be a number.".to_string())?,
            )
        }
        None => None,
    };
    if a.is_some() && !fixed_wager {
        return Err("Use -f with -a to set a fixed wager.".to_string());
    }
    let fixed_amount = if fixed_wager {
        a.unwrap_or(min_wager)
    } else {
        0
    };
    if fixed_wager {
        if fixed_amount < 1 || fixed_amount < min_wager {
            return Err(format!(
                "Fixed wager must be at least the minimum wager ({min_wager})."
            ));
        }
        if fixed_amount > max_wager {
            return Err(format!(
                "Fixed wager must be at most the maximum wager ({max_wager})."
            ));
        }
    }

    Ok(CreateSpec {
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
    })
}

fn extract_close_winner(tokens: &[&str], flags: &[(String, String)]) -> Option<String> {
    let close_names = ["e", "end", "close"];
    for (i, t) in tokens.iter().enumerate() {
        if let Some((name, inline)) = split_flag_token(t) {
            if close_names.contains(&name) {
                if let Some(v) = inline {
                    let v = v.trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
                if let Some(next) = tokens.get(i + 1) {
                    let next = next.trim();
                    if !next.is_empty() {
                        if let Some(rest) = next.strip_prefix('-') {
                            if matches!(rest, "1" | "2" | "3" | "4" | "5" | "6") {
                                return Some(next.to_string());
                            }
                            return None;
                        }
                        return Some(next.to_string());
                    }
                }
                return None;
            }
        }
    }
    for (n, v) in flags {
        let n = strip_dash(n);
        if close_names.contains(&n) {
            let v = v.trim();
            if !v.is_empty() && !v.eq_ignore_ascii_case("true") {
                return Some(v.to_string());
            }
        }
    }
    for n in 1..=6 {
        if flag_present(flags, &n.to_string()) {
            return Some(format!("-{n}"));
        }
    }
    None
}

fn parse_vote_amount(tokens: &[&str], flags: &[(String, String)]) -> Option<Option<i32>> {
    if let Some(v) = lookup_value(flags, tokens, &["a"]) {
        let v = v.trim();
        if v.is_empty() || v.eq_ignore_ascii_case("true") {
            return Some(Some(0));
        }
        return v.parse::<i32>().ok().map(Some);
    }
    // Trailing numeric amount (`!prediction -1 100`, `!prediction yes 100`).
    let mut trailing = None;
    for t in tokens {
        if split_flag_token(t).is_some() {
            continue;
        }
        if let Ok(n) = t.parse::<i32>() {
            trailing = Some(n);
        }
    }
    Some(trailing)
}

fn is_yes_no_word(t: &str) -> bool {
    matches!(
        t.to_ascii_lowercase().as_str(),
        "yes" | "y" | "true" | "no" | "n" | "false"
    )
}

fn first_word_is_yes_no(tokens: &[&str]) -> bool {
    tokens.first().is_some_and(|t| is_yes_no_word(t))
}

fn parse_ledger_count(tokens: &[&str], flags: &[(String, String)]) -> Option<u32> {
    for (i, t) in tokens.iter().enumerate() {
        if let Some((name, inline)) = split_flag_token(t) {
            if name == "ledger" {
                if let Some(v) = inline {
                    if let Ok(n) = v.trim().parse::<u32>() {
                        return Some(n);
                    }
                }
                if let Some(next) = tokens.get(i + 1) {
                    if let Ok(n) = next.trim().parse::<u32>() {
                        return Some(n);
                    }
                }
            }
        }
    }
    if tokens
        .first()
        .is_some_and(|t| t.eq_ignore_ascii_case("ledger"))
    {
        if let Some(next) = tokens.get(1) {
            if let Ok(n) = next.trim().parse::<u32>() {
                return Some(n);
            }
        }
    }
    if let Some(v) = flag_value_alias(flags, &["ledger"]) {
        let v = v.trim();
        if !v.is_empty() && !v.eq_ignore_ascii_case("true") {
            if let Ok(n) = v.parse::<u32>() {
                return Some(n);
            }
        }
    }
    None
}

fn is_reserved_bare_word(word: &str) -> bool {
    matches!(
        word,
        "end"
            | "close"
            | "delete"
            | "cancel"
            | "start"
            | "stop"
            | "force-expire"
            | "void"
            | "wagers"
            | "chains"
            | "ledger"
            | "status"
            | "help"
            | "chain"
    )
}

fn extract_a_amount(tokens: &[&str], flags: &[(String, String)]) -> Option<i32> {
    let v = lookup_value(flags, tokens, &["a"])?;
    let v = v.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("true") {
        return Some(0);
    }
    Some(v.parse::<i32>().unwrap_or(0))
}

fn has_double_down(flags: &[(String, String)], tokens: &[&str]) -> bool {
    flag_present(flags, "dd")
        || tokens
            .iter()
            .any(|t| split_flag_token(t).is_some_and(|(n, _)| n == "dd"))
}

fn parse_label_vote_fields(
    tokens: &[&str],
    flags: &[(String, String)],
) -> (String, Option<i32>, bool) {
    let double_down = has_double_down(flags, tokens);
    let mut words = collect_positional_words(tokens);
    let mut amount = extract_a_amount(tokens, flags);
    if amount.is_none() && words.len() >= 2 {
        if let Some(n) = words.last().and_then(|w| w.parse::<i32>().ok()) {
            words.pop();
            amount = Some(n);
        }
    }
    (words.join(" ").trim().to_string(), amount, double_down)
}

/// Parse `!vote <text> [-a <n>] [-dd]` (label vote; resolved by the handler
/// against the active prediction's options).
fn parse_vote_by_label(tokens: &[&str], flags: &[(String, String)]) -> PredictionCommand {
    let (text, amount, double_down) = parse_label_vote_fields(tokens, flags);
    PredictionCommand::VoteByLabel {
        text,
        amount,
        double_down,
    }
}

/// Recognize the `!pred <option>` / `!prediction <option>` shorthand: a bare
/// label invocation with only vote flags (`-a`, `-dd`) that fuzzy-matches an
/// active option. Returns `None` for explicit create/close/admin/option flags,
/// weighted votes, standalone `-dd`, reserved subcommands, or no match.
pub fn parse_label_vote_shorthand(
    raw_args: &str,
    flags: &[(String, String)],
    options: &[String],
) -> Option<PredictionCommand> {
    if flags
        .iter()
        .any(|(n, _)| !matches!(strip_dash(n), "a" | "dd"))
    {
        return None;
    }
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    for t in &tokens {
        if let Some((n, _)) = split_flag_token(t) {
            if !matches!(n, "a" | "dd") {
                return None;
            }
        }
    }
    let words = collect_positional_words(&tokens);
    let first = words.first()?;
    if is_reserved_bare_word(&first.to_ascii_lowercase()) {
        return None;
    }
    let (text, amount, double_down) = parse_label_vote_fields(&tokens, flags);
    if text.is_empty() {
        return None;
    }
    best_option_match(options, &text)?;
    Some(PredictionCommand::VoteByLabel {
        text,
        amount,
        double_down,
    })
}

/// Parse a routed `!prediction` / `!pred` invocation.
///
/// Create is the default when no close/vote form applies: `!prediction
/// <prompt>`, `!prediction -p <text>`, `!prediction -1 <label> ...`, or any
/// create flag. Close requires the dashed `-end`/`-close`/`-e` flags. Vote
/// forms: `yes|y|true` / `no|n|false` (ordinary locked wagers), bare `-1..-6`
/// with optional `-a`/trailing amount/`-dd`, or standalone `-dd`.
pub fn parse_prediction_command(
    raw_args: &str,
    name: &str,
    flags: &[(String, String)],
    defaults: &CreateDefaults,
) -> PredictionCommand {
    let tokens: Vec<&str> = raw_args.split_whitespace().collect();
    let first_word = tokens.first().copied().unwrap_or("");
    let first_lower = first_word.to_ascii_lowercase();

    if name == "vote" {
        return parse_vote_by_label(&tokens, flags);
    }

    if flag_present(flags, "delete") {
        return PredictionCommand::Delete;
    }
    if flag_present(flags, "cancel") {
        return PredictionCommand::Cancel;
    }
    let close_requested = flag_present_any(flags, &["e", "end", "close"])
        || tokens.iter().any(|t| {
            split_flag_token(t).is_some_and(|(n, _)| matches!(n, "e" | "end" | "close"))
        });
    if close_requested {
        return PredictionCommand::End {
            winner: extract_close_winner(&tokens, flags),
        };
    }
    let subcommand_flag = |name: &str| {
        flag_present(flags, name)
            || tokens
                .iter()
                .any(|t| split_flag_token(t).is_some_and(|(n, _)| n == name))
    };
    if subcommand_flag("status") || first_lower == "status" {
        return PredictionCommand::Status;
    }
    if subcommand_flag("help") || first_lower == "help" {
        return PredictionCommand::Help;
    }
    if subcommand_flag("chain") || first_lower == "chain" {
        return PredictionCommand::Chain;
    }
    if subcommand_flag("force-expire")
        || subcommand_flag("void")
        || first_lower == "force-expire"
        || first_lower == "void"
    {
        return PredictionCommand::ForceExpire;
    }
    if subcommand_flag("wagers") || first_lower == "wagers" {
        return PredictionCommand::Wagers;
    }
    if subcommand_flag("chains") || first_lower == "chains" {
        return PredictionCommand::Chains;
    }
    if subcommand_flag("ledger") || first_lower == "ledger" {
        return PredictionCommand::Ledger {
            count: parse_ledger_count(&tokens, flags),
        };
    }
    // Bare close/delete/cancel/end (and retired start/stop subcommands) are
    // invalid, never a create prompt.
    if matches!(
        first_lower.as_str(),
        "end"
            | "close"
            | "delete"
            | "cancel"
            | "start"
            | "stop"
            | "force-expire"
            | "void"
            | "wagers"
            | "chains"
            | "ledger"
    ) {
        return PredictionCommand::None;
    }

    let has_create_flag = flag_present_any(
        flags,
        &[
            "p", "prompt", "min", "minimum", "max", "maximum", "t", "expire", "f", "m", "h",
            "c", "create",
        ],
    ) || tokens.iter().any(|t| {
        split_flag_token(t).is_some_and(|(n, _)| {
            matches!(
                n,
                "p" | "prompt"
                    | "min"
                    | "minimum"
                    | "max"
                    | "maximum"
                    | "t"
                    | "expire"
                    | "f"
                    | "m"
                    | "h"
                    | "c"
                    | "create"
            )
        })
    });
    let has_option_flag = (1..=6).any(|n| flag_present(flags, &n.to_string()))
        || tokens
            .iter()
            .any(|t| split_flag_token(t).is_some_and(|(n, _)| is_option_name(n)));
    let option_label_flags = (1..=6).any(|n| {
        let key = n.to_string();
        flag_value_alias(flags, &[&key])
            .map(|v| {
                let v = v.trim();
                !v.is_empty() && !v.eq_ignore_ascii_case("true") && !is_signed_int(v)
            })
            .unwrap_or(false)
    }) || tokens.iter().enumerate().any(|(i, t)| {
        split_flag_token(t)
            .map(|(name, inline)| {
                if !is_option_name(name) {
                    return false;
                }
                if let Some(v) = inline {
                    let v = v.trim();
                    !v.is_empty() && !is_signed_int(v)
                } else {
                    tokens
                        .get(i + 1)
                        .is_some_and(|next| !next.starts_with('-') && !is_signed_int(next))
                }
            })
            .unwrap_or(false)
    });
    let has_dd = flag_present(flags, "dd")
        || tokens
            .iter()
            .any(|t| split_flag_token(t).is_some_and(|(n, _)| n == "dd"));
    let positional_present = tokens
        .iter()
        .any(|t| split_flag_token(t).is_none() && !is_yes_no_word(t));
    let create_requested = has_create_flag
        || option_label_flags
        || (!has_option_flag
            && !has_dd
            && !first_word_is_yes_no(&tokens)
            && (positional_present || (tokens.is_empty() && flags.is_empty())));

    if create_requested {
        return match parse_create_spec(&tokens, flags, defaults) {
            Ok(spec) => PredictionCommand::Create(spec),
            Err(msg) => PredictionCommand::InvalidCreate(msg),
        };
    }

    let double_down = has_dd;

    if let Some(first) = tokens.first() {
        let word = first.to_ascii_lowercase();
        let option = match word.as_str() {
            "yes" | "y" | "true" => Some(0usize),
            "no" | "n" | "false" => Some(1usize),
            _ => None,
        };
        if let Some(index) = option {
            let Some(amount) = parse_vote_amount(&tokens, flags) else {
                return PredictionCommand::None;
            };
            return PredictionCommand::Vote {
                option_indices: vec![index],
                amount,
                double_down,
            };
        }
    }

    let mut option_indices = Vec::new();
    for n in 1..=6 {
        let key = n.to_string();
        if flag_present(flags, &key)
            || tokens
                .iter()
                .any(|t| split_flag_token(t).is_some_and(|(name, _)| name == key))
        {
            option_indices.push(n - 1);
        }
    }
    if !option_indices.is_empty() {
        let Some(amount) = parse_vote_amount(&tokens, flags) else {
            return PredictionCommand::None;
        };
        return PredictionCommand::Vote {
            option_indices,
            amount,
            double_down,
        };
    }
    if double_down {
        return PredictionCommand::DoubleDown;
    }
    PredictionCommand::None
}
