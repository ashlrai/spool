//! All provider responses, engine calls and consent choices are in memory.
use super::*;
use std::cell::Cell;

const POOL: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const EXPECT: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const USER: &str = "U0000000000";
const TS: &str = "1800000000.123457";
const ROOT: &str = "1800000000.123456";
const BODY: &str = "Only this exact message\nwith a second line.";

struct Fake {
    status: Value,
    packet: Value,
    checked: Value,
    result: Value,
    checks: usize,
    posts: usize,
    readbacks: usize,
}
impl Fake {
    fn new(submitted: bool, thread: bool) -> Self {
        let mut status = json!({"version":1,"pool_sha256":POOL,"enabled":true,"share_all":true,
            "outbox":[],"deliveries":[]});
        let mut entry = json!({"id":"draft","agent":"room","transport":"slack","at":1800000000,
            "state":if submitted {"submitted"} else {"awaiting_review"}});
        let mut packet = json!({"version":1,"pool_sha256":POOL,"id":"draft","agent":"room",
            "transport":"slack","workspace":"T12345678","target":"C12345678","expect":EXPECT,
            "text":BODY,"secret":"omit"});
        if thread {
            status["deliveries"] =
                json!([{"id":"root","agent":"room","transport":"slack","state":"delivered"}]);
            entry["thread_root"] = json!("root");
            packet["thread_root"] = json!("root");
            packet["thread"] = json!(ROOT);
        }
        if submitted {
            packet["submitted"] = json!(1800000000);
            packet["sender_sha256"] = json!(EXPECT);
            status["deliveries"].as_array_mut().unwrap().push(entry);
        } else {
            status["outbox"] = json!([entry]);
        }
        Self {
            status,
            packet,
            checked: json!({"state":"connected","sender":USER,"extra":"omit"}),
            result: json!({"state":"delivered","pool_sha256":POOL,"id":"draft","version":1,"text":"omit"}),
            checks: 0,
            posts: 0,
            readbacks: 0,
        }
    }

    fn call(&mut self, args: &[&str]) -> Result<Value> {
        assert_eq!(args[..3], ["bus", "--expect-pool", POOL]);
        let pending = self.packet.get("submitted").is_some();
        match &args[3..] {
            ["status"] => Ok(self.status.clone()),
            ["preview", "--id", "draft"] if !pending => Ok(self.packet.clone()),
            ["pending", "--id", "draft"] if pending => Ok(self.packet.clone()),
            ["slack", "--id", "draft", "check", rest @ ..] => {
                let expected: &[&str] = if pending {
                    &["--pending", "--labels"]
                } else {
                    &["--labels"]
                };
                assert_eq!(rest, expected);
                self.checks += 1;
                Ok(self.checked.clone())
            }
            [
                "slack",
                "--id",
                "draft",
                "post",
                "--sender",
                USER,
                "--expect",
                EXPECT,
            ] if !pending => {
                self.posts += 1;
                if self.result.is_null() {
                    bail!("private engine diagnostic")
                }
                Ok(self.result.clone())
            }
            [
                "slack",
                "--id",
                "draft",
                "reconcile",
                "--sender",
                USER,
                "--expect",
                EXPECT,
                "--timestamp",
                TS,
            ] if pending => {
                self.readbacks += 1;
                Ok(self.result.clone())
            }
            _ => panic!("unexpected arguments {args:?}"),
        }
    }

    fn review(&mut self, gate: &Gate) -> Result<Value> {
        review(gate, POOL, "draft", |args| self.call(args))
    }

    fn confirm(
        &mut self,
        gate: &Gate,
        timestamp: Option<&str>,
        ask: impl FnOnce(&str) -> bool,
    ) -> Result<Value> {
        confirm_with(
            gate,
            POOL,
            "draft",
            Approval {
                expect: EXPECT,
                sender: USER,
                timestamp,
            },
            &mut |args| self.call(args),
            ask,
        )
    }
}

#[test]
fn private_preview_works_without_authorization_and_supplies_no_permit() -> Result<()> {
    let gate = Gate::default();
    for (cli, issue) in [
        ("missing_oauth", "missing_oauth"),
        ("not-public", "unavailable"),
        ("sender_unbound", "sender_unbound"),
    ] {
        let mut f = Fake::new(false, true);
        f.checked = json!({"state":cli,"check_local_receipt":true,"sender":USER,"error":"omit"});
        assert_eq!(
            f.review(&gate)?,
            json!({"state":"review","id":"draft","agent":"room","submitted":false,
            "text":BODY,"workspace":"T12345678","target":"C12345678","thread":ROOT,"thread_root":"root",
            "expect":EXPECT,"issue":issue})
        );
        assert_eq!(
            f.confirm(&gate, None, |_| panic!())?,
            failure("preview_changed")
        );
        assert_eq!((f.checks, f.posts), (1, 0));
    }
    Ok(())
}

#[test]
fn identity_scope_and_thread_must_be_proven_before_contacting_slack() -> Result<()> {
    let gate = Gate::default();
    for (key, bad) in [
        ("workspace", json!("C12345678")),
        ("target", json!("D12345678")),
        ("thread", json!("0.1")),
        ("pool_sha256", json!(EXPECT)),
        ("id", json!("another")),
        ("thread_root", json!("other")),
        ("expect", json!("bad")),
        ("transport", json!("other")),
        ("text", json!("a\0b")),
        ("text", json!("x".repeat(4097))),
        ("agent", json!("other")),
    ] {
        let mut f = Fake::new(false, true);
        f.packet[key] = bad;
        assert_ne!(f.review(&gate)?["state"], "review");
        assert_eq!(f.checks, 0);
    }
    for case in 0..8 {
        let mut f = Fake::new(false, true);
        match case {
            0 => f.status["enabled"] = json!(false),
            1 => f.status["share_all"] = json!(false),
            2 => f.status["pool_sha256"] = json!(EXPECT),
            3 => f.status["outbox"][0]["state"] = json!("submitted"),
            4 => f.status["outbox"][0]["transport"] = json!("imessage"),
            5 => f.status["deliveries"][0]["agent"] = json!("other"),
            6 => f.status["deliveries"][0]["state"] = json!("submitted"),
            _ => {
                let duplicate = f.status["outbox"][0].clone();
                f.status["deliveries"]
                    .as_array_mut()
                    .unwrap()
                    .push(duplicate);
            }
        }
        assert_ne!(f.review(&gate)?["state"], "review");
        assert_eq!(f.checks, 0);
    }
    Ok(())
}

#[test]
fn slack_character_limit_is_independent_of_mailbox_bytes_and_held_readbacks() -> Result<()> {
    let gate = Gate::default();
    let mut f = Fake::new(false, true);
    for text in [format!("{}🥝", "x".repeat(3999)), "🥝".repeat(1024)] {
        f.packet["text"] = json!(text);
        let row = f.review(&gate)?;
        assert_eq!(row["sender"], USER);
        assert!(row.get("issue").is_none());
    }
    let checks = f.checks;
    f.packet["text"] = json!("x".repeat(4001));
    assert_eq!(
        f.confirm(&gate, None, |_| panic!())?,
        failure("message_too_long")
    );
    let row = f.review(&gate)?;
    assert_eq!(row["text"], f.packet["text"]);
    assert_eq!(row["issue"], "message_too_long");
    assert!(row.get("sender").is_none());
    assert_eq!(
        f.confirm(&gate, None, |_| panic!())?,
        failure("preview_changed")
    );
    f.packet["text"] = json!("🥝".repeat(1025));
    assert_eq!(f.review(&gate)?, failure("invalid_receipt"));
    assert_eq!((f.checks, f.posts), (checks, 0));

    let mut held = Fake::new(true, true);
    held.packet["text"] = json!("x".repeat(4096));
    assert_eq!(held.review(&gate)?["sender"], USER);
    assert_eq!(
        held.confirm(&gate, Some(TS), |_| panic!())?,
        failure("delivered")
    );
    assert_eq!((held.posts, held.readbacks), (0, 1));
    Ok(())
}

#[test]
fn checked_labels_are_bounded_by_unicode_characters_and_cannot_override_ids() -> Result<()> {
    let gate = Gate::default();
    let mut f = Fake::new(false, false);
    for (label, valid) in [
        ("qa.bot", true),
        ("Region_2 - QA", true),
        (&"界".repeat(80), true),
        (&"界".repeat(81), false),
        ("QA (bot)", false),
        ("Jay's", false),
        (" .", false),
        ("...", false),
        ("leading ", false),
        (" leading", false),
        ("hidden\u{202e}", false),
    ] {
        f.checked["sender_name"] = json!(label);
        f.checked["target"] = json!("G55555555");
        let view = f.review(&gate)?;
        assert_eq!(
            view.get("sender_name").and_then(Value::as_str),
            valid.then_some(label)
        );
        assert_eq!(view["sender"], USER);
        assert_eq!(view["target"], "C12345678");
    }
    Ok(())
}

#[test]
fn one_review_one_choice_and_only_explicit_consent_can_post() -> Result<()> {
    for thread in [false, true] {
        for confirmed in [false, true] {
            let gate = Gate::default();
            let mut f = Fake::new(false, thread);
            assert_eq!(
                f.confirm(&gate, None, |_| panic!())?,
                failure("preview_changed")
            );
            f.checked["channel_name"] = json!("team-qa");
            f.checked["workspace_name"] = json!("Ashlr Lab");
            f.checked["sender_name"] = json!("Avery");
            let review = f.review(&gate)?;
            assert_eq!(review["sender"], USER);
            assert_eq!(review["channel_name"], "team-qa");
            assert!(review.get("secret").is_none() && review.get("extra").is_none());
            let result = f.confirm(&gate, None, |detail| {
                for field in [
                    BODY,
                    "Ashlr Lab (T12345678)",
                    "team-qa (C12345678)",
                    "draft",
                    "room",
                    "Avery (U0000000000)",
                ] {
                    assert!(detail.contains(field));
                }
                assert_eq!(detail.contains(ROOT), thread);
                assert_eq!(detail.contains("New channel message"), !thread);
                assert_eq!(review_busy(&gate), failure("busy"));
                confirmed
            })?;
            assert_eq!(
                result,
                failure(if confirmed { "delivered" } else { "cancelled" })
            );
            assert_eq!(
                f.confirm(&gate, None, |_| panic!())?,
                failure("preview_changed")
            );
            assert_eq!(
                (f.posts, f.readbacks, f.checks),
                (usize::from(confirmed), 0, 2)
            );
        }
    }
    Ok(())
}

fn review_busy(gate: &Gate) -> Value {
    review(gate, POOL, "draft", |_| panic!()).unwrap()
}

#[test]
fn changed_sender_draft_and_authorization_cannot_inherit_review() -> Result<()> {
    let gate = Gate::default();
    for case in 0..8 {
        let mut f = Fake::new(false, true);
        f.review(&gate)?;
        match case {
            0 => f.packet["text"] = json!("different"),
            1 => f.packet["target"] = json!("G11111111"),
            2 => f.packet["thread"] = json!(TS),
            3 => f.checked["sender"] = json!("U11111111"),
            4 => f.checked["sender_name"] = json!("Other name"),
            5 => f.packet["expect"] = json!(POOL),
            6 => f.status["share_all"] = json!(false),
            _ => f = Fake::new(true, true),
        }
        let code = f.confirm(&gate, None, |_| panic!())?;
        if case == 3 {
            assert_eq!(code, failure("different_sender"));
        } else {
            assert!(matches!(
                code["state"].as_str(),
                Some("preview_changed" | "pool_changed")
            ));
        }
        assert_eq!((f.posts, f.readbacks), (0, 0));
    }
    let mut f = Fake::new(false, false);
    f.review(&gate)?;
    let revoked = Cell::new(false);
    let result = confirm_with(
        &gate,
        POOL,
        "draft",
        Approval {
            expect: EXPECT,
            sender: USER,
            timestamp: None,
        },
        &mut |args| {
            if revoked.get() {
                f.status["share_all"] = json!(false);
            }
            f.call(args)
        },
        |_| {
            revoked.set(true);
            true
        },
    )?;
    assert_eq!(result, failure("preview_changed"));
    assert_eq!(f.posts, 0);
    Ok(())
}

#[test]
fn a_timestamp_never_posts_and_only_a_submitted_attempt_can_reconcile() -> Result<()> {
    for (submitted, ts) in [
        (false, Some(TS)),
        (true, None),
        (true, Some("1.0")),
        (true, Some(TS)),
    ] {
        let gate = Gate::default();
        let mut f = Fake::new(submitted, true);
        let review = f.review(&gate)?;
        assert_eq!(review["submitted"], submitted);
        assert!(review.get("sender_sha256").is_none());
        let result = f.confirm(&gate, ts, |_| panic!())?;
        let valid = submitted && ts == Some(TS);
        assert_eq!(result["state"] == "delivered", valid);
        assert_eq!((f.posts, f.readbacks), (0, usize::from(valid)));
    }
    Ok(())
}

#[test]
fn provider_extras_and_unknown_holds_never_become_diagnostics_or_retries() -> Result<()> {
    for (result, state) in [
        (Value::Null, "unavailable"),
        (
            json!({"state":"delivered","id":"other","version":1,"pool_sha256":POOL}),
            "invalid_receipt",
        ),
        (
            json!({"state":"invalid_auth","check_local_receipt":true,"details":"omit"}),
            "invalid_auth",
        ),
        (
            json!({"state":"secret","check_local_receipt":true}),
            "unavailable",
        ),
    ] {
        let gate = Gate::default();
        let mut f = Fake::new(false, false);
        f.checked["sender_name"] = json!("Bad\nName");
        f.checked["workspace_name"] = json!("x".repeat(81));
        f.checked["channel_name"] = json!("<https://example.invalid>");
        let review = f.review(&gate)?;
        for label in LABELS {
            assert!(review.get(label).is_none());
        }
        f.result = result;
        assert_eq!(
            f.confirm(&gate, None, |_| true)?,
            json!({"state":state,"check_local_receipt":true})
        );
        assert_eq!(
            f.confirm(&gate, None, |_| panic!())?,
            failure("preview_changed")
        );
        assert_eq!(f.posts, 1);
    }
    Ok(())
}
