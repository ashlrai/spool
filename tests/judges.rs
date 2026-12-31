//! What a judge gets to see of a change, and what is said about the rest. How the loop goes on
//! after that is in `improve.rs`.
#![cfg(unix)]
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

/// These files landed as one change, and nobody has read them yet. Nothing new is asked for.
fn landed(files: &[(&str, &[u8])]) -> Factory {
    let f = Factory::new();
    f.lands_first();
    f.json(&["improve", "pause"]);
    f.pass();
    let tree = f.root().join(".spool/improve/main/tree");
    for (name, text) in files {
        fs::write(tree.join(name), text).unwrap();
    }
    let dir = tree.to_str().unwrap();
    f.git(&["-C", dir, "add", "-A"]);
    f.git(&["-C", dir, "commit", "-qm", "Add what was missing"]);
    let commit = f.git(&["-C", dir, "rev-parse", "HEAD"]);
    f.remember(|old| {
        old["log"] = json!([{"job":"improve-main-mean-7","area":"mean","angle":"defect","at":1,
            "state":"landed","by":"ann","title":"Add what was missing","commit":commit}]);
    });
    f
}

/// What the judges of what landed got as this change, one after the other.
fn read(f: &Factory) -> Vec<String> {
    let of = |call: &Value| call["files"]["7.diff"].as_str().map(str::to_owned);
    f.requests("faults").iter().filter_map(of).collect()
}

fn row(done: &Value) -> &Value {
    &done["landings"][0]
}

#[test]
fn a_judge_sees_every_line_whatever_git_takes_for_text() {
    let f = landed(&[
        (".gitattributes", b"*.lock -diff\n"),
        ("some.lock", b"version = 2\n"),
        ("words.txt", b"a word\nand a \0 between two\n"),
        ("logo.png", b"\x89PNG\r\n\x1a\n\0\0\0\xff\xfe"),
    ]);
    f.turns(1);
    let text = read(&f).pop().unwrap();
    for line in ["+version = 2", "+a word", "+and a ␀ between two"] {
        assert!(text.lines().any(|l| l == line), "{line}: {text}");
    }
    // A picture has no lines. The judge and the person hear which one that is.
    let said = "[logo.png is no text, so nobody can show it here: new, 13 bytes.]";
    assert!(text.lines().any(|l| l == said), "{text}");
    let done = f.pass();
    assert_eq!(row(&done)["unseen"], json!(["logo.png"]), "{done}");
    assert_eq!(done["unread"]["changes"], 0);
    assert_eq!(done["unread"]["in_part"], 1);
    let short = f.json(&["improve", "status"]);
    assert_eq!(short["recent"][0]["unseen"], json!(["logo.png"]));
}

#[test]
fn a_judge_sees_the_lines_of_a_text_with_a_nul_before_it_lands_too() {
    let f = Factory::new();
    fs::write(f.root().join("app/words.txt"), "a\0b\nold line\n").unwrap();
    f.commit("Words");
    let area = json!({"id":"mean","files":["code_.py","words.txt"],"tests":["check.py"],
        "test":[PYTHON,"-B","check.py"]});
    f.program(json!({"areas":[area]}));
    let edits = json!({"code_.py":FIXED,"words.txt":"a\0b\nnew line\n",
        "check.py":format!("{TEST}assert mean([]) == 0\n")});
    let answer = json!({"brief":"Return zero for an empty list.","edits":edits});
    fs::write(f.root().join("change"), answer.to_string()).unwrap();
    f.turns(2);
    let asked = f.asked(true).pop().unwrap();
    let diff = asked["files"]["change.diff"].as_str().unwrap();
    assert!(diff.contains(" a␀b\n-old line\n+new line\n"), "{diff}");
    // What lands is what was written.
    assert_eq!(f.pass()["landed"], 1);
    assert_eq!(
        f.git(&["show", "spool/improve:words.txt"]),
        "a\0b\nnew line"
    );
}

/// So many lines, each its own.
fn table(lines: usize) -> String {
    (0..lines)
        .map(|n| format!("ROW_{n} = {} # a line of a long table\n", n * 7919 % 10007))
        .collect()
}

#[test]
fn a_change_that_is_too_long_for_one_call_is_read_in_parts() {
    let (long, test) = (table(2000), format!("{TEST}assert mean([]) == 0\n"));
    let f = landed(&[
        ("a_table.py", long.as_bytes()),
        ("check.py", test.as_bytes()),
    ]);
    let first = [
        "ROW_7 = ",
        "The seventh row.",
        "It says less than it did before.",
    ];
    f.reads("", json!([first]));
    f.turns(1);
    let done = f.pass();
    // Only a part was read, so nothing is over yet.
    assert_eq!(done["unread"]["changes"], 1, "{done}");
    assert_eq!(done["faults"]["open"], 0, "{done}");
    let parts = read(&f);
    assert_eq!(parts.len(), 1);
    let sizes = format!(
        "\n- check.py, {} bytes before and {} now\n- a_table.py, new, {} bytes\n",
        TEST.len(),
        test.len(),
        long.len()
    );
    assert!(parts[0].contains(&sizes), "{}", &parts[0][..900]);
    assert!(parts[0].contains("+assert mean([]) == 0"));
    assert!(parts[0].ends_with("[The rest is left out here.]"));

    let last = [
        "ROW_1999 = ",
        "The last row.",
        "It is not there twice as before.",
    ];
    f.reads("", json!([last]));
    for _ in 0..5 {
        f.turns(1);
    }
    let done = f.pass();
    assert_eq!(done["unread"]["changes"], 0, "{done}");
    assert_eq!(done["unread"]["in_part"], 0, "{done}");
    // One after the other they saw all of it, and what each found is one repair.
    let parts = read(&f);
    assert!((2..=6).contains(&parts.len()), "{}", parts.len());
    assert!(
        parts[1].contains("\nThis is part 2 of it"),
        "{}",
        &parts[1][..600]
    );
    let all: Vec<_> = parts.iter().flat_map(|part| part.lines()).collect();
    for line in long.lines() {
        assert!(all.contains(&&*format!("+{line}")), "{line}");
    }
    assert_eq!(done["faults"], json!({"found":1,"repaired":0,"open":1}));
    let fault = "The seventh row: It says less than it did before. The last row: It is not there twice as before.";
    assert_eq!(row(&done)["fault"], fault);
}

#[test]
fn whoever_has_room_for_a_long_change_reads_it_at_once() {
    let long = table(2000);
    let f = landed(&[("a_table.py", long.as_bytes())]);
    edit(&f.root().join("pool.json"), |pool| {
        let mut large = pool["resources"]["bob"].clone();
        large["context_bytes"] = json!(1 << 20);
        pool["resources"]["cy"] = large;
        pool["actions"]["cy"] = json!({"writer":"cy"});
    });
    f.turns(1);
    let parts = read(&f);
    assert_eq!(parts.len(), 1);
    assert!(long.lines().all(|line| parts[0].contains(line)));
    let done = f.pass();
    assert_eq!(done["unread"]["changes"], 0, "{done}");
    assert_eq!(row(&done)["unseen"], Value::Null);
}

#[test]
fn what_no_judge_gets_to_is_named_to_the_person() {
    let long = table(20_000);
    let f = landed(&[
        ("a_table.py", long.as_bytes()),
        (
            "check.py",
            format!("{TEST}assert mean([]) == 0\n").as_bytes(),
        ),
    ]);
    for _ in 0..8 {
        f.turns(1);
    }
    assert_eq!(read(&f).len(), 6);
    let done = f.pass();
    assert_eq!(done["unread"]["changes"], 0, "{done}");
    assert_eq!(done["unread"]["in_part"], 1, "{done}");
    assert_eq!(row(&done)["unseen"], json!(["a_table.py"]));

    // The same if nobody says a word about the second part.
    let f = landed(&[("a_table.py", long.as_bytes())]);
    f.turns(1);
    f.reads("This is part 2 of it", json!([]));
    for _ in 0..4 {
        f.turns(1);
    }
    // Two were asked, and each was told once what its answer lacks.
    assert_eq!(read(&f).len(), 5);
    let done = f.pass();
    assert_eq!(done["unread"]["changes"], 0, "{done}");
    assert_eq!(row(&done)["unseen"], json!(["a_table.py"]));
}

#[test]
fn a_judge_hears_what_a_change_takes_back_and_why_that_was_made() {
    for before in [false, true] {
        let f = Factory::new();
        if !before {
            f.lands_first();
        }
        f.change(
            FIXED,
            "Return zero for an empty list. An empty day must not stop the report.",
        );
        f.turns(if before { 2 } else { 1 });
        assert_eq!(f.pass()["landed"], 1);
        let raises = CODE.replace(
            "    return",
            "    if not rows:\n        raise ValueError\n    return",
        );
        let test = "try:\n    mean([])\n    raise SystemExit(1)\nexcept ValueError:\n    pass\n";
        f.changes(&raises, test, "Raise for an empty list. This is better.");
        let said = json!({"verdict":"land","reason":REASON,"quote":"raise ValueError"});
        let said = json!({"brief":"Judged.","edits":{"verdict.json":said.to_string()}});
        fs::write(f.root().join("verdict"), said.to_string()).unwrap();
        f.turns(4);
        let told = |call: &Value| {
            let texts = call["files"]
                .as_object()
                .unwrap()
                .values()
                .chain([&call["goal"]]);
            let texts: Vec<_> = texts.map(|text| text.as_str().unwrap()).collect();
            texts.concat()
        };
        let calls = f.requests(if before { "verdict" } else { "faults" });
        let calls: Vec<_> = calls.iter().map(told).collect();
        let back = calls
            .iter()
            .find(|text| text.contains("+        raise ValueError"));
        // The reason is that of the judge where one said it before the landing.
        let why = if before {
            REASON
        } else {
            "An empty day must not stop the report."
        };
        let line =
            format!("\n- improve-main-mean-1: \"Return zero for an empty list\" because \"{why}\"");
        assert!(back.unwrap().contains(&line), "{}", back.unwrap());
        let other = calls
            .iter()
            .find(|text| !text.contains("+        raise ValueError"));
        assert!(!other.unwrap().contains("It takes out lines"));
    }
}
