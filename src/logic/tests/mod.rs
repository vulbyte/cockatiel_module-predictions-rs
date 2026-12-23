use super::*;
use std::collections::HashMap;

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(n, val)| (n.to_string(), val.to_string()))
        .collect()
}

fn parse(raw_args: &str, flags: &[(&str, &str)]) -> PredictionCommand {
    parse_prediction_command(
        raw_args,
        "prediction",
        &pairs(flags),
        &CreateDefaults::default(),
    )
}

fn parse_vote(raw_args: &str, flags: &[(&str, &str)]) -> PredictionCommand {
    parse_prediction_command(
        raw_args,
        "vote",
        &pairs(flags),
        &CreateDefaults::default(),
    )
}

fn shorthand(raw_args: &str, flags: &[(&str, &str)], options: &[&str]) -> Option<PredictionCommand> {
    let options: Vec<String> = options.iter().map(|s| s.to_string()).collect();
    parse_label_vote_shorthand(raw_args, &pairs(flags), &options)
}

fn pred_simple() -> Prediction {
    Prediction::new(
        "p1".to_string(),
        "Will we hit 1k?".to_string(),
        vec!["Yes".to_string(), "No".to_string()],
        false,
        false,
        100,
        10000,
        false,
        0,
        180,
        86400,
        "twitch".to_string(),
        "chan".to_string(),
        "creator".to_string(),
        1000,
    )
}

fn pred_options(options: &[&str], multi: bool) -> Prediction {
    Prediction::new(
        "p".to_string(),
        "Multi".to_string(),
        options.iter().map(|s| s.to_string()).collect(),
        false,
        multi,
        100,
        1000,
        false,
        0,
        180,
        86400,
        String::new(),
        String::new(),
        String::new(),
        1000,
    )
}

fn expect_create(cmd: PredictionCommand) -> CreateSpec {
    match cmd {
        PredictionCommand::Create(spec) => spec,
        other => panic!("expected create, got {other:?}"),
    }
}

fn add_wager(p: &mut Prediction, user: &str, indices: &[usize], amount: i32, dd: bool) {
    p.wagers.insert(
        user.to_string(),
        Wager {
            option_indices: indices.to_vec(),
            amount,
            double_down: dd,
            platform: String::new(),
            handle: String::new(),
        },
    );
}

fn temp_path(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir()
        .join(format!("cockatiel_pred_test_{tag}_{}_{nanos}.json", std::process::id()))
        .to_string_lossy()
        .to_string()
}

// ── create parsing ────────────────────────────────────────────────

#[test]
fn simple_create_defaults() {
    let spec = expect_create(parse("Will we hit 1k?", &[]));
    assert_eq!(spec.prompt, "Will we hit 1k?");
    assert_eq!(spec.options, vec!["Yes", "No"]);
    assert_eq!(spec.min_wager, 100);
    assert_eq!(spec.max_wager, 10000);
    assert_eq!(spec.vote_secs, 180);
    assert_eq!(spec.expire_secs, 86400);
    assert!(!spec.fixed_wager);
    assert!(!spec.multi);
    assert!(!spec.hide_counts);
}

#[test]
fn create_alias_pred_and_config_defaults() {
    let defaults = CreateDefaults {
        min_wager: 5,
        max_wager: 50,
        vote_secs: 30,
        expire_secs: 600,
    };
    let cmd =
        parse_prediction_command("Will it rain?", "pred", &[], &defaults);
    let spec = expect_create(cmd);
    assert_eq!(spec.prompt, "Will it rain?");
    assert_eq!(spec.min_wager, 5);
    assert_eq!(spec.max_wager, 50);
    assert_eq!(spec.vote_secs, 30);
    assert_eq!(spec.expire_secs, 600);
}

#[test]
fn create_custom_options_and_flags() {
    let spec = expect_create(parse(
        "-1 Cat -2 Dog -3 Bird -p Which pet wins? -min 5 -max 50 -t 60 -expire 120 -m -h",
        &[
            ("1", "Cat"),
            ("2", "Dog"),
            ("3", "Bird"),
            ("p", "Which"),
            ("min", "5"),
            ("max", "50"),
            ("t", "60"),
            ("expire", "120"),
            ("m", "true"),
            ("h", "true"),
        ],
    ));
    assert_eq!(spec.options, vec!["Cat", "Dog", "Bird"]);
    assert_eq!(spec.prompt, "Which pet wins?");
    assert_eq!(spec.min_wager, 5);
    assert_eq!(spec.max_wager, 50);
    assert_eq!(spec.vote_secs, 60);
    assert_eq!(spec.expire_secs, 120);
    assert!(spec.multi);
    assert!(spec.hide_counts);
}

#[test]
fn create_positional_prompt_after_options() {
    let spec = expect_create(parse(
        "-1 Alpha -2 Beta Who wins the final?",
        &[("1", "Alpha"), ("2", "Beta")],
    ));
    assert_eq!(spec.options, vec!["Alpha", "Beta"]);
    assert_eq!(spec.prompt, "Who wins the final?");
}

#[test]
fn create_fixed_and_aliases() {
    let spec = expect_create(parse(
        "-f -a 500 -minimum 200 -maximum 1000 -prompt Fixed game",
        &[
            ("f", "true"),
            ("a", "500"),
            ("minimum", "200"),
            ("maximum", "1000"),
            ("prompt", "Fixed"),
        ],
    ));
    assert_eq!(spec.prompt, "Fixed game");
    assert!(spec.fixed_wager);
    assert_eq!(spec.fixed_amount, 500);
    assert_eq!(spec.min_wager, 200);
    assert_eq!(spec.max_wager, 1000);
}

#[test]
fn create_fixed_without_a_uses_min() {
    let spec = expect_create(parse(
        "-f -min 250 Prompt",
        &[("f", "true"), ("min", "250")],
    ));
    assert_eq!(spec.fixed_amount, 250);
}

#[test]
fn create_empty_prompt_allowed() {
    let spec = expect_create(parse("", &[]));
    assert_eq!(spec.prompt, "");
    assert_eq!(spec.options, vec!["Yes", "No"]);
}

#[test]
fn create_validation_errors() {
    assert!(matches!(
        parse("-a 100 Prompt", &[("a", "100")]),
        PredictionCommand::InvalidCreate(_)
    ));
    let cases = [
        (
            "-min 0 Prompt",
            vec![("min", "0")],
        ),
        (
            "-min 100 -max 50 Prompt",
            vec![("min", "100"), ("max", "50")],
        ),
        (
            "-min 100 -f -a 50 Prompt",
            vec![("min", "100"), ("f", "true"), ("a", "50")],
        ),
        (
            "-max 100 -f -a 200 Prompt",
            vec![("max", "100"), ("f", "true"), ("a", "200")],
        ),
        ("-t 0 Prompt", vec![("t", "0")]),
        ("-expire 0 Prompt", vec![("expire", "0")]),
        ("-1 Solo Prompt", vec![("1", "Solo")]),
        (
            "-f -a Prompt",
            vec![("f", "true"), ("a", "Prompt")],
        ),
    ];
    for (raw, flags) in cases {
        let cmd = parse(raw, &flags);
        assert!(
            matches!(cmd, PredictionCommand::InvalidCreate(_)),
            "{raw} -> {cmd:?}"
        );
    }
}

#[test]
fn close_requires_dash_and_winner_tokens() {
    assert_eq!(
        parse("-e -1", &[("e", "true"), ("1", "true")]),
        PredictionCommand::End {
            winner: Some("-1".to_string())
        }
    );
    assert_eq!(
        parse("-end yes", &[("end", "yes")]),
        PredictionCommand::End {
            winner: Some("yes".to_string())
        }
    );
    assert_eq!(
        parse("-close:2", &[("close", "2")]),
        PredictionCommand::End {
            winner: Some("2".to_string())
        }
    );
    assert_eq!(
        parse("-end", &[("end", "true")]),
        PredictionCommand::End { winner: None }
    );
    assert_eq!(
        parse("end yes", &[]),
        PredictionCommand::None
    );
    assert_eq!(parse("close", &[]), PredictionCommand::None);
    assert_eq!(
        parse("-cancel", &[("cancel", "true")]),
        PredictionCommand::Cancel
    );
    assert_eq!(
        parse("-delete", &[("delete", "true")]),
        PredictionCommand::Delete
    );
}

// ── vote parsing ──────────────────────────────────────────────────

#[test]
fn vote_parsing_forms() {
    assert_eq!(
        parse("yes 100", &[]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: Some(100),
            double_down: false
        }
    );
    assert_eq!(
        parse("NO -a 250", &[("a", "250")]),
        PredictionCommand::Vote {
            option_indices: vec![1],
            amount: Some(250),
            double_down: false
        }
    );
    assert_eq!(
        parse("true", &[]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: None,
            double_down: false
        }
    );
    assert_eq!(
        parse("-1 100", &[("1", "100")]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: Some(100),
            double_down: false
        }
    );
    assert_eq!(
        parse("-1 -a 100", &[("1", "true"), ("a", "100")]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: Some(100),
            double_down: false
        }
    );
    assert_eq!(
        parse(
            "-1 -a:100 -dd",
            &[("1", "true"), ("a", "100"), ("dd", "true")]
        ),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: Some(100),
            double_down: true
        }
    );
    assert_eq!(
        parse(
            "-1 -2 -a 100 -dd",
            &[("1", "true"), ("2", "true"), ("a", "100"), ("dd", "true")]
        ),
        PredictionCommand::Vote {
            option_indices: vec![0, 1],
            amount: Some(100),
            double_down: true
        }
    );
    assert_eq!(
        parse("-1", &[("1", "true")]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: None,
            double_down: false
        }
    );
    assert_eq!(
        parse("-dd", &[("dd", "true")]),
        PredictionCommand::DoubleDown
    );
    assert_eq!(
        parse("yes -dd", &[("dd", "true")]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: None,
            double_down: true
        }
    );
}

// ── wager validation ──────────────────────────────────────────────

#[test]
fn wager_min_max_and_fixed_validation() {
    let mut p = pred_simple();
    assert_eq!(
        p.cast_wager_vote("u1", &[0], Some(50), 2000, 1000),
        Err(WagerVoteError::InvalidAmount)
    );
    assert_eq!(
        p.cast_wager_vote("u1", &[0], Some(10001), 2000, 1_000_000),
        Err(WagerVoteError::AboveMaximum(10000))
    );
    p.cast_wager_vote("u1", &[0], None, 2000, 1000).unwrap();
    assert_eq!(p.wagers["u1"].amount, 100);

    let mut fixed = Prediction::new(
        "p2".into(),
        "Fixed".into(),
        vec!["A".into(), "B".into()],
        false,
        false,
        100,
        10000,
        true,
        500,
        180,
        86400,
        String::new(),
        String::new(),
        String::new(),
        0,
    );
    assert_eq!(
        fixed.cast_wager_vote("u1", &[0], Some(500), 2000, 1000),
        Err(WagerVoteError::FixedWager(500))
    );
    fixed.cast_wager_vote("u1", &[0], None, 2000, 1000).unwrap();
    assert_eq!(fixed.wagers["u1"].amount, 500);
}

#[test]
fn one_wager_immutable_and_closed_or_expired() {
    let mut p = pred_simple();
    p.cast_wager_vote("u1", &[1], Some(100), 2000, 1000).unwrap();
    assert_eq!(
        p.cast_wager_vote("u1", &[0], Some(100), 2000, 1000),
        Err(WagerVoteError::AlreadyWagered)
    );
    assert!(!p.voting_closed(180999));
    assert!(p.voting_closed(181000));
    assert_eq!(
        p.cast_wager_vote("u2", &[0], Some(100), 181000, 1000),
        Err(WagerVoteError::Expired)
    );
    let mut closed = pred_simple();
    closed.cancel();
    assert_eq!(
        closed.cast_wager_vote("u2", &[0], Some(100), 2000, 1000),
        Err(WagerVoteError::Closed)
    );
}

#[test]
fn multi_select_total_debit_and_score_guard() {
    let mut p = pred_options(&["A", "B", "C"], true);
    assert_eq!(
        p.cast_wager_vote("u1", &[0, 1], Some(100), 2000, 199),
        Err(WagerVoteError::InsufficientScore {
            required: 200,
            score: 199
        })
    );
    p.cast_wager_vote("u1", &[0, 1], Some(100), 2000, 200).unwrap();
    assert_eq!(p.wagers["u1"].option_indices, vec![0, 1]);
    assert_eq!(p.wagers["u1"].amount, 100);
    assert_eq!(p.pot(), 200);
    assert_eq!(p.option_counts(), vec![1, 1, 0]);

    let mut single = pred_simple();
    assert_eq!(
        single.cast_wager_vote("u1", &[0, 1], Some(100), 2000, 1000),
        Err(WagerVoteError::MultipleNotAllowed)
    );
    assert_eq!(
        single.cast_wager_vote("u1", &[], Some(100), 2000, 1000),
        Err(WagerVoteError::NoSelection)
    );
    assert_eq!(
        single.cast_wager_vote("u1", &[2], Some(100), 2000, 1000),
        Err(WagerVoteError::InvalidOption)
    );
}

// ── double down ───────────────────────────────────────────────────

#[test]
fn double_down_vote_and_max_semantics() {
    let mut p = pred_simple();
    p.cast_wager_vote_with_double_down("u1", &[0], Some(6000), true, 2000, 12000, 0)
        .unwrap();
    assert_eq!(p.wagers["u1"].amount, 12000);
    assert!(p.wagers["u1"].double_down);
    let mut p2 = pred_simple();
    assert_eq!(
        p2.cast_wager_vote_with_double_down("u1", &[0], Some(10001), true, 2000, 1_000_000, 0),
        Err(WagerVoteError::AboveMaximum(10000))
    );
    assert_eq!(
        p2.cast_wager_vote_with_double_down("u1", &[0], Some(100), true, 2000, 199, 0),
        Err(WagerVoteError::InsufficientScore {
            required: 200,
            score: 199
        })
    );
}

#[test]
fn standalone_double_down_math_and_errors() {
    let mut p = pred_options(&["A", "B"], true);
    assert_eq!(
        p.double_down_wager("u1", 2000, 1000, 0),
        Err(WagerVoteError::NoWager)
    );
    p.cast_wager_vote("u1", &[0, 1], Some(100), 2000, 1000).unwrap();
    assert_eq!(
        p.double_down_wager("u1", 2000, 199, 0),
        Err(WagerVoteError::InsufficientScore {
            required: 200,
            score: 199
        })
    );
    assert_eq!(p.double_down_wager("u1", 2000, 200, 0).unwrap(), 200);
    assert_eq!(p.wagers["u1"].amount, 200);
    assert!(p.wagers["u1"].double_down);
    assert_eq!(
        p.double_down_wager("u1", 2000, 1000, 0),
        Err(WagerVoteError::AlreadyDoubled)
    );
    let mut p2 = pred_simple();
    p2.cast_wager_vote("u1", &[0], Some(100), 2000, 1000).unwrap();
    assert_eq!(
        p2.double_down_wager("u1", 181000, 1000, 0),
        Err(WagerVoteError::Expired)
    );
    let mut closed = pred_simple();
    closed.cancel();
    assert_eq!(
        closed.double_down_wager("u1", 2000, 1000, 0),
        Err(WagerVoteError::Closed)
    );
}

// ── settlement chains ─────────────────────────────────────────────

#[test]
fn fresh_doubled_win_holds_payout() {
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[0], 200, true);
    add_wager(&mut p, "bob", &[1], 100, false);
    let mut chains = HashMap::new();
    let s = p.resolve_with_chains(0, &mut chains, 1.83);
    assert_eq!(s.pot, 300);
    assert_eq!(s.winning_total, 200);
    assert!(s.payouts.is_empty());
    assert_eq!(
        chains.get("alice"),
        Some(&DoubleDownChain {
            held: 300,
            streak: 1
        })
    );
    assert_eq!(s.chains_created, 1);
}

#[test]
fn consecutive_doubled_wins_accumulate() {
    let mut chains = HashMap::from([(
        "alice".to_string(),
        DoubleDownChain {
            held: 300,
            streak: 1,
        },
    )]);
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[0], 200, true);
    add_wager(&mut p, "bob", &[1], 200, false);
    let s = p.resolve_with_chains(0, &mut chains, 1.83);
    assert_eq!(s.pot, 400);
    assert!(s.payouts.is_empty());
    assert_eq!(
        chains["alice"],
        DoubleDownChain {
            held: 700,
            streak: 2
        }
    );
}

#[test]
fn non_doubled_win_applies_exponent_to_held_and_payout() {
    let mut chains = HashMap::from([(
        "alice".to_string(),
        DoubleDownChain {
            held: 100,
            streak: 2,
        },
    )]);
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[0], 100, false);
    add_wager(&mut p, "bob", &[1], 100, false);
    let s = p.resolve_with_chains(0, &mut chains, 1.5);
    assert_eq!(
        s.payouts,
        vec![Payout {
            user: "alice".into(),
            amount: 675
        }]
    );
    assert!(chains.is_empty());
    assert_eq!(s.chains_paid, 1);
}

#[test]
fn loss_forfeits_chain_without_deduction() {
    let mut chains = HashMap::from([(
        "alice".to_string(),
        DoubleDownChain {
            held: 500,
            streak: 2,
        },
    )]);
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[1], 100, false);
    add_wager(&mut p, "bob", &[0], 100, false);
    let s = p.resolve_with_chains(0, &mut chains, 1.83);
    assert!(s.payouts.iter().all(|payout| payout.user != "alice"));
    assert!(!chains.contains_key("alice"));
    assert_eq!(s.chains_forfeited, 1);
}

#[test]
fn skipped_chain_holder_is_paid_and_cleared() {
    let mut chains = HashMap::from([(
        "carol".to_string(),
        DoubleDownChain {
            held: 100,
            streak: 2,
        },
    )]);
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[0], 100, false);
    add_wager(&mut p, "bob", &[1], 100, false);
    let s = p.resolve_with_chains(0, &mut chains, 1.5);
    assert!(s.payouts.contains(&Payout {
        user: "carol".into(),
        amount: 225
    }));
    assert!(chains.is_empty());
    assert_eq!(s.chains_paid, 1);
}

#[test]
fn empty_winning_side_refunds_and_leaves_chains_untouched() {
    let mut chains = HashMap::from([(
        "alice".to_string(),
        DoubleDownChain {
            held: 300,
            streak: 1,
        },
    )]);
    let before = chains.clone();
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[1], 200, true);
    let s = p.resolve_with_chains(0, &mut chains, 1.83);
    assert_eq!(s.winning_total, 0);
    assert_eq!(
        s.refunds,
        vec![Refund {
            user: "alice".into(),
            amount: 200
        }]
    );
    assert!(s.payouts.is_empty());
    assert_eq!(chains, before);
    assert!(p.refunded);
}

#[test]
fn cancel_expire_and_delete_refund_doubled_stakes_and_leave_chains() {
    for op in ["cancel", "expire"] {
        let chains = HashMap::from([(
            "alice".to_string(),
            DoubleDownChain {
                held: 300,
                streak: 1,
            },
        )]);
        let before = chains.clone();
        let mut p = pred_simple();
        add_wager(&mut p, "alice", &[0, 1], 200, true);
        let refunds = if op == "cancel" { p.cancel() } else { p.expire() };
        assert_eq!(
            refunds,
            vec![Refund {
                user: "alice".into(),
                amount: 400
            }]
        );
        assert!(!p.is_open());
        assert_eq!(p.winner_index, -1);
        assert_eq!(chains, before);
        let mut del = pred_simple();
        add_wager(&mut del, "alice", &[0, 1], 200, true);
        assert_eq!(del.cancel(), refunds);
    }
}

#[test]
fn multi_select_pot_math() {
    let mut p = pred_options(&["A", "B"], true);
    add_wager(&mut p, "alice", &[0, 1], 100, false);
    add_wager(&mut p, "bob", &[1], 50, false);
    // pot = 100*2 + 50 = 250; winning_total (A) = 100; payout = floor(100*250/100) = 250.
    let mut chains = HashMap::new();
    let s = p.resolve_with_chains(0, &mut chains, 1.83);
    assert_eq!(s.pot, 250);
    assert_eq!(s.winning_total, 100);
    assert_eq!(
        s.payouts,
        vec![Payout {
            user: "alice".into(),
            amount: 250
        }]
    );
}

// ── exponent / credit ─────────────────────────────────────────────

#[test]
fn double_down_credit_floor_and_guards() {
    assert_eq!(double_down_credit(10, 5, 0, 2.0), 15);
    assert_eq!(double_down_credit(10, 5, 1, 1.5), 22); // floor(22.5)
    assert_eq!(double_down_credit(0, 0, 5, 2.0), 0);
    // Invalid exponent falls back to 1.83.
    let fallback = (15.0_f32 * 1.83).floor() as i32;
    assert_eq!(double_down_credit(10, 5, 1, f32::NAN), fallback);
    assert_eq!(double_down_credit(10, 5, 1, -1.0), fallback);
    assert_eq!(double_down_credit(10, 5, 1, 0.0), fallback);
    assert_eq!(double_down_credit(10, 5, 1, f32::INFINITY), fallback);
    // Overflow saturates.
    assert_eq!(double_down_credit(100, 100, 1000, 10.0), i32::MAX);
}

#[test]
fn read_wager_exponent_fresh_and_fallbacks() {
    let path = temp_path("exp");
    assert_eq!(read_wager_exponent(&path), DEFAULT_WAGER_EXPONENT);
    std::fs::write(
        &path,
        serde_json::json!({"module_specific": {"wager_exponent": 2.5}}).to_string(),
    )
    .unwrap();
    assert_eq!(read_wager_exponent(&path), 2.5);
    std::fs::write(
        &path,
        serde_json::json!({"module_specific": {"wager_exponent": 1.25}}).to_string(),
    )
    .unwrap();
    assert_eq!(read_wager_exponent(&path), 1.25);
    for bad in ["0", "-2", "null", "\"abc\""] {
        std::fs::write(
            &path,
            format!("{{\"module_specific\":{{\"wager_exponent\":{bad}}}}}"),
        )
        .unwrap();
        assert_eq!(read_wager_exponent(&path), DEFAULT_WAGER_EXPONENT, "{bad}");
    }
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(read_wager_exponent(&path), DEFAULT_WAGER_EXPONENT);
    let _ = std::fs::remove_file(&path);
}

// ── persistence ───────────────────────────────────────────────────

#[test]
fn prediction_persistence_roundtrip() {
    let mut p = Prediction::new(
        "p-rt".into(),
        "Roundtrip".into(),
        vec!["A".into(), "B".into(), "C".into()],
        true,
        true,
        10,
        500,
        true,
        25,
        60,
        120,
        "twitch".into(),
        "channel".into(),
        "user".into(),
        123456789,
    );
    add_wager(&mut p, "alice", &[0, 2], 50, true);
    add_wager(&mut p, "bob", &[1], 25, false);
    p.revision = 7;
    let json = prediction_to_json(&p);
    let loaded = prediction_from_json(&json).unwrap();
    assert_eq!(loaded, p);
}

#[test]
fn legacy_prediction_state_loads_with_defaults() {
    let legacy = serde_json::json!({
        "id": "legacy-1",
        "prompt": "Old",
        "options": ["Yes", "No"],
        "status": "open",
        "wagers": {
            "alice": { "option_index": 1, "amount": 100 },
            "bob": { "option_indices": [0], "amount": 5, "double_down": true }
        }
    });
    let loaded = prediction_from_json(&legacy).unwrap();
    assert_eq!(loaded.max_wager, DEFAULT_MAX_WAGER);
    assert_eq!(loaded.vote_secs, DEFAULT_VOTING_WINDOW_SECS);
    assert_eq!(loaded.expire_secs, DEFAULT_AUTO_EXPIRE_SECS);
    assert_eq!(loaded.created_at_ms, 0);
    assert_eq!(loaded.origin_platform, "");
    assert_eq!(loaded.origin_channel, "");
    assert_eq!(loaded.origin_user, "");
    assert!(!loaded.fixed_wager);
    assert!(!loaded.multi);
    assert!(!loaded.hide_counts);
    assert_eq!(loaded.max_streak, 0);
    assert!(!loaded.cap_doubled_stake);
    let alice = &loaded.wagers["alice"];
    assert_eq!(alice.option_indices, vec![1]);
    assert!(!alice.double_down);
    assert_eq!(alice.platform, "");
    assert_eq!(alice.handle, "");
    let bob = &loaded.wagers["bob"];
    assert_eq!(bob.option_indices, vec![0]);
    assert!(bob.double_down);

    let closed = serde_json::json!({
        "id": "closed-1",
        "options": ["Yes", "No"],
        "status": "closed"
    });
    assert!(prediction_from_json(&closed).is_none());
    assert!(prediction_from_json(&serde_json::json!({})).is_none());
}

#[test]
fn chains_persistence_roundtrip_and_malformed() {
    let mut chains = HashMap::new();
    chains.insert(
        "alice".to_string(),
        DoubleDownChain {
            held: 123,
            streak: 2,
        },
    );
    let json = chains_to_json(&chains);
    assert_eq!(chains_from_json(&json), chains);
    assert!(chains_from_json(&serde_json::json!([1, 2])).is_empty());
    let parsed = chains_from_json(&serde_json::json!({
        "ok": {"held": 5, "streak": 1},
        "zero": {"held": 0, "streak": 0},
        "bad": {"held": "x", "streak": 1}
    }));
    assert_eq!(
        parsed.get("ok"),
        Some(&DoubleDownChain {
            held: 5,
            streak: 1
        })
    );
    assert!(!parsed.contains_key("zero"));
    assert!(!parsed.contains_key("bad"));
}

// ── event rendering ───────────────────────────────────────────────

#[test]
fn render_open_two_options_bar_and_hidden_counts() {
    let mut p = pred_simple();
    add_wager(&mut p, "a", &[0], 100, false);
    add_wager(&mut p, "b", &[1], 100, false);
    let ev = render_prediction_event(&p, 3);
    assert_eq!(ev.state, RenderState::Active);
    assert_eq!(ev.priority, 10);
    assert_eq!(ev.event_id, "p1");
    assert_eq!(ev.title, "Will we hit 1k?");
    assert_eq!(ev.revision, 3);
    assert!(!ev.removed);
    let blocks: serde_json::Value = serde_json::from_str(&ev.blocks_json).unwrap();
    assert_eq!(blocks[0]["type"], "bar");
    assert_eq!(blocks[0]["total"], 2);
    assert_eq!(blocks[0]["segments"][0]["label"], "Yes");
    assert_eq!(blocks[0]["segments"][0]["value"], 1);
    assert!(ev.markdown.contains("Yes: 1"));
    assert!(ev.markdown.contains("Wager min: 100, max: 10000"));
    assert!(!ev.markdown.contains("Voting window:"));
    assert!(!ev.markdown.contains("Vote with"));
    assert!(ev.markdown.contains("Double down available"));

    p.hide_counts = true;
    let hidden = render_prediction_event(&p, 4);
    let hblocks: serde_json::Value = serde_json::from_str(&hidden.blocks_json).unwrap();
    assert_eq!(hblocks[0]["hidden"], true);
    assert!(hblocks[0].get("segments").is_none());
    assert!(hidden.markdown.contains("Yes: ?"));
    assert!(hidden.markdown.contains("Total votes: hidden"));
}

#[test]
fn render_three_options_bar_list_and_closed_states() {
    let mut p = pred_options(&["A", "B", "C"], true);
    add_wager(&mut p, "a", &[0], 100, false);
    p.hide_counts = true;
    let open = render_prediction_event(&p, 1);
    let blocks: serde_json::Value = serde_json::from_str(&open.blocks_json).unwrap();
    assert_eq!(blocks[0]["type"], "bar_list");
    assert_eq!(blocks[0]["hidden"], true);
    assert_eq!(blocks[0]["items"].as_array().unwrap().len(), 3);

    let mut resolved = p.clone();
    resolved.hide_counts = false;
    resolved.resolve_wager(0);
    let ev = render_prediction_event(&resolved, 2);
    assert_eq!(ev.state, RenderState::Resolved);
    assert_eq!(ev.priority, 5);
    assert!(ev.markdown.contains("Winner: A"));
    let rblocks: serde_json::Value = serde_json::from_str(&ev.blocks_json).unwrap();
    assert_eq!(rblocks[0]["type"], "bar_list");
    assert_eq!(rblocks[0]["hidden"], false);

    let mut empty_win = pred_simple();
    add_wager(&mut empty_win, "a", &[1], 100, false);
    empty_win.resolve_wager(0);
    let refund = render_prediction_event(&empty_win, 2);
    assert_eq!(refund.state, RenderState::Resolved);
    assert!(refund.markdown.contains("all wagers refunded"));

    let mut cancelled = pred_simple();
    cancelled.cancel();
    let cev = render_prediction_event(&cancelled, 2);
    assert_eq!(cev.state, RenderState::Closed);
    assert!(cev.markdown.contains("Cancelled — all wagers refunded."));

    let mut expired = pred_simple();
    expired.expire();
    let eev = render_prediction_event(&expired, 2);
    assert_eq!(eev.state, RenderState::Closed);
    assert!(eev.markdown.contains("Expired — all wagers refunded."));

    let removed = render_removed_event("p1", 9);
    assert!(removed.removed);
    assert_eq!(removed.state, RenderState::Closed);
    assert_eq!(removed.blocks_json, "[]");
    assert_eq!(removed.revision, 9);
}

#[test]
fn render_prediction_block_open_two_options() {
    let mut p = pred_simple();
    add_wager(&mut p, "a", &[0], 100, false);
    add_wager(&mut p, "b", &[1], 100, false);
    let ev = render_prediction_event(&p, 1);
    let blocks: serde_json::Value = serde_json::from_str(&ev.blocks_json).unwrap();
    let arr = blocks.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["type"], "bar");
    let pred = &arr[1];
    assert_eq!(pred["type"], "prediction");
    let opts = pred["options"].as_array().unwrap();
    assert_eq!(opts.len(), 2);
    assert_eq!(opts[0]["label"], "Yes");
    assert_eq!(opts[0]["value"], 1);
    assert_eq!(opts[1]["label"], "No");
    assert_eq!(opts[1]["value"], 1);
    assert_eq!(pred["total"], 2);
    assert_eq!(pred["hidden"], false);
    assert_eq!(pred["multi"], false);
    assert_eq!(pred["fixed_wager"], false);
    assert_eq!(pred["fixed_amount"], 0);
    assert_eq!(pred["min_wager"], 100);
    assert_eq!(pred["max_wager"], 10000);
    assert_eq!(pred["created_at_ms"], 1000);
    assert_eq!(pred["vote_secs"], 180);
    assert_eq!(pred["expire_secs"], 86400);
    assert_eq!(pred["vote_ends_at_ms"], 181000);
    assert_eq!(pred["expires_at_ms"], 86401000);
    assert_eq!(pred["winner_index"], -1);
    assert_eq!(pred["status"], "open");
    assert_eq!(pred["closed_reason"], "none");
    assert_eq!(pred["refunded"], false);
    assert_eq!(pred["double_down"], true);
}

#[test]
fn render_prediction_block_hidden_and_multi() {
    let mut p = pred_simple();
    add_wager(&mut p, "a", &[0], 100, false);
    p.hide_counts = true;
    let hidden = render_prediction_event(&p, 1);
    let hblocks: serde_json::Value = serde_json::from_str(&hidden.blocks_json).unwrap();
    assert_eq!(hblocks[0]["type"], "bar");
    assert_eq!(hblocks[0]["hidden"], true);
    assert!(hblocks[0].get("segments").is_none());
    let hp = &hblocks[1];
    assert_eq!(hp["type"], "prediction");
    assert_eq!(hp["hidden"], true);
    assert!(hp["total"].is_null());
    for opt in hp["options"].as_array().unwrap() {
        assert!(opt["value"].is_null());
        assert!(opt["label"].is_string());
    }

    let mut multi = pred_options(&["A", "B", "C"], true);
    add_wager(&mut multi, "a", &[0], 100, false);
    let ev = render_prediction_event(&multi, 1);
    let blocks: serde_json::Value = serde_json::from_str(&ev.blocks_json).unwrap();
    let arr = blocks.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["type"], "bar_list");
    assert_eq!(arr[0]["items"].as_array().unwrap().len(), 3);
    let pred = &arr[1];
    assert_eq!(pred["type"], "prediction");
    assert_eq!(pred["multi"], true);
    let opts = pred["options"].as_array().unwrap();
    assert_eq!(opts.len(), 3);
    assert_eq!(opts[0]["label"], "A");
    assert_eq!(opts[1]["label"], "B");
    assert_eq!(opts[2]["label"], "C");
    assert_eq!(opts[0]["value"], 1);
    assert_eq!(opts[1]["value"], 0);
    assert_eq!(opts[2]["value"], 0);
}

#[test]
fn render_prediction_block_closed_reasons_and_refund() {
    let mut p = pred_options(&["A", "B", "C"], false);
    add_wager(&mut p, "a", &[0], 100, false);
    p.resolve_wager(0);
    let ev = render_prediction_event(&p, 2);
    let blocks: serde_json::Value = serde_json::from_str(&ev.blocks_json).unwrap();
    let pred = &blocks[1];
    assert_eq!(pred["status"], "closed");
    assert_eq!(pred["closed_reason"], "resolved");
    assert_eq!(pred["winner_index"], 0);
    assert_eq!(pred["refunded"], false);

    let mut refund = pred_simple();
    add_wager(&mut refund, "a", &[1], 100, false);
    refund.resolve_wager(0);
    let rev = render_prediction_event(&refund, 2);
    let rblocks: serde_json::Value = serde_json::from_str(&rev.blocks_json).unwrap();
    assert_eq!(rblocks[1]["closed_reason"], "resolved");
    assert_eq!(rblocks[1]["refunded"], true);
    assert_eq!(rblocks[0]["type"], "bar");

    let mut cancelled = pred_simple();
    cancelled.cancel();
    let cev = render_prediction_event(&cancelled, 2);
    let cblocks: serde_json::Value = serde_json::from_str(&cev.blocks_json).unwrap();
    assert_eq!(cblocks[1]["status"], "closed");
    assert_eq!(cblocks[1]["closed_reason"], "cancelled");
    assert_eq!(cblocks[1]["winner_index"], -1);

    let mut expired = pred_simple();
    expired.expire();
    let eev = render_prediction_event(&expired, 2);
    let eblocks: serde_json::Value = serde_json::from_str(&eev.blocks_json).unwrap();
    assert_eq!(eblocks[1]["status"], "closed");
    assert_eq!(eblocks[1]["closed_reason"], "expired");

    let mut fixed = pred_simple();
    fixed.fixed_wager = true;
    fixed.fixed_amount = 250;
    let fev = render_prediction_event(&fixed, 2);
    let fblocks: serde_json::Value = serde_json::from_str(&fev.blocks_json).unwrap();
    assert_eq!(fblocks[1]["fixed_wager"], true);
    assert_eq!(fblocks[1]["fixed_amount"], 250);
    assert!(fev.markdown.contains("Fixed wager: 250"));
}

// ── auto-expire ───────────────────────────────────────────────────

#[test]
fn auto_expire_condition_and_refund_state() {
    let mut p = pred_simple();
    add_wager(&mut p, "alice", &[0, 1], 200, true);
    // created 1000ms + 86400s; make expiration immediate for the test.
    p.expire_secs = 10;
    p.created_at_ms = 1000;
    assert_eq!(p.expire_at_ms(), 11000);
    assert!(!p.is_expired(10999));
    assert!(p.auto_expire(10999).is_none());
    assert_eq!(
        p.auto_expire(11000),
        Some(vec![Refund {
            user: "alice".into(),
            amount: 400
        }])
    );
    assert_eq!(p.closed_reason, ClosedReason::Expired);
    assert_eq!(p.winner_index, -1);
    assert!(!p.is_open());
    assert!(p.auto_expire(12000).is_none());
}

// ── gates / winner resolution ─────────────────────────────────────

#[test]
fn vote_gate_role_rank_rep_and_missing_stats() {
    let user = UserInfo::default();
    assert!(vote_gate(Some(&user), 0.0, 0, 0, "user", 0.3, None).is_err());
    assert!(vote_gate(Some(&user), 0.3, 0, 0, "user", 0.3, None).is_ok());
    assert!(vote_gate(Some(&user), 1.0, 0, 0, "mod", 0.0, None).is_err());
    let moderator = UserInfo {
        is_moderator: true,
        ..Default::default()
    };
    assert!(vote_gate(Some(&moderator), 1.0, 5, 0, "mod", 0.0, Some(5)).is_ok());
    assert!(vote_gate(Some(&moderator), 1.0, 4, 0, "mod", 0.0, Some(5)).is_err());
    assert!(vote_gate(None, 1.0, 0, 0, "user", 0.0, None).is_err());
}

#[test]
fn winner_token_resolution() {
    let p = pred_simple();
    assert_eq!(resolve_winner(&p, "yes"), Some(0));
    assert_eq!(resolve_winner(&p, " NO "), Some(1));
    assert_eq!(resolve_winner(&p, "1"), Some(0));
    assert_eq!(resolve_winner(&p, "-2"), Some(1));
    assert_eq!(resolve_winner(&p, "3"), None);
    assert_eq!(resolve_winner(&p, "maybe"), None);
}

#[test]
fn uuid7_shape_unique() {
    let a = new_uuid7();
    let b = new_uuid7();
    assert_ne!(a, b);
    assert_eq!(a.len(), 36);
    assert_eq!(&a[14..15], "7");
}

// ── adjustment payload / journal / ledger / score lookup ──────────

#[test]
fn score_adjustment_payload_always_disables_multiplier() {
    for delta in [100, -250, 1, -1] {
        let payload = score_adjustment_payload("user-1", delta, "prediction wager");
        assert_eq!(payload["uuid7"], "user-1");
        assert_eq!(payload["delta"], delta);
        assert_eq!(payload["reason"], "prediction wager");
        assert_eq!(payload["multiplier"], serde_json::json!(false));
        assert!(payload.to_string().contains("\"multiplier\":false"));
    }
}

#[test]
fn adjustment_query_id_roundtrip_and_rejections() {
    let id = "01a2b3c4-0000-7000-8000-000000000001";
    let query_id = score_adjustment_query_id(id);
    assert_eq!(query_id, format!("userdb_adjust_score:{id}"));
    assert_eq!(parse_adjustment_query_id(&query_id), Some(id));
    assert_eq!(parse_adjustment_query_id("userdb_adjust_score"), None);
    assert_eq!(parse_adjustment_query_id("userdb_adjust_score:"), None);
    assert_eq!(parse_adjustment_query_id("prediction_get_score"), None);
    assert_eq!(parse_adjustment_query_id("other:id"), None);
}

#[test]
fn pending_adjustment_json_roundtrip_and_tolerance() {
    let entry = PendingAdjustment::new(
        "adj-1".into(),
        "pred-1".into(),
        "user-1".into(),
        500,
        "prediction payout".into(),
        123456,
    );
    let json = pending_adjustments_to_json(std::slice::from_ref(&entry));
    assert_eq!(pending_adjustments_from_json(&json), vec![entry.clone()]);

    let tolerant = pending_adjustments_from_json(&serde_json::json!([
        {"id": "adj-1", "uuid7": "user-1", "delta": 10, "attempts": -1},
        {"id": "adj-1", "uuid7": "user-2", "delta": 99},
        {"id": "", "uuid7": "user-3", "delta": 5},
        {"id": "adj-2", "uuid7": "", "delta": 5},
        {"id": "adj-3", "uuid7": "user-4", "delta": "oops"},
        {"id": "adj-4", "uuid7": "user-5", "delta": 7, "failed": true}
    ]));
    assert_eq!(tolerant.len(), 2);
    assert_eq!(tolerant[0].id, "adj-1");
    assert_eq!(tolerant[0].uuid7, "user-1");
    assert_eq!(tolerant[0].attempts, 0);
    assert_eq!(tolerant[0].reason, "userdb_adjust_score");
    assert_eq!(tolerant[1].id, "adj-4");
    assert!(tolerant[1].failed);
    assert!(pending_adjustments_from_json(&serde_json::json!({"x": 1})).is_empty());
}

#[test]
fn retry_backoff_grows_and_caps() {
    assert_eq!(retry_backoff_ms(0), RETRY_BASE_MS);
    assert_eq!(retry_backoff_ms(1), RETRY_BASE_MS);
    assert_eq!(retry_backoff_ms(2), RETRY_BASE_MS * 2);
    assert_eq!(retry_backoff_ms(3), RETRY_BASE_MS * 4);
    assert_eq!(retry_backoff_ms(100), RETRY_MAX_MS);
}

#[test]
fn pending_wager_score_correlates_and_fails_closed() {
    let pending = PendingWager::vote(
        "pred-1".into(),
        "user-1".into(),
        vec![0],
        Some(100),
        false,
    );
    let blob = serde_json::json!({"uuid7": "user-1", "score": 750}).to_string();
    let ok = pending_wager_score(&pending, true, blob.as_bytes(), "").unwrap();
    assert_eq!(
        ok,
        ScoreResult {
            uuid7: "user-1".into(),
            score: 750
        }
    );
    // Different user in the result -> rejected.
    let wrong = serde_json::json!({"uuid7": "user-2", "score": 750}).to_string();
    assert!(pending_wager_score(&pending, true, wrong.as_bytes(), "").is_err());
    // Query failure -> on-platform error string, blank falls back clearly.
    assert_eq!(
        pending_wager_score(&pending, false, b"", "user not found").unwrap_err(),
        "user not found"
    );
    assert_eq!(
        pending_wager_score(&pending, false, b"", "  ").unwrap_err(),
        "score lookup failed"
    );
    // Malformed or missing fields -> rejected.
    assert!(pending_wager_score(&pending, true, b"not json", "").is_err());
    assert!(
        pending_wager_score(&pending, true, br#"{"uuid7":"user-1"}"#, "").is_err()
    );
    assert!(pending_wager_score(&pending, true, br#"{"score":5}"#, "").is_err());
    assert_eq!(
        PendingWagerAction::DoubleDown.rejection_prefix(),
        "Double down rejected"
    );
}

#[test]
fn ledger_records_are_single_json_objects_with_timestamp_and_prediction_id() {
    let mut pred = pred_simple();
    pred.id = "pred-ledger".into();
    add_wager(&mut pred, "alice", &[0], 100, false);
    add_wager(&mut pred, "bob", &[1], 100, false);

    let created = ledger_prediction_created(&pred, 111);
    assert_eq!(created["timestamp_ms"], 111);
    assert_eq!(created["prediction_id"], "pred-ledger");
    assert_eq!(created["event"], "prediction_created");
    assert_eq!(created["options"][0], "Yes");

    let wager = ledger_wager_vote("pred-ledger", "alice", &[0], 100, 100, false, 222);
    assert_eq!(wager["event"], "wager_vote");
    assert_eq!(wager["timestamp_ms"], 222);
    assert_eq!(wager["prediction_id"], "pred-ledger");
    assert_eq!(wager["total_debit"], 100);

    let dd = ledger_double_down("pred-ledger", "alice", 100, 200, 100, 1, 223);
    assert_eq!(dd["event"], "double_down");
    assert_eq!(dd["old_amount"], 100);
    assert_eq!(dd["new_amount"], 200);

    let mut chains = HashMap::new();
    let settlement = pred.resolve_with_chains(0, &mut chains, 1.83);
    let closed = ledger_prediction_closed(&pred, &settlement, 333);
    assert_eq!(closed["event"], "prediction_closed");
    assert_eq!(closed["prediction_id"], "pred-ledger");
    assert_eq!(closed["winner_label"], "Yes");
    assert_eq!(closed["payouts"][0]["user"], "alice");
    assert_eq!(closed["payouts"][0]["amount"], 200);

    let ended = ledger_prediction_ended(
        "pred-ledger",
        "cancelled",
        &[Refund {
            user: "alice".into(),
            amount: 100,
        }],
        444,
    );
    assert_eq!(ended["event"], "prediction_cancelled");
    assert_eq!(ended["outcome"], "cancelled");
    assert_eq!(ended["refunds"][0]["amount"], 100);

    let adj = PendingAdjustment::new(
        "adj-1".into(),
        "pred-ledger".into(),
        "alice".into(),
        200,
        "prediction payout".into(),
        555,
    );
    let queued = ledger_adjustment(AdjustmentAudit::Queued, &adj, None, 555);
    assert_eq!(queued["event"], "adjustment_queued");
    assert_eq!(queued["adjustment_id"], "adj-1");
    assert_eq!(queued["prediction_id"], "pred-ledger");
    let applied = ledger_adjustment(AdjustmentAudit::Applied, &adj, None, 556);
    assert_eq!(applied["event"], "adjustment_applied");
    let failed = ledger_adjustment(AdjustmentAudit::Failed, &adj, Some("boom"), 557);
    assert_eq!(failed["event"], "adjustment_failed");
    assert_eq!(failed["error"], "boom");

    for entry in [&created, &wager, &dd, &closed, &ended, &queued, &failed] {
        let line = ledger_line(entry);
        assert!(!line.contains('\n'));
        let parsed: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(parsed["timestamp_ms"], entry["timestamp_ms"]);
        assert_eq!(parsed["prediction_id"], entry["prediction_id"]);
    }
}

// ── explicit create escape hatch + status/help/chain ───────────────

#[test]
fn create_explicit_flags_allow_reserved_and_vote_words_in_prompt() {
    let spec = expect_create(parse(
        "-c yes we win",
        &[("c", "true")],
    ));
    assert_eq!(spec.prompt, "yes we win");
    assert_eq!(spec.options, vec!["Yes", "No"]);

    let spec = expect_create(parse(
        "-create -1 Yes -2 No",
        &[("create", ""), ("1", "Yes"), ("2", "No")],
    ));
    assert_eq!(spec.prompt, "");
    assert_eq!(spec.options, vec!["Yes", "No"]);

    let spec = expect_create(parse(
        "-create -1 Yes -2 No Will it rain?",
        &[("create", ""), ("1", "Yes"), ("2", "No")],
    ));
    assert_eq!(spec.prompt, "Will it rain?");
    assert_eq!(spec.options, vec!["Yes", "No"]);

    let spec = expect_create(parse(
        "-c status",
        &[("c", "status")],
    ));
    assert_eq!(spec.prompt, "status");
}

#[test]
fn status_help_chain_parse_bare_and_dashed() {
    for raw in ["status", "-status"] {
        assert_eq!(parse(raw, &[]), PredictionCommand::Status, "{raw}");
    }
    for raw in ["help", "-help"] {
        assert_eq!(parse(raw, &[]), PredictionCommand::Help, "{raw}");
    }
    for raw in ["chain", "-chain"] {
        assert_eq!(parse(raw, &[]), PredictionCommand::Chain, "{raw}");
    }
    assert_eq!(
        parse("-status", &[("status", "true")]),
        PredictionCommand::Status
    );
    assert_eq!(
        parse("-help", &[("help", "true")]),
        PredictionCommand::Help
    );
    assert_eq!(
        parse("-chain", &[("chain", "true")]),
        PredictionCommand::Chain
    );
    assert_eq!(parse("status", &[]), PredictionCommand::Status);
    // Close flags are unaffected.
    assert_eq!(
        parse("-end yes", &[("end", "yes")]),
        PredictionCommand::End {
            winner: Some("yes".to_string())
        }
    );
}

#[test]
fn render_help_lists_commands_and_flags() {
    let help = render_help();
    for needle in [
        "<prompt>",
        "-c",
        "-1 -a 100",
        "yes 100",
        "-dd",
        "-end",
        "-close",
        "-e",
        "-cancel",
        "-delete",
        "-status",
        "-chain",
        "-min",
        "-max",
        "-t",
        "-expire",
        "-f",
        "-m",
        "-h",
    ] {
        assert!(help.contains(needle), "help missing {needle}: {help}");
    }
}

#[test]
fn render_status_open_wager_hidden_multi_and_chain() {
    let mut p = pred_simple();
    p.created_at_ms = 1_000;
    p.vote_secs = 180;
    p.expire_secs = 3600;
    add_wager(&mut p, "alice", &[0], 150, true);
    let chain = DoubleDownChain { held: 400, streak: 2 };
    let msg = render_status(Some(&p), "alice", Some(&chain), 11_000);
    assert!(msg.contains("Will we hit 1k?"));
    assert!(msg.contains("1. Yes: 1"));
    assert!(msg.contains("2. No: 0"));
    assert!(msg.contains("Status: open"));
    assert!(msg.contains("Voting closes in"));
    assert!(msg.contains("Expires in"));
    assert!(msg.contains("Yes — 150 per option (150 total) (double down)"));
    assert!(msg.contains("held 400, streak 2"));

    // Hidden counts while open.
    p.hide_counts = true;
    let hidden = render_status(Some(&p), "bob", None, 11_000);
    assert!(hidden.contains("1. Yes: ?"));
    assert!(hidden.contains("2. No: ?"));
    assert!(hidden.contains("no wager"));
    assert!(!hidden.contains("held"));

    // Multi-option wager labels.
    let mut multi = pred_options(&["A", "B", "C"], true);
    multi.created_at_ms = 1_000;
    add_wager(&mut multi, "alice", &[0, 2], 50, false);
    let msg = render_status(Some(&multi), "alice", None, 2_000);
    assert!(msg.contains("A, C — 50 per option (100 total)"));
}

#[test]
fn render_status_closed_and_no_prediction_with_chain() {
    let mut p = pred_simple();
    p.created_at_ms = 1_000;
    p.cancel();
    let msg = render_status(Some(&p), "alice", None, 2_000);
    assert!(msg.contains("Status: closed (cancelled)"));
    assert!(!msg.contains("Voting closes in"));
    assert!(!msg.contains("Expires in"));

    let chain = DoubleDownChain { held: 250, streak: 1 };
    let idle = render_status(None, "alice", Some(&chain), 2_000);
    assert!(idle.contains("No active prediction."));
    assert!(idle.contains("held 250, streak 1"));
    let idle_no_chain = render_status(None, "alice", None, 2_000);
    assert!(idle_no_chain.contains("No active prediction."));
    assert!(!idle_no_chain.contains("chain"));
}

#[test]
fn render_chain_held_and_none() {
    let none = render_chain(None, 1.83);
    assert!(none.contains("no held double-down chain"));
    let zero = render_chain(Some(&DoubleDownChain::default()), 1.83);
    assert!(zero.contains("no held double-down chain"));

    let chain = DoubleDownChain { held: 100, streak: 2 };
    let msg = render_chain(Some(&chain), 2.0);
    assert!(msg.contains("held 100"));
    assert!(msg.contains("streak 2"));
    assert!(msg.contains("400"));
}

// ── optional double-down streak cap ────────────────────────────────

#[test]
fn streak_cap_blocks_double_down_at_or_above_cap() {
    // cap = 2: a held chain with streak >= 2 cannot opt in to a new -dd.
    let mut p = pred_simple();
    p.max_streak = 2;
    assert_eq!(
        p.cast_wager_vote_with_double_down("u1", &[0], Some(100), true, 2000, 1000, 2),
        Err(WagerVoteError::StreakCapReached)
    );
    // Above the cap is also rejected, and no wager is recorded.
    assert_eq!(
        p.cast_wager_vote_with_double_down("u2", &[0], Some(100), true, 2000, 1000, 5),
        Err(WagerVoteError::StreakCapReached)
    );
    assert!(p.wagers.is_empty());
    // Voting without -dd still works and cashes out per existing rules.
    p.cast_wager_vote_with_double_down("u1", &[0], Some(100), false, 2000, 1000, 2)
        .unwrap();
    assert!(!p.wagers["u1"].double_down);
    // Below the cap can still double down.
    let mut below = pred_simple();
    below.max_streak = 2;
    below
        .cast_wager_vote_with_double_down("u3", &[0], Some(100), true, 2000, 1000, 1)
        .unwrap();
    assert_eq!(below.wagers["u3"].amount, 200);

    // Standalone -dd enforces the same cap.
    let mut standalone = pred_simple();
    standalone.max_streak = 2;
    standalone
        .cast_wager_vote("u1", &[0], Some(100), 2000, 1000)
        .unwrap();
    assert_eq!(
        standalone.double_down_wager("u1", 2000, 1000, 2),
        Err(WagerVoteError::StreakCapReached)
    );
    assert_eq!(standalone.wagers["u1"].amount, 100);
    assert_eq!(standalone.double_down_wager("u1", 2000, 1000, 1).unwrap(), 100);
    assert_eq!(standalone.wagers["u1"].amount, 200);
}

#[test]
fn streak_cap_unlimited_when_zero_and_persisted() {
    let mut p = pred_simple();
    p.max_streak = 0;
    p.cast_wager_vote_with_double_down("u1", &[0], Some(100), true, 2000, 1000, 999)
        .unwrap();
    assert_eq!(p.wagers["u1"].amount, 200);
    let mut p2 = pred_simple();
    p2.cast_wager_vote("u1", &[0], Some(100), 2000, 1000).unwrap();
    assert_eq!(p2.double_down_wager("u1", 2000, 1000, 999).unwrap(), 100);

    let mut saved = pred_simple();
    saved.max_streak = 3;
    saved.cap_doubled_stake = true;
    let loaded = prediction_from_json(&prediction_to_json(&saved)).unwrap();
    assert_eq!(loaded.max_streak, 3);
    assert!(loaded.cap_doubled_stake);
    assert_eq!(loaded, saved);
}

// ── optional doubled-stake cap ─────────────────────────────────────

#[test]
fn doubled_stake_cap_off_and_on() {
    // Off (default): base <= max, doubled stake may exceed max.
    let mut off = pred_simple();
    off.cast_wager_vote_with_double_down("u1", &[0], Some(6000), true, 2000, 100_000, 0)
        .unwrap();
    assert_eq!(off.wagers["u1"].amount, 12000);

    // On: doubled per-option stake must also be <= max_wager.
    let mut on = pred_simple();
    on.cap_doubled_stake = true;
    assert_eq!(
        on.cast_wager_vote_with_double_down("u1", &[0], Some(6000), true, 2000, 100_000, 0),
        Err(WagerVoteError::DoubledAboveMaximum(10000))
    );
    on.cast_wager_vote_with_double_down("u2", &[0], Some(5000), true, 2000, 100_000, 0)
        .unwrap();
    assert_eq!(on.wagers["u2"].amount, 10000);

    // Standalone double-down applies the same cap when enabled.
    let mut standalone_off = pred_simple();
    standalone_off
        .cast_wager_vote("u1", &[0], Some(6000), 2000, 100_000)
        .unwrap();
    assert_eq!(standalone_off.double_down_wager("u1", 2000, 100_000, 0).unwrap(), 6000);
    assert_eq!(standalone_off.wagers["u1"].amount, 12000);

    let mut standalone_on = pred_simple();
    standalone_on.cap_doubled_stake = true;
    standalone_on
        .cast_wager_vote("u1", &[0], Some(6000), 2000, 100_000)
        .unwrap();
    assert_eq!(
        standalone_on.double_down_wager("u1", 2000, 100_000, 0),
        Err(WagerVoteError::DoubledAboveMaximum(10000))
    );
    assert_eq!(standalone_on.wagers["u1"].amount, 6000);
    let mut ok = pred_simple();
    ok.cap_doubled_stake = true;
    ok.cast_wager_vote("u1", &[0], Some(5000), 2000, 100_000).unwrap();
    assert_eq!(ok.double_down_wager("u1", 2000, 100_000, 0).unwrap(), 5000);
    assert_eq!(ok.wagers["u1"].amount, 10000);
}

// ── future DM contact storage ──────────────────────────────────────

#[test]
fn wager_contact_capture_and_persistence() {
    let mut p = pred_simple();
    p.cast_wager_vote("alice-uuid-123456", &[0], Some(100), 2000, 1000)
        .unwrap();
    // No contact until captured from chat (old behavior/defaults).
    assert_eq!(p.wagers["alice-uuid-123456"].platform, "");
    assert_eq!(p.wagers["alice-uuid-123456"].handle, "");
    p.set_wager_contact("alice-uuid-123456", "twitch", "Alice");
    assert_eq!(p.wagers["alice-uuid-123456"].platform, "twitch");
    assert_eq!(p.wagers["alice-uuid-123456"].handle, "Alice");
    let loaded = prediction_from_json(&prediction_to_json(&p)).unwrap();
    assert_eq!(
        loaded.wagers["alice-uuid-123456"].platform,
        "twitch"
    );
    assert_eq!(loaded.wagers["alice-uuid-123456"].handle, "Alice");
    // Setting contact for an unknown user is a no-op.
    p.set_wager_contact("nobody", "discord", "Nobody");
    assert!(!p.wagers.contains_key("nobody"));
}

// ── admin commands: parse / render / role gate ─────────────────────

#[test]
fn admin_commands_parse_bare_and_dashed() {
    for raw in [
        "force-expire",
        "-force-expire",
        "void",
        "-void",
    ] {
        assert_eq!(parse(raw, &[]), PredictionCommand::ForceExpire, "{raw}");
    }
    assert_eq!(
        parse("-force-expire", &[("force-expire", "true")]),
        PredictionCommand::ForceExpire
    );
    assert_eq!(
        parse("-void", &[("void", "true")]),
        PredictionCommand::ForceExpire
    );
    for raw in ["wagers", "-wagers"] {
        assert_eq!(parse(raw, &[]), PredictionCommand::Wagers, "{raw}");
    }
    assert_eq!(
        parse("-wagers", &[("wagers", "true")]),
        PredictionCommand::Wagers
    );
    for raw in ["chains", "-chains"] {
        assert_eq!(parse(raw, &[]), PredictionCommand::Chains, "{raw}");
    }
    assert_eq!(
        parse("-chains", &[("chains", "true")]),
        PredictionCommand::Chains
    );
    // Ledger accepts an optional count (default handled at render time).
    assert_eq!(
        parse("ledger", &[]),
        PredictionCommand::Ledger { count: None }
    );
    assert_eq!(
        parse("-ledger", &[("ledger", "true")]),
        PredictionCommand::Ledger { count: None }
    );
    assert_eq!(
        parse("ledger 5", &[]),
        PredictionCommand::Ledger { count: Some(5) }
    );
    assert_eq!(
        parse("-ledger 25", &[("ledger", "25")]),
        PredictionCommand::Ledger { count: Some(25) }
    );
    assert_eq!(
        parse("-ledger:7", &[("ledger", "7")]),
        PredictionCommand::Ledger { count: Some(7) }
    );
    // Reserved bare admin words never become create prompts.
    for raw in [
        "force-expire",
        "void",
        "wagers",
        "chains",
        "ledger",
    ] {
        assert!(
            !matches!(parse(raw, &[]), PredictionCommand::Create(_)),
            "{raw}"
        );
    }
}

#[test]
fn admin_role_gate_and_hierarchy() {
    let basic = UserInfo::default();
    let mod_ = UserInfo {
        is_moderator: true,
        ..Default::default()
    };
    let admin = UserInfo {
        is_admin: true,
        ..Default::default()
    };
    let owner = UserInfo {
        is_owner: true,
        ..Default::default()
    };
    assert!(!role_gate(Some(&basic), "admin"));
    assert!(!role_gate(Some(&mod_), "admin"));
    assert!(role_gate(Some(&admin), "admin"));
    assert!(role_gate(Some(&owner), "admin"));
    // Admin satisfies creator/mod gates through the same hierarchy.
    assert!(role_gate(Some(&admin), "mod"));
    // A configurable "mod" admin role accepts moderators and above.
    assert!(role_gate(Some(&mod_), "mod"));
    assert!(role_gate(Some(&admin), "mod"));
    // Missing user always fails closed.
    assert!(!role_gate(None, "admin"));
}

#[test]
fn render_wagers_and_chains_lists() {
    assert_eq!(render_wagers(None), "No active prediction.");
    let mut p = pred_simple();
    assert_eq!(render_wagers(Some(&p)), "No wagers on the active prediction.");
    add_wager(&mut p, "0123456789abcdef", &[0], 150, true);
    add_wager(&mut p, "short", &[1], 50, false);
    let msg = render_wagers(Some(&p));
    assert!(msg.contains("01234567…"));
    assert!(msg.contains("Yes: 150 per option (150 total) (double down)"));
    assert!(msg.contains("short — No: 50 per option (50 total)"));
    assert!(!msg.contains("(double down) (double down)"));

    assert_eq!(
        render_chains(&HashMap::new(), 1.83),
        "No held double-down chains."
    );
    let mut chains = HashMap::new();
    chains.insert(
        "abcdefghijkl".to_string(),
        DoubleDownChain { held: 100, streak: 2 },
    );
    chains.insert(
        "zero".to_string(),
        DoubleDownChain { held: 0, streak: 0 },
    );
    let msg = render_chains(&chains, 2.0);
    assert!(msg.contains("abcdefgh…"));
    assert!(msg.contains("held 100"));
    assert!(msg.contains("streak 2"));
    assert!(msg.contains("400"));
    assert!(!msg.contains("zero"));

    assert_eq!(short_user_id("short"), "short");
    assert_eq!(short_user_id("0123456789"), "01234567…");
}

#[test]
fn ledger_tail_render_and_truncation() {
    assert_eq!(render_ledger_tail(&[], None), "No ledger entries found.");
    assert_eq!(
        render_ledger_tail(&["".to_string(), "   ".to_string()], None),
        "No ledger entries found."
    );
    let lines: Vec<String> = (0..15).map(|i| format!("{{\"n\":{i}}}")).collect();
    let msg = render_ledger_tail(&lines, None);
    assert!(msg.contains("last 10"));
    assert!(msg.contains("{\"n\":5}"));
    assert!(msg.contains("{\"n\":14}"));
    assert!(!msg.contains("{\"n\":4}"));
    let last3 = render_ledger_tail(&lines, Some(3));
    assert!(last3.contains("last 3"));
    assert!(last3.contains("{\"n\":12}"));
    assert!(!last3.contains("{\"n\":11}"));
    // Zero falls back to the default, and huge counts cap at 50.
    assert_eq!(clamp_ledger_count(None), 10);
    assert_eq!(clamp_ledger_count(Some(0)), 10);
    assert_eq!(clamp_ledger_count(Some(5)), 5);
    assert_eq!(clamp_ledger_count(Some(999)), 50);
    // Long lines are truncated safely on a char boundary, even with unicode.
    let long = format!("{}é{}", "a".repeat(200), "b".repeat(200));
    let truncated = truncate_chat_line(&long);
    assert!(truncated.chars().count() <= MAX_LEDGER_LINE_CHARS);
    assert!(truncated.ends_with('…'));
    assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());
    let rendered = render_ledger_tail(&[long], Some(1));
    assert!(rendered.contains('…'));
}

// ── fuzzy option matching & !vote / !pred shorthand ────────────────

#[test]
fn best_option_match_exact_case_numeric_and_yes_no() {
    let yes_no = vec!["Yes".to_string(), "No".to_string()];
    assert_eq!(best_option_match(&yes_no, "Yes"), Some(0));
    assert_eq!(best_option_match(&yes_no, "NO"), Some(1));
    assert_eq!(best_option_match(&yes_no, "  yes  "), Some(0));
    assert_eq!(best_option_match(&yes_no, "y"), Some(0));
    assert_eq!(best_option_match(&yes_no, "yeah"), Some(0));
    assert_eq!(best_option_match(&yes_no, "n"), Some(1));
    assert_eq!(best_option_match(&yes_no, "false"), Some(1));
    assert_eq!(best_option_match(&yes_no, "1"), Some(0));
    assert_eq!(best_option_match(&yes_no, "2"), Some(1));
    assert_eq!(best_option_match(&yes_no, "3"), None);
}

#[test]
fn best_option_match_typos_multiword_partial_and_ties() {
    let opts = vec![
        "Team Alpha".to_string(),
        "Team Beta".to_string(),
        "Other".to_string(),
    ];
    assert_eq!(best_option_match(&opts, "team alpha!"), Some(0));
    assert_eq!(best_option_match(&opts, "Teem Alfa"), Some(0));
    assert_eq!(best_option_match(&opts, "alpha"), Some(0));
    assert_eq!(best_option_match(&opts, "bet"), Some(1));
    assert_eq!(best_option_match(&opts, "betta"), Some(1));
    assert_eq!(best_option_match(&opts, "zzzzzz"), None);

    // Ambiguous prefix ties break deterministically to the lowest index.
    let tied = vec!["Alpha".to_string(), "Alpine".to_string()];
    assert_eq!(best_option_match(&tied, "alp"), Some(0));

    let multiword = vec!["Red Team".to_string(), "Blue Team".to_string()];
    assert_eq!(best_option_match(&multiword, "red"), Some(0));
    assert_eq!(best_option_match(&multiword, "blue team"), Some(1));
    assert_eq!(best_option_match(&multiword, "green"), None);
}

#[test]
fn vote_command_parses_label_amount_and_double_down() {
    assert_eq!(
        parse_vote("yes", &[]),
        PredictionCommand::VoteByLabel {
            text: "yes".to_string(),
            amount: None,
            double_down: false,
        }
    );
    assert_eq!(
        parse_vote("1", &[]),
        PredictionCommand::VoteByLabel {
            text: "1".to_string(),
            amount: None,
            double_down: false,
        }
    );
    assert_eq!(
        parse_vote("Team Alpha 250", &[]),
        PredictionCommand::VoteByLabel {
            text: "Team Alpha".to_string(),
            amount: Some(250),
            double_down: false,
        }
    );
    assert_eq!(
        parse_vote("Team Alpha -a 100 -dd", &[("a", "100"), ("dd", "true")]),
        PredictionCommand::VoteByLabel {
            text: "Team Alpha".to_string(),
            amount: Some(100),
            double_down: true,
        }
    );
    assert_eq!(
        parse("yes", &[]),
        PredictionCommand::Vote {
            option_indices: vec![0],
            amount: None,
            double_down: false,
        }
    );
}

#[test]
fn pred_shorthand_matches_open_option_but_skips_flags_and_reserved() {
    let yes_no = ["Yes", "No"];
    assert_eq!(
        shorthand("yes", &[], &yes_no),
        Some(PredictionCommand::VoteByLabel {
            text: "yes".to_string(),
            amount: None,
            double_down: false,
        })
    );
    let teams = ["Team Alpha", "Team Beta"];
    assert_eq!(
        shorthand("alpha 250", &[], &teams),
        Some(PredictionCommand::VoteByLabel {
            text: "alpha".to_string(),
            amount: Some(250),
            double_down: false,
        })
    );
    assert_eq!(
        shorthand("alpha -a 100 -dd", &[("a", "100"), ("dd", "true")], &teams),
        Some(PredictionCommand::VoteByLabel {
            text: "alpha".to_string(),
            amount: Some(100),
            double_down: true,
        })
    );
    // No option match -> do not intercept (falls back to normal parse/create).
    assert_eq!(shorthand("some new prompt", &[], &teams), None);
    assert_eq!(shorthand("maybe", &[], &yes_no), None);
    // Explicit create/close/option/admin/status flags are never intercepted.
    assert_eq!(shorthand("-c yes", &[("c", "true")], &yes_no), None);
    assert_eq!(shorthand("-p yes", &[("p", "yes")], &yes_no), None);
    assert_eq!(shorthand("-1 -a 100", &[("1", "true"), ("a", "100")], &yes_no), None);
    assert_eq!(shorthand("-dd", &[("dd", "true")], &yes_no), None);
    assert_eq!(shorthand("-end yes", &[("end", "yes")], &yes_no), None);
    assert_eq!(shorthand("status", &[], &["status", "No"]), None);
    assert_eq!(shorthand("-cancel", &[("cancel", "true")], &yes_no), None);
}

#[test]
fn render_help_mentions_vote_shorthand() {
    let help = render_help();
    assert!(help.contains("<option>"));
    assert!(help.contains("<option>"));
    assert!(help.contains(""));
}
