import subprocess,shutil
B=__import__('os').path.dirname(__file__)+'/'
shutil.copy(B+'longest.rs','src/queue/improve/longest.rs')
def edit(f,rs):
    s=open(f).read()
    for a,b in rs:
        assert s.count(a)==1,(f,s.count(a),a); s=s.replace(a,b)
    open(f,'w').write(s)
edit('src/queue/improve.rs',[
("mod issues;\nmod look;\n","mod issues;\nmod longest;\nmod look;\n"),
('''    tracker: issues::Tracker,
}
''','''    tracker: issues::Tracker,
    #[serde(default)]
    longest: longest::Longest,
}
'''),
('''    /// The job of the change whose fault it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repairs: Option<String>,
}

/// One request''','''    /// The job of the change whose fault it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repairs: Option<String>,
    /// The part of the way that it is to make shorter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    part: Option<String>,
}

/// One request'''),
('''        self.progress.tracker.asked(issue, &job);
''','''        self.progress.tracker.asked(issue, &job);
        if let Some(part) = &idea.part {
            self.progress.longest.asked(part, &job);
        }
'''),
('''            looked.unwrap_or_else(|error| eprintln!("{error:#}"));
        }
''','''            looked.unwrap_or_else(|error| eprintln!("{error:#}"));
        }
        moved |= !held && longest::step(&mut p)?;
'''),
('''"trouble":p.trouble, "delivery":p.delivery}''','''"trouble":p.trouble, "delivery":p.delivery, "longest":p.longest.needs()}'''),
('''    /// When its changes are judged, if not like all others.
''','''    /// The parts of the way, named as in `way` of `spool analytics`, that its code
    /// can make shorter. Once a day the longest becomes its next job.
    #[serde(default)]
    owns: Vec<String>,
    /// When its changes are judged, if not like all others.
'''),
('''            let able = |r: &crate::spec::Resource| {
''','''            if let Some(part) = a.owns.iter().find(|part| !crate::flow::known(part)) {
                bail!("area {} owns `{part}`, which is no part of the way", a.id);
            }
            let able = |r: &crate::spec::Resource| {
'''),
('''/// The loop that made this job and the area it is about, as its name has them.
''','''/// What a loop does about a part of the way, in a sentence.
pub(crate) fn does(state: &Path, part: &str) -> Option<String> {
    let folders = fs::read_dir(state.join("improve")).into_iter().flatten();
    let mut loops = folders.filter_map(|dir| load(&dir.ok()?.path()).ok());
    loops.find_map(|p| p.longest.does(part))
}

/// The loop that made this job and the area it is about, as its name has them.
'''),
])
edit('src/flow.rs',[('''/// What the loop knows of a change that arrived.
''','''pub(crate) fn known(part: &str) -> bool {
    PARTS.iter().any(|(id, _)| *id == part)
}

/// What the loop knows of a change that arrived.
''')])
edit('src/analytics.rs',[('''    let (way, places) = (flow::report(state), flow::places::report(state)?);
    let requests = flow::requests::report(state);
    let says = [&way, &requests, &places]
        .into_iter()
        .filter_map(|part| part["says"].as_str());
    let says = says.collect::<Vec<_>>().join(" ");
''','''    let requests = flow::requests::report(state);
    let (mut way, places) = (flow::report(state), flow::places::report(state)?);
    let longest = way["longest"].as_str();
    if let Some(does) = longest.and_then(|part| queue::improve::does(state, part)) {
        way["does"] = does.into();
    }
    let says = [&way["says"], &way["does"], &requests["says"], &places["says"]];
    let says = says.into_iter().filter_map(Value::as_str);
    let says = says.collect::<Vec<_>>().join(" ");
''')])
edit('src/inbox/sources.rs',[('''            if let Some(trouble) = row["trouble"].as_str() {
''','''            for part in row["longest"].as_array().into_iter().flatten() {
                let what = said(part, "what");
                let mean = long(part["ms"].as_u64().unwrap_or(0));
                out.push(Entry {
                    since: part["at"].as_u64(),
                    answers: vec![
                        Answer::open("See the numbers", "analytics", &["analytics"]),
                        Answer::go("Leave it"),
                    ],
                    ..Entry::new(
                        "slow",
                        &format!("{name}-{}", said(part, "part")),
                        "Look at what keeps your changes waiting.",
                        &format!("{mean} of the way of a change is {what}. Three changes of the loop did not make that shorter.")
                    )
                });
            }
            if let Some(trouble) = row["trouble"].as_str() {
''')])
edit('src/inbox/sources.rs',[('store::Ledger, team, topology, upkeep,','store::Ledger, team, topology, trace::long, upkeep,')])
edit('tests/inbox.rs',[('''    assert_eq!(f.entry("loop")["answers"][0]["open"], "improve");
}
''','''    assert_eq!(f.entry("loop")["answers"][0]["open"], "improve");

    // Two changes that did not help are no reason to ask yet, three are.
    let slow = |tries: usize| {
        let one = json!({"part":"sending","what":"waiting for the pull request before it","area":"a",
            "at":now(),"before":2_400_000,"job":"improve-main-a-1","over":now(),"landed":true,"after":2_400_000});
        f.write(
            ".spool/improve/main/progress.json",
            &json!({"serial":1,"granted":1,"areas":{},"log":[],"delivery":sent(json!({})),
                "longest":{"tries":vec![one; tries]}}),
        );
    };
    slow(2);
    assert_eq!(f.kinds(), [""; 0]);
    slow(3);
    let entry = f.entry("slow");
    assert_eq!(entry["answers"][0]["open"], "analytics");
    let why = entry["why"].as_str().unwrap();
    assert!(why.starts_with("40 min of the way of a change is waiting for"), "{why}");
}
''')])
edit('docs/inbox.md',[('''Leave a pull request closed, or look at why a release or a check fails |''','''Leave a pull request closed, look at why a release or a check fails, or at what [keeps changes waiting](improve.md#shorten-what-takes-the-longest) |''')])
edit('docs/analytics.md',[('''Without `ship` the way ends at `landing`.''','''**Does** says what the [loop](improve.md#shorten-what-takes-the-longest) does about the
longest part.

Without `ship` the way ends at `landing`.''')])
edit('docs/improve.md',[('''## Checks
''','''## Shorten what takes the longest

The loop measures [what a change waits for](analytics.md#see-what-a-change-waits-for)
from the idea to its branch. Say which area has the code for a part, and once a day the
longest part becomes the next job of that area:

```json
"owns": ["sending", "repair"]
```

The request has the numbers and the three jobs that waited longest. A part that takes
twice as long as the day before, and a tenth of the way or more, does not wait for the
next day. With fewer than ten changes in a day the loop chooses nothing.

A day after the change landed its number stands beside the old one, and only then the
same part can get another. If several areas own a part, they take turns. Once three
changes in a row did not make it a tenth shorter, the loop goes on with the next part
and your [inbox](inbox.md) has an entry: it may need another computer, a bigger plan or
a bigger goal. After a month the part gets another chance.

`spool analytics` says after its first sentence what is done about the longest part.
If no area owns it, it says that.

## Checks
''')])
t=open('tests/improve.rs').read()
mark='''#[cfg(unix)]
#[test]
fn a_pull_request_from_a_fork_is_never_taken_for_its_own() {
'''
assert t.count(mark)==1
t=t.replace(mark,'''#[test]
fn the_longest_part_of_the_way_becomes_the_next_job() {
    let f = Factory::new();
    let area = |owns: &str| json!([{"id":"mean","files":["code_.py"],"tests":["check.py"],
        "test":[PYTHON,"-B","check.py"],"owns":[owns]}]);
    f.program(json!({"areas":area("sendin")}));
    let wrong = f.run(&["improve", "run", "improve.json", "--plan"]);
    let wrong = String::from_utf8_lossy(&wrong.stderr);
    assert!(wrong.contains("no part of the way"), "{wrong}");

    f.program(json!({"areas":area("sending")}));
    let file = f.root().join(".spool/queue/arrived.jsonl");
    let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs() - 600;
    let line = |n: u64| json!({"job":format!("improve-own-mean-{n}"),"area":"mean","to":"main","at":at,
        "took":{"agent":300,"sending":1200 + n}}).to_string() + "\\n";
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, (1..=12).map(line).collect::<String>()).unwrap();
    let said = |f: &Factory| f.json(&["analytics"])["way"]["does"].clone();
    assert_eq!(said(&f), Value::Null);
    let done = f.round();
    assert_eq!(done["recent"][0]["angle"], "idea", "{done}");
    let asked = f.asked(false)[0]["goal"].as_str().unwrap().to_owned();
    for part in ["waiting for the pull request before it", "improve-own-mean-12 with 20 min"] {
        assert!(asked.contains(part), "{part}: {asked}");
    }
    let says = said(&f);
    let says = says.as_str().unwrap();
    assert!(says.ends_with("landed. Whether it helps shows after a day."), "{says}");
}

'''+mark)
open('tests/improve.rs','w').write(t)
