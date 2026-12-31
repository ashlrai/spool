//! What is said of a change with which the tests as they were before it fail. It is never
//! refused for that.
#![cfg(unix)]
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

const SAYS: &str = "The tests as they were before this change fail with it: test_two.";

/// Its test held that two and four have the mean three, and the change takes that away.
fn weaker(before: bool) -> Factory {
    let f = Factory::new();
    let test = "from code_ import mean\ndef test_two():\n    assert mean([2, 4]) == 3\ndef test_all():\n    test_two()\ntry:\n    test_all()\nexcept AssertionError:\n    raise SystemExit('FAILED test_two')\n";
    fs::write(f.root().join("app/check.py"), test).unwrap();
    f.commit("Name the tests");
    if !before {
        f.lands_first();
    }
    let test =
        test.replace("assert mean([2, 4]) == 3", "assert mean([2, 4])") + "assert mean([]) == 0\n";
    let code = "def mean(rows):\n    return sum(rows)\n";
    let edits = json!({"code_.py":code,"check.py":test});
    let answer =
        json!({"brief":"Return zero for an empty list. It divided by zero.","edits":edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f
}

#[test]
fn whoever_judges_a_change_hears_that_old_tests_fail_with_it() {
    let f = weaker(true);
    f.turns(2);
    let asked = f.asked(true);
    let goal = asked[0]["goal"].as_str().unwrap();
    assert!(goal.contains(SAYS), "{goal}");
    let done = f.pass();
    // It lands if the judge says so, and says of itself what the judge knew.
    assert_eq!(done["landed"], 1, "{done}");
    let row = &done["landings"][0];
    assert_eq!(row["old_tests_that_fail"], json!(["test_two"]), "{row}");
    let said = f.git(&["log", "-1", "--format=%B", "spool/improve"]);
    assert!(
        said.contains(&format!("\n\n{SAYS}\n\nReviewed by")),
        "{said}"
    );
    let short = f.json(&["improve", "status"]);
    assert_eq!(
        short["recent"][0]["old_tests_that_fail"],
        json!(["test_two"])
    );
    // The queue tells it too.
    let job = row["job"].as_str().unwrap();
    let shown = f.json(&["queue", "status", job]);
    assert!(
        shown
            .to_string()
            .contains("\"old_tests_that_fail\":[\"test_two\"]"),
        "{shown}"
    );

    // The same after the landing.
    let f = weaker(false);
    f.turns(1);
    assert_eq!(f.pass()["landed"], 1);
    f.json(&["queue", "work", "--live"]);
    let read = f.requests("faults");
    let files = read[0]["files"].as_object().unwrap();
    let diff = files.iter().find(|(name, _)| name.ends_with(".diff"));
    assert!(
        diff.unwrap().1.as_str().unwrap().contains(SAYS),
        "{files:?}"
    );
}

#[test]
fn nothing_is_said_of_a_change_that_keeps_what_the_tests_held() {
    let f = Factory::new();
    f.turns(2);
    let asked = f.asked(true);
    let goal = asked[0]["goal"].as_str().unwrap();
    assert!(!goal.contains("as they were before"), "{goal}");
    assert!(
        goal.contains("no test that was there says less now"),
        "{goal}"
    );
    let done = f.pass();
    assert_eq!(done["landed"], 1, "{done}");
    assert_eq!(done["landings"][0]["old_tests_that_fail"], Value::Null);
}
