use super::*;

#[test]
fn a_place_reads_like_people_say_it() {
    let said: Vec<_> = [1, 2, 3, 4, 11, 12, 13, 21, 22, 103, 111].map(nth).into();
    let told = "1st 2nd 3rd 4th 11th 12th 13th 21st 22nd 103rd 111th";
    assert_eq!(said.join(" "), told);
}

#[test]
fn an_account_gives_no_more_in_seven_days_than_its_person_allows() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let job = |days_ago: u64, percent| Done {
        at: now() - days_ago * DAY,
        account: "claude".into(),
        percent,
        ..Done::default()
    };
    assert!(within(state, "claude", 5));
    for mut done in [job(8, Some(90.0)), job(3, Some(3.0)), job(1, None)] {
        begin(state, &mut done).unwrap();
    }
    assert!(within(state, "claude", 5));
    begin(state, &mut job(0, Some(2.5))).unwrap();
    assert!(!within(state, "claude", 5));
    assert!(within(state, "claude", 6) && within(state, "codex", 5));
    // An answer to an old request counts when it was made, for the account that made it.
    let round = |days_ago: u64, percent| Round {
        at: now() - days_ago * DAY,
        account: "codex".into(),
        percent: Some(percent),
        ..Round::default()
    };
    let mut old = Done {
        rounds: vec![round(9, 80.0), round(2, 4.0)],
        ..job(20, Some(70.0))
    };
    begin(state, &mut old).unwrap();
    assert!(within(state, "claude", 6) && within(state, "codex", 5));
    assert!(!within(state, "codex", 4));
    // What cannot be read could be anything.
    std::fs::write(state.join(DONE), "{").unwrap();
    assert!(!within(state, "codex", 5));
}
