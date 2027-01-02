use crate::{
    feedback,
    queue::improve::ship,
    spec::{Map, Pool, Request},
};
use anyhow::Result;
use std::io;

struct ByteCount(usize);

impl io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Exact wire byte length of a serialized writer request, including #791
/// writable deduplication, JSON escaping, and baseline feedback.
pub(in crate::queue::improve) fn request_bytes(
    goal: &str,
    files: &Map<String>,
    writable: &[String],
    feedback_text: &str,
    timeout_ms: u64,
) -> Result<usize> {
    let req = Request {
        version: 1,
        role: "writer",
        goal,
        files,
        writable,
        briefs: &[],
        feedback: feedback_text,
        attempts: &[],
        unfinished: None,
        timeout_ms,
    };
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, &req)?;
    Ok(count.0)
}

pub(in crate::queue::improve) fn baseline_feedback(hint: &str) -> String {
    let hint = hint.to_owned();
    feedback::explanation(0, &[&hint]).to_string()
}

/// Largest usable context limit among enabled, permitted, budget-compatible actions.
pub(in crate::queue::improve) fn writer_limit(
    pool: &Pool,
    budget: u32,
    allow: &[String],
    public: bool,
) -> Option<usize> {
    let ok = |id: &String| {
        let r = &pool.resources[id];
        !r.disabled
            && (allow.is_empty() || allow.iter().any(|x| x == id))
            && (!pool.groups[&r.group].shared || public)
    };
    pool.actions
        .values()
        .filter(|a| a.units(pool) <= u64::from(budget) && ok(&a.writer) && a.readers.iter().all(ok))
        .filter_map(|a| {
            std::iter::once(&a.writer)
                .chain(&a.readers)
                .map(|id| pool.resources[id].input_limit())
                .min()
        })
        .max()
}

fn truncate(text: &str, max_bytes: usize, suffix: &str) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    ship::shorten(&mut out, max_bytes);
    out.push_str(suffix);
    out
}

/// Shrink one or two text payloads until the full serialized request fits.
/// Returns `Ok(false)` without mutating inputs if no candidate fits.
pub(in crate::queue::improve) fn fit_texts(
    limit: usize,
    first: &mut String,
    second: Option<&mut String>,
    suffix: &str,
    mut measure: impl FnMut(&str, Option<&str>) -> Result<usize>,
) -> Result<bool> {
    let second_str = second.as_deref().map(String::as_str);
    if measure(first, second_str)? <= limit {
        return Ok(true);
    }
    let total = first.len() + second_str.map_or(0, str::len);
    // At the first full payload its suffix disappears. Search both monotone
    // ranges, preferring the higher one; total was already measured above.
    let split = second_str.map_or(total, |b| {
        if first.len() < b.len() {
            first.len() * 2
        } else {
            (b.len() * 2).saturating_sub(1)
        }
    });
    let mut best: Option<(String, Option<String>)> = None;
    let first_orig = first.clone();
    let second_orig = second_str.map(str::to_owned);
    for (mut lo, mut hi) in [(split, total), (0, split)] {
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (a_cap, b_cap) = match &second_orig {
                None => (mid, 0),
                Some(b) => {
                    let a_cap = (mid / 2).clamp(mid.saturating_sub(b.len()), first_orig.len());
                    (a_cap, mid - a_cap)
                }
            };
            let a = truncate(&first_orig, a_cap, suffix);
            let b = second_orig.as_deref().map(|s| truncate(s, b_cap, suffix));
            if measure(&a, b.as_deref())? <= limit {
                best = Some((a, b));
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if best.is_some() {
            break;
        }
    }
    let Some((a, b)) = best else {
        return Ok(false);
    };
    *first = a;
    if let (Some(dst), Some(src)) = (second, b) {
        *dst = src;
    }
    Ok(true)
}

// Intercept this module's to_vec calls in tests so reverting request_bytes
// to the allocating implementation trips the regression test.
#[cfg(test)]
mod serde_json {
    pub(super) use ::serde_json::to_writer;
    use std::cell::Cell;

    thread_local! {
        pub(super) static BUILT_VECTOR: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn to_vec(req: &super::Request<'_>) -> ::serde_json::Result<Vec<u8>> {
        BUILT_VECTOR.set(true);
        ::serde_json::to_vec(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spec::Pool;
    use ::serde_json::{self, json};

    const WRITER_192_KIB: usize = 192 * 1024;

    #[test]
    fn measuring_a_request_builds_no_serialized_vector() -> Result<()> {
        use super::serde_json::{BUILT_VECTOR, to_vec};

        let writable = ["faults.json".to_owned()];
        let feedback = baseline_feedback("Report faults.");
        let mut files = Map::from([("faults.json".into(), String::new())]);
        let mut diff = "\"\n界\\".repeat(25_000);
        let suffix = "\n[truncated]";

        BUILT_VECTOR.set(false);
        assert!(fit_texts(
            WRITER_192_KIB,
            &mut diff,
            None,
            suffix,
            |a, _| {
                files.insert("1.diff".into(), a.to_owned());
                request_bytes("Review", &files, &writable, &feedback, 1000)
            }
        )?);
        assert!(diff.ends_with(suffix));
        files.insert("1.diff".into(), diff);
        let measured = request_bytes("Review", &files, &writable, &feedback, 1000)?;
        assert!(measured <= WRITER_192_KIB);
        assert!(!BUILT_VECTOR.get(), "measurement serialized a full vector");

        let wire = to_vec(&Request {
            version: 1,
            role: "writer",
            goal: "Review",
            files: &files,
            writable: &writable,
            briefs: &[],
            feedback: &feedback,
            attempts: &[],
            unfinished: None,
            timeout_ms: 1000,
        })?;
        assert!(BUILT_VECTOR.replace(false));
        assert_eq!(measured, wire.len());
        Ok(())
    }

    #[test]
    fn both_payload_boundaries_preserve_full_text_when_its_suffix_costs_more() {
        let suffix = "\n[truncated]\n";
        let writable = ["repair.diff".to_owned()];
        let short = "é".repeat(6);
        let long = "界".repeat(9) + "x";
        let measure = |a: &str, b: Option<&str>| {
            let files = Map::from([
                ("delivery.diff".into(), a.into()),
                ("checks.txt".into(), b.unwrap().into()),
                ("repair.diff".into(), String::new()),
            ]);
            let bytes = request_bytes("Repair", &files, &writable, "", 1000)?;
            let wire = serde_json::to_vec(&Request {
                version: 1,
                role: "writer",
                goal: "Repair",
                files: &files,
                writable: &writable,
                briefs: &[],
                feedback: "",
                attempts: &[],
                unfinished: None,
                timeout_ms: 1000,
            })?;
            assert_eq!(bytes, wire.len());
            assert!(std::str::from_utf8(&wire).is_ok());
            Ok(bytes)
        };
        for (short_first, originals) in [(true, (&short, &long)), (false, (&long, &short))] {
            let full = measure(originals.0, Some(originals.1)).unwrap();
            for cap in [full + 1, full, full - 1] {
                let (mut a, mut b) = (originals.0.clone(), originals.1.clone());
                assert!(fit_texts(cap, &mut a, Some(&mut b), suffix, measure).unwrap());
                assert!(measure(&a, Some(&b)).unwrap() <= cap);
                let (still_full, trimmed) = if short_first { (&a, &b) } else { (&b, &a) };
                assert_eq!(still_full, &short, "cap={cap}, short_first={short_first}");
                if cap < full {
                    assert_eq!(trimmed.strip_suffix(suffix), Some(&long[..12]));
                } else {
                    assert_eq!(trimmed, &long);
                }
            }
        }
    }

    #[test]
    fn writer_limit_ignores_disabled_shared_and_oversized_reader_routes() {
        let pool: Pool = serde_json::from_value(json!({
            "version": 1,
            "default": "a",
            "groups": {
                "small": {"billing": "subscription", "slots": 1, "limit": 10},
                "big": {"billing": "subscription", "slots": 1, "limit": 10},
                "shared_big": {"billing": "subscription", "slots": 1, "limit": 10, "shared": true}
            },
            "resources": {
                "w192": {"group": "small", "units": 1, "context_bytes": WRITER_192_KIB, "command": ["true"]},
                "r128": {"group": "small", "units": 1, "context_bytes": 128 * 1024, "command": ["true"]},
                "w256": {"group": "big", "units": 1, "context_bytes": 256 * 1024, "command": ["true"]},
                "w512_off": {"group": "big", "units": 1, "context_bytes": 512 * 1024, "disabled": true, "command": ["true"]},
                "w512_shared": {"group": "shared_big", "units": 1, "context_bytes": 512 * 1024, "command": ["true"]}
            },
            "actions": {
                "a": {"readers": [], "writer": "w192"},
                "b": {"readers": [], "writer": "w512_off"},
                "c": {"readers": [], "writer": "w512_shared"},
                "d": {"readers": ["r128"], "writer": "w256"}
            }
        }))
        .unwrap();
        // Private delivery-repair ignores disabled and shared 512 KiB workers;
        // action d is capped by its 128 KiB reader, so action a (192 KiB) wins.
        assert_eq!(writer_limit(&pool, 2, &[], false), Some(WRITER_192_KIB));
        // Public jobs may use the shared 512 KiB group.
        assert_eq!(writer_limit(&pool, 2, &[], true), Some(512 * 1024));
    }

    #[test]
    fn unbalanced_evidence_that_fits_envelope_is_not_truncated() {
        let goal = "Repair the loop's open pull request. Read checks.txt and delivery.diff.";
        let writable = vec!["repair.diff".to_owned()];
        let fb = baseline_feedback("Write a nonempty unified Git patch.");
        let timeout_ms = 300_000;
        let mut diff = "a".repeat(10 * 1024);
        let mut logs = "b".repeat(120 * 1024);
        let orig_diff = diff.clone();
        let orig_logs = logs.clone();
        let mut files = Map::from([
            ("repair.diff".to_owned(), String::new()),
            ("delivery.diff".to_owned(), diff.clone()),
            ("checks.txt".to_owned(), logs.clone()),
        ]);
        assert!(
            fit_texts(
                WRITER_192_KIB,
                &mut diff,
                Some(&mut logs),
                "\n[Output truncated.]\n",
                |a, b| {
                    files.insert("delivery.diff".to_owned(), a.to_owned());
                    files.insert("checks.txt".to_owned(), b.unwrap().to_owned());
                    request_bytes(goal, &files, &writable, &fb, timeout_ms)
                },
            )
            .unwrap()
        );
        assert_eq!(diff, orig_diff);
        assert_eq!(logs, orig_logs);
    }

    #[test]
    fn no_eligible_writer_and_unfit_base_or_suffix_return_explicit_no_fit() {
        let pool: Pool = serde_json::from_value(json!({
            "version": 1,
            "default": "a",
            "groups": {
                "shared_big": {"billing": "subscription", "slots": 1, "limit": 10, "shared": true},
                "off": {"billing": "subscription", "slots": 1, "limit": 10}
            },
            "resources": {
                "w_shared": {"group": "shared_big", "units": 1, "context_bytes": WRITER_192_KIB, "command": ["true"]},
                "w_off": {"group": "off", "units": 1, "context_bytes": WRITER_192_KIB, "disabled": true, "command": ["true"]}
            },
            "actions": {
                "a": {"readers": [], "writer": "w_shared"},
                "b": {"readers": [], "writer": "w_off"}
            }
        }))
        .unwrap();
        assert_eq!(writer_limit(&pool, 2, &[], false), None);

        let goal = "Repair the loop's open pull request.";
        let writable = vec!["repair.diff".to_owned()];
        let fb = baseline_feedback("Write a nonempty unified Git patch.");
        let timeout_ms = 300_000;
        let suffix = "\n[Output truncated.]\n";
        let empty_files = Map::from([
            ("repair.diff".to_owned(), String::new()),
            ("delivery.diff".to_owned(), String::new()),
            ("checks.txt".to_owned(), String::new()),
        ]);
        let base_bytes = request_bytes(goal, &empty_files, &writable, &fb, timeout_ms).unwrap();

        // 1) Base-only exceeds limit (including limit = 0 or huge goal).
        // 2) Base fits, but even suffix-only exceeds limit.
        for tight_limit in [0, base_bytes - 1, base_bytes + 4] {
            let mut diff = "x".repeat(256);
            let mut logs = "y".repeat(256);
            let orig_diff = diff.clone();
            let orig_logs = logs.clone();
            let mut files = empty_files.clone();
            let fitted = fit_texts(tight_limit, &mut diff, Some(&mut logs), suffix, |a, b| {
                files.insert("delivery.diff".to_owned(), a.to_owned());
                files.insert("checks.txt".to_owned(), b.unwrap().to_owned());
                request_bytes(goal, &files, &writable, &fb, timeout_ms)
            })
            .unwrap();
            assert!(!fitted, "expected no-fit for limit {tight_limit}");
            assert_eq!(diff, orig_diff);
            assert_eq!(logs, orig_logs);
        }
    }

    #[test]
    fn escape_heavy_192kib_and_giant_payloads_fit_exact_request_envelope() {
        // Reproduce both failure modes against a 192 KiB writer limit:
        // 1) Old `room / 2` raw byte cap (48 KiB diff + 48 KiB logs = 96 KiB) with
        //    JSON-escaped characters expands a few hundred bytes past 192 KiB once
        //    wrapped in the full request envelope + baseline feedback.
        // 2) Giant ~320 KiB serialized payload shrinks tightly to <= 192 KiB.
        let goal = "Repair the loop's open pull request. Read checks.txt and delivery.diff.";
        let writable = vec!["repair.diff".to_owned(), "repair.diff".to_owned()];
        let fb = baseline_feedback("Write a nonempty unified Git patch.");
        let timeout_ms = 300_000;

        for (label, raw_each, unit) in [
            ("near_limit_escape_heavy", WRITER_192_KIB / 4, "\"\n"),
            ("giant_320kib_payload", 160 * 1024, "x"),
        ] {
            let mut diff = unit.repeat(raw_each / unit.len() + 1);
            diff.truncate(raw_each);
            let mut logs = unit.repeat(raw_each / unit.len() + 1);
            logs.truncate(raw_each);

            let mut files = Map::from([
                ("repair.diff".to_owned(), String::new()),
                ("delivery.diff".to_owned(), diff.clone()),
                ("checks.txt".to_owned(), logs.clone()),
            ]);
            let before = request_bytes(goal, &files, &writable, &fb, timeout_ms).unwrap();
            assert!(
                before > WRITER_192_KIB,
                "{label}: expected overflow before packing, got {before}"
            );

            assert!(
                fit_texts(
                    WRITER_192_KIB,
                    &mut diff,
                    Some(&mut logs),
                    "\n[Output truncated.]\n",
                    |a, b| {
                        files.insert("delivery.diff".to_owned(), a.to_owned());
                        files.insert("checks.txt".to_owned(), b.unwrap().to_owned());
                        request_bytes(goal, &files, &writable, &fb, timeout_ms)
                    },
                )
                .unwrap()
            );

            files.insert("delivery.diff".to_owned(), diff);
            files.insert("checks.txt".to_owned(), logs);
            let after = request_bytes(goal, &files, &writable, &fb, timeout_ms).unwrap();
            eprintln!("{label}: limit={WRITER_192_KIB} before={before} after={after}");
            assert!(
                (WRITER_192_KIB - 256..=WRITER_192_KIB).contains(&after),
                "{label}: expected tight fit <= {WRITER_192_KIB}, got {after} (before: {before})"
            );
        }
    }

    #[test]
    fn single_oversized_review_diff_fits_with_full_envelope_and_feedback() {
        let goal = format!(
            "{}Review the landed diff and write faults.json.",
            "Project context line.\n".repeat(400)
        );
        let writable = vec!["faults.json".to_owned()];
        let fb = baseline_feedback("faults.json needs exact read and faults keys.");
        let timeout_ms = 300_000;
        let mut diff = "\"\\n".repeat(120 * 1024);
        let mut files = Map::from([
            (
                "faults.json".to_owned(),
                "{\"status\":\"pending\"}\n".to_owned(),
            ),
            ("1.diff".to_owned(), diff.clone()),
        ]);
        let before = request_bytes(&goal, &files, &writable, &fb, timeout_ms).unwrap();
        assert!(before > WRITER_192_KIB);

        assert!(
            fit_texts(
                WRITER_192_KIB,
                &mut diff,
                None,
                "\n[The rest is left out here.]",
                |a, _| {
                    files.insert("1.diff".to_owned(), a.to_owned());
                    request_bytes(&goal, &files, &writable, &fb, timeout_ms)
                },
            )
            .unwrap()
        );

        files.insert("1.diff".to_owned(), diff);
        let after = request_bytes(&goal, &files, &writable, &fb, timeout_ms).unwrap();
        eprintln!("review_single_giant: limit={WRITER_192_KIB} before={before} after={after}");
        assert!((WRITER_192_KIB - 256..=WRITER_192_KIB).contains(&after));
    }
}
