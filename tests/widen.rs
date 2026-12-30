//! Parallelism follows remaining usage, and unrelated changes share a check run.
#[path = "../src/queue/improve/widen.rs"]
mod widen;

use std::collections::BTreeSet;
use widen::Change;

fn change(id: &str, files: &[&str]) -> Change {
    Change {
        id: id.into(),
        files: files.iter().map(|file| (*file).to_string()).collect(),
    }
}

#[test]
fn parallelism_rises_while_usage_remains_and_falls_when_the_pool_is_empty() {
    assert_eq!(widen::slots(2, 40, 8), 3);
    assert_eq!(widen::slots(3, 40, 8), 4);
    assert_eq!(widen::slots(4, 0, 8), 0);
    assert_eq!(widen::slots(4, 40, 0), 0);
    let shown = widen::report(2, 40, 8, 6, 1800);
    assert_eq!(shown["slots"], 3);
    assert_eq!(shown["verified_per_hour"], 12);
}

#[test]
fn two_unrelated_changes_share_one_check_run() {
    let groups = widen::batches(&[
        change("left", &["a.rs"]),
        change("right", &["b.rs"]),
        change("again", &["a.rs"]),
    ]);
    assert_eq!(
        groups,
        vec![
            vec!["left".to_string(), "right".to_string()],
            vec!["again".to_string()]
        ]
    );
    let together = groups.iter().find(|group| group.len() == 2).unwrap();
    assert_eq!(together, &["left".to_string(), "right".to_string()]);
    let _ = BTreeSet::<String>::new();
}
