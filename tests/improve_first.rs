//! A part of a project that nobody has tested yet gets its first tests from the loop. They prove
//! themselves with small faults that Spool puts into the code.
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

const LEVEL: &str =
    "def level(n):\n    if n < 10:\n        return 0\n    return 1 if n <= 20 else 2\n";
const GOOD: &str = "from level import level\n\
    assert [level(n) for n in (9, 10, 20, 21)] == [0, 1, 1, 2]\n";

/// A project whose only part has no test.
fn untested() -> Factory {
    let f = Factory::new();
    fs::write(f.root().join("app/level.py"), LEVEL).unwrap();
    f.commit("Say the level");
    let area = json!({"id":"level","files":["level.py"],"tests":["tests/test_level.py"],
        "test":[PYTHON,"-B","-c","import sys; sys.path.insert(0, ''); exec(open('tests/test_level.py').read())"]});
    f.program(json!({"areas":[area]}));
    f.lands_first();
    f
}

fn writes(f: &Factory, test: &str) {
    let edits = json!({"tests/test_level.py":test});
    let answer =
        json!({"brief":"Test on which side of a limit a number is. Nothing else.","edits":edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
}

#[test]
fn a_part_without_a_test_gets_its_first_one_and_then_goes_on_like_any_other() {
    let f = untested();
    writes(&f, GOOD);
    let plan = f.json(&["improve", "run", "improve.json", "--plan"]);
    assert_eq!(plan["next"][0]["angle"], "first_tests", "{plan}");
    f.turns(1);
    let asked = f.asked(false);
    assert_eq!(asked.len(), 1);
    let goal = asked[0]["goal"].as_str().unwrap();
    assert!(
        goal.contains("Nobody has written a test") && goal.contains("tests/test_level.py"),
        "{goal}"
    );
    assert_eq!(asked[0]["files"]["tests/test_level.py"], "");
    assert_eq!(asked[0]["files"]["level.py"], LEVEL);

    let done = f.pass();
    assert_eq!(done["landed"], 1, "{done}");
    let landed = f.git(&["show", "--format=%s", "--name-status", "spool/improve"]);
    assert_eq!(
        landed,
        "Test on which side of a limit a number is\n\nA\ttests/test_level.py"
    );
    assert_eq!(
        f.git(&["show", "spool/improve:tests/test_level.py"]) + "\n",
        GOOD
    );

    // From now on a change can prove itself there.
    f.turns(1);
    let next = f.asked(false).pop().unwrap();
    let goal = next["goal"].as_str().unwrap();
    assert!(
        goal.contains("Find one real defect") && goal.contains("Add a test in"),
        "{goal}"
    );
    assert_eq!(next["files"]["tests/test_level.py"], GOOD);
}

#[test]
fn tests_that_find_no_fault_do_not_land_and_are_asked_for_again_only_when_the_code_changes() {
    let f = untested();
    writes(&f, "from level import level\nassert level(5) in (0, 1)\n");
    f.turns(3);
    let done = f.pass();
    assert_eq!(
        (&done["landed"], &done["open"]),
        (&json!(0), &json!([])),
        "{done}"
    );
    let why = done["recent"][0]["why"].as_str().unwrap();
    assert!(why.contains("small faults"), "{why}");
    // Both attempts of the one job.
    assert_eq!(f.asked(false).len(), 2);
    assert!(
        f.asked(false)[1]
            .to_string()
            .contains("on both sides of each limit")
    );

    fs::write(f.root().join("app/level.py"), LEVEL.replace("20", "30")).unwrap();
    f.commit("Raise a limit");
    writes(&f, &GOOD.replace("20, 21", "30, 31"));
    f.git(&["-C", "../.spool/improve/main/tree", "merge", "-q", "main"]);
    f.turns(2);
    assert_eq!(f.asked(false).len(), 3);
}

#[test]
fn where_no_test_can_run_only_a_few_parts_are_tried() {
    let f = untested();
    let areas: Vec<_> = (0..6)
        .map(|n| {
            fs::write(f.root().join(format!("app/part{n}.py")), LEVEL).unwrap();
            json!({"id":format!("part{n}"),"files":[format!("part{n}.py")],
            "tests":[format!("test_part{n}.py")],"test":["false"]})
        })
        .collect();
    f.commit("Six parts");
    f.program(json!({"areas":areas,"backlog":4}));
    f.lands_first();
    writes(&f, GOOD);
    for done in 1..=5 {
        f.turns(1);
        // One at a time, as long as none has landed.
        assert_eq!(
            f.json(&["improve", "status"])["open"]
                .as_array()
                .unwrap()
                .len(),
            usize::from(done <= 3)
        );
    }
    let jobs = f.pass();
    assert_eq!(jobs["recent"].as_array().unwrap().len(), 3, "{jobs}");
}

#[test]
fn a_file_without_anything_to_get_wrong_waits_for_a_test() {
    let f = untested();
    fs::write(f.root().join("app/level.py"), "NAME = 'level'\n").unwrap();
    f.commit("Only a name");
    writes(&f, GOOD);
    f.turns(2);
    assert!(f.asked(false).is_empty());
    let waits = f.json(&["improve", "status", "--all"]);
    assert_eq!(
        waits["areas"][0]["missing"], "tests/test_level.py",
        "{waits}"
    );
    // What a person wants there is done all the same, and brings the first test.
    f.json(&["improve", "idea", "level", "Say it in capitals."]);
    let edits = json!({"level.py":"NAME = 'LEVEL'\n",
        "tests/test_level.py":"from level import NAME\nassert NAME == 'LEVEL'\n"});
    let answer = json!({"brief":"Say it in capitals. It was small.","edits":edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f.turns(2);
    assert_eq!(f.pass()["landed"], 1);
}
