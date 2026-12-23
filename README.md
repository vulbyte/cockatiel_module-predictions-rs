# Cockatiel Predictions Module

Standalone unified chat predictions module (`predictions` binary) — `!prediction`
wager polls with parimutuel payouts and double-down chains. Pure, socket-free
logic lives in `src/logic/` (command parsing, wager validation, settlement,
chains, JSON persistence, event rendering). The binary wires it to the engine
and publishes generic `EventUpdate`/`EventSync` events for the shared browser
event window; there is no separate display process.

## Commands

`!prediction` and `!pred` are registered as direct aliases to the same command,
and `!vote` is registered as a dedicated label-vote command, on every fresh
session. The engine owns the global `command_token`; the legacy `command_flag`
key is ignored (unknown keys are accepted). Old
`!pred start/-l/-r/stop` left/right syntax is retired.

### Create

- `!prediction <prompt>` — create with 2 options `Yes` / `No`, single-choice,
  min wager 100, max wager 10000 per option, voting window 180s from creation,
  auto-expire 86400s (24h) from creation, counts visible.
- Options: `-1 <label>` … `-6 <label>` (2–6; omitted = `Yes`/`No`; one custom
  option is rejected).
- Prompt: `-p <text>` / `-prompt <text>` (multi-word recovered), otherwise the
  trailing positional text after removing flags/options. Empty prompt is
  allowed and defaults the title to `Prediction`.
- Explicit create: `-c` / `-create` force create mode so prompts may start with
  reserved/vote words (e.g. `!prediction -c yes we win`,
  `!prediction -create -1 Yes -2 No`). The flag is stripped from the prompt.
- Flags:
  - `-min <n>` / `-minimum <n>` minimum wager per option (default 100)
  - `-max <n>` / `-maximum <n>` maximum wager per option (default 10000)
  - `-t <secs>` voting window (default 180)
  - `-expire <secs>` auto-expire from creation (default 86400)
  - `-f` fixed-wager prediction; `-a <n>` sets the fixed stake (`-f` alone uses
    the min wager). Fixed stake must be `>= min` and `<= max`. `-a` on create
    without `-f` rejects create.
  - `-m` allow multiple selections per voter
  - `-h` hide live counts while open
- Validation: `min >= 1`, `max >= min`, positive `-t`/`-expire`; invalid creates
  reply with a clear system warning and do not start a prediction.
- Creating while a prediction is open supersedes it: refund every wager in full
  (doubled stakes included; chains untouched), broadcast the old closed/removed
  events, clear old state, then create the new one.

### Vote

- `!vote <option>` — easier label vote: `!vote yes`, `!vote no`, `!vote 1`,
  `!vote <option label>`, `!vote <text> -a 100 -dd`, and
  `!vote <text> 100` (optional trailing amount). Option matching is
  case/trim/punctuation-insensitive: exact labels win, `1..6` map to option
  indices, yes/no (and `y/n/true/false/yeah/...`) match default Yes/No options,
  and prefix/substring/token overlap/edit-distance (typo) matching applies with
  a sensible threshold and lowest-index tie-break. No active/open prediction or
  no matching option replies on-platform with a clear error listing options.
- `!pred <option>` / `!prediction <option>` shorthand: while a prediction is
  open, bare text with no explicit create/close/admin/option flags that matches
  an option votes by label (same flow as `!vote`). Without an open prediction
  or with no option match, existing create behaviour is preserved. Explicit
  create flags (`-c/-create`, `-p`), option flags (`-1..-6`), close/cancel/
  delete/admin/status/help/chain/standalone `-dd`, and weighted vote syntax are
  never intercepted.
- `!prediction -1 -a 100`, `!prediction -1 -2 -a 100`, `!prediction -1 -a:100`,
  `!prediction -1 100` (trailing amount), `!prediction -1` (stake = min),
  `!prediction yes -a 100` / `!prediction yes 100` (also `no`, `y/n/true/false`,
  case-insensitive; yes → option 0, no → option 1 as ordinary locked wagers).
- Every selected option receives the same stake per option; total debit is
  `stake × selected.len()`. The actor's chat score must cover the total, else
  the vote is rejected with required vs current score. Base stake is validated
  against `[min_wager, max_wager]`; fixed predictions reject voter `-a` and use
  `fixed_amount`. One immutable wager per user per prediction.
- Single-choice predictions reject multiple options; `-m` predictions accept
  multiple distinct options. Voting stops at the voting deadline
  (`"Voting has closed for this prediction."`); the prediction stays open until
  closed/cancelled/auto-expired.
- Votes respect `chat_voting_enabled`, `required_role`, `min_rank` and
  `min_rep` (missing stats default to 0). Before accepting a vote the module
  queries the engine's authoritative `prediction_get_score` (`{uuid7}`), not
  the chat CSS `score`. A failed/malformed lookup rejects the vote on-platform;
  only one vote/double-down lookup may be in flight at a time (concurrent ones
  get a clear rejection). The total is debited through the durable adjustment
  journal (`reason: "prediction wager"`, `multiplier: false`).

### Double down (`-dd`)

- Vote-time: `!prediction -1 -a 100 -dd` (also multi-select / yes-no). Base
  stake is validated against min/max first, then doubled per option. By
  default the doubled per-option stake may exceed `max_wager`; when
  `cap_doubled_stake` is enabled it must also be `<= max_wager` (rejected with
  "doubled wager must be at most {max}"). Total debit is
  `doubled_stake × selected.len()` checked against score.
- **Optional streak cap:** `max_streak` (default `null`/`0` = unlimited) is
  captured per prediction at creation. When the user's currently held
  double-down chain has `streak >= max_streak` (and `max_streak > 0`), new
  double-down opt-ins are rejected at vote time (`-dd`) and standalone
  (`!prediction -dd`) with a clear error ("double-down streak cap reached —
  vote without -dd to cash out your chain"). Voting without `-dd` still works
  and cashes out per the existing rules; below the cap or with no chain,
  double-down works as today. The cap also applies to standalone `-dd`.
- Standalone: `!prediction -dd` before the voting deadline doubles the existing
  wager per option, debiting `old_amount × selected.len()` and respecting the
  voting gates. It also reads authoritative score via `prediction_get_score`
  before validating (serialized with vote lookups). Rejects no wager, already
  doubled, closed/expired, or insufficient score. The extra debit goes through
  the durable journal (`reason: "prediction wager"`, `multiplier: false`).
- Chain scratch file is keyed by user UUID7 → `{held, streak}`. Chains change
  only at a completed close with explicit winner and `winning_total > 0`:
  - pot = `Σ amount × selected.len()`
  - winning_total = `Σ amount` over wagers containing the winner
  - payout per winning wager = `floor(amount × pot / winning_total)`
  - winning doubled wager: `held += payout`, `streak += 1`, no credit now.
  - winning non-doubled wager: credit
    `floor((held + payout) × wager_exponent^streak)`, clear chain.
  - losing wager: clear/forfeit chain, no score deduction.
  - chain holder who did not wager on this close: credit
    `floor(held × wager_exponent^streak)`, clear chain.
  - Cancel, delete, supersede, auto-expire and empty-winning-side refunds leave
    chains untouched.
- `wager_exponent` is re-read fresh from this module's `config.json` at each
  close (default `1.83`; missing/malformed/non-finite/`<= 0` falls back).
  Math uses `f32::powf`, floors, guards NaN/inf/overflow, clamps to
  `0..=i32::MAX`; streak 0 multiplier is `1.0`. Payouts use
  `reason: "prediction payout"`, refunds `"prediction refund"`. Every score
  adjustment (debits, payouts, refunds) explicitly sends `"multiplier": false`
  so the engine never applies the stream streak/activity multiplier.

### Status / help / chain

Read-only informational commands (no role gate, no state changes). Bare and
dashed forms are accepted; bare `status`/`help`/`chain` (and the admin words
below) are reserved and never treated as create prompts.

- `!prediction status` / `-status`: active prediction prompt, option labels and
  counts (`?` while open when `-h`), status / voting deadline / expiry time
  remaining (or closed), the requester's wager (labels, stake, double_down) if
  any, and their double-down chain (`held`, `streak`) if any. With no active
  prediction it says so but still shows the requester's chain.
- `!prediction help` / `-help`: concise command/flag help.
- `!prediction chain` / `-chain`: requester's held chain (`held`, `streak`,
  effective payout floor using `wager_exponent` re-read from config) or a
  no-held-chain message.

### Admin commands (gated by `admin_role`)

Bare and dashed forms are accepted; all require the configured `admin_role`
(default `admin`, matched through the same role hierarchy — e.g. `"mod"` or
`"owner"` also works). Denials reply with a clear on-platform message.

- `!prediction -force-expire` / `force-expire` (alias `-void` / `void`):
  admin-triggered expiry — refund all wagers in full (doubled stakes
  included), close with no winner (`CLOSED` event, expired/refunded), leave
  double-down chains untouched, clear state, record `prediction_force_expired`
  in the ledger, and send a system message.
- `!prediction -wagers` / `wagers`: list active prediction wagers (shortened
  user UUID, selected option labels, per-option stake, total debit,
  double-down flag) or say there are none / no active prediction.
- `!prediction -chains` / `chains`: list current held double-down chains
  (shortened user UUID, held, streak, effective payout with fresh
  `read_wager_exponent`) or say there are none.
- `!prediction -ledger [n]` / `ledger [n]`: show the last `n` ledger JSONL
  entries (default 10, capped at 50, long lines safely truncated for chat) or
  say the ledger is missing/empty.

### Close / cancel / delete / auto-expire

- `!prediction -end <winner>`, `-close <winner>`, `-e <winner>` (dashed only;
  bare end/close invalid). Winner is an option label (case-insensitive,
  trimmed) or 1-based index with/without leading dash (`-e -1`, `-e 1`,
  `-end yes`). Missing/unknown winner warns and keeps the prediction open.
- Only the creator role (`creator_role`, default `mod`) may create, close,
  cancel or delete; rejections reply with a system message. An admin (per
  `admin_role`) satisfies the creator gate through the role hierarchy.
- `-cancel`: refund all wagers in full, close with no winner (CLOSED event),
  chain untouched, system message `Prediction cancelled — all wagers refunded.`
- `-delete`: refund all wagers in full, clear state, emit only a removal event
  (never results), chain untouched.
- Auto-expire: background 1s tick closes even with no chat traffic at
  `created_at_ms + expire_secs`, refunding all wagers in full (CLOSED event
  showing expired/refunded), clears state, tells origin chat
  `Prediction expired — all wagers refunded.` Open predictions persist across
  restarts; an already-expired restored prediction is closed/refunded on
  reconnect. The active event is re-broadcast every 30s to stay fresh.

## Score integrity (authoritative scores, durable journal, audit ledger)

- **Manifest permissions:** `score:adjust` (score adjustments) and
  `prediction:read-score` (authoritative score reads).
- **Authoritative score lookup:** every vote and standalone double-down sends
  `prediction_get_score` with `{"uuid7": "<user>"}` and waits for the
  `DatabaseQueryResult` before mutating prediction state. Rank/role/rep gates
  still use chat stats (missing stats default). On query failure the command
  is rejected on-platform; while a lookup is in flight concurrent
  vote/double-down commands are rejected with a retry-later reply.
- **Durable adjustment journal:** every `userdb_adjust_score` delta is first
  persisted as an entry in `adjustment_journal_path` (`id`, `prediction_id`,
  `uuid7`, `delta`, `reason`, `created_at_ms`, `attempts`, `failed`) with the
  existing atomic temp+rename write, then sent with query id
  `userdb_adjust_score:<id>` (the engine routes the suffixed form to the same
  handler and ignores the suffix). Success removes the entry and persists the
  journal. Failure keeps it, logs, and retries with exponential backoff
  (`2s` base, capped at `300s`) on the 1s ticker and immediately on
  startup/reconnect. After `10` attempts the entry is marked `failed: true`,
  kept in the journal, and recorded as `adjustment_failed` in the ledger (no
  further retries/log spam). The payload always includes `"multiplier": false`.
- **Settlement safety:** close/cancel/delete/expire/supersede enqueue and
  persist all payout/refund ledger entries BEFORE saving double-down chain
  changes or clearing prediction state, so a crash does not lose credits.
  Remaining limitation: the user DB has no idempotency key, so a crash after
  the user DB applied an adjustment but before the success result/journal
  update could replay that adjustment once on restart; entries whose result was
  already processed are removed before state is cleared, minimizing the window.
- **Audit ledger:** `ledger_path` is append-only JSONL, one compact JSON object
  per line with `timestamp_ms`, `event` and `prediction_id` (where relevant).
  Records: `prediction_created`, `wager_vote`, `double_down`,
  `prediction_closed` (winner, pot, winning_total, payouts, refunds, chain
  outcomes), `prediction_cancelled` / `prediction_deleted` /
  `prediction_expired` / `prediction_force_expired` /
  `prediction_superseded` (refunds), and `adjustment_queued` /
  `adjustment_applied` / `adjustment_failed`. Appends are best-effort:
  failures are logged and never interrupt gameplay.

## Notifications

Notifications are **summary-only** right now: confirmations/settlement lines
go to the origin chat / shared system messages. Each wager also stores the
voter's platform and display handle/username captured at vote time (optional
fields, empty for older/legacy state) so future per-user DM notifications can
be added without a state migration; per-user DMs are not implemented yet.

## Rendering / relay

Generic engine `EventUpdate` events plus an authoritative `EventSync` (current
open prediction or empty) on every connect/reconnect; deleted predictions send
a removal event (`removed=true`, `state=Closed`, `blocks_json="[]"`). Two-option
predictions emit a head-to-head `bar` block first; 3+ options emit `bar_list`
first; hidden open counts render `?` / `hidden: true` in the legacy block. A
second `prediction` block (snake_case fields: `options[{label,value}]`,
`total`, `hidden`, `multi`, `fixed_wager`, `fixed_amount`, `min_wager`,
`max_wager`, `created_at_ms`, `vote_secs`, `expire_secs`, `vote_ends_at_ms`,
`expires_at_ms`, `winner_index`, `status`, `closed_reason`, `refunded`,
`double_down`) carries the full structured state for the event-window's fancy
prediction/versus HUD; when `hidden` it sets option values and `total` to
`null` so counts are not leaked. Markdown lists options, totals/results,
winner/refund notes, `Wager min: X, max: Y` (or `Fixed wager: X`), multi and
double-down notes, and omits the old vote-instruction and voting-window lines.

## Config (`config.json` → `module_specific`)

| Key | Default | Description |
| --- | --- | --- |
| `engine_ip` / `engine_port` | `127.0.0.1` / `9734` | Engine connection (mirrored to top-level `ip`/`port`). |
| `creator_role` | `mod` | Minimum role to create/close/cancel/delete. |
| `admin_role` | `admin` | Minimum role for admin commands (`-force-expire`/`-void`, `-wagers`, `-chains`, `-ledger`); also passes creator commands via hierarchy. |
| `required_role` | `user` | Minimum role to vote/double-down. |
| `min_rank` | `0.3` | Minimum chat CSS `rank_value` to vote. |
| `min_rep` | `null` | Optional minimum reputation (`merits - demerits`). |
| `chat_voting_enabled` | `true` | Allow chat wagers/double-down. |
| `min_wager` | `100` | Default minimum wager per option. |
| `max_wager` | `10000` | Default maximum wager per option. |
| `voting_window_secs` | `180` | Default voting window in seconds. |
| `auto_expire_secs` | `86400` | Default auto-expire from creation in seconds. |
| `max_streak` | `null` (`0`) | Optional double-down chain streak cap for new `-dd` opt-ins; `null`/`0` = unlimited. |
| `cap_doubled_stake` | `false` | When true, a doubled per-option stake must also be `<= max_wager`. |
| `wager_exponent` | `1.83` | Double-down chain growth base, re-read fresh at each close. |
| `state_path` | `~/.cockatiel/predictions/prediction_state.json` | Active open prediction persistence. |
| `double_down_state_path` | `~/.cockatiel/predictions/double_down_state.json` | Chain scratch file (`uuid7 → {held, streak}`). |
| `adjustment_journal_path` | `~/.cockatiel/predictions/pending_adjustments.json` | Durable pending score-adjustment journal (retried until confirmed or failed). |
| `ledger_path` | `~/.cockatiel/predictions/ledger.jsonl` | Append-only audit ledger (one JSON object per line). |
| `reconnect_base_secs` / `reconnect_max_secs` | `1` / `30` | Reconnect backoff bounds. |

Missing keys are backfilled by `ensure_defaults` while preserving existing
values. Top-level keys: `ip`, `port`, `module_name: "predictions"`, `position: 1`,
`priority: 100`.

## Data files

- `~/.cockatiel/predictions/prediction_state.json` — active open prediction
  (`id`, `prompt`, `options`, `status`, wager bounds/fixed/multi/hidden,
  `created_at_ms`, `vote_secs`, `expire_secs`, origin platform/channel/user,
  `wagers` map `{option_indices, amount, double_down, platform, handle}`,
  `revision`, `max_streak`, `cap_doubled_stake`). Written atomically (temp +
  rename), removed on close/cancel/delete/expire. Legacy single-wager entries
  `{option_index, amount}` load with `double_down=false`, empty
  platform/handle, `max_streak=0` (unlimited) and `cap_doubled_stake=false`;
  missing fields use defaults and closed/malformed state is ignored.
- `~/.cockatiel/predictions/double_down_state.json` — chain map, saved
  atomically after a settlement that changes chains; missing/malformed loads
  as empty.
- `~/.cockatiel/predictions/pending_adjustments.json` — durable pending
  score-adjustment journal, written atomically. Array of entries `{id,
  prediction_id, uuid7, delta, reason, created_at_ms, attempts, failed}`;
  malformed entries are skipped, duplicate ids ignored. Replayed on startup /
  reconnect, retried with backoff, failed entries retained with `failed: true`.
- `~/.cockatiel/predictions/ledger.jsonl` — append-only audit ledger; one JSON
  object per line (best-effort append, never blocks gameplay).
