//! Odd text for the tests of everything that reads what others wrote. A seed
//! always gives the same text, so what went wrong once goes wrong again.
use std::{
    collections::{
        HashMap,
        hash_map::{DefaultHasher, Entry},
    },
    hash::Hasher,
    ops::Range,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// How much of it each reader gets.
pub(crate) const MANY: usize = 20_000;
/// Far longer than the work takes. A busy computer is not a reader that hangs.
const PATIENCE: Duration = Duration::from_secs(60);

/// Ends of lines and strings, broken and unusual characters, and names that
/// mean something.
const PIECES: [&str; 32] = [
    "\0", "\r", "\n", "\r\n", "\t", " ", "\u{feff}", "\u{202e}", "\u{85}", "é", "😀", "\"", "\\",
    "\\n", "\\u0000", "\\ud800", "{", "}", "[", "]", "{}", "[]", ",", ":", "\"\"", "null", "true",
    "/", "..", ".git", "?", "%00",
];
/// At the limits of what fits, and past them.
const NUMBERS: [&str; 12] = [
    "0",
    "1",
    "-1",
    "1.5",
    "1e999",
    "255",
    "256",
    "4294967295",
    "4294967296",
    "9223372036854775807",
    "18446744073709551615",
    "18446744073709551616",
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
        self.fill(valid, &mut text);
        text.shrink_to_fit();
        text
    }

    fn fill<S: AsRef<[u8]>>(&mut self, valid: &[S], text: &mut Vec<u8>) {
        text.clear();
        if valid.is_empty() || self.below(16) == 0 {
            for _ in 0..self.below(12) {
                text.extend(self.pick(&PIECES).bytes());
                text.push(self.below(256) as u8);
            }
        } else {
            let first = self.below(valid.len());
            let bytes = valid[first].as_ref();
            text.extend_from_slice(bytes);
            for _ in 0..=self.below(3) {
                let other = self.below(valid.len());
                if other == first {
                    self.change(text, &bytes);
                } else {
                    self.change(text, &valid[other]);
                }
            }
        }
    }

    fn change<S: AsRef<[u8]>>(&mut self, text: &mut Vec<u8>, other: &S) {
        let at = self.below(text.len() + 1);
        let end = (at + self.below(24)).min(text.len());
        let word = word(text, at);
        match self.below(10) {
            0 if at < end => text[at] = self.below(256) as u8,
            1 => text.truncate(at),
            2 => drop(text.drain(at..end)),
            3 => {
                let count = 1 + self.below(2) * self.below(200);
                if at < end {
                    let add = (end - at) * count;
                    text.reserve(add);
                    for _ in 0..count {
                        text.extend_from_within(at..end);
                    }
                    text[at..].rotate_right(add);
                }
            }
            4 => drop(text.splice(at..at, self.pick(&PIECES).bytes())),
            5 => drop(text.splice(word, self.pick(&PIECES).bytes())),
            _ if text[word.clone()].iter().any(u8::is_ascii_digit) => {
                text.splice(word, self.pick(&NUMBERS).bytes());
            }
            _ => {
                let other = (*other).as_ref();
                let from = self::word(other, self.below(other.len() + 1));
                text.splice(word, other[from].iter().copied());
            }
        }
    }
}

/// The name, number or quoted text at a place.
pub(crate) fn word(text: &[u8], at: usize) -> Range<usize> {
    word_with(text, at, || {})
}

pub(crate) fn word_with(text: &[u8], at: usize, mut inspected: impl FnMut()) -> Range<usize> {
    let at = at.min(text.len());
    let apart = |b: &u8| b" ,:;=?&#|/\\{}[]()<>\t\r\n\x0b\x0c\x1e\x1f\0".contains(b);
    let mut open = None;
    let mut escaped = false;
    for (i, &b) in text.iter().enumerate() {
        if i > at && open.is_none() {
            break;
        }
        inspected();
        if escaped {
            escaped = false;
        } else if open.is_some() && b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            if let Some(from) = open.take() {
                let end = at == i + 1 && (at == text.len() || apart(&text[at]));
                if at >= from && (at <= i || end) {
                    return from..i + 1;
                }
            } else {
                open = Some(i);
            }
        }
    }
    if let Some(from) = open
        && at >= from
    {
        return from..text.len();
    }
    let stop = |b: &u8| apart(b) || *b == b'"';
    let from = text[..at].iter().rposition(stop).map_or(0, |i| i + 1);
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
    let mut second = DefaultHasher::new();
    second.write_u64(0x9e37_79b9_7f4a_7c15);
    [DefaultHasher::new(), second].map(|mut hash| {
        hash.write_usize(text.len());
        hash.write(text);
        hash.finish()
    })
}

/// Readers at work. Threads they start have no flag of their own.
static READING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Reading;

impl Drop for Reading {
    fn drop(&mut self) {
        READING.fetch_sub(1, Ordering::Release);
    }
}

// The panic hook runs before catch_unwind and may print the reader's input.
fn hide_reader_panics() -> Reading {
    thread_local! {
        static READER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if READER.try_with(|reader| reader.get()).unwrap_or(false) {
                return;
            }
            if READING.load(Ordering::Acquire) > 0 {
                if let Some(at) = info.location() {
                    eprintln!("a thread panicked at {at}; its message is hidden");
                }
            } else {
                previous(info);
            }
        }));
    });
    READER.with(|reader| reader.set(true));
    READING.fetch_add(1, Ordering::Release);
    Reading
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
    mut read: impl FnMut(&[u8]) -> bool + Send + 'static,
    patience: Duration,
) {
    assert!(
        !valid.is_empty(),
        "no valid examples were given; pass at least one valid example"
    );
    let given = Arc::new(Mutex::new((0usize, 0usize, false)));
    let stop = Arc::new(AtomicBool::new(false));
    let (done, end) = mpsc::channel();
    let now = given.clone();
    let stopped = stop.clone();
    let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let packed_runs = runs.clone();
    std::thread::spawn(move || {
        let _reading = hide_reader_panics();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (bytes, ranges, runs) = pack(valid, &stopped);
            if stopped.load(Ordering::Acquire) {
                return Err(0);
            }
            packed_runs.store(runs, Ordering::Release);
            let valid: Vec<&[u8]> = ranges.into_iter().map(|range| &bytes[range]).collect();
            let mut known = HashMap::with_capacity(runs.saturating_add(MANY));
            let mut give = |text: &[u8]| {
                let input = known.len() + 1;
                unseen(&mut known, fingerprint(text), |_| {
                    *now.lock().unwrap() = (input, text.len(), false);
                    read(text)
                })
            };
            for (i, &text) in valid.iter().enumerate() {
                if stopped.load(Ordering::Acquire) || give(text) == Some(false) {
                    return Err(i + 1);
                }
            }
            let mut odd = Odd::new(5);
            let mut text = Vec::new();
            Ok(std::iter::from_fn(|| {
                (!stopped.load(Ordering::Acquire)).then(|| {
                    odd.fill(&valid, &mut text);
                    give(&text)
                })
            })
            .flatten()
            .take(MANY)
            .filter(|&took| took)
            .count())
        }));
        now.lock().unwrap().2 = true;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(read)));
        let _ = done.send(result.ok());
    });
    let last = || {
        let (input, bytes, _) = *given.lock().unwrap();
        if input == 0 {
            return "the first input while preparing examples".to_string();
        }
        let runs = runs.load(Ordering::Acquire);
        let mut name = format!("input {input} ({bytes} bytes)");
        if input > runs {
            name.push_str(&format!(
                ", odd text {} (rerun with the same examples in the same order)",
                input - runs
            ));
        }
        name
    };
    let mut progress = (0, 0, false);
    let mut idle = Instant::now();
    let took = loop {
        match end.recv_timeout(Duration::from_millis(10)) {
            Ok(Some(Ok(took))) => break took,
            Ok(Some(Err(example))) => panic!(
                "an example is no longer valid: {}, example {example} in the supplied list; broaden the reader or correct the example",
                last()
            ),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = *given.lock().unwrap();
                if now != progress {
                    progress = now;
                    idle = Instant::now();
                } else if idle.elapsed() >= patience {
                    stop.store(true, Ordering::Release);
                    let limit = if patience.subsec_nanos() == 0 {
                        format!("{} seconds", patience.as_secs())
                    } else {
                        format!("{patience:?}")
                    };
                    if now.2 {
                        panic!(
                            "reader did not finish cleaning up within {limit} after {}; make reader cleanup return",
                            last()
                        );
                    }
                    if now.0 == 0 {
                        panic!(
                            "example preparation did not finish within {limit}; check how each example supplies its bytes"
                        );
                    }
                    panic!(
                        "no answer within {limit} to {}; make the reader return for every input",
                        last()
                    );
                }
            }
            Ok(None) if given.lock().unwrap().0 == 0 => panic!(
                "panic while preparing examples; check how each example supplies its bytes and run again"
            ),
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

fn pack<S: AsRef<[u8]>>(
    valid: Vec<S>,
    stopped: &AtomicBool,
) -> (Vec<u8>, Vec<Range<usize>>, usize) {
    pack_until(valid, fingerprint, Some(stopped))
}

pub(crate) fn pack_with<S: AsRef<[u8]>>(
    valid: Vec<S>,
    fingerprint: impl Fn(&[u8]) -> [u64; 2],
) -> (Vec<u8>, Vec<Range<usize>>, usize) {
    pack_until(valid, fingerprint, None)
}

fn pack_until<S: AsRef<[u8]>>(
    valid: Vec<S>,
    fingerprint: impl Fn(&[u8]) -> [u64; 2],
    stopped: Option<&AtomicBool>,
) -> (Vec<u8>, Vec<Range<usize>>, usize) {
    let mut runs = 0usize;
    let mut bytes = Vec::new();
    let mut ranges: Vec<Range<usize>> = Vec::with_capacity(valid.len());
    let mut packed = HashMap::new();
    let mut recent: Vec<(usize, usize, [u64; 2], usize)> = Vec::new();
    for text in valid {
        if stopped.is_some_and(|stop| stop.load(Ordering::Acquire)) {
            break;
        }
        let text = text.as_ref();
        // Keep every position for seeded picks. Consecutive copies need no hash.
        if let Some(last) = ranges.last()
            && &bytes[last.clone()] == text
        {
            ranges.push(last.clone());
            continue;
        }
        let address = text.as_ptr() as usize;
        if let Some(&(_, _, key, i)) = recent.iter().find(|&&(address_before, len, key, i)| {
            address_before == address
                && len == text.len()
                && packed.get(&key) == Some(&i)
                && &bytes[ranges[i].clone()] == text
        }) {
            ranges.push(ranges[i].clone());
            let _ = key;
            continue;
        }
        let key = fingerprint(text);
        if let Some(&i) = packed.get(&key) {
            let range: &Range<usize> = &ranges[i];
            if &bytes[range.clone()] == text {
                ranges.push(range.clone());
                continue;
            }
            if let Some(range) = ranges.iter().find(|range| &bytes[(*range).clone()] == text) {
                ranges.push(range.clone());
                continue;
            }
        }
        let i = ranges.len();
        packed.insert(key, i);
        if recent.len() == 2 {
            recent.remove(0);
        }
        recent.push((address, text.len(), key, i));
        runs += 1;
        let start = bytes.len();
        bytes.extend_from_slice(text);
        ranges.push(start..bytes.len());
    }
    (bytes, ranges, runs)
}
