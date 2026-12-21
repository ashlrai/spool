//! Exercise the public JSON Schemas that agents use before submitting work.
use serde_json::Value;
use std::process::Command;

fn check_bounds(kind: &str, expected: &[(&str, u64)]) {
    let output = Command::new(env!("CARGO_BIN_EXE_spool"))
        .args(["schema", kind])
        .output()
        .unwrap();
    assert!(output.status.success(), "spool schema {kind} failed");
    let schema: Value = serde_json::from_slice(&output.stdout).unwrap();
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
            ("/$defs/Group/properties/slots/minimum", 1),
            ("/$defs/Resource/properties/units/minimum", 1),
            ("/$defs/Resource/properties/context_bytes/minimum", 1),
            ("/$defs/Action/properties/readers/maxItems", 16),
        ],
    );
}

#[test]
fn mission_limits_match_snapshot_validation() {
    check_bounds(
        "mission",
        &[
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
