//! Odd text for the tests of everything that reads what others wrote. A seed
//! always gives the same text, so what went wrong once goes wrong again.
use std::{
    collections::{
        HashMap,
        hash_map::{DefaultHasher, Entry},
    },
    hash::Hasher,
    io::Write as _,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// How much of it each reader gets.
pub(crate) const MANY: usize = 20_000;
/// Far longer than the work takes. A busy computer is not a reader that hangs.
const PATIENCE: Duration = Duration::from_secs(60);
pub(crate) const POLL: Duration = Duration::from_millis(100);

/// Ends of lines and strings, broken and unusual characters, and names that
/// mean something.
const PIECES: [&str; 32] = [
    "\0", "\r", "\n", "\r\n", "\t", " ", "\u{feff}", "\u{202e}", "\u{85}", "é", "😀", "\"", "\\",
    "\\n", "\\u0000", "\\ud800", "{", "}", "[", "]", "{}", "[]", ",", ":", "\"\"", "null", "true",
    "/", "..", ".git", "?", "%00",
];
/// At the limits of what fits, and past them.
const NUMBERS: [&str; 35] = [
    "0",
    "1",
    "-1",
    "1.5",
    "1e999",
    "-129",
    "-128",
    "127",
    "128",
    "255",
    "256",
    "-32769",
    "-32768",
    "32767",
    "32768",
    "65535",
    "65536",
    "-2147483649",
    "-2147483648",
    "2147483647",
    "2147483648",
    "4294967295",
    "4294967296",
    "-9223372036854775809",
    "-9223372036854775808",
    "9223372036854775807",
    "9223372036854775808",
    "18446744073709551615",
    "18446744073709551616",
    "-170141183460469231731687303715884105729",
    "-170141183460469231731687303715884105728",
    "170141183460469231731687303715884105727",
    "170141183460469231731687303715884105728",
    "340282366920938463463374607431768211455",
    "340282366920938463463374607431768211456",
];

/// SplitMix64, which needs no more than a number to go on.
pub(crate) struct Odd(u64);

impl Odd {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        assert!(n > 0, "empty range; pass a positive upper bound to below");
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.below(from.len())]
    }

    /// Now and then pieces and bytes in a row. Mostly a valid example with one
    /// to three changes, because that gets further into a reader.
    pub(crate) fn text<S: AsRef<[u8]>>(&mut self, valid: &[S]) -> Vec<u8> {
        let mut text = Vec::new();
        self.fill_with(valid.len(), |i| &valid[i], &mut text);
        text.shrink_to_fit();
        text
    }

    pub(crate) fn fill_with<'a, S: AsRef<[u8]> + 'a>(
        &mut self,
        len: usize,
        get: impl Fn(usize) -> &'a S,
        text: &mut Vec<u8>,
    ) {
        text.clear();
        if len == 0 || self.below(16) == 0 {
            let pieces = self.below(12) + usize::from(len == 0);
            for _ in 0..pieces {
                text.extend(self.pick(&PIECES).bytes());
                text.push(self.below(256) as u8);
            }
        } else {
            let first = self.below(len);
            let bytes = get(first).as_ref();
            text.extend_from_slice(bytes);
            let mut read: [Option<(usize, &[u8])>; 3] = [None; 3];
            for slot in 0..=self.below(3) {
                let other = self.below(len);
                let source = || {
                    if other == first {
                        bytes
                    } else if let Some(&(_, found)) =
                        read.iter().flatten().find(|(i, _)| *i == other)
                    {
                        found
                    } else {
                        let found = get(other).as_ref();
                        read[slot] = Some((other, found));
                        found
                    }
                };
                self.change_from(text, source, word);
            }
        }
    }

    pub(crate) fn change_with<S: AsRef<[u8]>>(
        &mut self,
        text: &mut Vec<u8>,
        other: &S,
        find_word: impl FnMut(&[u8], usize) -> Range<usize>,
    ) {
        self.change_from(text, || (*other).as_ref(), find_word);
    }

    fn change_from<'a>(
        &mut self,
        text: &mut Vec<u8>,
        other: impl FnOnce() -> &'a [u8],
        mut find_word: impl FnMut(&[u8], usize) -> Range<usize>,
    ) {
        let at = self.below(text.len() + 1);
        let end = (at + self.below(24)).min(text.len());
        match self.below(10) {
            0 if at < text.len() => text[at] = self.below(256) as u8,
            0 => {}
            1 => text.truncate(at),
            2 => drop(text.drain(at..end)),
            3 => {
                let count = 1 + self.below(2) * self.below(200);
                if at < end {
                    let add = (end - at) * count;
                    text.reserve(add);
                    repeat(text, at..end, count, || {});
                    text[at..].rotate_right(add);
                }
            }
            4 => drop(text.splice(at..at, self.pick(&PIECES).bytes())),
            5 => {
                let word = find_word(text, at);
                text.splice(word, self.pick(&PIECES).bytes());
            }
            _ => {
                let word = find_word(text, at);
                if text[word.clone()].iter().any(u8::is_ascii_digit) {
                    text.splice(word, self.pick(&NUMBERS).bytes());
                } else {
                    let other = other();
                    let at = self.below(other.len() + 1);
                    let from = if other.is_empty() {
                        0..0
                    } else {
                        find_word(other, at)
                    };
                    text.splice(word, other[from].iter().copied());
                }
            }
        }
    }
}

pub(crate) fn repeat(
    text: &mut Vec<u8>,
    range: Range<usize>,
    count: usize,
    mut copied: impl FnMut(),
) {
    if count == 0 || range.start == range.end {
        return;
    }
    assert!(
        range.start < range.end,
        "repeat range starts at {} and ends at {}; use a start no greater than the end",
        range.start,
        range.end
    );
    let size = range.end - range.start;
    let start = text.len();
    assert!(
        range.end <= start,
        "repeat range ends at {}; use an end no greater than {start}",
        range.end
    );
    assert!(
        count <= (isize::MAX as usize - start) / size,
        "repeated text is too large; reduce the repeat count or segment length"
    );
    if size == 1 || (count > 1 && text[range.clone()].iter().all(|&b| b == text[range.start])) {
        text.resize(start + count * size, text[range.start]);
        copied();
        return;
    }
    let (start, count) = if range.end == start {
        // The original is already the first copy.
        (range.start, count + 1)
    } else {
        text.extend_from_within(range);
        copied();
        (start, count)
    };
    let mut copies = 1;
    while copies < count {
        let next = (count - copies).min(copies);
        text.extend_from_within(start..start + next * size);
        copied();
        copies += next;
    }
}

/// The name, number or quoted text at a place.
pub(crate) fn word(text: &[u8], at: usize) -> Range<usize> {
    word_with(text, at, || {})
}

pub(crate) fn word_with(text: &[u8], at: usize, inspected: impl FnMut()) -> Range<usize> {
    let at = at.min(text.len());
    let apart = |b: &u8| b.is_ascii_control() || b" ,:;=?!&#|@/\\{}[]()<>`*".contains(b);
    let starts = |i: usize| i == 0 || apart(&text[i - 1]) || matches!(text[i - 1], b'"' | b'\'');
    let inspected = std::cell::RefCell::new(inspected);
    let inspect = || (*inspected.borrow_mut())();
    let next_quote = |rest: &[u8], quote: u8| {
        let mut escaped = false;
        rest.iter().enumerate().position(|(i, &b)| {
            inspect();
            if escaped {
                escaped = false;
                false
            } else if b == b'\\' {
                escaped = true;
                false
            } else {
                // An apostrophe between letters closes nothing. Look past it.
                b == quote
                    && !(quote == b'\''
                        && i > 0
                        && rest[i - 1].is_ascii_alphanumeric()
                        && rest.get(i + 1).is_some_and(u8::is_ascii_alphanumeric))
            }
        })
    };
    // Where the quotes left were last counted, and whether their number was odd.
    let mut left = [None; 2];
    // Before the next quote of the same kind, closes gives the same answer.
    let mut cached = [None; 2];
    // A quote, and the next one after it if any, so that the search is not repeated.
    let mut ahead: [Option<(usize, Option<usize>)>; 2] = [None; 2];
    let mut closes = |rest: &[u8], quote: u8| {
        let pos = text.len() - rest.len();
        let slot = usize::from(quote == b'"');
        if let Some((until, answer)) = cached[slot]
            && pos < until
        {
            return answer;
        }
        let found = match ahead[slot] {
            Some((from, next)) if pos > from && next.is_none_or(|next| pos <= next) => {
                next.map(|next| next - pos)
            }
            _ => next_quote(rest, quote),
        };
        let Some(i) = found else {
            cached[slot] = Some((text.len() + 1, false));
            return false;
        };
        let next_at = pos + i;
        let answer = if i > 0 && !apart(&rest[i - 1]) {
            // Inside a word it is an apostrophe.
            quote == b'"' || rest.get(i + 1).is_none_or(|b| !b.is_ascii_alphanumeric())
        } else {
            // This quote may open the next field instead. See where that would end.
            let next = &rest[i + 1..];
            let second = next_quote(next, quote);
            ahead[slot] = Some((next_at, second.map(|end| next_at + 1 + end)));
            if let Some(end) = second {
                let after = &next[end + 1..];
                if end == 0 {
                    // Adjacent quotes may close one field and open the next.
                    next_quote(after, quote).is_some()
                } else if !apart(&next[0]) {
                    false
                } else if after.first().is_some_and(|b| !apart(b)) {
                    true
                } else if !apart(&next[end - 1]) || after.first().is_none_or(u8::is_ascii_control) {
                    false
                } else {
                    // Separators on both sides: an odd number of quotes left means this one closes.
                    // Count them all once. Later only take off those passed since.
                    let start = text.len() - after.len();
                    let counted = &mut left[slot];
                    let (mut passed, mut odd) = match *counted {
                        Some((from, odd)) => (&text[from..start], odd),
                        None => (after, false),
                    };
                    while let Some(i) = next_quote(passed, quote) {
                        odd = !odd;
                        passed = &passed[i + 1..];
                    }
                    *counted = Some((start, odd));
                    odd
                }
            } else {
                true
            }
        };
        cached[slot] = Some((next_at, answer));
        answer
    };
    let mut open = None;
    let mut escaped = false;
    let mut boundary = 0;
    // Every control byte before the same closing quote has the same answer.
    let mut closing = false;
    for (i, &b) in text.iter().enumerate() {
        if i > at && open.is_none() {
            break;
        }
        inspect();
        if let Some((from, quote)) = open
            && !closing
            && b.is_ascii_control()
            && {
                closing = closes(&text[i + 1..], quote);
                !closing
            }
        {
            if at >= from && at <= i {
                return from..i;
            }
            open = None;
            escaped = false;
        } else if escaped {
            escaped = false;
        } else if open.is_some() && b == b'\\' {
            escaped = true;
        } else if let Some((from, quote)) = open {
            if b == quote
                && !(quote == b'\''
                    && i > from
                    && text[i - 1].is_ascii_alphanumeric()
                    && text.get(i + 1).is_some_and(u8::is_ascii_alphanumeric)
                    && closes(&text[i + 1..], quote))
            {
                closing = false;
                open = None;
                boundary = i + 1;
                let end = at == i + 1 && (at == text.len() || apart(&text[at]));
                if at >= from && (at <= i || end) {
                    return from..i + 1;
                }
            }
        } else if b == b'"' || (b == b'\'' && starts(i)) {
            open = Some((i, b));
        }
    }
    if let Some((from, _)) = open
        && at >= from
    {
        return from..text.len();
    }
    let stop = |b: &u8| apart(b) || *b == b'"';
    let from = text[boundary.min(at)..at]
        .iter()
        .rposition(stop)
        .map_or(boundary.min(at), |i| boundary.min(at) + i + 1);
    let to = text[at..].iter().position(stop);
    from..to.map_or(text.len(), |i| at + i)
}

pub(crate) fn unseen<T: Eq + std::hash::Hash>(
    known: &mut HashMap<T, ()>,
    text: T,
    read: impl FnOnce(&T) -> bool,
) -> Option<bool> {
    match known.entry(text) {
        Entry::Occupied(_) => None,
        Entry::Vacant(entry) => {
            let took = read(entry.key());
            entry.insert(());
            Some(took)
        }
    }
}

fn fingerprint(text: &[u8]) -> [u64; 2] {
    fingerprint_with(text, DefaultHasher::new())
}

/// Reads the text once. One more number then gives the second half.
pub(crate) fn fingerprint_with(text: &[u8], mut hash: impl Hasher) -> [u64; 2] {
    hash.write_usize(text.len());
    hash.write(text);
    let first = hash.finish();
    hash.write_u64(0x9e37_79b9_7f4a_7c15);
    [first, hash.finish()]
}

/// Readers have run. Threads they start can outlive them and have no flag of their own.
static READING: AtomicUsize = AtomicUsize::new(0);

type Outcome = Option<Result<usize, usize>>;
type Hook = Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>;

thread_local! {
    static REPORTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FINISH: std::cell::RefCell<Option<Reading>> = const { std::cell::RefCell::new(None) };
}

struct Reading {
    done: mpsc::Sender<Outcome>,
    outcome: Outcome,
}

impl Drop for Reading {
    fn drop(&mut self) {
        let _ = self.done.send(self.outcome);
    }
}

/// Whoever calls this decides what may still be used after a panic.
fn caught<T>(run: impl FnOnce() -> T) -> std::thread::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
}

// The panic hook runs before catch_unwind and may print the reader's input.
fn hide_reader_panics() {
    thread_local! {
        static READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    static PREVIOUS: std::sync::OnceLock<Hook> = std::sync::OnceLock::new();
    let _ = PREVIOUS.get_or_init(std::panic::take_hook);
    // Set it for every input. The reader or others may have replaced it since the last one.
    // It captures nothing, so this allocates nothing.
    std::panic::set_hook(Box::new(|info| {
        if READER.try_with(|reader| reader.get()).unwrap_or(false) {
            return;
        }
        if READING.load(Ordering::Acquire) > 0
            && !REPORTING
                .try_with(|reporting| reporting.get())
                .unwrap_or(false)
        {
            // A closed log must not matter. A panic in this hook ends the process.
            let _ = writeln!(
                std::io::stderr(),
                "a thread panicked; its message is hidden because it may contain reader input; fix the reader and run again; if a test that uses no reader failed, run it alone to see its message"
            );
        } else if let Some(previous) = PREVIOUS.get() {
            previous(info);
        }
    }));
    READER.with(|reader| reader.set(true));
    READING.store(1, Ordering::Release);
}

/// Give a reader a lot of odd text. It says whether it took each one. The one
/// that makes it panic, or never come back, is named. A text that comes up again
/// keeps its first answer and is not read again.
pub(crate) fn each(valid: Vec<String>, read: impl FnMut(&[u8]) -> bool + Send + 'static) {
    each_from(valid, read);
}

pub(crate) fn each_from<S: AsRef<[u8]> + Send + 'static>(
    valid: Vec<S>,
    read: impl FnMut(&[u8]) -> bool + Send + 'static,
) {
    each_within(valid, read, PATIENCE);
}

pub(crate) fn each_within<S: AsRef<[u8]> + Send + 'static>(
    valid: Vec<S>,
    read: impl FnMut(&[u8]) -> bool + Send + 'static,
    patience: Duration,
) {
    each_with(valid, read, patience, fingerprint);
}

pub(crate) fn each_with<S: AsRef<[u8]> + Send + 'static>(
    valid: Vec<S>,
    mut read: impl FnMut(&[u8]) -> bool + Send + 'static,
    patience: Duration,
    fingerprint: impl Fn(&[u8]) -> [u64; 2] + Send + 'static,
) {
    // Stays set, so what the caller checks afterwards can still say why it failed.
    let before = REPORTING.with(|reporting| reporting.replace(true));
    let checked = caught(|| {
        assert!(
            !valid.is_empty(),
            "no valid examples were given; pass at least one valid example"
        );
        assert!(
            !patience.is_zero(),
            "reader timeout is zero; pass a positive duration"
        );
    });
    if let Err(error) = checked {
        // No reader ran, so later panics here are no easier to trust than before.
        REPORTING.with(|reporting| reporting.set(before));
        std::panic::resume_unwind(error);
    }
    // The last input, its size and, once reading ended, what went wrong or nothing.
    let given = Arc::new(Mutex::new((0usize, 0usize, None::<&str>)));
    let stop = Arc::new(AtomicBool::new(false));
    let (done, end) = mpsc::channel();
    let now = given.clone();
    let stopped = stop.clone();
    let runs = Arc::new(AtomicUsize::new(0));
    let packed_runs = runs.clone();
    let example = Arc::new(AtomicUsize::new(0));
    let reading_example = example.clone();
    let prepared = Arc::new(AtomicUsize::new(0));
    let preparing = prepared.clone();
    let generating = Arc::new(AtomicBool::new(false));
    let making_text = generating.clone();
    let cleaning = Arc::new(Mutex::new("reader"));
    let cleaning_up = cleaning.clone();
    std::thread::spawn(move || {
        hide_reader_panics();
        FINISH.with(|finish| {
            *finish.borrow_mut() = Some(Reading {
                done,
                outcome: None,
            });
        });
        let result = caught(|| {
            // An example may have replaced the hook before the next one is read.
            let valid = valid.into_iter().inspect(|_| hide_reader_panics());
            // So may the example or reader that ran just before a fingerprint.
            let fingerprint = |text: &[u8]| {
                hide_reader_panics();
                fingerprint(text)
            };
            let example_key = |text: &[u8]| {
                making_text.store(true, Ordering::Release);
                let key = fingerprint(text);
                // The fingerprint may have replaced the hook before the example is dropped.
                hide_reader_panics();
                making_text.store(false, Ordering::Release);
                key
            };
            let (bytes, unique, runs) = pack_until(
                valid,
                example_key,
                &stopped,
                &preparing,
                &reading_example,
                hide_reader_panics,
            );
            if stopped.load(Ordering::Acquire) {
                return Err(0);
            }
            let distinct = unique.len();
            packed_runs.store(distinct, Ordering::Release);
            let total = runs.last().map_or(0, |&(_, end)| end);
            let positions = Positions::from_runs(runs, distinct, total);
            let examples: Vec<&[u8]> = unique
                .iter()
                .map(|(range, ..)| &bytes[range.clone()])
                .collect();
            let mut known = HashMap::with_capacity(distinct.saturating_add(MANY));
            let mut inputs = 0usize;
            let mut saw_empty = false;
            let mut call = |text: &[u8]| {
                inputs += 1;
                *now.lock().unwrap() = (inputs, text.len(), None);
                hide_reader_panics();
                read(text)
            };
            for (&text, &(_, position, key)) in examples.iter().zip(&unique) {
                reading_example.store(position, Ordering::Release);
                if stopped.load(Ordering::Acquire) || !call(text) {
                    return Err(position);
                }
                known.insert(key, ());
                saw_empty |= text.is_empty();
            }
            reading_example.store(0, Ordering::Release);
            drop(unique);
            let mut odd = Odd::new(5);
            let mut text = Vec::new();
            let pick = |i: usize| &examples[positions.get(i)];
            Ok(std::iter::from_fn(|| {
                (!stopped.load(Ordering::Acquire)).then(|| {
                    making_text.store(true, Ordering::Release);
                    odd.fill_with(total, pick, &mut text);
                    if text.is_empty() && std::mem::replace(&mut saw_empty, true) {
                        return None;
                    }
                    let key = fingerprint(&text);
                    if stopped.load(Ordering::Acquire) {
                        return None;
                    }
                    unseen(&mut known, key, |_| {
                        making_text.store(false, Ordering::Release);
                        call(&text)
                    })
                })
            })
            .flatten()
            .take(MANY)
            .filter(|&took| took)
            .count())
        });
        let reason = match &result {
            Ok(Ok(_)) => "",
            Ok(Err(_)) => {
                "; an example is no longer valid; broaden the reader or correct the example"
            }
            Err(_) if now.lock().unwrap().0 == 0 => {
                if making_text.load(Ordering::Acquire) {
                    "; panic while preparing examples; check fingerprinting and run again"
                } else {
                    "; panic while preparing examples; check how each example supplies its bytes and run again"
                }
            }
            Err(_) if making_text.load(Ordering::Acquire) => {
                "; panic while making odd text; check text generation and fingerprinting and run again"
            }
            Err(_) => "; the reader panicked; fix the reader and run again",
        };
        now.lock().unwrap().2 = Some(reason);
        let cleaned = caught(|| {
            hide_reader_panics();
            let dropped = caught(|| drop(read));
            // Cleanup may have replaced it too, and what is dropped next may hold input.
            hide_reader_panics();
            drop(dropped);
        });
        // What that panicked with may panic when dropped as well, and lose the outcome.
        std::mem::forget(cleaned);
        // Dropping the cleanup panic payload may have replaced the hook too.
        hide_reader_panics();
        // What the reader panicked with gets the whole time limit to clean up too.
        *cleaning_up.lock().unwrap() = "panic value";
        preparing.fetch_add(1, Ordering::Release);
        let outcome = caught(|| result.ok()).unwrap_or_else(|error| {
            // Dropping what that panicked with may panic again or leak input.
            std::mem::forget(error);
            None
        });
        // Both the panic payload and fingerprint cleanup may replace the hook.
        hide_reader_panics();
        *cleaning_up.lock().unwrap() = "fingerprint";
        // The reader is gone. What is cleaned up next gets the whole time limit too.
        preparing.fetch_add(1, Ordering::Release);
        let cleaned = caught(|| drop(fingerprint));
        *cleaning_up.lock().unwrap() = "reader";
        std::mem::forget(cleaned);
        hide_reader_panics();
        FINISH.with(|finish| {
            if let Some(reading) = finish.borrow_mut().as_mut() {
                reading.outcome = outcome;
            }
        });
    });
    let supplied_example = || {
        let example = example.load(Ordering::Acquire);
        if example > 0 {
            format!(", example {example} in the supplied list")
        } else {
            String::new()
        }
    };
    let last = || {
        let (input, bytes, _) = *given.lock().unwrap();
        if input == 0 {
            return format!(
                "the first input while preparing examples{}",
                supplied_example()
            );
        }
        let runs = runs.load(Ordering::Acquire);
        let mut name = format!("input {input} ({bytes} bytes)");
        name.push_str(&supplied_example());
        if input > runs {
            name.push_str(&format!(
                ", odd text {} (rerun with the same examples in the same order and save what the reader gets on call {input})",
                input - runs
            ));
        }
        name
    };
    let mut progress = ((0, 0, None), 0);
    let mut idle = Instant::now();
    let took = loop {
        match end.recv_timeout(patience.min(POLL)) {
            Ok(Some(Ok(took))) => break took,
            Ok(Some(Err(_))) => panic!(
                "an example is no longer valid: {}; broaden the reader or correct the example",
                last()
            ),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = *given.lock().unwrap();
                let seen = (now, prepared.load(Ordering::Acquire));
                if seen != progress {
                    progress = seen;
                    idle = Instant::now();
                } else if idle.elapsed() >= patience {
                    stop.store(true, Ordering::Release);
                    let limit = if patience.subsec_nanos() == 0 {
                        format!("{} seconds", patience.as_secs())
                    } else {
                        format!("{patience:?}")
                    };
                    if let Some(reason) = now.2 {
                        let who = *cleaning.lock().unwrap();
                        panic!(
                            "{who} did not finish cleaning up within {limit} after {}; make {who} cleanup return{reason}",
                            if reason.is_empty() {
                                "answering every input".to_string()
                            } else {
                                last()
                            }
                        );
                    }
                    if now.0 == 0 {
                        let check = if generating.load(Ordering::Acquire) {
                            "make fingerprinting return for every example"
                        } else {
                            "check how each example supplies its bytes"
                        };
                        panic!(
                            "example preparation did not finish within {limit}{}; {check}",
                            supplied_example()
                        );
                    }
                    if generating.load(Ordering::Acquire) {
                        panic!(
                            "no new odd text within {limit} after input {}; check text generation and fingerprinting",
                            now.0
                        );
                    }
                    panic!(
                        "no answer within {limit} to {}; make the reader return for every input",
                        last()
                    );
                }
            }
            Ok(None) | Err(_) if given.lock().unwrap().0 == 0 => {
                let check = if generating.load(Ordering::Acquire) {
                    "fingerprinting"
                } else {
                    "how each example supplies its bytes"
                };
                panic!(
                    "panic while preparing examples{}; check {check} and run again",
                    supplied_example()
                )
            }
            Ok(None) | Err(_) if generating.load(Ordering::Acquire) => {
                let input = given.lock().unwrap().0;
                panic!(
                    "panic while making odd text after input {input}; check text generation and fingerprinting and run again"
                )
            }
            Ok(None) | Err(_) => panic!(
                "the reader panicked before answering {}; fix the reader and run again",
                last()
            ),
        }
    };
    // What is always turned away at the door tests only the door.
    assert!(
        took > MANY / 100,
        "took only {took} of {MANY} odd texts (need more than {}); add valid examples or broaden the reader",
        MANY / 100
    );
}

pub(crate) enum Positions {
    Uniform(usize, usize),
    Runs {
        runs: Vec<(usize, usize)>,
        near: Vec<usize>,
        width: usize,
    },
    Packed {
        table: Vec<u8>,
        width: usize,
        bits: usize,
        mask: u128,
    },
}

impl Positions {
    pub(crate) fn from_runs(runs: Vec<(usize, usize)>, distinct: usize, total: usize) -> Self {
        assert!(
            !runs.is_empty(),
            "no example runs were given; pass at least one example run"
        );
        assert!(
            runs[0].1 > 0,
            "the first example run is empty; pass a positive end position"
        );
        if distinct == 1 {
            return Self::Uniform(total, 1);
        }
        if distinct > 1 {
            // The list may end partway through the last run.
            let width = runs[0].1;
            let equal = runs
                .iter()
                .enumerate()
                .all(|(i, &(_, end))| end == (i + 1).saturating_mul(width).min(total));
            if equal && (0..).zip(&runs).all(|(i, &(id, _))| id == i % distinct) {
                return Self::Uniform(width, distinct);
            }
            // Equal runs need one entry each, even when their order changes.
            let width = if equal { width } else { 1 };
            let bits = (usize::BITS - (distinct - 1).leading_zeros()) as usize;
            if let Some(packed_bits) = total.div_ceil(width).checked_mul(bits) {
                let packed_bytes = packed_bits.div_ceil(8);
                if packed_bytes < runs.len() * std::mem::size_of::<(usize, usize)>() {
                    let mut table = vec![0u8; packed_bytes];
                    let mut start = 0;
                    for &(id, end) in &runs {
                        let end = end.div_ceil(width);
                        for i in start..end {
                            let bit = i * bits;
                            let byte = bit / 8;
                            let shift = bit % 8;
                            let width = (shift + bits).div_ceil(8);
                            let value = (id as u128) << shift;
                            for (to, from) in table[byte..byte + width]
                                .iter_mut()
                                .zip(value.to_le_bytes())
                            {
                                *to |= from;
                            }
                        }
                        start = end;
                    }
                    return Self::Packed {
                        table,
                        width,
                        bits,
                        mask: (1u128 << bits) - 1,
                    };
                }
            }
        }
        // Keep the run at the start of each equal part. A search then stays within
        // one part, where one run ends on average.
        let width = total.div_ceil(runs.len());
        let mut near = Vec::with_capacity(runs.len());
        for (run, &(_, end)) in runs.iter().enumerate() {
            near.resize(end.div_ceil(width), run);
        }
        Self::Runs { runs, near, width }
    }

    fn get(&self, i: usize) -> usize {
        self.get_with(i, || {})
    }

    pub(crate) fn get_with(&self, i: usize, mut searched: impl FnMut()) -> usize {
        match self {
            Self::Uniform(width, distinct) => i / *width % *distinct,
            Self::Runs { runs, near, width } => {
                let part = i / width;
                let from = near[part];
                let to = *near.get(part + 1).unwrap_or(&(runs.len() - 1));
                let run = runs[from..to].partition_point(|&(_, end)| {
                    searched();
                    end <= i
                });
                runs[from + run].0
            }
            Self::Packed {
                table,
                width,
                bits,
                mask,
            } => {
                let bit = (i / width) * bits;
                let byte = bit / 8;
                let shift = bit % 8;
                let width = (shift + bits).div_ceil(8);
                let value = table[byte..byte + width]
                    .iter()
                    .rev()
                    .fold(0u128, |value, &next| (value << 8) | u128::from(next));
                ((value >> shift) & *mask) as usize
            }
        }
    }
}

pub(crate) fn pack<S: AsRef<[u8]>>(
    valid: Vec<S>,
    stopped: &AtomicBool,
    prepared: &AtomicUsize,
    example: &AtomicUsize,
) -> (
    Vec<u8>,
    Vec<(Range<usize>, usize, [u64; 2])>,
    Vec<(usize, usize)>,
) {
    pack_until(valid, fingerprint, stopped, prepared, example, || {})
}

pub(crate) fn pack_with<S: AsRef<[u8]>>(
    valid: Vec<S>,
    fingerprint: impl Fn(&[u8]) -> [u64; 2],
) -> (Vec<u8>, Vec<Range<usize>>, usize) {
    // Nobody stops or watches this one.
    let never = AtomicBool::new(false);
    let unread = AtomicUsize::new(0);
    let (bytes, unique, runs) = pack_until(valid, fingerprint, &never, &unread, &unread, || {});
    let total = runs.last().map_or(0, |&(_, end)| end);
    let mut ranges = Vec::with_capacity(total);
    for (id, end) in runs {
        ranges.resize(end, unique[id].0.clone());
    }
    (bytes, ranges, unique.len())
}

fn pack_until<S: AsRef<[u8]>>(
    valid: impl IntoIterator<Item = S>,
    fingerprint: impl Fn(&[u8]) -> [u64; 2],
    stopped: &AtomicBool,
    prepared: &AtomicUsize,
    example: &AtomicUsize,
    after_read: impl Fn(),
) -> (
    Vec<u8>,
    Vec<(Range<usize>, usize, [u64; 2])>,
    Vec<(usize, usize)>,
) {
    let mut bytes = Vec::new();
    let mut unique: Vec<(Range<usize>, usize, [u64; 2])> = Vec::new();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut packed: HashMap<[u64; 2], usize> = HashMap::new();
    // What last came after each distinct text. Until something did, the text itself.
    let mut next: Vec<usize> = Vec::new();
    let mut addresses: HashMap<(usize, usize), usize> = HashMap::new();
    let mut position = 0usize;
    for text in valid {
        if stopped.load(Ordering::Acquire) {
            // A cleanup panic must not drop the rest together while unwinding.
            after_read();
            std::mem::forget(caught(|| drop(text)));
            continue;
        }
        position += 1;
        example.store(position, Ordering::Release);
        let text = text.as_ref();
        // Supplying bytes may replace the hook. Duplicates skip fingerprinting.
        after_read();
        if stopped.load(Ordering::Acquire) {
            continue;
        }
        prepared.fetch_add(1, Ordering::Release);
        let same = |id: usize| &bytes[unique[id].0.clone()] == text;
        // Keep every position for seeded picks. Consecutive copies need no hash.
        if let Some((last_id, end)) = runs.last_mut()
            && same(*last_id)
        {
            *end = position;
            continue;
        }
        // Lists often repeat in the same order. What came next before needs no hash.
        if let [.., (before, _), (last, _)] = runs[..] {
            next[before] = last;
            let id = next[last];
            if same(id) {
                runs.push((id, position));
                continue;
            }
        }
        // An address can be used again for other text, so compare the bytes too.
        let address = (
            if text.is_empty() {
                0
            } else {
                text.as_ptr() as usize
            },
            text.len(),
        );
        if let Some(&id) = addresses.get(&address)
            && same(id)
        {
            runs.push((id, position));
            continue;
        }
        let key = fingerprint(text);
        if stopped.load(Ordering::Acquire) {
            continue;
        }
        if let Some(&id) = packed.get(&key)
            && let Some(id) = std::iter::once(id)
                .chain(0..unique.len())
                .find(|&id| same(id))
        {
            addresses.insert(address, id);
            runs.push((id, position));
            continue;
        }
        let id = unique.len();
        packed.insert(key, id);
        next.push(id);
        addresses.insert(address, id);
        let start = bytes.len();
        bytes.extend_from_slice(text);
        unique.push((start..bytes.len(), position, key));
        runs.push((id, position));
    }
    (bytes, unique, runs)
}
