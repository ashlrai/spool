//! Grow a regression suite, carry passing cases forward and stop when covered.
//! Only the candidate data leaves the worker process.
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

#[path = "../src/odd.rs"]
mod odd;

const BIN: &str = env!("CARGO_BIN_EXE_spool");

struct Alloc;

static LIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ALLOCS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[global_allocator]
static ALLOC: Alloc = Alloc;

unsafe impl std::alloc::GlobalAlloc for Alloc {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { std::alloc::System.alloc(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size(), std::sync::atomic::Ordering::Relaxed);
            ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        LIVE.fetch_sub(layout.size(), std::sync::atomic::Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(ptr, layout) };
    }

    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { std::alloc::System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            LIVE.fetch_add(layout.size(), std::sync::atomic::Ordering::Relaxed);
            ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        let new_ptr = unsafe { std::alloc::System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
            ALLOCS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if new_size >= layout.size() {
                LIVE.fetch_add(
                    new_size - layout.size(),
                    std::sync::atomic::Ordering::Relaxed,
                );
            } else {
                LIVE.fetch_sub(
                    layout.size() - new_size,
                    std::sync::atomic::Ordering::Relaxed,
                );
            }
        }
        new_ptr
    }
}

fn read(mut cmd: Command, root: &Path, code: i32) -> Value {
    let output = cmd.current_dir(root).output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{cmd:?} {output:?}");
    if code == 2 {
        assert!(output.stdout.is_empty());
        return Value::Null;
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("contract.py"),
        r#"
FAMILY = "parity"
TARGETS = {"even": "One even integer", "odd": "One odd integer"}
def evaluate(case):
    return {"even" if case[0] % 2 == 0 else "odd"}
"#,
    )
    .unwrap();
    fs::write(
        root.join("propose.py"),
        r#"
import json, sys
from pathlib import Path
key, = json.load(sys.stdin)["writable"]
with Path(__file__).with_name("calls").open("a") as out:
    print(sys.argv[1], key, file=out)
print(json.dumps({"brief":"proposal", "edits": {key: sys.argv[1]}}))
"#,
    )
    .unwrap();
    let worker = |answer| {
        json!({"group":"cpu","units":1,"context_bytes":8192,
              "command":["python3","-I","-S",root.join("propose.py"),answer]})
    };
    let pool = json!({"version":1,"default":"first",
        "groups":{"cpu":{"slots":2,"limit":5,"billing":"local"}},
        "resources":{"first":worker("[2]"),"next":worker("[3]")},
        "actions":{"first":{"writer":"first"},"next":{"writer":"next"}}});
    fs::write(root.join("pool.json"), pool.to_string()).unwrap();
    dir
}

fn corpus(root: &Path, verb: &str, args: &[&str], code: i32) -> Value {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/discover/corpus.py");
    let mut cmd = Command::new("python3");
    cmd.args(["-I", "-S"])
        .arg(&script)
        .args([verb, "contract.py"])
        .args(args);
    if matches!(verb, "collect" | "recover" | "drive") {
        cmd.args(["--pool", "pool.json", "--spool", BIN]);
    }
    read(cmd, root, code)
}

#[test]
#[should_panic(expected = "no example runs were given; pass at least one example run")]
fn empty_example_runs_say_what_to_supply() {
    odd::Positions::from_runs(Vec::new(), 0, 0);
}

#[test]
#[should_panic(expected = "the first example run is empty; pass a positive end position")]
fn an_empty_first_run_names_the_position_to_correct() {
    odd::Positions::from_runs(vec![(0, 0), (1, 2)], 2, 2);
}

#[test]
fn one_example_run_needs_no_table() {
    let positions = odd::Positions::from_runs(vec![(0, 1_000)], 1, 1_000);
    assert_eq!(position_bytes(&positions), 0);
    assert_eq!(positions.get_with(999, || {}), 0);
}

#[test]
fn one_example_run_needs_no_search() {
    let positions = odd::Positions::from_runs(vec![(0, 1_000)], 1, 1_000);
    let mut searched = 0;
    for i in 0..1_000 {
        assert_eq!(positions.get_with(i, || searched += 1), 0);
    }
    assert_eq!(searched, 0);
}

#[test]
fn equally_long_example_runs_need_no_search() {
    let distinct = 1_024;
    let width = 1_024;
    let total = distinct * width;
    let runs = (0..distinct).map(|i| (i, (i + 1) * width)).collect();
    let positions = odd::Positions::from_runs(runs, distinct, total);
    let mut searched = 0usize;
    for i in 0..total {
        assert_eq!(positions.get_with(i, || searched += 1), i / width);
    }
    assert_eq!(searched, 0);
}

#[test]
fn repeating_example_positions_need_no_table() {
    let distinct = 256;
    let total = distinct * 128;
    let runs = (0..total).map(|i| (i % distinct, i + 1)).collect();
    let positions = odd::Positions::from_runs(runs, distinct, total);
    assert_eq!(position_bytes(&positions), 0);
    for i in 0..total {
        assert_eq!(positions.get_with(i, || {}), i % distinct);
    }
}

fn position_bytes(positions: &odd::Positions) -> usize {
    match positions {
        odd::Positions::Packed { table, .. } => table.capacity(),
        odd::Positions::Runs { runs, near, .. } => {
            (2 * runs.capacity() + near.capacity()) * std::mem::size_of::<usize>()
        }
        odd::Positions::Uniform(..) => 0,
    }
}

#[test]
fn repeating_examples_with_a_short_last_run_need_no_table() {
    let distinct = 256;
    let width = 4;
    let total = distinct * width * 128 - 1;
    let runs = (0..distinct * 128)
        .map(|i| (i % distinct, ((i + 1) * width).min(total)))
        .collect();
    let positions = odd::Positions::from_runs(runs, distinct, total);
    assert_eq!(position_bytes(&positions), 0);
    for i in 0..total {
        assert_eq!(positions.get_with(i, || {}), i / width % distinct);
    }
}

#[test]
fn equal_runs_that_change_order_keep_one_entry_each() {
    let distinct = 256;
    let width = 12;
    let total = distinct * 2 * width;
    let id = |run: usize| (run + run / distinct) % distinct;
    let runs = (0..distinct * 2)
        .map(|i| (id(i), (i + 1) * width))
        .collect();
    let positions = odd::Positions::from_runs(runs, distinct, total);
    assert_eq!(position_bytes(&positions), distinct * 2);
    for i in 0..total {
        assert_eq!(positions.get_with(i, || {}), id(i / width));
    }
}

#[test]
fn uneven_example_runs_need_about_one_search_step() {
    let distinct = 16_384;
    let mut total = 0;
    let runs: Vec<(usize, usize)> = (0..distinct)
        .map(|id| {
            total += 1 + id * 7_919 % 64;
            (id, total)
        })
        .collect();
    let positions = odd::Positions::from_runs(runs.clone(), distinct, total);
    let mut searched = 0usize;
    let mut start = 0;
    for (id, end) in runs {
        for i in start..end {
            assert_eq!(positions.get_with(i, || searched += 1), id);
        }
        start = end;
    }
    // Searching all the runs takes 15 steps for each position. Allow a tenth.
    assert!(
        searched * 2 <= total * 3,
        "searched {searched} steps for {total} positions"
    );
}

#[test]
fn unique_example_positions_need_no_search() {
    let examples = 40_000;
    let positions = odd::Positions::from_runs(
        (0..examples).map(|i| (i, i + 1)).collect(),
        examples,
        examples,
    );
    let mut searched = 0;
    for i in [0, examples / 2, examples - 1] {
        assert_eq!(positions.get_with(i, || searched += 1), i);
    }
    assert_eq!(searched, 0);
}

#[test]
fn many_distinct_repeated_example_positions_need_no_search() {
    let distinct = 65_537;
    let total = distinct * 2;
    let runs: Vec<(usize, usize)> = (0..total).map(|i| (i % distinct, i + 1)).collect();
    let positions = odd::Positions::from_runs(runs, distinct, total);
    let mut searched = 0;
    for i in [0, 1, distinct - 1, distinct, distinct + 1, total - 1] {
        assert_eq!(positions.get_with(i, || searched += 1), i % distinct);
    }
    assert_eq!(searched, 0);
}

#[test]
fn packed_examples_are_counted_when_fingerprints_collide() {
    let (bytes, ranges, runs) = odd::pack_with(vec![b"a", b"b", b"b"], |_| [0, 0]);
    assert_eq!(runs, 2);
    assert_eq!(
        ranges
            .iter()
            .map(|range| &bytes[range.clone()])
            .collect::<Vec<_>>(),
        vec![&b"a"[..], &b"b"[..], &b"b"[..]]
    );
}

#[test]
fn repeated_examples_are_reused_after_a_fingerprint_collision() {
    let (bytes, ranges, runs) = odd::pack_with(vec![b"a", b"b", b"a", b"b"], |_| [0, 0]);
    assert_eq!(runs, 2);
    assert_eq!(bytes, b"ab");
    assert_eq!(ranges, vec![0..1, 1..2, 0..1, 1..2]);
}

#[test]
fn alternating_examples_reuse_fingerprints() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let examples = [&b"first"[..], &b"second"[..]].repeat(500);
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text[0] as u64, 0]
    });
    assert_eq!(calls.get(), 2);
    assert_eq!(runs, 2);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(
            &bytes[range.clone()],
            if i % 2 == 0 {
                &b"first"[..]
            } else {
                &b"second"[..]
            }
        );
    }
}

#[test]
fn three_alternating_examples_reuse_fingerprints() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let examples = [&b"first"[..], &b"second"[..], &b"third"[..]].repeat(500);
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text[0] as u64, 0]
    });
    assert_eq!(calls.get(), 3);
    assert_eq!(runs, 3);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(
            &bytes[range.clone()],
            [&b"first"[..], &b"second"[..], &b"third"[..]][i % 3]
        );
    }
}

#[test]
fn four_alternating_examples_reuse_fingerprints() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let examples = [&b"alpha"[..], &b"beta"[..], &b"gamma"[..], &b"delta"[..]].repeat(500);
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text[0] as u64, 0]
    });
    assert_eq!(calls.get(), 4);
    assert_eq!(runs, 4);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(
            &bytes[range.clone()],
            [&b"alpha"[..], &b"beta"[..], &b"gamma"[..], &b"delta"[..]][i % 4]
        );
    }
}

#[test]
fn five_alternating_examples_reuse_fingerprints() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let examples = [
        &b"alpha"[..],
        &b"beta"[..],
        &b"gamma"[..],
        &b"delta"[..],
        &b"epsilon"[..],
    ]
    .repeat(500);
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text[0] as u64, 0]
    });
    assert_eq!(calls.get(), 5);
    assert_eq!(runs, 5);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(
            &bytes[range.clone()],
            [
                &b"alpha"[..],
                &b"beta"[..],
                &b"gamma"[..],
                &b"delta"[..],
                &b"epsilon"[..]
            ][i % 5]
        );
    }
}

#[test]
fn many_alternating_examples_are_fingerprinted_once_each() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let letters: Vec<u8> = (0..100).collect();
    let examples: Vec<&[u8]> = letters.chunks(1).cycle().take(5_000).collect();
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text[0] as u64, 0]
    });
    assert_eq!(calls.get(), 100);
    assert_eq!(runs, 100);
    assert_eq!(ranges.len(), 5_000);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(&bytes[range.clone()], &letters[i % 100..][..1]);
    }
}

#[test]
fn a_repeated_list_in_buffers_of_its_own_is_fingerprinted_once() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let examples: Vec<Vec<u8>> = (0..5_000).map(|i| vec![(i % 100) as u8]).collect();
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [u64::from(text[0]), 0]
    });
    // Once for each distinct example, and once where the list first starts over.
    assert_eq!(calls.get(), 101);
    assert_eq!(runs, 100);
    assert_eq!(bytes.len(), 100);
    assert_eq!(ranges.len(), 5_000);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(&bytes[range.clone()], &[(i % 100) as u8][..]);
    }
}

#[test]
fn equal_text_in_two_buffers_is_fingerprinted_once_per_buffer() {
    use std::cell::Cell;
    let calls = Cell::new(0);
    let (one, two) = (b"first".to_vec(), b"first".to_vec());
    let examples = [&one[..], &b"second"[..], &two[..], &b"second"[..]].repeat(500);
    let (bytes, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text[0] as u64, 0]
    });
    assert_eq!(calls.get(), 3);
    assert_eq!(runs, 2);
    assert_eq!(ranges.len(), 2_000);
    for (i, range) in ranges.iter().enumerate() {
        assert_eq!(
            &bytes[range.clone()],
            [&b"first"[..], &b"second"[..]][i % 2]
        );
    }
}

#[test]
fn empty_examples_at_different_addresses_are_fingerprinted_once() {
    use std::cell::Cell;
    let bytes = vec![0; 500];
    let examples: Vec<&[u8]> = (0..500).flat_map(|i| [&bytes[i..i], &b"x"[..]]).collect();
    let calls = Cell::new(0);
    let (_, ranges, runs) = odd::pack_with(examples, |text| {
        calls.set(calls.get() + 1);
        [text.len() as u64, 0]
    });
    assert_eq!(calls.get(), 2);
    assert_eq!(runs, 2);
    assert_eq!(ranges.len(), 1_000);
}

#[test]
fn odd_text_has_up_to_three_changes() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    // Each example repeats its own letter, so a change brings in at most one other.
    let valid = ('A'..='H').map(|c| format!("{c}{c} ").repeat(8)).collect();
    let most = Arc::new(AtomicUsize::new(0));
    let seen = most.clone();
    odd::each(valid, move |text| {
        let letters = (b'A'..=b'H')
            .filter(|c| text.windows(2).any(|pair| pair == [*c, *c]))
            .count();
        seen.fetch_max(letters.saturating_sub(1), Ordering::Relaxed);
        true
    });
    assert_eq!(most.load(Ordering::Relaxed), 3);
}

#[test]
fn odd_text_keeps_only_the_bytes_it_uses() {
    let valid = vec![vec![b'x'; 4096]];
    let mut spare = 0usize;
    let mut most = 1usize;
    for seed in 0..64 {
        let mut rng = odd::Odd::new(seed);
        for _ in 0..16 {
            let text = rng.text(&valid);
            spare += text.capacity() - text.len();
            most = most.max(text.capacity() / text.len().max(1));
        }
    }
    assert_eq!((spare, most), (0, 1));
}

#[test]
fn word_does_not_scan_the_rest_of_the_text_for_quotes() {
    let text = format!("a {}", "x".repeat(10_000));
    let mut inspected = 0;
    assert_eq!(odd::word_with(text.as_bytes(), 0, || inspected += 1), 0..1);
    assert_eq!(inspected, 1);
}

#[test]
fn quotes_left_are_not_counted_again_for_every_field() {
    let text = "\",\n".repeat(1_000);
    let len = text.len();
    let mut inspected = 0;
    let found = odd::word_with(text.as_bytes(), len, || inspected += 1);
    assert_eq!(found, len..len);
    // More than one pass, because looking ahead counts too.
    assert!(
        inspected > len && inspected <= 5 * len,
        "inspected {inspected} bytes of a text of {len}"
    );
}

#[test]
fn escaped_quotes_are_not_rescanned_for_every_unfinished_line() {
    let text = "\\\"\n".repeat(1_000);
    let len = text.len();
    let mut inspected = 0;
    let found = odd::word_with(text.as_bytes(), len, || inspected += 1);
    assert_eq!(found, len..len);
    assert!(
        inspected <= 3 * len,
        "inspected {inspected} bytes of a text of {len}"
    );

    let text = format!("{text}\"next\"");
    let total = text.len();
    let mut inspected = 0;
    let found = odd::word_with(text.as_bytes(), len + 1, || inspected += 1);
    assert_eq!(found, len..total);
    assert!(
        inspected <= 3 * total,
        "inspected {inspected} bytes of a text of {total}"
    );
}

#[test]
fn the_gap_after_an_unfinished_line_is_looked_through_only_once() {
    let text = format!("\"a\n{}", ",".repeat(97)).repeat(1_000);
    let len = text.len();
    let mut inspected = 0;
    let found = odd::word_with(text.as_bytes(), len, || inspected += 1);
    assert_eq!(found, len..len);
    // One pass to read the text and one to look ahead.
    assert!(
        inspected <= 2 * len,
        "inspected {inspected} bytes of a text of {len}"
    );
}

#[test]
fn zero_repeats_of_a_reversed_empty_range_do_not_panic() {
    let mut text = b"abcdef".to_vec();
    let mut copies = 0;
    odd::repeat(&mut text, 3..2, 0, || copies += 1);
    assert_eq!(copies, 0);
    assert_eq!(text, b"abcdef");
}

#[test]
#[should_panic(
    expected = "repeat range starts at 3 and ends at 2; use a start no greater than the end"
)]
fn a_reversed_repeat_range_names_the_bounds_to_correct() {
    let mut text = b"abcdef".to_vec();
    odd::repeat(&mut text, 3..2, 1, || {});
}

#[test]
fn repeating_an_empty_segment_does_not_copy() {
    let mut text = b"abcdef".to_vec();
    let mut copies = 0;
    odd::repeat(&mut text, 2..2, 200, || copies += 1);
    assert_eq!(copies, 0);
    assert_eq!(text, b"abcdef");
}

#[test]
#[should_panic(expected = "repeat range ends at 4; use an end no greater than 3")]
fn a_repeat_past_the_end_names_the_bound_to_correct() {
    let mut text = b"abc".to_vec();
    odd::repeat(&mut text, 1..4, 1, || {});
}

#[test]
fn oversized_repeats_fail_before_the_first_copy() {
    let mut text = b"abc".to_vec();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        odd::repeat(&mut text, 0..2, usize::MAX, || panic!("copied"));
    }));
    let error = failed.expect_err("an oversized repeat was accepted");
    let message = error.downcast_ref::<&str>().unwrap();
    assert!(message.contains("reduce the repeat count"), "{message}");
    assert_eq!(text, b"abc");
}

#[test]
fn repeating_one_byte_takes_one_copy() {
    let mut text = b"abcdef".to_vec();
    let mut copies = 0;
    odd::repeat(&mut text, 1..2, 200, || copies += 1);
    assert_eq!(copies, 1);
    assert_eq!(&text[..6], b"abcdef");
    assert_eq!(&text[6..], &[b'b'; 200]);
}

#[test]
fn repeating_a_run_of_spaces_takes_one_copy() {
    let mut text = b"a    b".to_vec();
    let mut copies = 0;
    odd::repeat(&mut text, 1..5, 200, || copies += 1);
    assert_eq!(copies, 1);
    assert_eq!(&text[..6], b"a    b");
    assert_eq!(&text[6..], &[b' '; 800]);
}

#[test]
fn repeating_a_suffix_counts_the_original_as_the_first_copy() {
    let mut text = b"abcdef".to_vec();
    let mut copies = 0;
    odd::repeat(&mut text, 4..6, 255, || copies += 1);
    assert_eq!(copies, 8);
    assert_eq!(&text[..4], b"abcd");
    assert_eq!(&text[4..], &b"ef".repeat(256)[..]);
}

#[test]
fn repeated_segments_take_fewer_copies() {
    let mut text = b"abcdef".to_vec();
    let mut copies = 0;
    odd::repeat(&mut text, 1..3, 200, || copies += 1);
    assert_eq!(copies, 9);
    assert_eq!(&text[..6], b"abcdef");
    assert_eq!(&text[6..], &b"bc".repeat(200)[..]);
}

#[test]
fn copying_from_an_empty_example_only_searches_the_destination() {
    let mut searches = 0;
    let mut copies = 0;
    for seed in 0..256 {
        let mut probe = odd::Odd::new(seed);
        probe.below(6);
        probe.below(24);
        if probe.below(10) < 6 {
            continue;
        }
        let mut text = b"alpha".to_vec();
        odd::Odd::new(seed).change_with(&mut text, b"", |bytes, at| {
            searches += 1;
            odd::word(bytes, at)
        });
        assert!(text.is_empty());
        copies += 1;
    }
    assert!(copies > 0);
    assert_eq!(searches, copies);
}

#[test]
fn odd_change_scans_for_a_word_only_when_replacing_one() {
    let mut scanned = 0usize;
    let mut skipped = 0usize;
    let other = b"delta epsilon";
    for seed in 0..64u64 {
        let mut rng = odd::Odd::new(seed);
        let mut text = b"alpha beta gamma".to_vec();
        let before = scanned;
        rng.change_with(&mut text, other, |bytes, at| {
            scanned += 1;
            odd::word(bytes, at)
        });
        if scanned == before {
            skipped += 1;
        }
    }
    assert!(
        skipped > 0 && skipped < 64,
        "skipped word scan on {skipped} of 64 changes"
    );
}

#[test]
fn a_byte_change_with_an_empty_span_still_changes_the_byte() {
    let seed = (0..20_000u64)
        .find(|&seed| {
            let mut probe = odd::Odd::new(seed);
            probe.below(2) == 0
                && probe.below(24) == 0
                && probe.below(10) == 0
                && probe.below(256) as u8 != b'x'
        })
        .expect("no seed chose a byte change with an empty span");
    let mut text = b"x".to_vec();
    odd::Odd::new(seed).change_with(&mut text, b"other", odd::word);
    assert_ne!(text, b"x");
    assert_eq!(text.len(), 1);
}

#[test]
fn a_byte_change_with_no_byte_to_change_stays_a_no_op() {
    let seed = (0..1024u64)
        .find(|&seed| {
            let mut probe = odd::Odd::new(seed);
            probe.below(1);
            probe.below(24);
            probe.below(10) == 0
        })
        .expect("no seed chose a byte change");
    let mut scanned = false;
    let mut text = Vec::new();
    odd::Odd::new(seed).change_with(&mut text, b"other", |bytes, at| {
        scanned = true;
        odd::word(bytes, at)
    });
    assert!(!scanned, "seed {seed} scanned for a word");
    assert!(text.is_empty(), "seed {seed} changed empty text");
}

#[test]
fn quoted_text_is_one_word() {
    let text = br#"xx "a b" yy"#;
    assert_eq!(odd::word(text, 4), 3..8);
    assert_eq!(odd::word(text, 5), 3..8);
    assert_eq!(odd::word(br#""a b""#, 2), 0..5);
}

#[test]
fn single_quoted_text_is_one_word() {
    let text = br#"xx 'a b' yy"#;
    assert_eq!(odd::word(text, 4), 3..8);
    assert_eq!(odd::word(text, 8), 3..8);
    assert_eq!(odd::word(br#"'a b'"#, 2), 0..5);
    assert_eq!(odd::word(br#"xx 'a \'b\' c' 'd'"#, 4), 3..14);
    assert_eq!(odd::word(br#"xx 'say "hi"' yy"#, 5), 3..13);
    assert_eq!(odd::word(br#"xx don't yy"#, 7), 3..8);
}

#[test]
fn apostrophe_inside_a_single_quoted_field_stays_inside() {
    let text = b"'say don't stop'";
    assert_eq!(odd::word(text, 7), 0..16);
    assert_eq!(odd::word(text, 12), 0..16);
}

#[test]
fn punctuation_after_a_contraction_keeps_the_quoted_field_whole() {
    let text = b"'say don't stop.'";
    assert_eq!(odd::word(text, 7), 0..17);
    assert_eq!(odd::word(text, 12), 0..17);
}

#[test]
fn several_contractions_keep_the_quoted_field_whole() {
    let text = b"'we don't say it isn't so'";
    assert_eq!(odd::word(text, 2), 0..text.len());
    assert_eq!(odd::word(text, 12), 0..text.len());
    let text = b"'a\ndon't b' c";
    assert_eq!(odd::word(text, 1), 0..11);
    assert_eq!(odd::word(text, 12), 12..13);
}

#[test]
fn unfinished_quoted_text_is_one_word() {
    let text = br#"xx "a b"#;
    assert_eq!(odd::word(text, 4), 3..7);
    assert_eq!(odd::word(text, 7), 3..7);
    assert_eq!(odd::word(text, 0), 0..2);
}

#[test]
fn escaped_quotes_stay_inside_a_quoted_word() {
    let text = br#"xx "a \"b\" c" "d""#;
    assert_eq!(odd::word(text, 4), 3..14);
    assert_eq!(odd::word(text, 16), 15..18);
    assert_eq!(odd::word(br#""a\\" "b""#, 7), 6..9);
}

#[test]
fn separator_or_end_after_quoted_text_keeps_the_whole_word() {
    assert_eq!(odd::word(br#"{"k": "a b"}"#, 11), 6..11);
    assert_eq!(odd::word(br#"xx "a b" yy"#, 8), 3..8);
    assert_eq!(odd::word(br#""a b""#, 5), 0..5);
    assert_eq!(odd::word(br#""a b""c d""#, 5), 5..10);
}

#[test]
fn tabs_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"a\t123", 0), 0..1);
    assert_eq!(odd::word(b"a\t123", 3), 2..5);
    assert_eq!(odd::word(b"\"a b\"\t\"c\"", 5), 0..5);
}

#[test]
fn vertical_tabs_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"a\x0b123", 0), 0..1);
    assert_eq!(odd::word(b"a\x0b123", 3), 2..5);
    assert_eq!(odd::word(b"\"a b\"\x0b\"c\"", 5), 0..5);
}

#[test]
fn form_feeds_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"a\x0c123", 0), 0..1);
    assert_eq!(odd::word(b"a\x0c123", 3), 2..5);
    assert_eq!(odd::word(b"\"a b\"\x0c\"c\"", 5), 0..5);
}

#[test]
fn record_separators_keep_json_values_apart_in_odd_text() {
    let text = b"\x1e123\x1e456\n";
    assert_eq!(odd::word(text, 2), 1..4);
    assert_eq!(odd::word(text, 6), 5..8);
    assert_eq!(odd::word(b"\"a b\"\x1e123", 5), 0..5);
}

#[test]
fn file_and_group_separators_keep_fields_apart_in_odd_text() {
    for separator in [b'\x1c', b'\x1d'] {
        let text = [b'a', separator, b'1', b'2', b'3'];
        assert_eq!(odd::word(&text, 0), 0..1);
        assert_eq!(odd::word(&text, 3), 2..5);
    }
}

#[test]
fn unit_separators_keep_fields_apart_in_odd_text() {
    let text = b"name\x1f123";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 6), 5..8);
    assert_eq!(odd::word(b"\"a b\"\x1f123", 5), 0..5);
}

#[test]
fn closed_quotes_can_contain_control_separators() {
    let text = b"\"a\tb\" \"c\"";
    assert_eq!(odd::word(text, 1), 0..5);
    assert_eq!(odd::word(text, 3), 0..5);
    assert_eq!(odd::word(text, 7), 6..9);
    assert_eq!(odd::word(b"\"a\nb\"", 1), 0..5);
    assert_eq!(odd::word(b"\"a\0b\"", 3), 0..5);
}

#[test]
fn adjacent_quoted_fields_stay_separate_after_a_newline() {
    let text = b"\"a\n\"\"b\"";
    assert_eq!(odd::word(text, 1), 0..4);
    assert_eq!(odd::word(text, 5), 4..7);
    assert_eq!(odd::word(b"\"a\n\"\"", 1), 0..2);
}

#[test]
fn single_quoted_field_closes_before_non_ascii_text() {
    let text = "'a\nb'é".as_bytes();
    assert_eq!(odd::word(text, 1), 0..5);
    assert_eq!(odd::word(text, 3), 0..5);
}

#[test]
fn a_long_quote_with_many_lines_does_not_hang() {
    use std::{sync::mpsc, time::Duration};
    let mut text = vec![b'\n'; 400_000];
    text[0] = b'"';
    text[399_999] = b'"';
    let (done, end) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(odd::word(&text, 1));
    });
    let found = end.recv_timeout(Duration::from_secs(10));
    assert_eq!(found.ok(), Some(0..400_000));
}

#[test]
fn unfinished_quote_does_not_consume_the_next_quoted_field() {
    for separator in [b'\n', b'\0'] {
        let text = [
            b'"', b'j', b'o', b'b', separator, b'"', b'n', b'e', b'x', b't', b'"',
        ];
        assert_eq!(odd::word(&text, 2), 0..4);
        assert_eq!(odd::word(&text, 7), 5..11);
    }
}

#[test]
fn unfinished_quote_leaves_a_field_that_starts_with_a_separator_whole() {
    for separator in ['\n', '\0'] {
        for field in ["/tmp", "[ab]", "{ab}", " abc"] {
            for rest in ["", "\n\"other", ", \"c\""] {
                let text = format!("\"job{separator}\"{field}\"{rest}");
                assert_eq!(odd::word(text.as_bytes(), 2), 0..4, "{text:?}");
                assert_eq!(odd::word(text.as_bytes(), 7), 5..11, "{text:?}");
            }
        }
    }
    let closed = b"\"a\n\",\"/b\"";
    assert_eq!(odd::word(closed, 1), 0..4);
    assert_eq!(odd::word(closed, 7), 5..9);
}

#[test]
fn a_contraction_in_the_next_field_does_not_close_an_unfinished_quote() {
    let text = b"'job\n'/don't'";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 7), 5..13);
}

#[test]
fn an_apostrophe_does_not_close_an_unfinished_quote_before_it() {
    let text = b"'job\ndon't stop";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 6), 5..10);
    assert_eq!(odd::word(b"'a\nb' c", 1), 0..5);
    assert_eq!(odd::word(b"'a\nb'.", 1), 0..5);
}

#[test]
fn unfinished_quotes_do_not_cross_control_separators() {
    let text = b"\"file\0other";
    assert_eq!(odd::word(text, 2), 0..5);
    assert_eq!(odd::word(text, 8), 6..11);
    let text = b"\"job\r\nnext";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 7), 6..10);
    assert_eq!(odd::word(b"\"one\x1etwo", 6), 5..8);
}

#[test]
fn del_bytes_separate_words_in_odd_text() {
    let text = b"\"job\x7fnext";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 6), 5..9);
    assert_eq!(odd::word(b"name\x7f123", 6), 5..8);
}

#[test]
fn escape_bytes_separate_words_in_odd_text() {
    let text = b"\"job\x1bnext";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 6), 5..9);
    assert_eq!(odd::word(b"name\x1b123", 6), 5..8);
}

#[test]
fn backspace_bytes_separate_words_in_odd_text() {
    let text = b"\"job\x08next";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 6), 5..9);
    assert_eq!(odd::word(b"name\x08123", 6), 5..8);
}

#[test]
fn nul_bytes_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"a\0123", 0), 0..1);
    assert_eq!(odd::word(b"a\0 123", 4), 3..6);
    assert_eq!(odd::word(b"\"a b\"\0\"c\"", 5), 0..5);
}

#[test]
fn asterisks_separate_words_in_odd_text() {
    let text = b"price*100";
    assert_eq!(odd::word(text, 2), 0..5);
    assert_eq!(odd::word(text, 7), 6..9);
    assert_eq!(odd::word(br#""a*b""#, 3), 0..5);
}

#[test]
fn equals_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"a=123", 0), 0..1);
    assert_eq!(odd::word(b"a=123", 3), 2..5);
    assert_eq!(odd::word(b"\"a b\"=\"c\"", 5), 0..5);
}

#[test]
fn backslashes_separate_words_in_odd_text() {
    assert_eq!(odd::word(br"dir\123", 0), 0..3);
    assert_eq!(odd::word(br"dir\123", 5), 4..7);
    assert_eq!(odd::word(br#""dir\123""#, 5), 0..9);
}

#[test]
fn pipes_separate_words_in_odd_text() {
    let text = b"name|123|status";
    assert_eq!(odd::word(text, 6), 5..8);
    assert_eq!(odd::word(text, 10), 9..15);
    assert_eq!(odd::word(br#""a|b"|123"#, 5), 0..5);
}

#[test]
fn at_signs_separate_words_in_odd_text() {
    let text = b"user@host";
    assert_eq!(odd::word(text, 2), 0..4);
    assert_eq!(odd::word(text, 7), 5..9);
    assert_eq!(odd::word(br#""a@b""#, 3), 0..5);
}

#[test]
fn angle_brackets_separate_words_in_odd_text() {
    let text = b"<count>123</count>";
    assert_eq!(odd::word(text, 2), 1..6);
    assert_eq!(odd::word(text, 8), 7..10);
    assert_eq!(odd::word(br#""a<b>c""#, 3), 0..7);
}

#[test]
fn parentheses_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"f(123)", 0), 0..1);
    assert_eq!(odd::word(b"f(123)", 3), 2..5);
    assert_eq!(odd::word(b"(\"a b\")", 6), 1..6);
}

#[test]
fn query_separators_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"path?a=1&b=2", 0), 0..4);
    assert_eq!(odd::word(b"path?a=1&b=2", 5), 5..6);
    assert_eq!(odd::word(b"path?a=1&b=2", 7), 7..8);
    assert_eq!(odd::word(b"path?a=1&b=2", 9), 9..10);
    assert_eq!(odd::word(b"\"a b\"?\"c\"", 5), 0..5);
    assert_eq!(odd::word(b"\"a b\"&\"c\"", 5), 0..5);
}

#[test]
fn exclamation_marks_separate_words_in_odd_text() {
    assert_eq!(odd::word(b"status!123", 2), 0..6);
    assert_eq!(odd::word(b"status!123", 8), 7..10);
    assert_eq!(odd::word(b"\"a!b\"", 3), 0..5);
}

#[test]
fn backquotes_separate_words_in_odd_text() {
    let text = b"`run 123` next";
    assert_eq!(odd::word(text, 2), 1..4);
    assert_eq!(odd::word(text, 6), 5..8);
    assert_eq!(odd::word(b"\"a`b\"", 3), 0..5);
}

#[test]
fn url_fragments_are_separate_words_in_odd_text() {
    let text = b"page?id=123#top";
    assert_eq!(odd::word(text, 9), 8..11);
    assert_eq!(odd::word(text, 13), 12..15);
    assert_eq!(odd::word(br#""123#top""#, 2), 0..9);
}

#[test]
fn unquoted_words_stop_at_adjacent_quotes() {
    assert_eq!(odd::word(br#"a"b c""#, 0), 0..1);
    assert_eq!(odd::word(br#""a b"c"#, 5), 5..6);
}

#[test]
fn unquoted_word_after_single_quoted_text_starts_after_the_quote() {
    assert_eq!(odd::word(b"'a b'c", 5), 5..6);
    assert_eq!(odd::word(b"'a b'c", 6), 5..6);
}

#[test]
fn word_clamps_an_index_past_the_end_of_text() {
    assert_eq!(odd::word(b"a b", 10), 2..3);
    assert_eq!(odd::word(br#""a b""#, 10), 0..5);
    assert_eq!(odd::word(b"", 1), 0..0);
}

#[test]
fn a_huge_odd_text_does_not_flood_the_log() {
    let named = |example: String| {
        let failed = std::panic::catch_unwind(|| odd::each(vec![example], |_| panic!("broke")));
        failed
            .unwrap_err()
            .downcast_ref::<String>()
            .unwrap()
            .clone()
    };
    let short = named("[1]".to_string());
    assert!(
        short.contains("the reader panicked before answering input 1 (3 bytes)"),
        "{short}"
    );
    assert!(!short.contains("[1]"), "{short}");
    assert!(short.contains("fix the reader"), "{short}");
    let long = named("\0".repeat(100_000));
    assert!(long.len() < 20_000, "{} bytes in the log", long.len());
    assert!(long.contains("(100000 bytes)"));
}

#[test]
fn reader_finishes_cleaning_up_before_each_returns() {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    struct Guard(Arc<AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(50));
            self.0.store(true, Ordering::Release);
        }
    }
    let done = Arc::new(AtomicBool::new(false));
    let guard = Guard(done.clone());
    odd::each(vec!["[1]".to_string()], move |_| {
        let _ = &guard;
        true
    });
    assert!(
        done.load(Ordering::Acquire),
        "worker thread was still dropping the reader after each returned"
    );
}

#[test]
fn cleanup_panic_after_the_last_answer_does_not_lose_the_count() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Guard(Arc<AtomicBool>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
            panic!("cleanup broke");
        }
    }
    let dropped = Arc::new(AtomicBool::new(false));
    let guard = Guard(dropped.clone());
    odd::each(vec!["[1]".to_string()], move |_| {
        let _ = &guard;
        true
    });
    assert!(
        dropped.load(Ordering::Acquire),
        "reader cleanup did not run"
    );
}

#[test]
fn cleanup_panic_payload_drop_does_not_lose_the_count() {
    struct Payload;
    impl Drop for Payload {
        fn drop(&mut self) {
            panic!("payload cleanup broke");
        }
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            std::panic::panic_any(Payload);
        }
    }
    let guard = Guard;
    odd::each(vec!["[1]".to_string()], move |_| {
        let _ = &guard;
        true
    });
}

#[test]
fn nested_cleanup_panic_payloads_do_not_lose_the_count() {
    struct Last;
    impl Drop for Last {
        fn drop(&mut self) {
            panic!("last payload cleanup broke");
        }
    }
    struct Payload;
    impl Drop for Payload {
        fn drop(&mut self) {
            std::panic::panic_any(Last);
        }
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            std::panic::panic_any(Payload);
        }
    }
    let guard = Guard;
    odd::each(vec!["[1]".to_string()], move |_| {
        let _ = &guard;
        true
    });
}

#[test]
fn a_reader_that_hangs_while_cleaning_up_times_out() {
    use std::{
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };
    struct Guard {
        cleaning: Arc<AtomicBool>,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            self.cleaning.store(true, Ordering::Release);
            let (lock, wake) = &*self.gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
    }
    let cleaning = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard {
        cleaning: cleaning.clone(),
        gate: gate.clone(),
    };
    let check = move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(500),
        );
    };
    let (done, end) = mpsc::channel();
    std::thread::spawn(move || {
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).is_err();
        let _ = done.send(failed);
    });
    let finished = end.recv_timeout(Duration::from_secs(5));
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert_eq!(finished.ok(), Some(true));
    assert!(cleaning.load(Ordering::Acquire));
}

#[test]
fn a_reader_that_hangs_cleaning_up_after_a_panic_times_out() {
    use std::{
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::Duration,
    };
    struct Guard {
        cleaning: Arc<AtomicBool>,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            self.cleaning.store(true, Ordering::Release);
            let (lock, wake) = &*self.gate;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
    }
    let cleaning = Arc::new(AtomicBool::new(false));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard {
        cleaning: cleaning.clone(),
        gate: gate.clone(),
    };
    let check = move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let _ = &guard;
                panic!("broke")
            },
            Duration::from_millis(500),
        );
    };
    let (done, end) = mpsc::channel();
    std::thread::spawn(move || {
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check)).is_err();
        let _ = done.send(failed);
    });
    let finished = end.recv_timeout(Duration::from_secs(5));
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert_eq!(finished.ok(), Some(true));
    assert!(cleaning.load(Ordering::Acquire));
}

#[test]
fn cleanup_timeout_says_cleanup_hung_and_what_to_do() {
    use std::{
        sync::{Arc, Condvar, Mutex, mpsc},
        time::Duration,
    };
    struct Guard(Arc<(Mutex<bool>, Condvar)>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let (lock, wake) = &*self.0;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard(gate.clone());
    let check = move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(200),
        );
    };
    let (done, end) = mpsc::channel();
    std::thread::spawn(move || {
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
            .expect_err("a reader that hung during cleanup was accepted");
        let message = error
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| error.downcast_ref::<&str>().map(|s| (*s).to_string()))
            .unwrap();
        let _ = done.send(message);
    });
    let message = end.recv_timeout(Duration::from_secs(5)).unwrap();
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert!(
        message.contains("reader did not finish cleaning up"),
        "{message}"
    );
    assert!(message.contains("within 200ms"), "{message}");
    assert!(message.contains("make reader cleanup return"), "{message}");
    // Every input was answered, so none of them is worth saving.
    assert!(message.contains("after answering every input"), "{message}");
    assert!(!message.contains("save what the reader gets"), "{message}");
}

#[test]
fn cleanup_timeout_after_refusal_reports_both_problems() {
    use std::{
        sync::{Arc, Condvar, Mutex},
        time::Duration,
    };
    struct Guard(Arc<(Mutex<bool>, Condvar)>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let (lock, wake) = &*self.0;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard(gate.clone());
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let _ = &guard;
                false
            },
            Duration::from_millis(200),
        );
    }))
    .expect_err("a reader that refused an example and hung was accepted");
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("reader did not finish cleaning up"),
        "{message}"
    );
    assert!(
        message.contains("an example is no longer valid"),
        "{message}"
    );
    assert!(
        message.contains("broaden the reader or correct the example"),
        "{message}"
    );
}

#[test]
fn cleanup_timeout_after_panic_reports_both_problems() {
    use std::{
        sync::{Arc, Condvar, Mutex},
        time::Duration,
    };
    struct Guard(Arc<(Mutex<bool>, Condvar)>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let (lock, wake) = &*self.0;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard(gate.clone());
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let _ = &guard;
                panic!("broke");
            },
            Duration::from_millis(200),
        );
    }))
    .expect_err("a reader that panicked and hung was accepted");
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("reader did not finish cleaning up"),
        "{message}"
    );
    assert!(message.contains("the reader panicked"), "{message}");
    assert!(
        message.contains("fix the reader and run again"),
        "{message}"
    );

    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            panic!("bad example");
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard(gate.clone());
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec![Example],
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(200),
        );
    }))
    .expect_err("a preparation panic followed by hung cleanup was accepted");
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("reader did not finish cleaning up"),
        "{message}"
    );
    assert!(
        message.contains("panic while preparing examples"),
        "{message}"
    );
    assert!(
        message.contains("check how each example supplies its bytes and run again"),
        "{message}"
    );
}

#[test]
fn cleanup_timeout_after_preparation_panic_says_cleanup_hung() {
    use std::{
        sync::{Arc, Condvar, Mutex, mpsc},
        time::Duration,
    };
    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            panic!("bad example");
        }
    }
    struct Guard(Arc<(Mutex<bool>, Condvar)>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let (lock, wake) = &*self.0;
            let mut open = lock.lock().unwrap();
            while !*open {
                open = wake.wait(open).unwrap();
            }
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let guard = Guard(gate.clone());
    let check = move || {
        odd::each_within(
            vec![Example],
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(200),
        );
    };
    let (done, end) = mpsc::channel();
    std::thread::spawn(move || {
        let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check))
            .expect_err("a reader that hung during cleanup was accepted");
        let message = error
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| error.downcast_ref::<&str>().map(|s| (*s).to_string()))
            .unwrap();
        let _ = done.send(message);
    });
    let message = end.recv_timeout(Duration::from_secs(5)).unwrap();
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert!(
        message.contains("reader did not finish cleaning up"),
        "{message}"
    );
    assert!(
        message.contains("the first input while preparing examples"),
        "{message}"
    );
    assert!(message.contains("within 200ms"), "{message}");
    assert!(message.contains("make reader cleanup return"), "{message}");
}

#[test]
#[should_panic(expected = "reader timeout is zero; pass a positive duration")]
fn a_zero_reader_timeout_names_the_limit_to_correct() {
    odd::each_within(vec!["[1]"], |_| true, std::time::Duration::ZERO);
}

#[test]
fn subsecond_timeout_reports_the_actual_limit_instead_of_zero_seconds() {
    use std::{
        sync::{Arc, Condvar, Mutex},
        time::Duration,
    };
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let wait = gate.clone();
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let (lock, wake) = &*wait;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = wake.wait(open).unwrap();
                }
                true
            },
            Duration::from_millis(200),
        );
    }))
    .expect_err("a hanging reader was accepted");
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(message.contains("within 200ms"), "{message}");
    assert!(!message.contains("within 0 seconds"), "{message}");
}

#[test]
fn a_timed_out_reader_does_not_keep_receiving_odd_text() {
    use std::{
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    };
    struct Guard(mpsc::Sender<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let wait = gate.clone();
    let (done, dropped) = mpsc::channel();
    let guard = Guard(done);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec!["[1]".to_string()],
            move |_| {
                let _ = &guard;
                if seen.fetch_add(1, Ordering::Relaxed) == 0 {
                    let (lock, wake) = &*wait;
                    let mut open = lock.lock().unwrap();
                    while !*open {
                        open = wake.wait(open).unwrap();
                    }
                }
                true
            },
            Duration::from_millis(200),
        );
    }));
    assert!(failed.is_err());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    dropped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn a_timed_out_fingerprint_does_not_send_text_to_the_reader() {
    use std::{cell::Cell, sync::mpsc, time::Duration};
    let (go, wait) = mpsc::channel();
    let (reading, calls) = mpsc::channel();
    let (started, blocked) = mpsc::channel();
    let first = Cell::new(true);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_with(
            vec!["[1]"],
            move |_| {
                reading.send(()).unwrap();
                true
            },
            Duration::from_millis(200),
            move |_| {
                if first.replace(false) {
                    return [0, 0];
                }
                started.send(()).unwrap();
                wait.recv().unwrap();
                [1, 0]
            },
        );
    }));
    let error = failed.expect_err("a blocked fingerprint was accepted");
    blocked.try_recv().unwrap();
    go.send(()).unwrap();
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("no new odd text within 200ms after input 1"),
        "{message}"
    );
    assert!(message.contains("fingerprinting"), "{message}");
    assert!(!message.contains("make the reader return"), "{message}");
    calls.try_recv().unwrap();
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(5)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_fingerprint_panic_before_hung_cleanup_does_not_blame_the_reader() {
    use std::{cell::Cell, sync::mpsc, time::Duration};
    struct Guard(mpsc::Receiver<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.recv();
        }
    }
    let (go, wait) = mpsc::channel();
    let guard = Guard(wait);
    let first = Cell::new(true);
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_with(
            vec!["[1]"],
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(200),
            move |_| {
                assert!(first.replace(false), "broke");
                [0, 0]
            },
        );
    }))
    .expect_err("a panicking fingerprint was accepted");
    let _ = go.send(());
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("reader did not finish cleaning up"),
        "{message}"
    );
    assert!(
        message.contains("panic while making odd text; check text generation"),
        "{message}"
    );
    assert!(!message.contains("the reader panicked"), "{message}");
}

#[test]
fn a_fingerprint_that_hangs_cleaning_up_does_not_blame_the_reader() {
    use std::{sync::mpsc, time::Duration};
    struct Guard(mpsc::Receiver<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.recv();
        }
    }
    let (go, wait) = mpsc::channel();
    let guard = Guard(wait);
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_with(
            vec!["[1]"],
            |_| false,
            Duration::from_millis(200),
            move |_| {
                let _ = &guard;
                [0, 0]
            },
        );
    }))
    .expect_err("a fingerprint that hung during cleanup was accepted");
    let _ = go.send(());
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("fingerprint did not finish cleaning up within 200ms"),
        "{message}"
    );
    assert!(
        message.contains("make fingerprint cleanup return"),
        "{message}"
    );
    assert!(
        message.contains("an example is no longer valid"),
        "{message}"
    );
    assert!(!message.contains("reader cleanup"), "{message}");
}

#[test]
fn reader_and_fingerprint_cleanup_each_get_the_whole_time_limit() {
    use std::time::Duration;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    let (reader, hasher) = (Guard, Guard);
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_with(
            vec!["[1]"],
            move |_| {
                let _ = &reader;
                false
            },
            Duration::from_secs(1),
            move |_| {
                let _ = &hasher;
                [0, 0]
            },
        );
    }))
    .expect_err("a refused example was accepted");
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("an example is no longer valid"),
        "{message}"
    );
    assert!(!message.contains("did not finish"), "{message}");
}

#[test]
fn reader_and_panic_payload_cleanup_each_get_the_whole_time_limit() {
    use std::time::Duration;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    let reader = Guard;
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec!["[1]"],
            move |_| {
                let _ = &reader;
                std::panic::panic_any(Guard);
            },
            Duration::from_secs(1),
        );
    }))
    .expect_err("a panicking reader was accepted");
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("the reader panicked before answering input 1"),
        "{message}"
    );
    assert!(!message.contains("did not finish"), "{message}");
}

#[test]
fn a_panic_value_that_hangs_cleaning_up_does_not_blame_the_reader() {
    use std::{cell::Cell, sync::mpsc, time::Duration};
    struct Guard(mpsc::Receiver<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.recv();
        }
    }
    let (go, wait) = mpsc::channel();
    let wait = Cell::new(Some(wait));
    let error = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_with(
            vec!["[1]"],
            |_| true,
            Duration::from_millis(200),
            move |_| std::panic::panic_any(Guard(wait.take().unwrap())),
        );
    }))
    .expect_err("a panic value that hung during cleanup was accepted");
    let _ = go.send(());
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("panic value did not finish cleaning up within 200ms"),
        "{message}"
    );
    assert!(
        message.contains("make panic value cleanup return"),
        "{message}"
    );
    assert!(message.contains("check fingerprinting"), "{message}");
    assert!(!message.contains("reader cleanup"), "{message}");
}

#[test]
fn idle_reader_checks_ten_times_per_second() {
    let checks = std::time::Duration::from_secs(1).as_millis() / odd::POLL.as_millis();
    assert_eq!(checks, 10);
}

#[test]
fn a_busy_reader_is_not_cut_off_by_the_total_time() {
    use std::time::Duration;
    let mut answered = 0usize;
    odd::each_within(
        vec!["[1]".to_string()],
        move |_| {
            answered += 1;
            if answered <= 20 {
                std::thread::sleep(Duration::from_millis(35));
            }
            true
        },
        Duration::from_millis(500),
    );
}

#[test]
fn a_reader_panic_does_not_print_the_input_before_it_is_caught() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("the reader panicked before answering input 1"));
    assert!(!log.contains("private-corpus-text"));
}

#[test]
#[ignore]
fn reader_panic_in_a_process_of_its_own() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["private-corpus-text".to_string()], |text| {
            panic!("invalid input: {}", String::from_utf8_lossy(text));
        });
    });
    assert!(failed.is_err());
}

#[test]
fn a_replaced_panic_hook_does_not_print_the_next_readers_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "replaced_panic_hook_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-hook-text"), "{log}");
    assert!(
        log.contains("the reader panicked before answering input 1"),
        "{log}"
    );
}

#[test]
#[ignore]
fn replaced_panic_hook_in_a_process_of_its_own() {
    odd::each(vec!["[1]".to_string()], |_| true);
    drop(std::panic::take_hook());
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["private-hook-text".to_string()], |text| {
            panic!("invalid input: {}", String::from_utf8_lossy(text));
        });
    });
    assert!(failed.is_err());
}

#[test]
fn a_reader_that_drops_the_panic_hook_does_not_print_its_next_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_drops_the_panic_hook_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-next-text"), "{log}");
    assert!(
        log.contains("the reader panicked before answering input 2"),
        "{log}"
    );
}

#[test]
#[ignore]
fn reader_drops_the_panic_hook_in_a_process_of_its_own() {
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec!["[1]", "private-next-text"], |text| {
            if text == b"[1]" {
                drop(std::panic::take_hook());
                return true;
            }
            panic!("invalid input: {}", String::from_utf8_lossy(text));
        });
    });
    assert!(failed.is_err());
}

#[test]
fn fingerprint_panics_after_a_reader_drops_the_hook_stay_private() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "fingerprint_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-fingerprint-text"));
    assert!(
        log.contains("panic while making odd text after input 1; check text generation"),
        "{log}"
    );
    assert!(!log.contains("fix the reader"), "{log}");
}

#[test]
#[ignore]
fn fingerprint_panic_in_a_process_of_its_own() {
    let failed = std::panic::catch_unwind(|| {
        let first = std::cell::Cell::new(true);
        odd::each_with(
            vec!["[1]"],
            |_| {
                drop(std::panic::take_hook());
                true
            },
            std::time::Duration::from_secs(60),
            move |text| {
                if first.replace(false) {
                    return [0, 0];
                }
                panic!(
                    "private-fingerprint-text: {}",
                    String::from_utf8_lossy(text)
                );
            },
        );
    });
    assert!(failed.is_err());
}

#[test]
fn a_failure_after_the_reader_finished_can_be_understood() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "failure_after_a_reader_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("caller-check-text"), "{log}");
    assert!(!log.contains("other-thread-text"), "{log}");
    assert!(
        log.contains("if a test that uses no reader failed, run it alone to see its message"),
        "{log}"
    );
}

#[test]
#[ignore]
fn failure_after_a_reader_in_a_process_of_its_own() {
    odd::each(vec!["[1]".to_string()], |_| true);
    let failed = std::panic::catch_unwind(|| {
        panic!("caller-check-text");
    });
    assert!(failed.is_err());
    let other = std::thread::spawn(|| {
        panic!("other-thread-text");
    });
    assert!(other.join().is_err());
}

#[test]
fn a_panic_in_a_readers_own_thread_does_not_print_the_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_thread_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-thread-text"));
    assert!(!log.contains("corpus.rs"), "{log}");
    assert!(log.contains("its message is hidden"), "{log}");
    assert!(
        log.contains(
            "its message is hidden because it may contain reader input; fix the reader and run again"
        ),
        "{log}"
    );
}

#[test]
fn a_hidden_panic_with_a_closed_log_does_not_end_the_process() {
    let (reader, log) = std::io::pipe().unwrap();
    drop(reader);
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_thread_panic_in_a_process_of_its_own",
        ])
        .stderr(log)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn reader_thread_panic_in_a_process_of_its_own() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["private-thread-text".to_string()], |text| {
            let text = text.to_vec();
            std::thread::Builder::new()
                .name("reader-child".to_string())
                .spawn(move || {
                    panic!("invalid input: {}", String::from_utf8_lossy(&text));
                })
                .unwrap()
                .join()
                .unwrap();
            true
        });
    });
    assert!(failed.is_err());
}

#[test]
fn dropping_a_reader_panic_payload_does_not_print_the_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_panic_payload_drop_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-payload-text"), "{log}");
    assert!(log.contains("its message is hidden"), "{log}");
}

#[test]
#[ignore]
fn reader_panic_payload_drop_in_a_process_of_its_own() {
    struct Payload(Vec<u8>);
    impl Drop for Payload {
        fn drop(&mut self) {
            let text = std::mem::take(&mut self.0);
            let _ = std::thread::spawn(move || {
                panic!("invalid input: {}", String::from_utf8_lossy(&text));
            })
            .join();
        }
    }
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["private-payload-text".to_string()], |text| {
            std::panic::panic_any(Payload(text.to_vec()));
        });
    });
    assert!(failed.is_err());
}

#[test]
fn reader_cleanup_that_drops_the_panic_hook_does_not_print_the_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_cleanup_drops_the_panic_hook_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-cleanup-text"), "{log}");
    assert!(
        log.contains("the reader panicked before answering input 1"),
        "{log}"
    );
}

#[test]
#[ignore]
fn reader_cleanup_drops_the_panic_hook_in_a_process_of_its_own() {
    struct Payload(Vec<u8>);
    impl Drop for Payload {
        fn drop(&mut self) {
            panic!("invalid input: {}", String::from_utf8_lossy(&self.0));
        }
    }
    struct Cleanup;
    impl Drop for Cleanup {
        fn drop(&mut self) {
            drop(std::panic::take_hook());
        }
    }
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            drop(std::panic::take_hook());
            std::panic::panic_any(Cleanup);
        }
    }
    let failed = std::panic::catch_unwind(|| {
        let guard = Guard;
        odd::each(vec!["private-cleanup-text".to_string()], move |text| {
            let _ = &guard;
            std::panic::panic_any(Payload(text.to_vec()));
        });
    });
    assert!(failed.is_err());
}

#[test]
fn dropping_a_readers_thread_local_does_not_print_the_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_thread_local_drop_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-thread-local-text"), "{log}");
    assert!(log.contains("its message is hidden"), "{log}");
}

#[test]
#[ignore]
fn reader_thread_local_drop_in_a_process_of_its_own() {
    use std::{cell::RefCell, sync::mpsc, time::Duration};
    struct Held {
        text: Vec<u8>,
        done: mpsc::Sender<()>,
    }
    impl Drop for Held {
        fn drop(&mut self) {
            let text = std::mem::take(&mut self.text);
            let _ = std::thread::spawn(move || {
                panic!("invalid input: {}", String::from_utf8_lossy(&text));
            })
            .join();
            let _ = self.done.send(());
        }
    }
    thread_local! {
        static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
    }
    let (done, finished) = mpsc::channel();
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            drop(std::panic::take_hook());
        }
    }
    let guard = Guard;
    odd::each_with(
        vec!["private-thread-local-text"],
        move |text| {
            HELD.with(|held| {
                let mut held = held.borrow_mut();
                if held.is_none() {
                    *held = Some(Held {
                        text: text.to_vec(),
                        done: done.clone(),
                    });
                }
            });
            true
        },
        Duration::from_secs(60),
        move |text| {
            use std::{collections::hash_map::DefaultHasher, hash::Hasher};
            let _ = &guard;
            let mut hash = DefaultHasher::new();
            hash.write(text);
            [hash.finish(), text.len() as u64]
        },
    );
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn detached_thread_from_reader_cleanup_does_not_print_the_input() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "detached_reader_cleanup_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-detached-text"), "{log}");
    assert!(log.contains("its message is hidden"), "{log}");
}

#[test]
#[ignore]
fn detached_reader_cleanup_in_a_process_of_its_own() {
    use std::{cell::RefCell, sync::mpsc, time::Duration};
    struct Held {
        text: Vec<u8>,
        go: mpsc::Receiver<()>,
        done: mpsc::Sender<()>,
    }
    impl Drop for Held {
        fn drop(&mut self) {
            let text = std::mem::take(&mut self.text);
            let go = std::mem::replace(&mut self.go, mpsc::channel().1);
            let done = self.done.clone();
            std::thread::spawn(move || {
                go.recv().unwrap();
                let _ = std::panic::catch_unwind(|| {
                    panic!("invalid input: {}", String::from_utf8_lossy(&text));
                });
                let _ = done.send(());
            });
        }
    }
    thread_local! {
        static HELD: RefCell<Option<Held>> = const { RefCell::new(None) };
    }
    let (go, wait) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let mut wait = Some(wait);
    odd::each(vec!["private-detached-text".to_string()], move |text| {
        HELD.with(|held| {
            if let Some(go) = wait.take() {
                *held.borrow_mut() = Some(Held {
                    text: text.to_vec(),
                    go,
                    done: done.clone(),
                });
            }
        });
        true
    });
    go.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn copying_an_example_does_not_print_its_private_text() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "example_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-example-text"));
    assert!(log.contains("panic while preparing examples"), "{log}");
    assert!(
        log.contains("check how each example supplies its bytes"),
        "{log}"
    );
    assert!(!log.contains("fix the reader"), "{log}");
}

#[test]
#[ignore]
fn example_panic_in_a_process_of_its_own() {
    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            panic!("private-example-text");
        }
    }
    let failed = std::panic::catch_unwind(|| odd::each_from(vec![Example], |_| true));
    assert!(failed.is_err());
}

#[test]
fn an_example_that_drops_the_panic_hook_does_not_print_the_next_one() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "example_drops_the_panic_hook_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-second-example"), "{log}");
    assert!(
        log.contains("panic while preparing examples, example 2 in the supplied list"),
        "{log}"
    );
}

#[test]
#[ignore]
fn example_drops_the_panic_hook_in_a_process_of_its_own() {
    enum Example {
        DropsHook,
        Panics,
    }
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            match self {
                Self::DropsHook => {
                    drop(std::panic::take_hook());
                    b"[1]"
                }
                Self::Panics => panic!("private-second-example"),
            }
        }
    }
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec![Example::DropsHook, Example::Panics], |_| true);
    });
    assert!(failed.is_err());
}

#[test]
fn an_example_that_drops_the_panic_hook_does_not_print_itself() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "example_fingerprint_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-own-text"), "{log}");
    assert!(
        log.contains("panic while preparing examples, example 1 in the supplied list"),
        "{log}"
    );
}

#[test]
#[ignore]
fn example_fingerprint_panic_in_a_process_of_its_own() {
    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            drop(std::panic::take_hook());
            b"private-own-text"
        }
    }
    let failed = std::panic::catch_unwind(|| {
        odd::each_with(
            vec![Example],
            |_| true,
            std::time::Duration::from_secs(60),
            |text| panic!("invalid input: {}", String::from_utf8_lossy(text)),
        );
    });
    assert!(failed.is_err());
}

#[test]
fn duplicate_example_cleanup_stays_private_after_reading_drops_the_hook() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "duplicate_example_cleanup_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-duplicate-text"));
    assert!(log.contains("panic while preparing examples, example 2 in the supplied list"));
}

#[test]
#[ignore]
fn duplicate_example_cleanup_in_a_process_of_its_own() {
    struct Example(&'static str, bool);
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            if self.1 {
                drop(std::panic::take_hook());
            }
            self.0.as_bytes()
        }
    }
    impl Drop for Example {
        fn drop(&mut self) {
            if self.1 {
                panic!("invalid input: {}", self.0);
            }
        }
    }
    let text = "private-duplicate-text";
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec![Example(text, false), Example(text, true)], |_| true);
    });
    assert!(failed.is_err());
}

#[test]
fn example_cleanup_stays_private_after_a_fingerprint_drops_the_hook() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "example_cleanup_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-example-cleanup"));
    assert!(log.contains("panic while preparing examples"));
}

#[test]
#[ignore]
fn example_cleanup_panic_in_a_process_of_its_own() {
    struct Example(&'static str);
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            self.0.as_bytes()
        }
    }
    impl Drop for Example {
        fn drop(&mut self) {
            panic!("invalid input: {}", self.0);
        }
    }
    let failed = std::panic::catch_unwind(|| {
        odd::each_with(
            vec![Example("private-example-cleanup")],
            |_| true,
            std::time::Duration::from_secs(60),
            |_| {
                drop(std::panic::take_hook());
                [0, 0]
            },
        );
    });
    assert!(failed.is_err());
}

#[test]
fn leftover_examples_stay_private_after_preparation_times_out() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "leftover_examples_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!log.contains("private-leftover-text"), "{log}");
}

#[test]
fn a_leftover_panic_does_not_expose_the_next_cleanup_panic() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "leftover_examples_in_a_process_of_its_own",
        ])
        .env("SPOOL_TEST_FIRST_LEFTOVER_PANICS", "1")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("example preparation did not finish"), "{log}");
    assert!(!log.contains("private-leftover-text"), "{log}");
}

#[test]
#[ignore]
fn leftover_examples_in_a_process_of_its_own() {
    use std::{
        sync::{Arc, Condvar, Mutex, mpsc},
        time::Duration,
    };
    enum Example {
        Blocks(Arc<(Mutex<bool>, Condvar)>),
        DropsHook,
        Panics,
    }
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            if let Self::Blocks(gate) = self {
                let (lock, wake) = &**gate;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = wake.wait(open).unwrap();
                }
            }
            b"[1]"
        }
    }
    impl Drop for Example {
        fn drop(&mut self) {
            match self {
                Self::Blocks(_) => {}
                Self::DropsHook => drop(std::panic::take_hook()),
                Self::Panics => panic!("private-leftover-text"),
            }
        }
    }
    struct Guard(mpsc::Sender<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let mut valid = vec![Example::Blocks(gate.clone())];
    if std::env::var_os("SPOOL_TEST_FIRST_LEFTOVER_PANICS").is_some() {
        valid.push(Example::Panics);
    }
    valid.extend([Example::DropsHook, Example::Panics]);
    let (done, dropped) = mpsc::channel();
    let guard = Guard(done);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            valid,
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(200),
        );
    }));
    assert!(failed.is_err());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    dropped.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn a_reader_timeout_prints_its_diagnostic_instead_of_hiding_it() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "reader_timeout_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(log.contains("no answer within 200ms to input 1"), "{log}");
    assert!(!log.contains("its message is hidden"), "{log}");
    assert!(!log.contains("private-timeout-text"), "{log}");
}

#[test]
#[ignore]
fn reader_timeout_in_a_process_of_its_own() {
    use std::{
        sync::{Arc, Condvar, Mutex},
        time::Duration,
    };
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let wait = gate.clone();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            vec!["private-timeout-text".to_string()],
            move |_| {
                let (lock, wake) = &*wait;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = wake.wait(open).unwrap();
                }
                true
            },
            Duration::from_millis(200),
        );
    }));
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    assert!(failed.is_err());
}

#[test]
fn preparation_can_take_longer_than_the_idle_limit_when_making_progress() {
    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            std::thread::sleep(std::time::Duration::from_millis(35));
            b"[1]"
        }
    }
    let error = std::panic::catch_unwind(|| {
        odd::each_within(
            (0..20).map(|_| Example).collect(),
            |_| false,
            std::time::Duration::from_millis(300),
        );
    })
    .expect_err("a refused example was accepted");
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("an example is no longer valid"),
        "{message}"
    );
}

#[test]
fn a_slow_example_is_reported_as_preparation() {
    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            std::thread::sleep(std::time::Duration::from_millis(200));
            b"[1]"
        }
    }
    let error = std::panic::catch_unwind(|| {
        odd::each_within(
            vec![Example],
            |_| true,
            std::time::Duration::from_millis(20),
        );
    })
    .expect_err("slow preparation was accepted");
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("example preparation did not finish"),
        "{message}"
    );
    assert!(
        message.contains("check how each example supplies its bytes"),
        "{message}"
    );
}

#[test]
fn preparation_failure_names_the_supplied_example() {
    use std::time::Duration;
    enum Example {
        Good,
        Panic,
        Slow,
    }
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            match self {
                Self::Good => b"[1]",
                Self::Panic => panic!("bad example"),
                Self::Slow => {
                    std::thread::sleep(Duration::from_millis(200));
                    b"[1]"
                }
            }
        }
    }
    let panic_error = std::panic::catch_unwind(|| {
        odd::each_from(vec![Example::Good, Example::Good, Example::Panic], |_| true);
    })
    .expect_err("a panicking example was accepted");
    let panic_message = panic_error.downcast_ref::<String>().unwrap();
    assert!(
        panic_message.contains("panic while preparing examples, example 3 in the supplied list"),
        "{panic_message}"
    );

    let timeout_error = std::panic::catch_unwind(|| {
        odd::each_within(
            vec![Example::Good, Example::Slow],
            |_| true,
            Duration::from_millis(20),
        );
    })
    .expect_err("a slow example was accepted");
    let timeout_message = timeout_error.downcast_ref::<String>().unwrap();
    assert!(
        timeout_message.contains(
            "example preparation did not finish within 20ms, example 2 in the supplied list"
        ),
        "{timeout_message}"
    );
}

#[test]
fn a_panic_while_fingerprinting_an_example_names_the_step() {
    let error = std::panic::catch_unwind(|| {
        odd::each_with(
            vec!["[1]", "[2]"],
            |_| true,
            std::time::Duration::from_secs(60),
            |text| {
                assert_ne!(text, b"[2]");
                [0, 0]
            },
        );
    })
    .expect_err("a panicking fingerprint was accepted");
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("example 2 in the supplied list"),
        "{message}"
    );
    assert!(
        message.contains("check fingerprinting and run again"),
        "{message}"
    );
    assert!(!message.contains("supplies its bytes"), "{message}");
}

#[test]
fn nested_preparation_panic_payloads_do_not_blame_the_reader() {
    struct Last;
    impl Drop for Last {
        fn drop(&mut self) {
            panic!("last payload broke");
        }
    }
    struct Payload;
    impl Drop for Payload {
        fn drop(&mut self) {
            std::panic::panic_any(Last);
        }
    }
    struct Example;
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            std::panic::panic_any(Payload);
        }
    }
    let error = std::panic::catch_unwind(|| odd::each_from(vec![Example], |_| true))
        .expect_err("a panicking example was accepted");
    let message = error.downcast_ref::<String>().unwrap();
    assert!(
        message.contains("panic while preparing examples, example 1 in the supplied list"),
        "{message}"
    );
    assert!(!message.contains("the reader panicked"), "{message}");
}

#[test]
fn timed_out_preparation_keeps_the_failing_example_position() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    struct Example<'a>(Option<&'a AtomicBool>);
    impl AsRef<[u8]> for Example<'_> {
        fn as_ref(&self) -> &[u8] {
            if let Some(stop) = self.0 {
                stop.store(true, Ordering::Release);
            }
            b"[1]"
        }
    }
    let stopped = AtomicBool::new(false);
    let prepared = AtomicUsize::new(0);
    let example = AtomicUsize::new(0);
    odd::pack(
        vec![Example(None), Example(Some(&stopped)), Example(None)],
        &stopped,
        &prepared,
        &example,
    );
    assert_eq!(example.load(Ordering::Acquire), 2);
}

#[test]
fn completed_packing_keeps_the_example_position_for_a_timeout() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let stopped = AtomicBool::new(false);
    let prepared = AtomicUsize::new(0);
    let example = AtomicUsize::new(0);
    odd::pack(vec![b"[1]", b"[2]"], &stopped, &prepared, &example);
    stopped.store(true, Ordering::Release);
    assert_eq!(example.load(Ordering::Acquire), 2);
}

#[test]
fn timed_out_preparation_does_not_read_further_examples() {
    use std::{
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    };
    struct Example {
        reads: Arc<AtomicUsize>,
        gate: Option<Arc<(Mutex<bool>, Condvar)>>,
    }
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            if let Some(gate) = &self.gate {
                let (lock, wake) = &**gate;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = wake.wait(open).unwrap();
                }
            }
            b"[1]"
        }
    }
    struct Guard(mpsc::Sender<()>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (done, dropped) = mpsc::channel();
    let guard = Guard(done);
    let valid = vec![
        Example {
            reads: reads.clone(),
            gate: Some(gate.clone()),
        },
        Example {
            reads: reads.clone(),
            gate: None,
        },
    ];
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_within(
            valid,
            move |_| {
                let _ = &guard;
                true
            },
            Duration::from_millis(200),
        );
    }));
    assert!(failed.is_err());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    dropped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}

#[test]
fn timed_out_preparation_does_not_copy_the_blocked_example() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "timed_out_example_copy_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn timed_out_example_copy_in_a_process_of_its_own() {
    for fingerprint in [false, true] {
        check_timed_out_copy(fingerprint);
    }
}

fn check_timed_out_copy(fingerprint: bool) {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        sync::{Arc, Condvar, Mutex, mpsc},
        time::Duration,
    };
    struct Example {
        bytes: Vec<u8>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        fingerprint: bool,
        live: Arc<AtomicUsize>,
        done: mpsc::Sender<()>,
    }
    impl AsRef<[u8]> for Example {
        fn as_ref(&self) -> &[u8] {
            let (lock, wake) = &*self.gate;
            let mut open = lock.lock().unwrap();
            while !self.fingerprint && !*open {
                open = wake.wait(open).unwrap();
            }
            &self.bytes
        }
    }
    impl Drop for Example {
        fn drop(&mut self) {
            self.live
                .store(LIVE.load(Ordering::Relaxed), Ordering::Relaxed);
            let _ = self.done.send(());
        }
    }
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let live = Arc::new(AtomicUsize::new(0));
    let (done, dropped) = mpsc::channel();
    let example = Example {
        bytes: vec![b'x'; 16_000_000],
        gate: gate.clone(),
        fingerprint,
        live: live.clone(),
        done,
    };
    let before = LIVE.load(Ordering::Relaxed);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let wait = gate.clone();
        odd::each_with(
            vec![example],
            |_| true,
            Duration::from_millis(200),
            move |_| {
                let (lock, wake) = &*wait;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = wake.wait(open).unwrap();
                }
                [0, 0]
            },
        );
    }));
    assert!(failed.is_err());
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    dropped.recv_timeout(Duration::from_secs(5)).unwrap();
    let added = live.load(Ordering::Relaxed).saturating_sub(before);
    assert!(added < 8_000_000, "copied {added} bytes after timeout");
}

#[test]
fn a_reader_panic_names_the_odd_text_after_duplicate_examples() {
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec!["[1]", "[1]", "[2]"], |text| {
            if text != b"[1]" && text != b"[2]" {
                panic!("broke");
            }
            true
        });
    });
    let error = failed.expect_err("a panicking reader was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("input 3 ("), "{error}");
    assert!(error.contains("odd text 1 ("), "{error}");
    assert!(
        error.contains("rerun with the same examples in the same order"),
        "{error}"
    );
}

#[test]
fn a_failure_on_odd_text_names_the_reader_call_to_save() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let failed = std::panic::catch_unwind(move || {
        odd::each_from(vec!["[1]", "[1]", "[2]"], move |text| {
            count.fetch_add(1, Ordering::Relaxed);
            assert!(text == b"[1]" || text == b"[2]", "broke");
            true
        });
    });
    let error = failed.expect_err("a panicking reader was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    let wanted = format!(
        "save what the reader gets on call {})",
        calls.load(Ordering::Relaxed)
    );
    assert!(error.contains(wanted.as_str()), "{error}");
}

#[test]
fn reader_input_is_not_copied_into_a_panic_log() {
    let secret = "a-corpus-secret".to_string();
    let input = secret.clone();
    let bytes = secret.len();
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec![input], |_| panic!("broke"));
    });
    let error = failed.expect_err("a panicking reader was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(!error.contains(secret.as_str()), "{error}");
    let wanted = format!("input 1 ({bytes} bytes)");
    assert!(error.contains(wanted.as_str()), "{error}");
}

#[test]
fn a_reader_that_takes_only_the_examples_is_refused() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["[1]".to_string()], |text| text == b"[1]");
    });
    let error = failed.expect_err("unchanged examples were counted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("took only 0"), "{error}");
}

#[test]
fn low_acceptance_error_names_the_threshold_and_next_step() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["[1]".to_string()], |text| text == b"[1]");
    });
    let error = failed.expect_err("reader that took only the example was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(
        error.contains("of 20000 odd texts (need more than 200)"),
        "{error}"
    );
    assert!(error.contains("add valid examples"), "{error}");
}

#[test]
fn a_reader_that_takes_only_empty_odd_text_is_refused() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["[1]".to_string()], |text| {
            text == b"[1]" || text.is_empty()
        });
    });
    let error = failed.expect_err("repeated empty text was counted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("took only 1"), "{error}");
}

#[test]
fn a_fingerprint_reads_the_text_only_once() {
    use std::hash::Hasher;
    struct Counted(usize);
    impl Hasher for Counted {
        fn write(&mut self, bytes: &[u8]) {
            self.0 += bytes.len();
        }
        fn finish(&self) -> u64 {
            self.0 as u64
        }
    }
    let text = vec![b'x'; 4096];
    let mut hash = Counted(0);
    let [first, second] = odd::fingerprint_with(&text, &mut hash);
    assert_ne!(first, second);
    // The text once, its length and one more number.
    assert!(
        hash.0 >= text.len() && hash.0 <= text.len() + 16,
        "hashed {} bytes for a text of {}",
        hash.0,
        text.len()
    );
}

#[test]
fn odd_text_is_hashed_once_when_first_seen() {
    use std::{
        collections::HashMap,
        hash::{Hash, Hasher},
        sync::atomic::{AtomicUsize, Ordering},
    };
    static HASHES: AtomicUsize = AtomicUsize::new(0);
    struct Counted(u8);
    impl Hash for Counted {
        fn hash<H: Hasher>(&self, state: &mut H) {
            HASHES.fetch_add(1, Ordering::Relaxed);
            self.0.hash(state);
        }
    }
    impl PartialEq for Counted {
        fn eq(&self, other: &Self) -> bool {
            self.0 == other.0
        }
    }
    impl Eq for Counted {}
    let mut known = HashMap::new();
    assert_eq!(odd::unseen(&mut known, Counted(1), |_| true), Some(true));
    assert_eq!(HASHES.load(Ordering::Relaxed), 1);
    assert_eq!(odd::unseen(&mut known, Counted(1), |_| true), None);
    assert_eq!(HASHES.load(Ordering::Relaxed), 2);
}

#[test]
fn empty_text_is_fingerprinted_only_once() {
    use std::{
        collections::hash_map::DefaultHasher,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    odd::each_with(
        vec!["", "[1]"],
        |_| true,
        Duration::from_secs(60),
        move |text| {
            if text.is_empty() {
                count.fetch_add(1, Ordering::Relaxed);
            }
            odd::fingerprint_with(text, DefaultHasher::new())
        },
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn odd_text_that_comes_up_again_is_not_read_again() {
    use std::{
        collections::HashSet,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    let repeats = Arc::new(AtomicUsize::new(0));
    let again = repeats.clone();
    let mut seen = HashSet::new();
    odd::each(vec!["[1]".to_string()], move |text| {
        if !seen.insert(text.to_vec()) {
            again.fetch_add(1, Ordering::Relaxed);
        }
        true
    });
    assert_eq!(repeats.load(Ordering::Relaxed), 0);
}

#[test]
fn odd_text_that_comes_up_again_does_not_use_up_a_turn() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let reads = Arc::new(AtomicUsize::new(0));
    let count = reads.clone();
    odd::each(vec!["x".to_string()], move |_| {
        count.fetch_add(1, Ordering::Relaxed);
        true
    });
    assert_eq!(reads.load(Ordering::Relaxed), odd::MANY + 1);
}

#[test]
fn a_refused_example_is_named_as_refused() {
    let failed = std::panic::catch_unwind(|| {
        odd::each(vec!["[1]".to_string(), "[2]".to_string()], |text| {
            text == b"[1]"
        });
    });
    let error = failed.expect_err("a refused example was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(
        error.contains("an example is no longer valid: input 2 (3 bytes)"),
        "{error}"
    );
    assert!(!error.contains("[2]"), "{error}");
    assert!(
        error.contains("broaden the reader or correct the example"),
        "{error}"
    );
}

#[test]
fn a_reader_panic_names_the_example_after_duplicates() {
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec!["[1]", "[1]", "[2]"], |text| {
            if text == b"[2]" {
                panic!("broke");
            }
            true
        });
    });
    let error = failed.expect_err("a panicking reader was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("example 3 in the supplied list"), "{error}");
}

#[test]
fn a_refused_example_keeps_its_position_after_duplicates() {
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec!["[1]", "[1]", "[2]"], |text| text == b"[1]");
    });
    let error = failed.expect_err("a refused example was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("example 3 in the supplied list"), "{error}");
}

#[test]
fn a_refused_example_is_named_only_once() {
    let failed = std::panic::catch_unwind(|| {
        odd::each_from(vec!["[1]", "[1]", "[2]"], |text| text == b"[1]");
    });
    let error = failed.expect_err("a refused example was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert_eq!(
        error.matches("example 3 in the supplied list").count(),
        1,
        "{error}"
    );
}

#[test]
fn empty_examples_do_not_expose_later_panics() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--nocapture",
            "empty_examples_panic_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(
        log.contains("no valid examples were given; pass at least one valid example"),
        "{log}"
    );
    assert!(!log.contains("private-after-empty-text"), "{log}");
    assert!(log.contains("its message is hidden"), "{log}");
}

#[test]
#[ignore]
fn empty_examples_panic_in_a_process_of_its_own() {
    std::thread::spawn(|| odd::each(vec!["[1]".to_string()], |_| true))
        .join()
        .unwrap();
    let _ = std::panic::catch_unwind(|| odd::each(Vec::new(), |_| true));
    let _ = std::panic::catch_unwind(|| panic!("private-after-empty-text"));
}

#[test]
fn empty_examples_are_refused() {
    let failed = std::panic::catch_unwind(|| odd::each(Vec::new(), |_| true));
    let error = failed.expect_err("empty examples were accepted");
    let message = error
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| error.downcast_ref::<String>().map(String::as_str))
        .unwrap();
    assert!(message.contains("at least one valid example"), "{message}");
}

#[test]
fn empty_examples_error_says_what_happened_and_what_to_do() {
    let failed = std::panic::catch_unwind(|| odd::each(Vec::new(), |_| true));
    let error = failed.expect_err("empty examples were accepted");
    let message = error
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| error.downcast_ref::<String>().map(String::as_str))
        .unwrap();
    assert!(
        message.contains("no valid examples were given"),
        "{message}"
    );
    assert!(
        message.contains("pass at least one valid example"),
        "{message}"
    );
}

#[test]
#[should_panic(expected = "empty range; pass a positive upper bound to below")]
fn an_empty_range_names_the_bound_to_correct() {
    odd::Odd::new(1).below(0);
}

#[test]
fn odd_text_has_numbers_at_each_limit_and_just_past_it() {
    let texts: std::collections::HashSet<Vec<u8>> = (0..8192)
        .map(|seed| odd::Odd::new(seed).text(&["1"]))
        .collect();
    for number in [
        i128::MIN.to_string(),
        "-170141183460469231731687303715884105729".to_string(),
        u128::MAX.to_string(),
        "340282366920938463463374607431768211456".to_string(),
    ] {
        assert!(
            texts.contains(number.as_bytes()),
            "no odd text was {number}"
        );
    }
    let minimums = [
        i8::MIN as i128,
        i16::MIN as i128,
        i32::MIN as i128,
        i64::MIN as i128,
    ];
    for number in minimums
        .into_iter()
        .flat_map(|minimum| [minimum, minimum - 1])
    {
        assert!(
            texts.contains(number.to_string().as_bytes()),
            "no odd text was {number}"
        );
    }
    for limit in [
        i8::MAX as u128,
        u8::MAX as u128,
        i16::MAX as u128,
        u16::MAX as u128,
        i32::MAX as u128,
        u32::MAX as u128,
        i64::MAX as u128,
        u64::MAX as u128,
        i128::MAX as u128,
    ] {
        for number in [limit, limit + 1] {
            assert!(
                texts.contains(number.to_string().as_bytes()),
                "no odd text was {number}"
            );
        }
    }
}

#[test]
fn odd_text_generates_pieces_when_given_no_valid_examples() {
    let empty: &[&[u8]] = &[];
    for seed in 0..64 {
        assert!(
            !odd::Odd::new(seed).text(empty).is_empty(),
            "seed {seed} generated empty text"
        );
    }
}

#[test]
fn odd_text_reads_its_starting_example_at_most_once() {
    use std::cell::Cell;
    struct Counted(Cell<usize>);
    impl AsRef<[u8]> for Counted {
        fn as_ref(&self) -> &[u8] {
            self.0.set(self.0.get() + 1);
            b"one two three"
        }
    }
    let valid = [Counted(Cell::new(0))];
    for seed in 0..256 {
        valid[0].0.set(0);
        odd::Odd::new(seed).text(&valid);
        let reads = valid[0].0.get();
        assert!(reads <= 1, "seed {seed} read the example {reads} times");
    }
}

#[test]
fn odd_text_reads_another_example_only_when_copying_a_word() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Counted {
        bytes: Vec<u8>,
        reads: Arc<AtomicUsize>,
    }
    impl AsRef<[u8]> for Counted {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            &self.bytes
        }
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let valid: Vec<Counted> = (0..8u8)
        .map(|i| Counted {
            bytes: vec![b'0' + i; 1024],
            reads: reads.clone(),
        })
        .collect();
    let mut lazy = false;
    'seeds: for seed in 0..256u64 {
        let mut rng = odd::Odd::new(seed);
        for _ in 0..4 {
            let before = reads.load(Ordering::Relaxed);
            rng.text(&valid);
            if reads.load(Ordering::Relaxed) - before == 1 {
                lazy = true;
                break 'seeds;
            }
        }
    }
    assert!(
        lazy,
        "every change read another example, even when it did not copy a word"
    );
}

#[test]
fn odd_fill_looks_up_another_example_only_when_copying_a_word() {
    use std::cell::Cell;
    let valid = [&b"123"[..]; 64];
    let lookups = Cell::new(0);
    let mut text = Vec::new();
    let mut skipped = 0usize;
    for seed in 0..64u64 {
        let mut rng = odd::Odd::new(seed);
        lookups.set(0);
        rng.fill_with(
            valid.len(),
            |i| {
                lookups.set(lookups.get() + 1);
                &valid[i]
            },
            &mut text,
        );
        if lookups.get() == 1 {
            skipped += 1;
        }
    }
    assert!(
        skipped > 32,
        "skipped extra example lookups on only {skipped} of 64 seeds"
    );
}

#[test]
fn odd_fill_looks_up_each_example_at_most_once() {
    use std::cell::Cell;
    let valid = [&b"alpha beta"[..], &b"gamma delta"[..]];
    let lookups = [Cell::new(0), Cell::new(0)];
    let mut text = Vec::new();
    for seed in 0..2_000u64 {
        lookups.iter().for_each(|count| count.set(0));
        odd::Odd::new(seed).fill_with(
            valid.len(),
            |i| {
                lookups[i].set(lookups[i].get() + 1);
                &valid[i]
            },
            &mut text,
        );
        assert!(
            lookups.iter().all(|count| count.get() <= 1),
            "seed {seed} looked up an example again"
        );
    }
}

#[test]
fn odd_each_does_not_rescan_valid_examples_for_every_seen_text() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Counted {
        bytes: Vec<u8>,
        reads: Arc<AtomicUsize>,
    }
    impl AsRef<[u8]> for Counted {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            &self.bytes
        }
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let valid: Vec<Counted> = (0..64)
        .map(|i| Counted {
            bytes: format!("[{i}]").into_bytes(),
            reads: reads.clone(),
        })
        .collect();
    odd::each_from(valid, |_| true);
    assert_eq!(
        reads.load(Ordering::Relaxed),
        64,
        "read valid examples {} times",
        reads.load(Ordering::Relaxed)
    );
}

#[test]
fn odd_each_fingerprints_each_example_once() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let valid: Vec<Vec<u8>> = (0..64u8).map(|i| vec![i]).collect();
    // Refusing the last example stops before any odd text needs a fingerprint.
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        odd::each_with(
            valid,
            |text| text[0] != 63,
            std::time::Duration::from_secs(60),
            move |text| {
                count.fetch_add(1, Ordering::Relaxed);
                [u64::from(text[0]), 0]
            },
        );
    }));
    let error = failed.expect_err("a refused example was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("example 64 in the supplied list"), "{error}");
    assert_eq!(calls.load(Ordering::Relaxed), 64);
}

#[test]
fn colliding_valid_examples_are_all_checked_by_the_reader() {
    use std::{collections::hash_map::DefaultHasher, hash::Hasher, time::Duration};
    let collide = |text: &[u8]| {
        if text == b"a" || text == b"b" {
            [0, 0]
        } else {
            let mut hash = DefaultHasher::new();
            hash.write(text);
            [hash.finish(), text.len() as u64]
        }
    };
    let failed = std::panic::catch_unwind(|| {
        odd::each_with(
            vec![b"a", b"b"],
            |text| text != b"b",
            Duration::from_secs(60),
            collide,
        );
    });
    let error = failed.expect_err("a colliding refused example was skipped");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("input 2 (1 bytes)"), "{error}");
    assert!(error.contains("example 2 in the supplied list"), "{error}");

    let failed = std::panic::catch_unwind(|| {
        odd::each_with(
            vec![b"a", b"b"],
            |text| {
                assert!(text == b"a" || text == b"b", "broke");
                true
            },
            Duration::from_secs(60),
            collide,
        );
    });
    let error = failed.expect_err("a panicking reader was accepted");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("input 3 ("), "{error}");
    assert!(error.contains("odd text 1 ("), "{error}");
    assert!(
        error.contains("save what the reader gets on call 3)"),
        "{error}"
    );
}

#[test]
fn odd_each_drops_examples_after_copying_them() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Counted {
        bytes: Vec<u8>,
        dropped: Arc<AtomicUsize>,
    }
    impl AsRef<[u8]> for Counted {
        fn as_ref(&self) -> &[u8] {
            &self.bytes
        }
    }
    impl Drop for Counted {
        fn drop(&mut self) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
    let dropped = Arc::new(AtomicUsize::new(0));
    let valid: Vec<Counted> = (0..8)
        .map(|i| Counted {
            bytes: format!("[{i}]").into_bytes(),
            dropped: dropped.clone(),
        })
        .collect();
    let seen = Arc::new(AtomicUsize::new(0));
    let count = seen.clone();
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        odd::each_from(valid, move |_| {
            count.store(dropped.load(Ordering::Relaxed), Ordering::Relaxed);
            false
        });
    }));
    assert!(failed.is_err());
    assert_eq!(seen.load(Ordering::Relaxed), 8);
}

#[test]
fn odd_each_does_not_keep_every_seen_text_in_memory() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_memory_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_memory_in_a_process_of_its_own() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let mut count = 0usize;
    odd::each(vec!["a ".repeat(1024)], move |_| {
        count += 1;
        if count == odd::MANY {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
        }
        true
    });
    let kept = kept.load(Ordering::Relaxed);
    assert!(
        kept < 8_000_000,
        "odd::each kept {kept} bytes in memory for {} texts of 2048 bytes",
        odd::MANY
    );
}

#[test]
fn odd_each_shares_consecutive_identical_examples() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_duplicate_memory_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_duplicate_memory_in_a_process_of_its_own() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        odd::each_from(vec![&[b'x'; 4096][..]; 4096], move |_| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            false
        });
    });
    assert!(failed.is_err());
    let kept = kept.load(Ordering::Relaxed);
    assert!(kept > 0 && kept < 4096 * 4096 / 10, "kept {kept} bytes");

    // Alternating examples still need only two copies of their bytes.
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        let valid = [&[b'x'; 4096][..], &[b'y'; 4096][..]].repeat(2048);
        odd::each_from(valid, move |text| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            text[0] == b'x'
        });
    });
    let error = failed.expect_err("the second example was lost");
    let error = error.downcast_ref::<String>().unwrap();
    assert!(error.contains("example 2 in the supplied list"), "{error}");
    let kept = kept.load(Ordering::Relaxed);
    assert!(kept > 0 && kept < 4096 * 4096 / 10, "kept {kept} bytes");

    // Each position needs a slice, but the whole run needs one fingerprint.
    let examples = 131_072;
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        odd::each_from(vec!["x"; examples], move |_| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            false
        });
    });
    assert!(failed.is_err());
    let kept = kept.load(Ordering::Relaxed);
    let slices = examples * std::mem::size_of::<&[u8]>();
    assert!(kept > 0 && kept < slices + 1_000_000, "kept {kept} bytes");
}

#[test]
fn odd_each_compresses_runs_of_identical_examples() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_run_memory_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_run_memory_in_a_process_of_its_own() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let examples = 1_000_000;
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        odd::each_from(vec!["x"; examples], move |_| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            false
        });
    });
    assert!(failed.is_err());
    let kept = kept.load(Ordering::Relaxed);
    let slices = examples * std::mem::size_of::<&[u8]>();
    assert!(kept > 0 && kept < slices / 10, "kept {kept} bytes");
}

#[test]
fn odd_each_packs_alternating_example_positions() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_alternating_memory_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_alternating_memory_in_a_process_of_its_own() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let examples = 1_000_000;
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        let valid = ["a", "b"].repeat(examples / 2);
        odd::each_from(valid, move |_| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            false
        });
    });
    assert!(failed.is_err());
    let kept = kept.load(Ordering::Relaxed);
    let slices = examples * std::mem::size_of::<&[u8]>();
    assert!(kept > 0 && kept < slices / 10, "kept {kept} bytes");
}

#[test]
fn odd_each_packs_257_alternating_example_positions() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_wide_positions_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_wide_positions_in_a_process_of_its_own() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let names: Vec<&'static str> = (0..257)
        .map(|i| Box::leak(format!("[{i}]").into_boxed_str()) as &'static str)
        .collect();
    let examples = 1_000_000;
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        let valid = names.iter().copied().cycle().take(examples).collect();
        odd::each_from(valid, move |_| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            false
        });
    });
    assert!(failed.is_err());
    let kept = kept.load(Ordering::Relaxed);
    let runs = examples * std::mem::size_of::<(usize, usize)>();
    assert!(kept > 0 && kept < runs / 5, "kept {kept} bytes");
}

#[test]
fn odd_each_packs_513_alternating_example_positions() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_513_positions_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_513_positions_in_a_process_of_its_own() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let names: Vec<&'static str> = (0..513)
        .map(|i| Box::leak(format!("[{i}]").into_boxed_str()) as &'static str)
        .collect();
    let examples = 1_000_000;
    let before = LIVE.load(Ordering::Relaxed);
    let kept = Arc::new(AtomicUsize::new(0));
    let seen = kept.clone();
    let failed = std::panic::catch_unwind(move || {
        let valid = names.iter().copied().cycle().take(examples).collect();
        odd::each_from(valid, move |_| {
            seen.store(
                LIVE.load(Ordering::Relaxed).saturating_sub(before),
                Ordering::Relaxed,
            );
            false
        });
    });
    assert!(failed.is_err());
    let kept = kept.load(Ordering::Relaxed);
    let runs = examples * std::mem::size_of::<(usize, usize)>();
    assert!(kept > 0 && kept < runs / 5, "kept {kept} bytes");
}

#[test]
fn odd_each_reuses_one_buffer_for_generated_texts() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_allocations_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_allocations_in_a_process_of_its_own() {
    let before = ALLOCS.load(std::sync::atomic::Ordering::Relaxed);
    odd::each(vec!["[1, 2, 3]".to_string()], |_| true);
    let allocs = ALLOCS
        .load(std::sync::atomic::Ordering::Relaxed)
        .saturating_sub(before);
    assert!(
        allocs < odd::MANY / 10,
        "odd::each made {allocs} allocations for {} odd texts",
        odd::MANY
    );
}

#[test]
fn odd_each_packs_valid_examples_instead_of_allocating_each_one() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "--test-threads=1",
            "odd_each_example_allocations_in_a_process_of_its_own",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[test]
#[ignore]
fn odd_each_example_allocations_in_a_process_of_its_own() {
    let examples = 4_000;
    let valid: Vec<String> = (0..examples).map(|i| format!("[{i}]")).collect();
    let before = ALLOCS.load(std::sync::atomic::Ordering::Relaxed);
    odd::each(valid, |_| true);
    let allocs = ALLOCS
        .load(std::sync::atomic::Ordering::Relaxed)
        .saturating_sub(before);
    assert!(
        allocs < examples / 10,
        "odd::each made {allocs} allocations for {examples} valid examples"
    );
}

#[test]
fn second_team_gets_only_missing_cases_and_cannot_replace_the_corpus() {
    let dir = fixture();
    let root = dir.path();
    let run = |verb: &str, args: &[&str], code| corpus(root, verb, args, code);
    let work = |feed: &str| {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--feed", feed]);
        read(cmd, root, 0)
    };
    run(
        "prepare",
        &["start", "--resource", "first", "--units", "1"],
        0,
    );
    let next = ["start", "--id", "pass1", "--resource", "next"];
    run("recover", &next, 2);
    assert!(!root.join("start/recovery").exists());
    let original = work("pass1=start/profile.json");
    assert_eq!(original["counts"], json!({"verified":1,"failed":1}));
    let partial = ["start", "--id", "pass1", "--out", "seed.json"];
    assert_eq!(run("collect", &partial, 1)["written"], false);
    assert!(!root.join("seed.json").exists());
    run(
        "recover",
        &["start", "--id", "different", "--resource", "next"],
        2,
    );
    assert!(!root.join("start/recovery").exists());
    let retry = run("recover", &next, 0);
    run("recover", &next, 2);
    assert_eq!(retry["missing"], json!(["odd"]));
    assert_eq!(retry["prior"], json!({"even":"verified","odd":"failed"}));
    let second = work("pass2=start/recovery/profile.json");
    assert_eq!(second["finished"], 1);
    assert_eq!(second["feeds"]["pass2"]["granted_units"], 1);
    let collect = ["start/recovery", "--id", "pass2", "--out", "seed.json"];
    assert_eq!(run("collect", &collect, 0)["added"], 1);
    run("collect", &collect, 2);
    assert_eq!(
        run("audit", &["--seed", "seed.json"], 0)["covered"],
        json!(["even", "odd"])
    );
    run(
        "prepare",
        &["done", "--resource", "next", "--seed", "seed.json"],
        0,
    );
    let complete = work("pass3=done/profile.json");
    assert_eq!(complete["feeds"]["pass3"]["counts"], json!({"clean":2}));
    assert_eq!(complete["finished"], 0);
    assert_eq!(complete["units"], 3);
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 3);
    assert_eq!(calls.lines().last(), Some("[3] case-odd.json"));
}

#[test]
fn drive_restarts_between_passes_and_pays_only_for_missing_cases() {
    let dir = fixture();
    let root = dir.path();
    let run = |verb: &str, args: &[&str], code| corpus(root, verb, args, code);
    let cli = |commands: &[&str]| {
        let mut cmd = Command::new(BIN);
        cmd.arg("queue").args(commands);
        read(cmd, root, 0)
    };
    run(
        "prepare",
        &["jobs", "--resource", "first", "--units", "1"],
        0,
    );
    let drive = |id: &str, backup: &str, options: &[&str], code| {
        let mut args = vec!["jobs", "--id", id, "--backup", backup];
        args.extend_from_slice(options);
        run("drive", &args, code)
    };
    let submit = ["--submit", "--budget", "4"];
    let tick = |code| drive("one", "next", &submit, code);
    let preview = drive("one", "next", &[], 0);
    assert_eq!(preview["max_units"], 4);
    assert_eq!(preview["status"], "preview");
    assert!(!root.join("jobs/drive.json").exists());
    drive("one", "next", &["--budget", "3", "--submit"], 2);
    drive("one", "first", &submit, 2);
    assert!(!root.join("jobs/drive.json").exists());
    cli(&["pause"]);
    assert_eq!(tick(1)["status"], "paused");
    assert_eq!(cli(&["status"])["counts"], json!({}));
    cli(&["resume"]);
    assert_eq!(tick(1)["status"], "waiting");
    assert_eq!(tick(1)["receipts"], json!({"odd":"queued","even":"queued"}));
    assert!(!root.join("jobs/recovery").exists());
    let work = ["work", "--all-in", "--learn"];
    assert_eq!(cli(&work)["counts"], json!({"verified":1,"failed":1}));
    drive("one", "other", &submit, 2);
    let next = tick(1);
    assert_eq!(next["campaign"], "one-recovery");
    assert_eq!(next["prior"], json!({"even":"verified","odd":"failed"}));
    assert_eq!(next["receipts"], json!({"odd":"queued"}));
    assert_eq!(tick(1)["receipts"], next["receipts"]);
    assert_eq!(cli(&work)["finished"], 1);
    assert_eq!(tick(0)["status"], "complete");
    assert_eq!(tick(0)["missing"], json!([]));
    let seeds = root.join("jobs/verified.json");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&seeds).unwrap()).unwrap(),
        json!([[2], [3]])
    );
    fs::write(&seeds, "[]").unwrap();
    tick(2);
    assert_eq!(fs::read(&seeds).unwrap(), b"[]");
    assert_eq!(cli(&work)["finished"], 0);
    assert_eq!(
        fs::read_to_string(root.join("calls"))
            .unwrap()
            .lines()
            .count(),
        3
    );
}

#[test]
fn an_impossible_time_in_a_saved_run_does_not_stop_the_queue() {
    let dir = fixture();
    let root = dir.path();
    let prepare = ["jobs", "--resource", "first", "--units", "1"];
    corpus(root, "prepare", &prepare, 0);
    let drive = [
        "jobs", "--id", "one", "--backup", "next", "--submit", "--budget", "4",
    ];
    let work = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--learn"]);
        read(cmd, root, 0)
    };
    corpus(root, "drive", &drive, 1);
    assert_eq!(work()["counts"], json!({"verified":1,"failed":1}));
    let next = corpus(root, "drive", &drive, 1);
    assert_eq!(next["receipts"], json!({"odd":"queued"}));
    // Put a damaged copy beside the real runs.
    let mut dirs = vec![root.to_path_buf()];
    let run = loop {
        let dir = dirs.pop().expect("no saved run");
        if dir.join("record.json").is_file() {
            break dir;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            }
        }
    };
    let copy = run.with_file_name("q-one");
    fs::create_dir(&copy).unwrap();
    let path = copy.join("record.json");
    fs::copy(run.join("record.json"), &path).unwrap();
    let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record["id"] = json!("q-one");
    for event in record["events"].as_array_mut().unwrap() {
        if matches!(event["event"].as_str(), Some("joined" | "check")) {
            event["detail"]["elapsed_ms"] = json!(u64::MAX);
        }
    }
    fs::write(&path, record.to_string()).unwrap();
    assert_eq!(work()["finished"], 1);
}

#[test]
fn a_lost_call_is_waited_for_before_a_backup_gets_what_failed() {
    let dir = fixture();
    let root = dir.path();
    let path = root.join("propose.py");
    let lost = r#"if key == "case-even.json" and not Path(__file__).with_name("found").exists():
    print('{"version":1,"status":"uncertain","stage":"transport"}')
    sys.exit(70)
print(json.dumps("#;
    let script = fs::read_to_string(&path).unwrap();
    fs::write(path, script.replace("print(json.dumps(", lost)).unwrap();
    let prepare = ["jobs", "--resource", "first", "--units", "2"];
    corpus(root, "prepare", &prepare, 0);
    let args = [
        "jobs", "--id", "one", "--backup", "next", "--submit", "--budget", "6",
    ];
    let tick = |code| corpus(root, "drive", &args, code);
    let work = || {
        let mut cmd = Command::new(BIN);
        cmd.args(["queue", "work", "--all-in", "--jobs", "1"]);
        read(cmd, root, 0)
    };
    assert_eq!(tick(1)["status"], "waiting");
    assert_eq!(work()["counts"], json!({"uncertain":1,"failed":1}));
    for _ in 0..2 {
        let next = tick(1);
        assert_eq!(next["status"], "waiting");
        assert_eq!(next["isolated"], json!({}));
        assert_eq!(next["receipts"], json!({"even":"uncertain","odd":"failed"}));
        assert_eq!(work()["finished"], 0);
    }
    assert!(!root.join("jobs/recovery").exists());

    // Its agent has surely ended by now.
    let path = root.join(".spool/capacity.json");
    let mut ledger: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for call in ledger["pending"].as_object_mut().unwrap().values_mut() {
        call["until"] = json!(1);
    }
    fs::write(path, ledger.to_string()).unwrap();
    fs::write(root.join("found"), "").unwrap();
    assert_eq!(work()["counts"], json!({"verified":1,"failed":1}));
    assert_eq!(tick(1)["receipts"], json!({"odd":"queued"}));
    assert_eq!(work()["finished"], 1);
    assert_eq!(tick(0)["status"], "complete");
    let calls = fs::read_to_string(root.join("calls")).unwrap();
    assert_eq!(calls.matches("case-even.json").count(), 2);
    assert_eq!(calls.matches("case-odd.json").count(), 3);
}

#[test]
fn an_interrupted_results_line_does_not_corrupt_the_next_outcome() {
    let dir = fixture();
    let root = dir.path();
    let prepare = ["jobs", "--resource", "first", "--units", "1"];
    corpus(root, "prepare", &prepare, 0);
    let drive = [
        "jobs", "--id", "one", "--backup", "next", "--submit", "--budget", "4",
    ];
    corpus(root, "drive", &drive, 1);
    let results = root.join(".spool/queue/results.jsonl");
    fs::write(&results, "{\"job\":\"cut\"").unwrap();
    let mut cmd = Command::new(BIN);
    cmd.args(["queue", "work", "--all-in", "--learn"]);
    assert_eq!(
        read(cmd, root, 0)["counts"],
        json!({"verified":1,"failed":1})
    );
    let text = fs::read_to_string(&results).unwrap();
    let valid = text
        .lines()
        .filter(|line| serde_json::from_str::<Value>(line).is_ok())
        .count();
    assert_eq!(valid, 2, "{text}");
}
