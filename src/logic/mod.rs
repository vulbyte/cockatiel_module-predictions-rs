//! Pure prediction logic — no sockets, no engine types, fully unit-testable.
//!
//! Split into submodules:
//! * [`command`] — `!prediction`/`!pred` parsing and create validation
//! * [`persist`] — JSON roundtrips for open state and double-down chains
//! * [`render`] — generic engine event rendering
//! * this module — roles/gates, wagers, parimutuel settlement, chains, UUID7

use std::collections::HashMap;

mod command;
mod journal;
mod ledger;
mod persist;
mod render;

pub use command::*;
pub use journal::*;
pub use ledger::*;
pub use persist::*;
pub use render::*;

pub const DEFAULT_WAGER_EXPONENT: f32 = 1.83;
pub const DEFAULT_VOTING_WINDOW_SECS: u32 = 180;
pub const DEFAULT_AUTO_EXPIRE_SECS: u32 = 86400;
pub const DEFAULT_MIN_WAGER: i32 = 100;
pub const DEFAULT_MAX_WAGER: i32 = 10000;
pub const DEFAULT_ADMIN_ROLE: &str = "admin";
pub const DEFAULT_LEDGER_TAIL: u32 = 10;
pub const MAX_LEDGER_TAIL: u32 = 50;
pub const MAX_LEDGER_LINE_CHARS: usize = 240;

// ── roles / gates ──────────────────────────────────────────────────────────

/// The user's platform role, from coarsest to most privileged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    User,
    Sponsor,
    Moderator,
    Admin,
    Owner,
}

/// Minimal projection of `UserData` so the role gate stays proto-free.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UserInfo {
    pub is_sponsor: bool,
    pub is_moderator: bool,
    pub is_admin: bool,
    pub is_owner: bool,
}

impl UserInfo {
    pub fn role(&self) -> Role {
        if self.is_owner {
            Role::Owner
        } else if self.is_admin {
            Role::Admin
        } else if self.is_moderator {
            Role::Moderator
        } else if self.is_sponsor {
            Role::Sponsor
        } else {
            Role::User
        }
    }
}

/// Map a configured role name onto its [`Role`] level. Unknown requirements
/// default to `Moderator` so a typo'd `creator_role` never opens the door to
/// unprivileged users.
pub fn required_role_level(required: &str) -> Role {
    match required.trim().to_lowercase().as_str() {
        "owner" => Role::Owner,
        "admin" => Role::Admin,
        "mod" | "moderator" => Role::Moderator,
        "sponsor" => Role::Sponsor,
        "user" | "" => Role::User,
        _ => Role::Moderator,
    }
}

/// Role gate: missing user always fails closed.
pub fn role_gate(user: Option<&UserInfo>, required: &str) -> bool {
    match user {
        Some(u) => u.role() >= required_role_level(required),
        None => false,
    }
}

/// Why a vote failed the configured gates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoteGateError {
    Role,
    Rank,
    Reputation,
}

impl VoteGateError {
    pub fn message(&self) -> &'static str {
        match self {
            VoteGateError::Role => "you do not have permission to vote in this prediction",
            VoteGateError::Rank => "your rank is too low to vote in this prediction",
            VoteGateError::Reputation => "your reputation is too low to vote in this prediction",
        }
    }
}

/// Voting gate: role, numeric rank floor, and optional reputation floor
/// (rep = merits - demerits). Missing stats are 0.
pub fn vote_gate(
    user: Option<&UserInfo>,
    rank: f32,
    merits: i32,
    demerits: i32,
    required_role: &str,
    min_rank: f32,
    min_rep: Option<i32>,
) -> Result<(), VoteGateError> {
    if !role_gate(user, required_role) {
        return Err(VoteGateError::Role);
    }
    if rank < min_rank {
        return Err(VoteGateError::Rank);
    }
    if let Some(min_rep) = min_rep {
        let rep = merits.saturating_sub(demerits);
        if rep < min_rep {
            return Err(VoteGateError::Reputation);
        }
    }
    Ok(())
}

/// Parse a CSS numeric property (`rank_value`, `score`, ...).
pub fn parse_css_f32(props: &HashMap<String, String>, key: &str) -> Option<f32> {
    props.get(key).and_then(|v| v.trim().parse::<f32>().ok())
}

pub fn parse_css_i32(props: &HashMap<String, String>, key: &str) -> Option<i32> {
    props.get(key).and_then(|v| v.trim().parse::<i32>().ok())
}

// ── wagers / chains ────────────────────────────────────────────────────────

/// One user's immutable wager. `amount` is the stake per selected option; the
/// full debit is `amount * option_indices.len()`. `double_down` marks a wager
/// whose per-option stake was doubled (at vote time or later via `-dd`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wager {
    pub option_indices: Vec<usize>,
    pub amount: i32,
    pub double_down: bool,
    /// Platform the voter used at vote time (for future per-user notices).
    pub platform: String,
    /// Display handle/username captured at vote time (for future DMs).
    pub handle: String,
}

/// A user's held double-down chain: `held` is accumulated unpaid payout,
/// `streak` is consecutive doubled-down predictions won.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DoubleDownChain {
    pub held: i32,
    pub streak: u32,
}

/// Why a wager vote / double down was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WagerVoteError {
    InvalidOption,
    NoSelection,
    MultipleNotAllowed,
    Closed,
    Expired,
    AlreadyWagered,
    InvalidAmount,
    AboveMaximum(i32),
    FixedWager(i32),
    InsufficientScore { required: i32, score: i32 },
    NotWagerPoll,
    NoWager,
    AlreadyDoubled,
    StakeOverflow,
    StreakCapReached,
    DoubledAboveMaximum(i32),
}

impl WagerVoteError {
    pub fn message(&self, option_count: usize, min_wager: i32, _max_wager: i32) -> String {
        match self {
            WagerVoteError::InvalidOption => {
                format!("invalid option — choose 1..{option_count}")
            }
            WagerVoteError::NoSelection => "pick at least one option".to_string(),
            WagerVoteError::MultipleNotAllowed => {
                "this prediction is single-choice — pick one option".to_string()
            }
            WagerVoteError::Closed => "this prediction is closed".to_string(),
            WagerVoteError::Expired => "Voting has closed for this prediction.".to_string(),
            WagerVoteError::AlreadyWagered => {
                "you have already wagered on this prediction".to_string()
            }
            WagerVoteError::InvalidAmount => {
                format!("wager must be at least {min_wager}")
            }
            WagerVoteError::AboveMaximum(max) => {
                format!("wager must be at most {max}")
            }
            WagerVoteError::FixedWager(n) => {
                format!("this prediction has a fixed wager of {n}")
            }
            WagerVoteError::InsufficientScore { required, score } => {
                format!(
                    "not enough score — this wager requires {required} point{} (you have {score})",
                    if *required == 1 { "" } else { "s" }
                )
            }
            WagerVoteError::NotWagerPoll => {
                "double down is only available on wager predictions".to_string()
            }
            WagerVoteError::NoWager => {
                "you have not wagered on this prediction".to_string()
            }
            WagerVoteError::AlreadyDoubled => {
                "you have already doubled down on this prediction".to_string()
            }
            WagerVoteError::StakeOverflow => "wager amount is too large".to_string(),
            WagerVoteError::StreakCapReached => {
                "double-down streak cap reached — vote without -dd to cash out your chain"
                    .to_string()
            }
            WagerVoteError::DoubledAboveMaximum(max) => {
                format!("doubled wager must be at most {max}")
            }
        }
    }
}

/// `(held + current_payout) * wager_exponent^streak`, floored and clamped to
/// `0..=i32::MAX`. Invalid exponents (non-finite or `<= 0`) fall back to
/// [`DEFAULT_WAGER_EXPONENT`]; non-finite/overflowing results saturate.
pub fn double_down_credit(
    held: i32,
    current_payout: i64,
    streak: u32,
    wager_exponent: f32,
) -> i32 {
    let base = (held as i64).saturating_add(current_payout).max(0);
    if base == 0 {
        return 0;
    }
    let exponent = if wager_exponent.is_finite() && wager_exponent > 0.0 {
        wager_exponent
    } else {
        DEFAULT_WAGER_EXPONENT
    };
    let multiplier = if streak == 0 {
        1.0_f32
    } else {
        exponent.powf(streak as f32)
    };
    let result = base as f32 * multiplier;
    if result.is_nan() {
        return 0;
    }
    if !result.is_finite() {
        return i32::MAX;
    }
    if result <= 0.0 {
        return 0;
    }
    result.floor().min(i32::MAX as f32) as i32
}

/// Parse a JSON value as f32 without introducing an f64 type in module code.
pub(crate) fn value_as_f32(v: &serde_json::Value) -> Option<f32> {
    if let Some(s) = v.as_str() {
        return s.trim().parse::<f32>().ok();
    }
    if v.is_number() {
        return v.to_string().parse::<f32>().ok();
    }
    None
}

/// Read `module_specific.wager_exponent` fresh from the module config file.
/// Falls back to [`DEFAULT_WAGER_EXPONENT`] when the file/key is missing,
/// malformed, non-finite, or non-positive.
pub fn read_wager_exponent(path: &str) -> f32 {
    let Ok(data) = std::fs::read_to_string(path) else {
        return DEFAULT_WAGER_EXPONENT;
    };
    let Ok(root) = serde_json::from_str::<serde_json::Value>(&data) else {
        return DEFAULT_WAGER_EXPONENT;
    };
    root.get("module_specific")
        .and_then(|ms| ms.get("wager_exponent"))
        .and_then(value_as_f32)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(DEFAULT_WAGER_EXPONENT)
}

// ── prediction state ───────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PredictionStatus {
    Open,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosedReason {
    None,
    Resolved,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prediction {
    pub id: String,
    pub prompt: String,
    pub options: Vec<String>,
    pub status: PredictionStatus,
    pub winner_index: i32,
    pub closed_reason: ClosedReason,
    pub refunded: bool,
    pub hide_counts: bool,
    pub multi: bool,
    pub min_wager: i32,
    pub max_wager: i32,
    pub fixed_wager: bool,
    pub fixed_amount: i32,
    pub created_at_ms: i64,
    pub vote_secs: u32,
    pub expire_secs: u32,
    pub origin_platform: String,
    pub origin_channel: String,
    pub origin_user: String,
    pub wagers: HashMap<String, Wager>,
    pub revision: u32,
    /// Max held double-down chain streak allowed to opt in to a new double
    /// down (0 = unlimited), captured from config at creation.
    pub max_streak: u32,
    /// When true, a doubled per-option stake must also be <= max_wager.
    pub cap_doubled_stake: bool,
}

/// One payout credit (parimutuel/chain, integer floor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payout {
    pub user: String,
    pub amount: i32,
}

/// One full refund.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refund {
    pub user: String,
    pub amount: i32,
}

/// Outcome of resolving a prediction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WagerSettlement {
    pub winner_index: usize,
    pub pot: i64,
    pub winning_total: i64,
    pub payouts: Vec<Payout>,
    pub refunds: Vec<Refund>,
    pub chains_created: usize,
    pub chains_paid: usize,
    pub chains_forfeited: usize,
}

/// Result of an accepted vote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoteResult {
    pub selected: Vec<usize>,
}

impl Prediction {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        prompt: String,
        options: Vec<String>,
        hide_counts: bool,
        multi: bool,
        min_wager: i32,
        max_wager: i32,
        fixed_wager: bool,
        fixed_amount: i32,
        vote_secs: u32,
        expire_secs: u32,
        origin_platform: String,
        origin_channel: String,
        origin_user: String,
        created_at_ms: i64,
    ) -> Self {
        let min_wager = min_wager.max(1);
        let max_wager = max_wager.max(min_wager);
        let fixed_amount = if fixed_wager {
            fixed_amount.clamp(min_wager, max_wager)
        } else {
            0
        };
        Prediction {
            id,
            prompt,
            options,
            status: PredictionStatus::Open,
            winner_index: -1,
            closed_reason: ClosedReason::None,
            refunded: false,
            hide_counts,
            multi,
            min_wager,
            max_wager,
            fixed_wager,
            fixed_amount,
            created_at_ms,
            vote_secs: vote_secs.max(1),
            expire_secs: expire_secs.max(1),
            origin_platform,
            origin_channel,
            origin_user,
            wagers: HashMap::new(),
            revision: 1,
            max_streak: 0,
            cap_doubled_stake: false,
        }
    }

    pub fn from_spec(
        id: String,
        spec: &CreateSpec,
        origin_platform: String,
        origin_channel: String,
        origin_user: String,
        created_at_ms: i64,
    ) -> Self {
        Self::new(
            id,
            spec.prompt.clone(),
            spec.options.clone(),
            spec.hide_counts,
            spec.multi,
            spec.min_wager,
            spec.max_wager,
            spec.fixed_wager,
            spec.fixed_amount,
            spec.vote_secs,
            spec.expire_secs,
            origin_platform,
            origin_channel,
            origin_user,
            created_at_ms,
        )
    }

    pub fn is_open(&self) -> bool {
        self.status == PredictionStatus::Open
    }

    /// Number of wagers selecting each option (a multi-select wager counts for
    /// every selected option).
    pub fn option_counts(&self) -> Vec<i32> {
        let mut counts = vec![0i32; self.options.len()];
        for wager in self.wagers.values() {
            for &i in &wager.option_indices {
                if let Some(c) = counts.get_mut(i) {
                    *c = c.saturating_add(1);
                }
            }
        }
        counts
    }

    pub fn total_counts(&self) -> i32 {
        self.option_counts()
            .into_iter()
            .fold(0i32, i32::saturating_add)
    }

    /// Total staked credits: `sum(amount * selected.len())`.
    pub fn pot(&self) -> i64 {
        self.wagers
            .values()
            .map(|w| w.amount as i64 * w.option_indices.len() as i64)
            .sum()
    }

    pub fn winning_total(&self, winner_index: usize) -> i64 {
        self.wagers
            .values()
            .filter(|w| w.option_indices.contains(&winner_index))
            .map(|w| w.amount as i64)
            .sum()
    }

    pub fn voting_closed(&self, now_ms: i64) -> bool {
        now_ms >= self.created_at_ms.saturating_add(self.vote_secs as i64 * 1000)
    }

    pub fn expire_at_ms(&self) -> i64 {
        self.created_at_ms.saturating_add(self.expire_secs as i64 * 1000)
    }

    pub fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expire_at_ms()
    }

    /// Record the user's single immutable wager. `amount` is the explicit `-a`
    /// stake per selected option (None = minimum, or fixed wager). The base
    /// stake is validated against `[min_wager, max_wager]`; a double-down
    /// doubles the per-option stake after validation (so a doubled stake may
    /// exceed `max_wager`). Total debit is `stake * selected.len()`.
    #[allow(clippy::too_many_arguments)]
    pub fn cast_wager_vote_with_double_down(
        &mut self,
        user: &str,
        option_indices: &[usize],
        amount: Option<i32>,
        double_down: bool,
        now_ms: i64,
        score: i32,
        chain_streak: u32,
    ) -> Result<VoteResult, WagerVoteError> {
        if self.status != PredictionStatus::Open {
            return Err(WagerVoteError::Closed);
        }
        if self.voting_closed(now_ms) {
            return Err(WagerVoteError::Expired);
        }
        if option_indices.is_empty() {
            return Err(WagerVoteError::NoSelection);
        }
        let mut selected = option_indices.to_vec();
        selected.sort_unstable();
        selected.dedup();
        if selected.iter().any(|&i| i >= self.options.len()) {
            return Err(WagerVoteError::InvalidOption);
        }
        if !self.multi && selected.len() > 1 {
            return Err(WagerVoteError::MultipleNotAllowed);
        }
        if self.wagers.contains_key(user) {
            return Err(WagerVoteError::AlreadyWagered);
        }
        let min = self.min_wager.max(1);
        let max = self.max_wager.max(min);
        let base_stake = if self.fixed_wager {
            if amount.is_some() {
                return Err(WagerVoteError::FixedWager(self.fixed_amount));
            }
            self.fixed_amount
        } else {
            let stake = amount.unwrap_or(min);
            if stake <= 0 || stake < min {
                return Err(WagerVoteError::InvalidAmount);
            }
            if stake > max {
                return Err(WagerVoteError::AboveMaximum(max));
            }
            stake
        };
        if base_stake <= 0 {
            return Err(WagerVoteError::InvalidAmount);
        }
        if double_down && self.max_streak > 0 && chain_streak >= self.max_streak {
            return Err(WagerVoteError::StreakCapReached);
        }
        let stake = if double_down {
            base_stake
                .checked_mul(2)
                .ok_or(WagerVoteError::StakeOverflow)?
        } else {
            base_stake
        };
        if double_down && self.cap_doubled_stake && stake > max {
            return Err(WagerVoteError::DoubledAboveMaximum(max));
        }
        let total = stake
            .checked_mul(selected.len() as i32)
            .ok_or(WagerVoteError::StakeOverflow)?;
        if score < total {
            return Err(WagerVoteError::InsufficientScore {
                required: total,
                score,
            });
        }
        self.wagers.insert(
            user.to_string(),
            Wager {
                option_indices: selected.clone(),
                amount: stake,
                double_down,
                platform: String::new(),
                handle: String::new(),
            },
        );
        self.revision = self.revision.saturating_add(1);
        Ok(VoteResult { selected })
    }

    pub fn cast_wager_vote(
        &mut self,
        user: &str,
        option_indices: &[usize],
        amount: Option<i32>,
        now_ms: i64,
        score: i32,
    ) -> Result<VoteResult, WagerVoteError> {
        self.cast_wager_vote_with_double_down(
            user,
            option_indices,
            amount,
            false,
            now_ms,
            score,
            0,
        )
    }

    /// Record the voter's platform/display handle on their existing wager for
    /// future per-user notifications (no behavior change today).
    pub fn set_wager_contact(&mut self, user: &str, platform: &str, handle: &str) {
        if let Some(wager) = self.wagers.get_mut(user) {
            wager.platform = platform.to_string();
            wager.handle = handle.to_string();
        }
    }

    /// Standalone `-dd`: double the user's existing wager per option, debiting
    /// `old_amount * selected.len()`.
    pub fn double_down_wager(
        &mut self,
        user: &str,
        now_ms: i64,
        score: i32,
        chain_streak: u32,
    ) -> Result<i32, WagerVoteError> {
        if self.status != PredictionStatus::Open {
            return Err(WagerVoteError::Closed);
        }
        if self.voting_closed(now_ms) {
            return Err(WagerVoteError::Expired);
        }
        let Some(wager) = self.wagers.get(user) else {
            return Err(WagerVoteError::NoWager);
        };
        if wager.double_down {
            return Err(WagerVoteError::AlreadyDoubled);
        }
        if self.max_streak > 0 && chain_streak >= self.max_streak {
            return Err(WagerVoteError::StreakCapReached);
        }
        let old_amount = wager.amount;
        let len = wager.option_indices.len() as i32;
        let new_amount = old_amount
            .checked_mul(2)
            .ok_or(WagerVoteError::StakeOverflow)?;
        if self.cap_doubled_stake && new_amount > self.max_wager.max(self.min_wager.max(1)) {
            return Err(WagerVoteError::DoubledAboveMaximum(
                self.max_wager.max(self.min_wager.max(1)),
            ));
        }
        let extra = old_amount
            .checked_mul(len)
            .ok_or(WagerVoteError::StakeOverflow)?;
        if score < extra {
            return Err(WagerVoteError::InsufficientScore {
                required: extra,
                score,
            });
        }
        if let Some(wager) = self.wagers.get_mut(user) {
            wager.amount = new_amount;
            wager.double_down = true;
        }
        self.revision = self.revision.saturating_add(1);
        Ok(extra)
    }

    /// Resolve to an explicit winner with parimutuel settlement + double-down
    /// chains. `winning_total > 0`: payouts/holds/forfeits/skip payouts.
    /// `winning_total == 0`: full refunds, chains untouched.
    pub fn resolve_with_chains(
        &mut self,
        winner_index: usize,
        chains: &mut HashMap<String, DoubleDownChain>,
        wager_exponent: f32,
    ) -> WagerSettlement {
        let pot: i64 = self
            .wagers
            .values()
            .map(|w| w.amount as i64 * w.option_indices.len() as i64)
            .sum();
        let winning_total = self.winning_total(winner_index);
        let mut payouts = Vec::new();
        let mut refunds = Vec::new();
        let mut chains_created = 0usize;
        let mut chains_paid = 0usize;
        let mut chains_forfeited = 0usize;
        if winning_total > 0 {
            for (user, wager) in &self.wagers {
                let is_winner = wager.option_indices.contains(&winner_index);
                if is_winner {
                    let current_payout = if wager.amount > 0 {
                        wager.amount as i64 * pot / winning_total
                    } else {
                        0
                    };
                    let chain = chains.get(user).copied().unwrap_or_default();
                    if wager.double_down {
                        let new_held = (chain.held as i64)
                            .saturating_add(current_payout)
                            .clamp(0, i32::MAX as i64)
                            as i32;
                        let new_streak = chain.streak.saturating_add(1);
                        if new_held > 0 || new_streak > 0 {
                            chains.insert(
                                user.clone(),
                                DoubleDownChain {
                                    held: new_held,
                                    streak: new_streak,
                                },
                            );
                            chains_created += 1;
                        }
                    } else {
                        let credit = double_down_credit(
                            chain.held,
                            current_payout,
                            chain.streak,
                            wager_exponent,
                        );
                        if credit > 0 {
                            payouts.push(Payout {
                                user: user.clone(),
                                amount: credit,
                            });
                        }
                        if let Some(removed) = chains.remove(user) {
                            if removed.held > 0 || removed.streak > 0 {
                                chains_paid += 1;
                            }
                        }
                    }
                } else if let Some(removed) = chains.remove(user) {
                    if removed.held > 0 || removed.streak > 0 {
                        chains_forfeited += 1;
                    }
                }
            }
            // Chain holders who skipped this prediction cash out.
            let skipped: Vec<String> = chains
                .keys()
                .filter(|user| !self.wagers.contains_key(*user))
                .cloned()
                .collect();
            for user in skipped {
                if let Some(removed) = chains.remove(&user) {
                    let credit =
                        double_down_credit(removed.held, 0, removed.streak, wager_exponent);
                    if credit > 0 {
                        payouts.push(Payout {
                            user,
                            amount: credit,
                        });
                        chains_paid += 1;
                    }
                }
            }
        } else {
            refunds = self.refund_all();
        }
        self.status = PredictionStatus::Closed;
        self.winner_index = winner_index as i32;
        self.closed_reason = ClosedReason::Resolved;
        self.refunded = winning_total == 0;
        self.revision = self.revision.saturating_add(1);
        WagerSettlement {
            winner_index,
            pot,
            winning_total,
            payouts,
            refunds,
            chains_created,
            chains_paid,
            chains_forfeited,
        }
    }

    pub fn resolve_wager(&mut self, winner_index: usize) -> WagerSettlement {
        let mut chains = HashMap::new();
        self.resolve_with_chains(winner_index, &mut chains, DEFAULT_WAGER_EXPONENT)
    }

    fn refund_all(&self) -> Vec<Refund> {
        self.wagers
            .iter()
            .filter_map(|(user, w)| {
                let total = w.amount as i64 * w.option_indices.len() as i64;
                (total > 0).then(|| Refund {
                    user: user.clone(),
                    amount: i32::try_from(total).unwrap_or(i32::MAX),
                })
            })
            .collect()
    }

    /// Cancel: refund all wagers in full including doubled stakes, close with
    /// no winner. Chains are untouched.
    pub fn cancel(&mut self) -> Vec<Refund> {
        let refunds = self.refund_all();
        self.status = PredictionStatus::Closed;
        self.winner_index = -1;
        self.closed_reason = ClosedReason::Cancelled;
        self.refunded = true;
        self.revision = self.revision.saturating_add(1);
        refunds
    }

    /// Auto-expire: refund all wagers in full, close with no winner. Chains
    /// are untouched.
    pub fn expire(&mut self) -> Vec<Refund> {
        let refunds = self.refund_all();
        self.status = PredictionStatus::Closed;
        self.winner_index = -1;
        self.closed_reason = ClosedReason::Expired;
        self.refunded = true;
        self.revision = self.revision.saturating_add(1);
        refunds
    }

    /// Close/refund only if open and past `created_at_ms + expire_secs`.
    pub fn auto_expire(&mut self, now_ms: i64) -> Option<Vec<Refund>> {
        if self.status == PredictionStatus::Open && self.is_expired(now_ms) {
            Some(self.expire())
        } else {
            None
        }
    }
}

/// Resolve a winner token: option label (case-insensitive, trimmed) or a
/// 1-based index with/without leading dash (`1` / `-1`).
pub fn resolve_winner(pred: &Prediction, token: &str) -> Option<usize> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    if let Some(i) = pred
        .options
        .iter()
        .position(|o| o.trim().eq_ignore_ascii_case(token))
    {
        return Some(i);
    }
    let digits = token.strip_prefix('-').unwrap_or(token);
    let n = digits.parse::<usize>().ok()?;
    if n >= 1 && n <= pred.options.len() {
        Some(n - 1)
    } else {
        None
    }
}

// ── confirmations ──────────────────────────────────────────────────────────

pub fn wager_vote_confirmation(
    pred: &Prediction,
    result: &VoteResult,
    stake: i32,
    double_down: bool,
) -> String {
    let labels: Vec<&str> = result
        .selected
        .iter()
        .filter_map(|&i| pred.options.get(i).map(String::as_str))
        .collect();
    let label = if labels.is_empty() {
        "(none)".to_string()
    } else {
        labels.join(", ")
    };
    let total = stake.saturating_mul(result.selected.len() as i32);
    let dd = if double_down { " (double down)" } else { "" };
    if result.selected.len() > 1 {
        format!(
            "Wager counted on prediction \"{}\": {} — staked {} point{} on each of {} options ({} total){}.",
            pred.prompt,
            label,
            stake,
            if stake == 1 { "" } else { "s" },
            result.selected.len(),
            total,
            dd
        )
    } else {
        format!(
            "Wager counted on prediction \"{}\": {} — staked {} point{} ({} total){}.",
            pred.prompt,
            label,
            stake,
            if stake == 1 { "" } else { "s" },
            total,
            dd
        )
    }
}

pub fn double_down_confirmation(pred: &Prediction, wager: &Wager, extra_debit: i32) -> String {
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
    if wager.option_indices.len() > 1 {
        format!(
            "Double down on prediction \"{}\": {} — now staked {} points on each of {} options ({} total), extra {} debited.",
            pred.prompt,
            label,
            wager.amount,
            wager.option_indices.len(),
            total,
            extra_debit
        )
    } else {
        format!(
            "Double down on prediction \"{}\": {} — now staked {} points ({} total), extra {} debited.",
            pred.prompt, label, wager.amount, total, extra_debit
        )
    }
}

/// Generate a UUIDv7-shaped random id using system time + random state hashers.
pub fn new_uuid7() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let r1 = RandomState::new().build_hasher().finish();
    let r2 = RandomState::new().build_hasher().finish();

    let mut b = [0u8; 16];
    b[0] = (ms >> 40) as u8;
    b[1] = (ms >> 32) as u8;
    b[2] = (ms >> 24) as u8;
    b[3] = (ms >> 16) as u8;
    b[4] = (ms >> 8) as u8;
    b[5] = ms as u8;
    b[6] = ((r1 >> 56) as u8 & 0x0F) | 0x70;
    b[7] = (r1 >> 48) as u8;
    b[8] = ((r1 >> 40) as u8 & 0x3F) | 0x80;
    b[9] = (r1 >> 32) as u8;
    b[10] = (r1 >> 24) as u8;
    b[11] = (r1 >> 16) as u8;
    b[12] = (r1 >> 8) as u8;
    b[13] = r1 as u8;
    b[14] = (r2 >> 8) as u8;
    b[15] = r2 as u8;

    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13],
        b[14], b[15]
    )
}

#[cfg(test)]
#[path = "tests/mod.rs"]
mod tests;
