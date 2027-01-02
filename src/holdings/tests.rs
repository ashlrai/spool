use super::*;
use crate::{meter, offers::Missed};

const NOW: u64 = 1_797_900_000;
const DAY: u64 = 24 * HOUR;

fn pool(value: Value) -> Pool {
    let mut all = json!({"version":1,"default":"none","groups":{},"resources":{},"actions":{}});
    for (key, part) in value.as_object().unwrap() {
        all[key] = part.clone();
    }
    for group in all["groups"].as_object_mut().unwrap().values_mut() {
        for (key, usual) in [("slots", json!(1)), ("limit", json!(u32::MAX))] {
            group.as_object_mut().unwrap().entry(key).or_insert(usual);
        }
    }
    let pool: Pool = serde_json::from_value(all).unwrap();
    pool
}

fn observed(ids: &[&str]) -> Value {
    let window = json!({"kind":"observed","limit":100,"max_age_seconds":300});
    ids.iter()
        .map(|id| ((*id).to_owned(), window.clone()))
        .collect()
}

fn worker(group: &str, provider: &str) -> Value {
    json!({"group":group,"command":["python3","worker.py",provider],"units":1,"context_bytes":4096})
}

fn read(ledger: &mut Ledger, pool: &Pool, id: &str, left: u16, resets_at: u64, at: u64) {
    ledger
        .usage
        .observe(pool, id, left * 100, resets_at, at, at)
        .unwrap();
}

fn accounts(pool: &Pool, ledger: &Ledger, at: u64) -> Value {
    with(pool, ledger, at, true, &Value::Null)
}

fn accounts_with(pool: &Pool, ledger: &Ledger, at: u64, keys: bool) -> Value {
    with(pool, ledger, at, keys, &Value::Null)
}

fn with(pool: &Pool, ledger: &Ledger, at: u64, keys: bool, team: &Value) -> Value {
    let mut usage = meter::snapshot(pool, ledger, at, Default::default()).unwrap();
    crate::leftover::add_report(pool, "no history".as_ref(), &mut usage);
    list(
        pool,
        ledger,
        &usage,
        &Default::default(),
        &Value::Null,
        &|_| keys,
        team,
    )
}

fn one<'a>(list: &'a Value, name: &str) -> &'a Value {
    let mut found = list
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["name"] == name);
    let first = found
        .next()
        .unwrap_or_else(|| panic!("no {name} in {list:#}"));
    assert!(found.next().is_none(), "two of {name}");
    first
}

fn limit<'a>(account: &'a Value, name: &str) -> &'a Value {
    let mut limits = account["limits"].as_array().unwrap().iter();
    limits
        .find(|l| l["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {account:#}"))
}

/// Each account with what it is and what runs out on it.
fn labels(list: &Value) -> Vec<String> {
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let rows = list.as_array().unwrap().iter().map(|a| {
        let limits: Vec<_> = a["limits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| text(&l["name"]))
            .collect();
        let of = [&a["name"], &a["kind"], &a["tool"], &a["maker"], &a["mark"]].map(text);
        format!("{} | {}", of.join(" | "), limits.join(", "))
    });
    rows.collect()
}

#[test]
fn every_account_and_limit_has_the_name_people_know() {
    let mut fable = worker("claude", "claude");
    fable["windows"] = json!(["fable"]);
    let mut local = worker("here", "ollama");
    local["command"] = json!(["python3", "worker.py", "ollama", "--model", "small"]);
    let p = pool(json!({
        "windows":observed(&["claude-short","claude-week","fable","duet-day","duet-week","codex-primary",
            "codex-secondary","google-short","google-week","grok-week","glm-short","glm-week",
            "devin-pro-day","devin-pro-week","anthropic-grant","openai-grant"]),
        "groups":{
            "claude":{"billing":"subscription","windows":["claude-week","claude-short"]},
            "codex":{"billing":"subscription","windows":["codex-primary","codex-secondary"]},
            "agy":{"billing":"subscription","windows":["google-short","google-week"]},
            "grok":{"billing":"subscription","windows":["grok-week"]},
            "devin":{"billing":"subscription","windows":["devin-pro-day","devin-pro-week"]},
            "glm":{"billing":"subscription","windows":["glm-short","glm-week"]},
            "anthropic":{"billing":"credit","windows":["anthropic-grant"]},
            "openai":{"billing":"credit","windows":["openai-grant"]},
            "xai":{"billing":"api"},"here":{"billing":"local"},"tools":{"billing":"local"}
        },
        "resources":{
            "claude":worker("claude","claude"),"fable":fable,"codex":worker("codex","codex"),
            "agy":worker("agy","agy"),"grok":worker("grok","grok"),"devin":worker("devin","devin"),
            "glm":worker("glm","glm"),"anthropic":worker("anthropic","anthropic"),
            "openai":worker("openai","openai"),"xai":worker("xai","xai"),"local":local,
            "search":{"group":"tools","command":["search"],"host":"shed","units":1,"context_bytes":4096}
        }
    }));
    let list = accounts(&p, &Ledger::default(), NOW);
    assert_eq!(
        labels(&list),
        [
            "Claude subscription | Subscription | Claude Code | Anthropic | claude-code | 5 hours, Weekly, Fable weekly",
            "Codex subscription | Subscription | Codex | OpenAI | codex | 5 hours, Weekly",
            "Grok subscription | Subscription | Grok Build | xAI | grok | Weekly",
            "Devin | Subscription | Devin | Cognition | devin | Daily, Weekly",
            "Antigravity | Subscription | Antigravity | Google | antigravity | 5 hours, Weekly",
            "GLM Lite | Subscription | Claude Code | Z.ai | zai | 5 hours, Weekly",
            "Claude Duet | Persistent agent | - | Anthropic | claude-duet | 24-hour credit, Weekly credit",
            "OpenAI organization | Organization | - | OpenAI | openai | Credit",
            "Anthropic organization | Organization | - | Anthropic | anthropic | Credit",
            "xAI organization | Organization | - | xAI | xai | ",
            "This computer | Local model | - | - | ollama | ",
            "shed | Computer | - | - | - | ",
        ]
    );
    // Nobody has to know what `fable` means to see that it holds for one worker only.
    let claude = one(&list, "Claude subscription");
    assert_eq!(limit(claude, "Fable weekly")["only_for"], json!(["fable"]));
    assert!(limit(claude, "Weekly")["only_for"].is_null());
    assert_eq!(claude["workers"], json!(["claude", "fable"]));
    assert_eq!(claude["groups"], json!(["claude"]));
}

#[test]
fn a_plan_called_after_its_maker_is_not_the_organization_of_that_name() {
    let plan = |windows: Value| json!({"billing":"subscription","windows":windows});
    let pool = pool(json!({
        "windows":observed(&["claude-week", "codex-primary"]),
        "groups":{"anthropic":plan(json!(["claude-week"])),"openai":plan(json!(["codex-primary"])),
            "xai":plan(json!([])),"openrouter":{"billing":"credit"}},
        "resources":{"claude":worker("anthropic", "claude"),"codex":worker("openai", "codex"),
            "grok":worker("xai", "grok"),"router":worker("openrouter", "openai")}
    }));
    let list = accounts(&pool, &Ledger::default(), NOW);
    let of = |name| {
        (
            one(&list, name)["kind"].clone(),
            one(&list, name)["groups"].clone(),
        )
    };
    for (name, kind, group) in [
        ("Claude subscription", "Subscription", "anthropic"),
        ("Codex subscription", "Subscription", "openai"),
        ("Grok subscription", "Subscription", "xai"),
        ("OpenRouter", "API credit", "openrouter"),
    ] {
        assert_eq!(of(name), (json!(kind), json!([group])), "{name}");
    }
    assert_eq!(list.as_array().unwrap().len(), 4);
}

#[test]
fn a_second_account_and_one_with_a_name_of_its_own_stay_apart() {
    let mut value = json!({
        "windows":observed(&["claude-week","claude-2-week","claude-opus-week","codex-primary",
            "research-week","acme-tokens","meter"]),
        "groups":{
            "claude":{"billing":"subscription","windows":["claude-week","claude-opus-week"]},
            "claude-2":{"billing":"subscription","windows":["claude-2-week"]},
            "studio-codex":{"billing":"subscription","windows":["codex-primary"]},
            "research":{"billing":"subscription","windows":["research-week"]},
            "acme":{"billing":"api","windows":["acme-tokens"]},
            "devin":{"billing":"subscription","windows":["meter"]},
            "devin-included":{"billing":"subscription","windows":["meter"]}
        },
        "resources":{
            "claude":worker("claude","claude"),"second":worker("claude-2","claude"),
            "codex":worker("studio-codex","codex"),"research":worker("research","claude"),
            "acme":{"group":"acme","command":["acme"],"units":1,"context_bytes":4096},
            "devin":worker("devin","devin"),"swe":worker("devin-included","devin")
        }
    });
    let list = accounts(&pool(value.clone()), &Ledger::default(), NOW);
    let names = |list: &Value| -> Vec<_> {
        labels(list)
            .iter()
            .map(|row| {
                let (name, _) = row.split_once(" | ").unwrap();
                format!("{name}: {}", row.rsplit_once(" | ").unwrap().1)
            })
            .collect()
    };
    assert_eq!(
        names(&list),
        [
            "Claude subscription: Weekly, Opus weekly",
            "Claude subscription (2): Weekly",
            "Claude subscription (Research): Weekly",
            "Codex subscription (Studio): Weekly",
            "Devin: Meter",
            "Acme: Tokens",
        ]
    );
    // Two groups with a limit in common are one account.
    assert_eq!(
        one(&list, "Devin")["groups"],
        json!(["devin", "devin-included"])
    );

    value["groups"]["claude-2"]["name"] = json!("Claude at work");
    let given = pool(value.clone());
    assert!(
        names(&accounts(&given, &Ledger::default(), NOW))
            .contains(&"Claude at work: Weekly".into())
    );
    // Trust and waiting jobs hold on to the fingerprint, and a name changes neither.
    let hash = |pool: &Pool| crate::spec::hash(pool).unwrap();
    value["groups"]["claude-2"]
        .as_object_mut()
        .unwrap()
        .remove("name");
    assert_eq!(hash(&given), hash(&pool(value)));
}

#[test]
fn a_limit_says_what_is_left_and_whether_it_lasts() {
    let p = pool(json!({
        "windows":observed(&["claude-short","claude-week","codex-primary","grok-week","openai-grant"]),
        "groups":{
            "claude":{"billing":"subscription","windows":["claude-week","claude-short"]},
            "codex":{"billing":"subscription","windows":["codex-primary"]},
            "grok":{"billing":"subscription","windows":["grok-week"]},
            "openai":{"billing":"credit","windows":["openai-grant"]}
        },
        "resources":{"claude":worker("claude","claude"),"codex":worker("codex","codex"),
            "grok":worker("grok","grok"),"openai":worker("openai","openai")},
        "collectors":{"codex":{"command":["read"],"windows":["codex-primary"]}}
    }));
    let mut l = Ledger::default();
    // Half of the week has passed. One will last at this pace, one will not.
    let end = NOW + 84 * HOUR;
    read(&mut l, &p, "claude-week", 60, end, NOW);
    read(&mut l, &p, "claude-short", 90, NOW + 4 * HOUR + 3500, NOW);
    read(&mut l, &p, "codex-primary", 25, end, NOW);
    read(&mut l, &p, "openai-grant", 40, NOW + 9 * DAY, NOW);
    let list = accounts(&p, &l, NOW + 60);
    let claude = one(&list, "Claude subscription");
    let week = limit(claude, "Weekly");
    assert_eq!(
        (&week["state"], &week["percent_left"]),
        (&json!("current"), &json!(60.0))
    );
    assert_eq!(
        (&week["resets_at"], &week["read_at"]),
        (&json!(end), &json!(NOW))
    );
    assert_eq!(
        (&week["lasts_until_reset"], &week["tightest"]),
        (&json!(true), &json!(true))
    );
    assert!(week["runs_out_at"].is_null() && week["help"].is_null());
    // Two minutes of five hours say nothing about a pace.
    assert!(limit(claude, "5 hours")["lasts_until_reset"].is_null());
    let codex = limit(one(&list, "Codex subscription"), "Weekly");
    assert_eq!(codex["lasts_until_reset"], false);
    assert_eq!(codex["runs_out_at"], NOW + 28 * HOUR);
    let credit = limit(one(&list, "OpenAI organization"), "Credit");
    assert_eq!(
        (&credit["ends_at"], &credit["resets_at"]),
        (&json!(NOW + 9 * DAY), &Value::Null)
    );
    assert!(credit["lasts_until_reset"].is_null());
    assert_eq!(one(&list, "Claude subscription")["state"], "ready");
    let grok = one(&list, "Grok subscription");
    assert_eq!(
        (&grok["state"], &grok["limits"][0]["state"]),
        (&json!("unread"), &json!("unread"))
    );
    assert_eq!(grok["limits"][0]["note"], "It was never read.");
    assert!(
        grok["limits"][0]["help"]
            .as_str()
            .unwrap()
            .contains("usage page")
    );

    // Ten minutes later nothing was read again, and then the periods end.
    let old = accounts(&p, &l, NOW + 600);
    let codex = limit(one(&old, "Codex subscription"), "Weekly");
    assert_eq!(
        (&codex["state"], &codex["percent_left"]),
        (&json!("old"), &json!(25.0))
    );
    assert_eq!(codex["help"], "Spool reads it again with the next refresh.");
    assert!(codex["lasts_until_reset"].is_null());
    let over = accounts(&p, &l, NOW + 10 * DAY);
    let codex = one(&over, "Codex subscription");
    assert_eq!(
        (&codex["state"], &codex["limits"][0]["percent_left"]),
        (&json!("started_over"), &Value::Null)
    );
    assert_eq!(one(&over, "OpenAI organization")["state"], "ended");
}

#[test]
fn what_starts_over_next_comes_first_and_the_rest_keeps_its_order() {
    let p = pool(json!({
        "windows":observed(&["claude-short","claude-week","codex-primary","grok-week","openai-grant"]),
        "groups":{
            "claude":{"billing":"subscription","windows":["claude-week","claude-short"]},
            "codex":{"billing":"subscription","windows":["codex-primary"]},
            "grok":{"billing":"subscription","windows":["grok-week"]},
            "openai":{"billing":"credit","windows":["openai-grant"]},
            "xai":{"billing":"api"}
        },
        "resources":{"claude":worker("claude","claude"),"codex":worker("codex","codex"),
            "grok":worker("grok","grok"),"openai":worker("openai","openai"),"xai":worker("xai","xai")}
    }));
    let mut l = Ledger::default();
    let (soon, later, end) = (NOW + 2 * HOUR, NOW + 4 * HOUR, NOW + 9 * DAY);
    read(&mut l, &p, "claude-week", 60, NOW + 84 * HOUR, NOW);
    read(&mut l, &p, "claude-short", 90, later, NOW);
    read(&mut l, &p, "codex-primary", 25, soon, NOW);
    read(&mut l, &p, "openai-grant", 40, end, NOW);
    let by_reset = |at: u64| by_reset(&json!({"as_of":at,"accounts":accounts(&p, &l, at)}));
    assert_eq!(
        by_reset(NOW + 60),
        json!([
            {"id":"codex","name":"Codex subscription","limit":"Weekly","state":"current",
                "percent_left":25.0,"resets_at":soon},
            {"id":"claude","name":"Claude subscription","limit":"5 hours","state":"current",
                "percent_left":90.0,"resets_at":later},
            {"id":"openai","name":"OpenAI organization","limit":"Credit","state":"current",
                "percent_left":40.0,"ends_at":end},
            {"id":"grok","name":"Grok subscription","limit":"Weekly","state":"unread"},
            {"id":"xai","name":"xAI organization"}
        ])
    );
    // All that was read is over, and nobody knows what comes next.
    let old = by_reset(NOW + 10 * DAY);
    let ids: Vec<_> = old
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["id"])
        .collect();
    assert_eq!(ids, ["claude", "codex", "grok", "openai", "xai"]);
    // A credit that has ended does not start over.
    assert_eq!(
        old[3],
        json!({"id":"openai","name":"OpenAI organization","limit":"Credit","state":"ended",
            "ended_at":end})
    );
}

#[test]
fn a_credit_that_somebody_entered_shows_its_dollars() {
    let window = "anthropic-grant";
    let mut p = pool(json!({"windows":observed(&[window]),
        "groups":{"mac":{"billing":"local"}},"resources":{"mac":worker("mac","local")}}));
    let row = |p: &Pool, credit: Value, at: u64, keys: bool| {
        let mut l = Ledger::default();
        let credit = serde_json::from_value(credit).unwrap();
        l.usage.enter(p, window, credit, NOW).unwrap();
        one(&accounts_with(p, &l, at, keys), "Anthropic organization").clone()
    };
    let end = NOW + 28 * DAY;
    let credit =
        json!({"left":150_000_000,"of":200_000_000,"ends_at":end,"said_at":NOW,"monthly":true});
    let mut blocked = credit.clone();
    blocked["blocked"] = json!([NOW + 9 * DAY, "its own spending limit"]);

    let fine = row(&p, credit.clone(), NOW + 600, false);
    let limit = &fine["limits"][0];
    assert_eq!(
        (&limit["dollars_left"], &limit["dollars"], &limit["ends_at"]),
        (&json!(150.0), &json!(200.0), &json!(end))
    );
    // It does not grow old. Its key is missing, and that is the next step.
    assert_eq!(
        (&limit["state"], &limit["read_at"]),
        (&json!("current"), &json!(NOW))
    );
    assert_eq!(
        (&fine["state"], &fine["fix"]),
        (&json!("needs_key"), &json!("key"))
    );
    assert!(fine["never_read"].is_null() && limit["estimated"].is_null());

    let shut = row(&p, blocked.clone(), NOW + 600, true);
    let limit = &shut["limits"][0];
    assert_eq!(
        (&limit["state"], &limit["resets_at"], &limit["note"]),
        (
            &json!("blocked"),
            &json!(NOW + 9 * DAY),
            &json!("What blocks it: its own spending limit.")
        )
    );
    assert_eq!(
        turns(limit),
        Some(("ends_at", end)),
        "not when the block ends"
    );
    let open = row(&p, blocked, NOW + 10 * DAY, true);
    assert_eq!(open["limits"][0]["state"], "current");
    assert_eq!(open["note"], "No agent of this pool uses it.");
    let over = row(&p, credit.clone(), end, true);
    assert_eq!(over["limits"][0]["state"], "ended");
    assert_eq!(over["limits"][0]["dollars_left"], 0.0);
    let note = over["limits"][0]["note"].as_str().unwrap();
    assert!(note.starts_with("The next one has come."), "{note}");
    assert_eq!(
        (&over["fix"], &over["limits"][0]["monthly"]),
        (&json!("credit"), &json!(true))
    );
    // Of one with nothing left the page may not say when it ends.
    let empty = json!({"left":0,"of":200_000_000,"said_at":NOW});
    for at in [NOW + 600, NOW + 400 * DAY] {
        // A key would not help now.
        let gone = row(&p, empty.clone(), at, false);
        let limit = &gone["limits"][0];
        assert_eq!(
            [&gone["state"], &gone["fix"], &limit["ends_at"]],
            [&json!("used_up"), &json!("credit"), &Value::Null]
        );
        let note = limit["note"].as_str().unwrap();
        assert!(note.starts_with("When the next credit comes"), "{note}");
    }
    let mut again = credit.clone();
    (again["left"], again["next"]) = (json!(0), json!(400_000_000));
    let gone = row(&p, again.clone(), NOW + 600, false);
    let limit = &gone["limits"][0];
    assert_eq!(
        [&limit["next_dollars"], &limit["next_at"], &limit["ends_at"]],
        [&json!(400.0), &json!(end), &Value::Null]
    );
    assert_eq!(turns(limit), Some(("resets_at", end)), "the next one comes");
    let come = row(&p, again, end, false);
    assert_eq!([&come["state"], &come["fix"]], ["ended", "credit"]);

    let group = json!({"billing":"credit","slots":1,"limit":u32::MAX,"windows":[window]});
    p.groups
        .insert("anthropic".into(), serde_json::from_value(group).unwrap());
    p.resources.insert(
        "api".into(),
        serde_json::from_value(worker("anthropic", "anthropic")).unwrap(),
    );
    assert_eq!(row(&p, credit, NOW + 600, true)["state"], "ready");
}

#[test]
fn what_is_used_up_stays_so_until_it_starts_over() {
    let p = pool(json!({
        "windows":observed(&["claude-week","fable"]),
        "groups":{"claude":{"billing":"subscription","windows":["claude-week"]}},
        "resources":{"claude":worker("claude","claude"),
            "fable":{"group":"claude","command":["work"],"windows":["fable"],"units":1,"context_bytes":4096}}
    }));
    let mut l = Ledger::default();
    read(&mut l, &p, "claude-week", 50, NOW + 2 * DAY, NOW);
    read(&mut l, &p, "fable", 0, NOW + 2 * DAY, NOW);
    let list = accounts(&p, &l, NOW + 60);
    let claude = &list[0];
    // The plan goes on when one model has nothing left.
    assert_eq!(claude["state"], "ready");
    let fable = limit(claude, "Fable weekly");
    assert_eq!(
        (&fable["state"], &fable["runs_out_at"]),
        (&json!("used_up"), &Value::Null)
    );
    assert_eq!(limit(claude, "Weekly")["tightest"], true);
    read(&mut l, &p, "claude-week", 0, NOW + 2 * DAY, NOW + 120);
    for (at, state) in [
        (NOW + 200, "used_up"),
        (NOW + DAY, "used_up"),
        (NOW + 2 * DAY, "started_over"),
    ] {
        assert_eq!(accounts(&p, &l, at)[0]["state"], state);
    }
}

#[test]
fn the_credit_of_duet_is_an_account_of_its_own() {
    let p = pool(json!({
        "windows":observed(&["claude-week","duet-day","duet-week"]),
        "groups":{"claude":{"billing":"subscription","windows":["claude-week"]}},
        "resources":{"claude":{"group":"claude","command":["work"],"units":1,"context_bytes":4096,
            "windows":["duet-day"]}}
    }));
    let mut l = Ledger::default();
    let never = accounts(&p, &l, NOW);
    let duet = one(&never, "Claude Duet");
    assert_eq!(
        (&duet["kind"], &duet["state"]),
        (&json!("Persistent agent"), &json!("unread"))
    );
    assert_eq!(duet["workers"], json!(["claude"]));
    assert!(
        limit(duet, "Weekly credit")["help"]
            .as_str()
            .unwrap()
            .contains("Google Chrome")
    );

    // Before its first use the page shows no end for the 24 hours.
    read(&mut l, &p, "duet-day", 100, NOW + 900, NOW);
    read(&mut l, &p, "duet-week", 87, NOW + 3 * DAY, NOW);
    let list = accounts(&p, &l, NOW + 60);
    let day = limit(one(&list, "Claude Duet"), "24-hour credit");
    assert_eq!(
        (&day["percent_left"], &day["resets_at"]),
        (&json!(100.0), &Value::Null)
    );
    assert_eq!(
        day["note"],
        "It has not started. Its time begins with the first request."
    );
    assert!(day["lasts_until_reset"].is_null());
    assert_eq!(one(&list, "Claude Duet")["state"], "ready");
    // They have not started over when that reading gets old.
    let later = accounts(&p, &l, NOW + HOUR);
    let day = limit(one(&later, "Claude Duet"), "24-hour credit");
    assert_eq!(
        (&day["state"], &day["percent_left"]),
        (&json!("old"), &json!(100.0))
    );
    // Then they have one.
    read(&mut l, &p, "duet-day", 99, NOW + DAY, NOW + 120);
    let day = accounts(&p, &l, NOW + 130);
    let day = limit(one(&day, "Claude Duet"), "24-hour credit");
    assert_eq!(
        (&day["resets_at"], &day["note"]),
        (&json!(NOW + DAY), &Value::Null)
    );

    // What was in the way is said as long as the numbers are old.
    let why = "Google Chrome is closed.".to_owned();
    l.claude_page = Some(Missed { at: NOW + 200, why });
    let list = accounts(&p, &l, NOW + HOUR);
    let duet = one(&list, "Claude Duet");
    assert_eq!(
        limit(duet, "Weekly credit")["help"],
        "Google Chrome is closed."
    );
    assert!(
        duet["about"]
            .as_str()
            .unwrap()
            .contains("The offer ends on January 8, 2027.")
    );
    let after = accounts(&p, &l, DUET_OFFER);
    assert!(
        !one(&after, "Claude Duet")["about"]
            .as_str()
            .unwrap()
            .contains("promotional")
    );
}

#[test]
fn every_persistent_agent_can_be_listed_and_waits_for_nothing() {
    let plan = json!({"billing":"subscription"});
    let p = pool(json!({"groups":{
        "instinct":plan, "grok-bot":plan, "devin-bot":plan, "meta-muse":plan
    },"resources":{}}));
    let list = accounts(&p, &Ledger::default(), NOW);
    assert_eq!(
        labels(&list),
        [
            "Instinct | Persistent agent | - | Instinct | instinct | ",
            "Grok Bot | Persistent agent | - | xAI | grokbot | ",
            "Devin Bot | Persistent agent | - | Cognition | devin-bot | ",
            "Meta Muse | Persistent agent | - | Meta | muse | ",
        ]
    );
    for row in list.as_array().unwrap() {
        assert_eq!(row["state"], "no_limit", "{row:#}");
        assert!(row["never_read"].is_null(), "{row:#}");
    }
}

#[test]
fn each_teammate_is_an_account_and_says_what_it_draws_from() {
    let p = pool(json!({
        "windows":{"duet-day":{"kind":"observed","limit":100,"max_age_seconds":3600}},
        "groups":{"devin":{"billing":"subscription"},"dot":{"billing":"subscription"}},
        "resources":{"devin":worker("devin", "devin")},
    }));
    let team = json!({
        "dot":{"kind":"chatgpt-dot","state":"working","checked_at":NOW},
        "second":{"kind":"dot","state":"idle","checked_at":NOW},
        "duet":{"kind":"claude-duet","state":"waits","checked_at":NOW},
        "dev":{"kind":"devin-bot","state":"unseen","checked_at":NOW},
        "grok":{"kind":"grok-bot","state":"unseen"},
        "own":{"kind":"codex","name":"Night shift","mark":"codex","state":"idle","checked_at":NOW},
    });
    let list = with(&p, &Ledger::default(), NOW, true, &team);
    let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
    let rows = list.as_array().unwrap().iter().map(|a| {
        let all = [
            &a["id"],
            &a["name"],
            &a["kind"],
            &a["teammate"]["state"],
            &a["uses"],
            &a["fix"],
        ];
        all.map(text).join(" | ")
    });
    assert_eq!(
        rows.collect::<Vec<_>>(),
        [
            "devin | Devin | Subscription | - | - | -",
            "claude-duet | Claude Duet | Persistent agent | waits | - | -",
            "@second | OpenAI Dot (@second) | Persistent agent | idle | - | -",
            "chatgpt-dot | OpenAI Dot | Persistent agent | working | - | -",
            "grok-bot | Grok Bot | Persistent agent | unseen | grok | refresh",
            "devin-bot | Devin Bot | Persistent agent | unseen | devin | -",
            "@own | Night shift | Persistent agent | idle | - | -",
        ]
    );
    assert_eq!(one(&list, "Claude Duet")["limits"][0]["id"], "duet-day");
    // What a person has to do once stands only where nothing was seen of it.
    let needs = |name: &str| one(&list, name)["note"].is_string();
    assert!(needs("Devin Bot") && !needs("OpenAI Dot") && !needs("Grok Bot"));
}

#[test]
fn a_dot_has_no_limit_to_read_and_says_what_counts_instead() {
    let of = |group: &str, resources: Value| {
        let plan = json!({"billing":"subscription"});
        let p = pool(json!({"groups":{group:plan},"resources":resources}));
        accounts(&p, &Ledger::default(), NOW)
    };
    // Nobody here has to work through it. The person who has one can still list it.
    for group in ["dot", "openai-dot", "chatgpt-dot"] {
        let list = of(group, json!({}));
        let dot = one(&list, "OpenAI Dot");
        assert_eq!(
            labels(&list),
            ["OpenAI Dot | Persistent agent | - | OpenAI | chatgpt-dot | "]
        );
        assert_eq!(dot["state"], "no_limit");
        // Nothing it left itself says that it is there, so this says what it needs.
        assert_eq!(dot["fix"], "agent");
        assert!(dot["note"].as_str().unwrap().contains("GitHub"), "{dot:#}");
        let about = dot["about"].as_str().unwrap();
        for part in ["Codex or ChatGPT Work", "in a day", "OpenAI chooses"] {
            assert!(about.contains(part), "{about}");
        }
        assert!(!about.contains("Duet"), "{about}");
    }
    let work = json!({"group":"dot","command":["bridge"],"units":1,"context_bytes":4096});
    let mut off = work.clone();
    off["disabled"] = json!(true);
    let state = |r: Value| one(&of("dot", json!({"helper":r})), "OpenAI Dot")["state"].clone();
    assert_eq!(state(work), "no_limit");
    assert_eq!(state(off), "off");
}

#[test]
fn a_count_of_spool_is_never_taken_for_what_a_plan_holds() {
    let p = pool(json!({
        "windows":{"day":{"kind":"periodic","limit":10,"seconds":DAY,"anchor":0},
            "slow":{"kind":"rolling","limit":10,"seconds":HOUR},
            "promo-credit":{"kind":"expires","limit":4,"expires_at":NOW + DAY}},
        "groups":{
            "devin":{"billing":"subscription","limit":400},
            "grok":{"billing":"subscription","windows":["day"],"limit":5},
            "promo":{"billing":"credit","windows":["promo-credit"]},
            "acme":{"billing":"api","windows":["slow"]},
            "free":{"billing":"subscription"},
            "openai":{"billing":"credit","expires_at":NOW},
            "here":{"billing":"local","limit":9},"shed":{"billing":"local","limit":0}
        },
        "resources":{"devin":worker("devin","devin"),"grok":worker("grok","grok"),
            "promo":{"group":"promo","command":["work"],"units":1,"context_bytes":4096},
            "acme":{"group":"acme","command":["work"],"units":1,"context_bytes":4096},
            "openai":worker("openai","openai"),
            "free":{"group":"free","command":["work"],"units":1,"context_bytes":4096},
            "local":{"group":"here","command":["work"],"units":1,"context_bytes":4096},
            "away":{"group":"shed","command":["work"],"units":1,"context_bytes":4096,"host":"shed"}}
    }));
    let mut l = Ledger::default();
    l.spent.insert("devin".into(), 20);
    let list = accounts(&p, &l, NOW);
    let own = &one(&list, "Devin")["limits"][0];
    assert_eq!(
        (&own["name"], &own["counted_by_spool"]),
        (&json!("Your limit for Spool"), &json!(true))
    );
    assert_eq!(
        (&own["units_left"], &own["units"], &own["percent_left"]),
        (&json!(380), &json!(400), &json!(95.0))
    );
    // Where the limit of the plan is known, nobody asks for a second one, until that is used up.
    let grok = one(&list, "Grok subscription");
    assert_eq!(limit(grok, "Daily")["tightest"], true);
    assert_eq!(grok["limits"].as_array().unwrap().len(), 1);
    l.spent.insert("grok".into(), 5);
    let grok = accounts(&p, &l, NOW);
    let grok = one(&grok, "Grok subscription");
    assert_eq!(
        (
            &grok["state"],
            &limit(grok, "Your limit for Spool")["tightest"]
        ),
        (&json!("used_up"), &json!(true))
    );
    let promo = one(&list, "Promo");
    assert_eq!(limit(promo, "Credit")["ends_at"], NOW + DAY);
    assert_eq!(limit(promo, "Credit")["units_left"], 4);
    assert!(limit(one(&list, "Acme"), "Slow")["resets_at"].is_null());
    let ended = one(&list, "OpenAI organization");
    assert_eq!(
        (&ended["state"], &ended["limits"][0]["ends_at"]),
        (&json!("ended"), &json!(NOW))
    );
    // Nothing is known here, and that is said.
    let free = one(&list, "Free");
    assert_eq!(
        (&free["limits"], &free["state"]),
        (&json!([]), &json!("no_reading"))
    );
    assert!(
        free["note"]
            .as_str()
            .unwrap()
            .starts_with("Nothing in this pool reads")
    );
    // A computer of one's own has a count only when it stops the work.
    assert_eq!(one(&list, "This computer")["limits"], json!([]));
    assert_eq!(one(&list, "shed")["state"], "used_up");
}

#[test]
fn the_limit_of_an_agent_in_the_cloud_is_not_the_one_of_its_account() {
    let cloud = json!({"group":"devin-cloud","command":["python3","cloud.py","devin"],"units":1,
        "context_bytes":4096,"probe":true,"target":{"kind":"hosted_session","provider":"devin"}});
    let mut devin = json!({"billing":"subscription","windows":["devin-week"]});
    let of = |devin: &Value, desk: &Value, spent: [u64; 2], left: Option<u16>| {
        let p = pool(json!({
            "windows":observed(&["devin-week"]),
            "groups":{"devin":devin,
                "devin-cloud":{"billing":"credit","limit":3,"windows":["devin-week"]}},
            "resources":{"devin":desk,"devin-cloud":cloud}
        }));
        let mut l = Ledger::default();
        for (group, n) in ["devin", "devin-cloud"].into_iter().zip(spent) {
            l.spent.insert(group.into(), n);
        }
        if let Some(left) = left {
            read(&mut l, &p, "devin-week", left, NOW + 4 * DAY, NOW);
        }
        one(&accounts(&p, &l, NOW), "Devin").clone()
    };
    let named = |account: &Value| {
        let limits = account["limits"].as_array().unwrap().iter();
        limits.map(|l| l["name"].clone()).collect::<Vec<_>>()
    };
    let desk = worker("devin", "devin");
    // It has started its three sessions. The one on this computer goes on.
    let account = of(&devin, &desk, [9, 3], Some(70));
    assert_eq!(account["state"], "ready", "{account:#}");
    assert_eq!(named(&account), ["Weekly"]);
    assert_eq!(limit(&account, "Weekly")["tightest"], true);
    // Also where nothing says what is left of the plan.
    assert_eq!(named(&of(&devin, &desk, [9, 3], None)), ["Weekly"]);
    // With a limit for both, the account has the one that still holds work back.
    devin["limit"] = json!(10);
    assert_eq!(named(&of(&devin, &desk, [9, 3], Some(70))), ["Weekly"]);
    let account = of(&devin, &desk, [9, 3], None);
    assert_eq!(limit(&account, "Your limit for Spool")["units_left"], 1);
    // Nothing of it works any more once both are used up, or the other one is off.
    let mut off = desk.clone();
    off["disabled"] = json!(true);
    for (desk, spent) in [(&desk, 10), (&off, 0)] {
        let account = of(&devin, desk, [spent, 3], Some(70));
        assert_eq!(account["state"], "used_up", "{account:#}");
        assert_eq!(limit(&account, "Your limit for Spool")["tightest"], true);
    }
}

#[test]
fn a_cloud_cap_does_not_replace_nested_windows_or_an_independent_account() {
    let mut fable = worker("claude", "claude");
    fable["windows"] = json!(["fable"]);
    let mut config = json!({
        "windows":observed(&["claude-week","claude-short","fable","claude-2-week"]),
        "groups":{
            "claude":{"billing":"subscription","windows":["claude-week","claude-short"]},
            "claude-cloud":{"billing":"credit","limit":3,"expires_at":NOW,"windows":["claude-week","claude-short"]},
            "claude-2":{"billing":"subscription","name":"Other Claude","windows":["claude-2-week"]}
        },
        "resources":{"claude":worker("claude","claude"),"fable":fable,
            "cloud":{"group":"claude-cloud","command":["python3","cloud.py","claude"],"units":1,
                "context_bytes":4096,"probe":true,"target":{"kind":"hosted_session","provider":"claude"}},
            "other":worker("claude-2","claude")}
    });
    let show = |config: &Value, shared: Option<u16>| {
        let p = pool(config.clone());
        let mut l = Ledger::default();
        read(&mut l, &p, "claude-2-week", 62, NOW + 5 * DAY, NOW);
        if let Some(short) = shared {
            read(&mut l, &p, "claude-week", 70, NOW + 4 * DAY, NOW);
            read(&mut l, &p, "claude-short", short, NOW + HOUR, NOW);
            if p.windows.contains_key("fable") {
                read(&mut l, &p, "fable", 0, NOW + 3 * DAY, NOW);
            }
        }
        accounts(&p, &l, NOW)
    };
    let get = |list: &Value| one(list, "Claude subscription").clone();
    let other = |list: &Value| one(list, "Other Claude").clone();
    let known = show(&config, Some(40));
    let claude = get(&known);
    assert_eq!(claude["state"], "ready");
    assert_eq!(limit(&claude, "5 hours")["percent_left"], 40.0);
    assert_eq!(limit(&claude, "5 hours")["tightest"], true);
    assert_eq!(limit(&claude, "Weekly")["percent_left"], 70.0);
    assert_eq!(limit(&claude, "Fable weekly")["only_for"], json!(["fable"]));
    assert_eq!(limit(&claude, "Fable weekly")["state"], "used_up");
    assert_eq!(claude["limits"].as_array().unwrap().len(), 3);
    let separate = other(&known);
    assert_eq!(limit(&separate, "Weekly")["percent_left"], 62.0);
    assert_eq!(separate["groups"], json!(["claude-2"]));
    // A shared exhausted short window still holds back every agent on this account.
    let exhausted = show(&config, Some(0));
    assert_eq!(get(&exhausted)["state"], "used_up");
    assert_eq!(other(&exhausted), separate);
    // An uncapped route is not a provider reading, and an expired cloud cap is not one either.
    let unread = get(&show(&config, None));
    assert_eq!(unread["state"], "unread");
    assert!(limit(&unread, "Weekly")["percent_left"].is_null());
    // Known model-only readings stay visible even when all their workers are off.
    let mut only_cloud = config.clone();
    only_cloud["resources"]["claude"]["disabled"] = json!(true);
    only_cloud["resources"]["fable"]["disabled"] = json!(true);
    let shown = show(&only_cloud, Some(40));
    let ended = get(&shown);
    let disabled_model = limit(&ended, "Fable weekly");
    assert_eq!(limit(&ended, "Your limit for Spool")["tightest"], true);
    assert_eq!(disabled_model["state"], "used_up");
    assert_eq!(disabled_model["percent_left"], 0.0);
    assert_eq!(disabled_model["only_for"], json!(["fable"]));
    assert!(disabled_model["tightest"].is_null());
    assert_eq!(limit(&ended, "Weekly")["percent_left"], 70.0);
    assert_eq!(limit(&ended, "5 hours")["percent_left"], 40.0);
    assert_eq!(ended["state"], "ended");
    assert_eq!(ended["workers"], json!(["cloud"]));
    assert_eq!(other(&shown), separate);
    // A disabled, uncapped route cannot hide the only active group's expired own allowance.
    // Separate expiry-only case: no model-specific window participates.
    config["resources"]["claude"]["disabled"] = json!(true);
    config["resources"].as_object_mut().unwrap().remove("fable");
    config["windows"].as_object_mut().unwrap().remove("fable");
    let ended = get(&show(&config, Some(40)));
    let own = limit(&ended, "Your limit for Spool");
    assert_eq!(own["state"], "ended");
    assert_eq!(own["percent_left"], 0.0);
    assert_eq!(own["ends_at"], NOW);
    assert_eq!(own["tightest"], true);
    assert_eq!(ended["state"], "ended");
}

#[test]
fn a_disabled_model_reading_does_not_stand_for_the_active_account() {
    let mut fable = worker("claude", "claude");
    fable["windows"] = json!(["fable"]);
    fable["disabled"] = json!(true);
    let mut config = json!({
        "windows":observed(&["fable"]),
        "groups":{"claude":{"billing":"subscription"}},
        "resources":{"claude":worker("claude","claude"),"fable":fable}
    });
    let show = |config: &Value, known: bool| {
        let p = pool(config.clone());
        let mut l = Ledger::default();
        if known {
            read(&mut l, &p, "fable", 0, NOW + DAY, NOW);
        }
        one(&accounts(&p, &l, NOW), "Claude subscription").clone()
    };
    let account = show(&config, true);
    assert_eq!(account["state"], "no_reading");
    let scoped = limit(&account, "Fable weekly");
    assert_eq!(scoped["only_for"], json!(["fable"]));
    assert_eq!(scoped["state"], "used_up");
    assert!(scoped["tightest"].is_null());
    let unknown = show(&config, false);
    assert_eq!(unknown["state"], "no_reading");
    assert!(unknown["limits"].as_array().unwrap().is_empty());
    // A number set by the user is not masked by this unrelated provider reading.
    config["groups"]["claude"]["limit"] = json!(3);
    let capped = show(&config, true);
    let own = limit(&capped, "Your limit for Spool");
    assert_eq!(own["state"], "current");
    assert_eq!(own["tightest"], true);
    assert_eq!(limit(&capped, "Fable weekly")["only_for"], json!(["fable"]));
}

#[test]
fn an_account_nobody_can_use_says_why() {
    let mut off = worker("grok", "grok");
    off["disabled"] = json!(true);
    let mut read_but_off = worker("codex", "codex");
    read_but_off["disabled"] = json!(true);
    let p = pool(json!({
        "windows":observed(&["claude-week","grok-week","codex-primary"]),
        "groups":{
            "claude":{"billing":"subscription","windows":["claude-week"]},
            "grok":{"billing":"subscription","windows":["grok-week"]},
            "codex":{"billing":"subscription","windows":["codex-primary"]},
            "here":{"billing":"local"},"shed":{"billing":"local"},"attic":{"billing":"local"}
        },
        "resources":{
            "claude":worker("claude","claude"),"opus":worker("claude","claude"),"grok":off,"codex":read_but_off,
            "local":worker("here","local"),
            "shed":{"group":"shed","command":["work"],"host":"shed","units":1,"context_bytes":4096},
            "attic":{"group":"attic","command":["work"],"host":"attic","units":1,"context_bytes":4096}
        }
    }));
    let mut l = Ledger::default();
    read(&mut l, &p, "claude-week", 80, NOW + DAY, NOW);
    read(&mut l, &p, "codex-primary", 70, NOW + DAY, NOW);
    let usage = meter::snapshot(&p, &l, NOW, Default::default()).unwrap();
    let seen = json!({
        "local":{"observation":{"state":"available","evidence":"model_listed"}},
        "shed":{"observation":{"state":"unavailable","evidence":"server_unreachable"}},
        "opus":{"observation":{"state":"unavailable","evidence":"signed_out"}}
    });
    let states = |out: &[&str]| -> Vec<_> {
        let out = out.iter().map(|id| (*id).to_owned()).collect();
        let list = list(&p, &l, &usage, &out, &seen, &|_| true, &Value::Null);
        let rows = list.as_array().unwrap().iter();
        rows.map(|a| {
            format!(
                "{} {}",
                a["name"].as_str().unwrap(),
                a["state"].as_str().unwrap()
            )
        })
        .collect()
    };
    let rest = [
        "Codex subscription ready",
        "Grok subscription off",
        "This computer ready",
        "attic unchecked",
        "shed offline",
    ];
    assert_eq!(
        states(&[]),
        [&["Claude subscription ready"][..], &rest].concat()
    );
    assert_eq!(
        states(&["claude"]),
        [&["Claude subscription signed_out"][..], &rest].concat()
    );

    l.cooldowns.insert("claude".into(), NOW + 300);
    let paused = accounts(&p, &l, NOW);
    let claude = one(&paused, "Claude subscription");
    assert_eq!(
        (&claude["state"], &claude["paused_until"]),
        (&json!("paused"), &json!(NOW + 300))
    );
}

#[test]
fn what_was_never_read_keeps_its_place_and_says_what_helps() {
    let mut glm = worker("glm", "glm");
    glm["env"] = json!(["HOME", "ZAI_CODING_PLAN_KEY"]);
    glm["disabled"] = json!(true);
    let mut anthropic = worker("anthropic", "anthropic");
    anthropic["env"] = json!(["ANTHROPIC_API_KEY"]);
    let p = pool(json!({
        "windows":observed(&["codex-primary","google-week","grok-week","duet-week","glm-week",
            "openai-grant","anthropic-grant","kimi-week"]),
        "groups":{
            "codex":{"billing":"subscription","windows":["codex-primary"]},
            "agy":{"billing":"subscription","windows":["google-week"]},
            "grok":{"billing":"subscription","limit":50},
            "glm":{"billing":"subscription","windows":["glm-week"]},
            "anthropic":{"billing":"credit","windows":["anthropic-grant"]},
            "here":{"billing":"local"},"attic":{"billing":"local"}
        },
        "resources":{"codex":worker("codex","codex"),"agy":worker("agy","agy"),"grok":worker("grok","grok"),
            "glm":glm,"anthropic":anthropic,"local":worker("here","local"),
            "old":{"group":"attic","command":["work"],"units":1,"context_bytes":4096,"disabled":true}},
        "collectors":{"agy":{"command":["read"],"windows":["google-week"]}}
    }));
    let mut l = Ledger::default();
    read(&mut l, &p, "codex-primary", 70, NOW + DAY, NOW);
    read(&mut l, &p, "anthropic-grant", 60, NOW + DAY, NOW);
    let usage = meter::snapshot(&p, &l, NOW, Default::default()).unwrap();
    let rows = |has: &[&str]| -> Vec<String> {
        let has = |key: &str| has.contains(&key);
        let list = list(
            &p,
            &l,
            &usage,
            &Default::default(),
            &Value::Null,
            &has,
            &Value::Null,
        );
        let text = |value: &Value| value.as_str().unwrap_or("-").to_owned();
        let rows = list.as_array().unwrap().iter();
        rows.map(|a| {
            [&a["name"], &a["state"], &a["fix"], &a["needs_key"]]
                .map(text)
                .join(" | ")
        })
        .collect()
    };
    // A count of Spool is no reading of the plan, and a computer that is off is no account.
    assert_eq!(
        rows(&[]),
        [
            "Codex subscription | ready | - | -",
            "Grok subscription | unread | page | -",
            "Antigravity | unread | refresh | -",
            "GLM Lite | needs_key | key | ZAI_CODING_PLAN_KEY",
            "Kimi Code | unread | program | -",
            "Claude Duet | unread | offers | -",
            "OpenAI organization | unread | credit | -",
            "Anthropic organization | needs_key | key | ANTHROPIC_API_KEY",
            "This computer | unchecked | - | -",
        ]
    );
    let ready = rows(&["ANTHROPIC_API_KEY", "ZAI_CODING_PLAN_KEY"]);
    assert_eq!(ready[7], "Anthropic organization | ready | - | -");
    assert_eq!(ready[3], "GLM Lite | off | turn_on | -");
}

#[test]
fn an_organization_that_signs_in_needs_no_key() {
    let mut anthropic = worker("anthropic", "claude");
    let command = anthropic["command"].as_array_mut().unwrap();
    command.extend(["--console", "~/made-up"].map(|word| json!(word)));
    let p = pool(json!({
        "windows":observed(&["anthropic-grant"]),
        "groups":{"anthropic":{"billing":"credit","windows":["anthropic-grant"]}},
        "resources":{"anthropic":anthropic}
    }));
    let mut l = Ledger::default();
    read(&mut l, &p, "anthropic-grant", 60, NOW + DAY, NOW);
    let usage = meter::snapshot(&p, &l, NOW, Default::default()).unwrap();
    let row = |evidence: &str| {
        let seen = json!({"anthropic":{"observation":{"state":"unavailable","evidence":evidence}}});
        let out = Default::default();
        let list = list(&p, &l, &usage, &out, &seen, &|_| false, &Value::Null);
        let row = one(&list, "Anthropic organization");
        ["state", "fix", "needs_key"].map(|key| row[key].as_str().unwrap_or("-").to_owned())
    };
    assert_eq!(row("none"), ["ready", "-", "-"]);
    assert_eq!(row("signed_out"), ["signed_out", "sign_in", "-"]);
}
