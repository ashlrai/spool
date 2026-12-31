//! Exercise the public JSON Schemas that agents use before submitting work.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn schema(kind: &str) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["schema", kind])
        .output()
        .unwrap();
    assert!(output.status.success(), "spool schema {kind} failed");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn check_bounds(kind: &str, expected: &[(&str, u64)]) {
    let schema = schema(kind);
    let mut errors = Vec::new();
    for &(path, bound) in expected {
        let actual = schema.pointer(path).and_then(Value::as_u64);
        if actual != Some(bound) {
            errors.push(format!("{path} expected {bound}, got {actual:?}"));
        }
    }
    assert!(
        errors.is_empty(),
        "spool schema {kind}\n{}",
        errors.join("\n")
    );
}

#[test]
fn pool_limits_match_worker_admission() {
    check_bounds(
        "pool",
        &[
            ("/properties/check_inside/minItems", 1),
            ("/$defs/Resource/properties/command/minItems", 1),
            ("/$defs/Collector/properties/command/minItems", 1),
            ("/$defs/Collector/properties/windows/minItems", 1),
            ("/$defs/Group/properties/slots/minimum", 1),
            ("/$defs/Resource/properties/units/minimum", 1),
            ("/$defs/Resource/properties/context_bytes/minimum", 1),
            ("/$defs/Action/properties/readers/maxItems", 16),
            ("/$defs/Resource/properties/apps/maxItems", 32),
        ],
    );
}

#[test]
fn the_label_for_issues_is_as_long_as_github_allows() {
    let label = |bound: &str| format!("/properties/issues/{bound}");
    let (min, max) = (label("minLength"), label("maxLength"));
    check_bounds("improvement", &[(&min, 1), (&max, 50)]);
}

#[test]
fn no_more_than_32_jobs_wait_for_others() {
    check_bounds("improvement", &[("/properties/offer/maximum", 32)]);
}

#[test]
fn mission_limits_match_snapshot_validation() {
    check_bounds(
        "mission",
        &[
            ("/properties/verify/minItems", 1),
            ("/$defs/Guard/properties/verify/minItems", 1),
            ("/properties/budget/minimum", 1),
            ("/properties/files/minItems", 1),
            ("/properties/files/maxItems", 512),
            ("/properties/writable/minItems", 1),
            ("/properties/guards/maxItems", 32),
        ],
    );
}

#[test]
fn experiment_requires_samples_in_both_splits() {
    check_bounds(
        "experiment",
        &[
            ("/properties/minimum_per_family/minimum", 1),
            ("/properties/train/minItems", 1),
            ("/properties/test/minItems", 1),
        ],
    );
}

#[test]
fn cycle_requires_version_one_experiments_and_follow_up_work() {
    check_bounds(
        "cycle",
        &[
            ("/properties/version/minimum", 1),
            ("/properties/version/maximum", 1),
            ("/properties/rounds/minItems", 1),
            ("/properties/work/minItems", 1),
        ],
    );
}

#[test]
fn observation_bounds_match_meter_admission() {
    check_bounds(
        "observation",
        &[
            ("/properties/version/minimum", 1),
            ("/properties/version/maximum", 1),
            ("/properties/windows/minProperties", 1),
            ("/$defs/Reading/properties/reset_at/minimum", 1),
            ("/$defs/Reading/properties/remaining_bps/maximum", 10000),
        ],
    );
}

#[test]
fn browser_profiles_require_nonempty_sources_and_window_maps() {
    check_bounds(
        "browser",
        &[
            ("/properties/sources/minProperties", 1),
            ("/$defs/Source/properties/windows/minProperties", 1),
        ],
    );
}

const ID: &str = "^[A-Za-z0-9_-]{1,96}$";

fn optional(owner: &Value, field: &str, kind: &str) {
    assert!(
        !owner["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k == field)
    );
    let types = owner["properties"][field]["type"].as_array().unwrap();
    assert_eq!(types.len(), 2);
    for t in [kind, "null"] {
        assert!(types.iter().any(|v| v == t), "missing {t} for {field}");
    }
}

#[test]
fn pool_maps_resource_references_and_actions_preserve_their_types() {
    let s = schema("pool");
    for (name, def, required) in [
        ("windows", "Window", false),
        ("collectors", "Collector", false),
        ("groups", "Group", true),
        ("resources", "Resource", true),
        ("actions", "Action", true),
    ] {
        let field = &s["properties"][name];
        assert_eq!(field["propertyNames"]["pattern"], ID, "{name}");
        assert_eq!(
            field["additionalProperties"]["$ref"],
            format!("#/$defs/{def}")
        );
        assert_eq!(
            field["minProperties"].as_u64().unwrap_or(0),
            u64::from(required)
        );
        assert_eq!(
            s["required"].as_array().unwrap().iter().any(|k| k == name),
            required
        );
    }
    assert_eq!(s["properties"]["default"]["pattern"], ID);
    let resource = &s["$defs"]["Resource"];
    let action = &s["$defs"]["Action"];
    let r = &resource["properties"];
    let a = &action["properties"];
    for field in [
        &r["group"],
        &r["env"]["items"],
        &a["readers"]["items"],
        &a["writer"],
    ] {
        assert_eq!(field["type"], "string");
        assert_eq!(field["pattern"], ID);
    }
    optional(resource, "host", "string");
    assert_eq!(r["host"]["pattern"], "^[A-Za-z0-9._][A-Za-z0-9._-]*$");
    assert_eq!(
        r["host"]["not"],
        json!({"type":"string","pattern":"^[Ll][Oo][Cc][Aa][Ll]$"})
    );
    assert_eq!(a["readers"]["uniqueItems"], true);
    optional(action, "max_attempts", "integer");
    assert_eq!(a["max_attempts"]["minimum"], 1);
    assert_eq!(a["max_attempts"]["maximum"], 8);
}

#[test]
fn mission_hint_text_policy_binding_and_batch_names_have_explicit_limits() {
    let m = schema("mission");
    let fields = &m["properties"];
    assert_eq!(fields["family"]["pattern"], ID);
    let hints = &fields["verify_hints"];
    assert_eq!(hints["propertyNames"]["pattern"], ID);
    assert_eq!(hints["maxProperties"], 32);
    assert_eq!(hints["additionalProperties"]["type"], "string");
    optional(&m, "verify_failure_line", "string");
    for (field, max) in [
        (&fields["goal"], 65536),
        (&hints["additionalProperties"], 448),
        (&fields["verify_failure_line"], 512),
    ] {
        assert_eq!(field["minLength"], 1);
        assert_eq!(field["maxLength"], max);
    }
    assert_eq!(
        schema("policy")["properties"]["pool_sha256"]["pattern"],
        "^[0-9a-f]{64}$"
    );
    let batch = schema("batch");
    let job = &batch["$defs"]["Job"];
    assert_eq!(batch["properties"]["jobs"]["items"]["$ref"], "#/$defs/Job");
    assert_eq!(job["properties"]["id"]["pattern"], "^[A-Za-z0-9_-]{1,94}$");
    optional(job, "action", "string");
    assert_eq!(job["properties"]["action"]["pattern"], ID);
}

#[test]
fn dashboard_names_and_observation_destinations_preserve_typed_values() {
    let b = schema("browser");
    let sources = &b["properties"]["sources"];
    let mut names: Vec<_> = sources["propertyNames"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["anthropic", "claude", "grok", "openai"]);
    assert_eq!(sources["additionalProperties"]["$ref"], "#/$defs/Source");
    let source = &b["$defs"]["Source"];
    for key in ["account", "grant"] {
        optional(source, key, "string");
        assert_eq!(source["properties"][key]["minLength"], 1);
        assert_eq!(source["properties"][key]["maxLength"], 128);
    }
    // Human-facing labels can contain spaces. Only the destination is an ID.
    let windows = &source["properties"]["windows"];
    assert!(windows.get("propertyNames").is_none());
    assert_eq!(windows["additionalProperties"]["type"], "string");
    assert_eq!(windows["additionalProperties"]["pattern"], ID);
    let sample = schema("observation");
    let windows = &sample["properties"]["windows"];
    assert_eq!(windows["propertyNames"]["pattern"], ID);
    assert_eq!(windows["additionalProperties"]["$ref"], "#/$defs/Reading");
}

// Pair the published shapes with actual CLI admission. No worker, checker,
// provider or registered browser is needed for any of these boundaries.
fn write(root: &Path, file: &str, value: &Value) {
    fs::write(root.join(file), value.to_string()).unwrap();
}

fn cli(root: &Path, args: &[&str], code: i32) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_spool"));
    if args == ["observe"] {
        cmd.stdin(fs::File::open(root.join("observation.json")).unwrap());
    }
    let out = cmd.args(args).current_dir(root).output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    if code == 0 {
        serde_json::from_slice(&out.stdout).unwrap()
    } else {
        Value::Null
    }
}

fn pool() -> Value {
    json!({"version":1, "default":"writer",
        "groups":{"solo":{"slots":1,"billing":"local","limit":5}},
        "resources":{"worker":{"group":"solo","host":null,"units":1,"context_bytes":131072,"command":["unused"]}},
        "actions":{"writer":{"writer":"worker","max_attempts":null}}
    })
}

fn mission() -> Value {
    json!({"version":1,"root":".","family":"repair","goal":"fix","budget":1,
           "files":["file"],"writable":["file"],"verify":["unused"],"timeout_ms":5000})
}

#[test]
fn rust_admits_maximum_names_host_and_text_but_rejects_overflow() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let key = format!("Aa_-{}", "9".repeat(92));
    let mut p = pool();
    p["resources"]["worker"]["env"] = json!([key]);
    let check_pool = |p: &Value, code| {
        write(root, "pool.json", p);
        cli(root, &["pool"], code);
    };
    check_pool(&p, 0);
    p["resources"]["worker"]["env"] = json!([format!("{key}x")]);
    check_pool(&p, 2);
    p["resources"]["worker"]["env"] = json!([]);
    for (host, code) in [
        ("_mac-1.local", 0),
        ("-option", 2),
        ("", 2),
        ("bad host", 2),
    ] {
        p["resources"]["worker"]["host"] = json!(host);
        check_pool(&p, code);
    }
    let mut p = pool();
    p["groups"][&key] = p["groups"]["solo"].clone();
    p["resources"][&key] = p["resources"]["worker"].clone();
    p["resources"][&key]["group"] = json!(key);
    p["actions"][&key] = json!({"readers":["worker"],"writer":key,"max_attempts":8});
    p["default"] = json!(key);
    check_pool(&p, 0);
    p["actions"][&key]["readers"] = json!(["worker", "worker"]);
    check_pool(&p, 2);
    for field in ["groups", "resources", "actions"] {
        let mut changed = pool();
        changed[field] = json!({});
        check_pool(&changed, 2);
    }
    check_pool(&pool(), 0);
    fs::write(root.join("file"), "input").unwrap();
    let mut m = mission();
    m["family"] = json!(key);
    m["goal"] = json!("a".repeat(65536));
    m["verify_hints"] = json!({&key:"x".repeat(448)});
    m["verify_failure_line"] = json!("x".repeat(512));
    let inspect = |m: &Value, code| {
        write(root, "mission.json", m);
        cli(root, &["queue", "inspect", "mission.json"], code);
    };
    inspect(&m, 0);
    // The schema counts characters, not bytes.
    m["goal"] = json!(format!("é{}", "a".repeat(65535)));
    inspect(&m, 0);
    for (field, invalid) in [
        ("family", json!(format!("{key}x"))),
        ("goal", json!("x".repeat(65537))),
        ("verify_hints", json!({&key:"x".repeat(449)})),
        ("verify_hints", json!({"bad name":"hint"})),
        ("verify_failure_line", json!("x".repeat(513))),
    ] {
        let mut changed = m.clone();
        changed[field] = invalid;
        inspect(&changed, 2);
    }
}

#[test]
fn rust_checks_the_actual_pool_digest_and_combined_batch_id() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    fs::write(root.join("file"), "input").unwrap();
    write(root, "mission.json", &mission());
    let p = cli(root, &["pool"], 0);
    let digest = p["pool_sha256"].as_str().unwrap();
    assert_eq!(digest.len(), 64);
    assert!(
        digest
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    let mut policy = json!({"version":1,"pool_sha256":digest,"routes":{"repair":"writer"}});
    let plan = ["plan", "mission.json", "--policy", "policy.json"];
    write(root, "policy.json", &policy);
    cli(root, &plan, 0);
    policy["pool_sha256"] = json!("A".repeat(64));
    write(root, "policy.json", &policy);
    cli(root, &plan, 2);

    for (prefix, len, action, code) in [
        ("x", 94, Value::Null, 0),
        ("x", 94, json!("writer"), 0),
        ("x", 95, Value::Null, 2),
        ("xy", 94, Value::Null, 2),
        ("x", 1, json!("missing"), 2),
    ] {
        let batch = json!({"version":1,"jobs":[{"id":"y".repeat(len),"mission":"mission.json","action":action}]});
        write(root, "batch.json", &batch);
        cli(
            root,
            &["batch", "batch.json", "--id", prefix, "--plan"],
            code,
        );
    }
}

#[test]
fn rust_names_a_writable_entry_that_is_not_an_input_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    fs::write(root.join("file"), "input").unwrap();
    let mut m = mission();
    m["writable"] = json!(["missing"]);
    write(root, "mission.json", &m);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["queue", "inspect", "mission.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        text.contains("writable names missing, which is not an input file")
            && text.contains("For a new file, make an empty one first"),
        "{text}"
    );
}

#[test]
#[cfg(unix)]
fn rust_rejects_control_characters_in_mission_file_names() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    for (name, code) in [("plain name", 0), ("file\nforged", 2), ("file\u{1b}[2J", 2)] {
        fs::write(root.join(name), "input").unwrap();
        let mut m = mission();
        m["files"] = json!([name]);
        m["writable"] = json!([name]);
        write(root, "mission.json", &m);
        cli(root, &["queue", "inspect", "mission.json"], code);
    }
}

#[test]
fn rust_names_an_input_directory_and_the_next_step() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    fs::create_dir(root.join("inputdir")).unwrap();
    let mut m = mission();
    m["files"] = json!(["inputdir"]);
    m["writable"] = json!(["inputdir"]);
    write(root, "mission.json", &m);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["queue", "inspect", "mission.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        text.contains(
            "input file inputdir must be a regular file without symlinks. Replace it or remove it from files"
        ),
        "{text}"
    );
}

#[test]
fn rust_names_an_input_file_that_is_not_utf8_text() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    fs::write(root.join("file"), b"\xff\xfe").unwrap();
    write(root, "mission.json", &mission());
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["queue", "inspect", "mission.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(text.contains("cannot read file as UTF-8 text"), "{text}");
}

#[test]
fn rust_rejects_oversized_mission_before_reading_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    let mut names = Vec::new();
    let chunk = vec![0xff; 256 * 1024];
    for i in 0..9 {
        let name = format!("file_{i}");
        fs::write(root.join(&name), &chunk).unwrap();
        names.push(name);
    }
    let mut m = mission();
    m["files"] = json!(names);
    m["writable"] = json!([names[0]]);
    write(root, "mission.json", &m);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["queue", "inspect", "mission.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(text.contains("mission exceeds 2 MiB"), "{text}");
}

#[test]
fn rust_names_a_missing_input_file() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    let mut m = mission();
    m["files"] = json!(["missing_input"]);
    m["writable"] = json!(["missing_input"]);
    write(root, "mission.json", &m);
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["queue", "inspect", "mission.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        text.contains("for a new file, make an empty one first: cannot find ")
            && text.contains("missing_input"),
        "{text}"
    );
}

#[test]
fn rust_counts_verifier_hint_characters_not_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    write(root, "pool.json", &pool());
    fs::write(root.join("file"), "input").unwrap();
    let mut m = mission();
    let accepted = format!("é{}", "h".repeat(447));
    assert_eq!(accepted.chars().count(), 448);
    assert!(accepted.len() > 448);
    m["verify_hints"] = json!({"hint": accepted});
    write(root, "mission.json", &m);
    cli(root, &["queue", "inspect", "mission.json"], 0);
    m["verify_hints"] = json!({"hint": format!("é{}", "h".repeat(448))});
    write(root, "mission.json", &m);
    cli(root, &["queue", "inspect", "mission.json"], 2);
}

#[test]
fn rust_accepts_observed_identifiers_and_rejects_invalid_window_names() {
    use std::time::{SystemTime, UNIX_EPOCH};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut p = pool();
    let name = "a".repeat(96);
    p["windows"] = json!({&name:{"kind":"observed","max_age_seconds":300,"limit":100}});
    write(root, "pool.json", &p);
    let at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for (id, code) in [(name.as_str(), 0), ("bad name", 2)] {
        write(
            root,
            "observation.json",
            &json!({"version":1,"observed_at":at,
            "windows":{(id):{"remaining_bps":10000,"reset_at":at+3600}}}),
        );
        cli(root, &["observe"], code);
    }
}

// Use the same offline Python timezone check as tests/browser.rs. Preparing
// an unregistered extension needs no account, URL fetch or Chrome session.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn rust_accepts_the_four_advertised_dashboard_sources_and_bounds_their_labels() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut p = pool();
    for name in ["promo", "plan", "week", "credit"] {
        p["windows"][name] = json!({"kind":"observed","max_age_seconds":300,"limit":100});
    }
    write(root, "pool.json", &p);
    let label = "a".repeat(128);
    let profile = json!({"version":1,"timezone":"UTC","interval":1,"sources":{
        "anthropic":{"account":label,"grant":label,"windows":{"credit":"promo"}},
        "claude":{"account":null,"grant":null,"windows":{"This week":"plan"}},
        "grok":{"account":label,"windows":{"weekly":"week"}},
        "openai":{"account":label,"windows":{"credit":"credit"}}
    }});
    write(root, "profile.json", &profile);
    let out = cli(
        root,
        &["browser", "prepare", "profile.json", "--out", "reader"],
        0,
    );
    assert_eq!(out["registered"], false);
    for (path, value) in [
        ("/sources/anthropic/grant", json!("g".repeat(129))),
        ("/sources/openai/account", json!("")),
        (
            "/sources/claude/windows/This week",
            json!("bad destination"),
        ),
        ("/sources/unsupported", profile["sources"]["grok"].clone()),
    ] {
        let mut bad = profile.clone();
        if path == "/sources/unsupported" {
            bad["sources"].as_object_mut().unwrap().remove("grok");
            bad["sources"]["unsupported"] = value;
        } else {
            *bad.pointer_mut(path).unwrap() = value;
        }
        write(root, "profile.json", &bad);
        cli(
            root,
            &["browser", "prepare", "profile.json", "--out", "rejected"],
            2,
        );
        assert!(!root.join("rejected").exists());
    }
}

fn plan_text(root: &Path, code: i32) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["plan", "mission.json"])
        .current_dir(root)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{out:?}");
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn request_bytes(text: &str) -> usize {
    for marker in ["needs ", "minimum request "] {
        if let Some(rest) = text.split(marker).nth(1)
            && let Some(digits) = rest.split(" bytes").next()
            && let Ok(size) = digits.parse()
        {
            return size;
        }
    }
    panic!("no request size in {text}");
}

fn pad_writer(root: &Path, target: usize) {
    let path = root.join("a");
    loop {
        let text = plan_text(root, 2);
        let size = request_bytes(&text);
        if size == target {
            return;
        }
        let mut body = fs::read_to_string(&path).unwrap();
        if size < target {
            body.push_str(&"x".repeat(target - size));
        } else {
            let extra = size - target;
            assert!(body.len() > extra, "cannot shrink to {target} from {size}");
            body.truncate(body.len() - extra);
        }
        fs::write(&path, body).unwrap();
    }
}

#[test]
fn an_oversized_job_names_the_largest_allowed_route_and_its_files() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut p = pool();
    p["resources"]["small"] = json!({
        "group":"solo","host":null,"units":1,"context_bytes":200000,"command":["unused"]
    });
    p["resources"]["wide"] = json!({
        "group":"solo","host":null,"units":1,"context_bytes":393216,"command":["unused"]
    });
    p["resources"]["off"] = json!({
        "group":"solo","host":null,"units":1,"context_bytes":524288,"command":["unused"],
        "disabled":true
    });
    p["actions"] = json!({
        "small":{"writer":"small"},
        "wide":{"writer":"wide"},
        "off":{"writer":"off"}
    });
    p["default"] = json!("wide");
    write(root, "pool.json", &p);
    fs::write(root.join("a"), "x".repeat(220_000)).unwrap();
    fs::write(root.join("b"), "y".repeat(220_000)).unwrap();
    let mut m = mission();
    m["files"] = json!(["a", "b"]);
    m["writable"] = json!(["a", "b"]);
    m["budget"] = json!(2);
    write(root, "mission.json", &m);
    pad_writer(root, 426_911);
    let before_pool = fs::read_to_string(root.join("pool.json")).unwrap();
    let before_a = fs::read(root.join("a")).unwrap();
    let before_b = fs::read(root.join("b")).unwrap();
    let text = plan_text(root, 2);
    assert!(text.contains("426911"), "{text}");
    assert!(text.contains("393216"), "{text}");
    assert!(
        text.contains("largest allowed route wide"),
        "must name the largest allowed route: {text}"
    );
    assert!(
        !text.contains("largest allowed route small")
            && !text.contains("largest allowed route off"),
        "{text}"
    );
    assert!(
        text.contains("more than one file"),
        "must say the job has more than one file: {text}"
    );
    assert_eq!(
        fs::read_to_string(root.join("pool.json")).unwrap(),
        before_pool
    );
    assert_eq!(fs::read(root.join("a")).unwrap(), before_a);
    assert_eq!(fs::read(root.join("b")).unwrap(), before_b);
    let saved: Value = serde_json::from_str(&before_pool).unwrap();
    assert_eq!(saved["resources"]["wide"]["context_bytes"], 393216);
    assert_eq!(saved["resources"]["off"]["context_bytes"], 524288);

    fs::write(root.join("a"), "ok").unwrap();
    fs::write(root.join("b"), "ok").unwrap();
    let fits = plan_text(root, 0);
    assert!(
        !fits.contains("largest allowed route") && !fits.contains("more than one file"),
        "a job that fits says nothing: {fits}"
    );

    fs::remove_file(root.join("b")).unwrap();
    m["files"] = json!(["a"]);
    m["writable"] = json!(["a"]);
    write(root, "mission.json", &m);
    fs::write(root.join("a"), "x".repeat(430_000)).unwrap();
    pad_writer(root, 426_911);
    let one = plan_text(root, 2);
    assert!(one.contains("426911") && one.contains("393216"), "{one}");
    assert!(one.contains("largest allowed route wide"), "{one}");
    assert!(
        one.contains("one file") && !one.contains("more than one file"),
        "must say the job has one file: {one}"
    );
}
