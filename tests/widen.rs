//! Parallelism and shared checks, with made-up pools and no network.
#[path = "../src/queue/improve/widen.rs"]
mod widen;

use widen::{Change, batches, next, per_hour};

#[test]
fn parallelism_rises_while_usage_remains_and_falls_when_the_pool_is_empty() {
    assert_eq!(next(1, 4, 8), 2);
    assert_eq!(next(2, 4, 8), 3);
    assert_eq!(next(8, 4, 8), 8);
    assert_eq!(next(3, 0, 8), 0);
}

#[test]
fn two_unrelated_changes_share_one_check_run() {
    let changes = [
        Change {
            id: "docs",
            files: &["docs/cloud.md"],
        },
        Change {
            id: "site",
            files: &["site/connect.md"],
        },
        Change {
            id: "also-docs",
            files: &["docs/cloud.md", "docs/README.md"],
        },
    ];
    assert_eq!(
        batches(&changes),
        vec![vec!["docs", "site"], vec!["also-docs"]]
    );
}

#[test]
fn verified_results_per_hour_use_the_seconds_that_passed() {
    assert_eq!(per_hour(3, 1800), 6);
    assert_eq!(per_hour(3, 0), 0);
}
