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
        self.change_with(text, other, word);
    }

    pub(crate) fn change_with<S: AsRef<[u8]>>(
        &mut self,
        text: &mut Vec<u8>,
        other: &S,
        mut find_word: impl FnMut(&[u8], usize) -> Range<usize>,
    ) {
        let at = self.below(text.len() + 1);
        let end = (at + self.below(24)).min(text.len());
        match self.below(10) {
            0 if at < end => text[at] = self.below(256) as u8,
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
                    let other = (*other).as_ref();
                    let from = find_word(other, self.below(other.len() + 1));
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
    let size = range.end - range.start;
    let start = text.len();
    if count == 0 || size == 0 {
        return;
    }
    text.extend_from_within(range);
    copied();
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

pub(crate) fn word_with(text: &[u8], at: usize, mut inspected: impl FnMut()) -> Range<usize> {
    let at = at.min(text.len());
    let apart = |b: &u8| b" ,:;=/{}[]()\t\r\n\x0b\x0c".contains(b);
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
    if let Some(from) = open {
        if at >= from {
            return from..text.len();
        }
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
    let mut bytes = Vec::new();
    let mut ends = Vec::with_capacity(valid.len() + 1);
    ends.push(0);
    for text in valid {
        bytes.extend_from_slice(text.as_ref());
        ends.push(bytes.len());
    }
    let given = Arc::new(Mutex::new((0usize, 0usize, false)));
    let stop = Arc::new(AtomicBool::new(false));
    let (done, end) = mpsc::channel();
    let now = given.clone();
    let stopped = stop.clone();
    std::thread::spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let valid: Vec<&[u8]> = ends.windows(2).map(|w| &bytes[w[0]..w[1]]).collect();
            let mut known = HashMap::with_capacity(valid.len().saturating_add(MANY));
            let mut give = |text: &[u8]| {
                let input = known.len() + 1;
                unseen(&mut known, fingerprint(text), |_| {
                    *now.lock().unwrap() = (input, text.len(), false);
                    read(text)
                })
            };
            if !valid
                .iter()
                .all(|&text| !stopped.load(Ordering::Acquire) && give(text).unwrap_or(true))
            {
                return None;
            }
            let mut odd = Odd::new(5);
            let mut text = Vec::new();
            Some(
                std::iter::from_fn(|| {
                    (!stopped.load(Ordering::Acquire)).then(|| {
                        odd.fill(&valid, &mut text);
                        give(&text)
                    })
                })
                .flatten()
                .take(MANY)
                .filter(|&took| took)
                .count(),
            )
        }));
        now.lock().unwrap().2 = true;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(read)));
        let _ = done.send(result.ok());
    });
    let last = || {
        let (input, bytes, _) = *given.lock().unwrap();
        format!("input {input} ({bytes} bytes)")
    };
    let mut progress = (0, 0, false);
    let mut idle = Instant::now();
    let took = loop {
        match end.recv_timeout(Duration::from_millis(10)) {
            Ok(Some(Some(took))) => break took,
            Ok(Some(None)) => panic!(
                "an example is no longer valid: {}; broaden the reader or correct the example",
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
                    panic!(
                        "no answer within {limit} to {}; make the reader return for every input",
                        last()
                    );
                }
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
