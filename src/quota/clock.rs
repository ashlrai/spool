//! What was counted while the clock said another time. How much was used before that in the
//! period of now is not known any more, so this one is closed, and the next one is open.
use super::*;

/// The count of a period that has not begun by the clock of now. If it was right then and
/// is wrong now, that period comes back.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Ahead {
    last_at: u64,
    used: u64,
}

impl Usage {
    /// From now on the period of now counts, and it ends when it should.
    pub(crate) fn by_clock(&mut self, at: u64) {
        for counter in self.0.values_mut() {
            if let Cow::Owned(own) = counter.by_clock(at) {
                *counter = own;
            }
        }
    }
}

impl Counter {
    /// The same as it counts at this time.
    pub(super) fn by_clock(&self, at: u64) -> Cow<'_, Self> {
        let rolling = match self.window {
            Window::Rolling { seconds, .. } => Some(seconds),
            _ => None,
        };
        let limit = self.window.limit();
        if !self.goes_on(at) {
            let ahead = Ahead {
                last_at: self.last_at,
                used: self.used,
            };
            return Cow::Owned(Self {
                ahead: self.ahead.or(Some(ahead)),
                last_at: at,
                used: limit,
                events: rolling.map(|_| (at, limit)).into_iter().collect(),
                ..self.clone()
            });
        }
        let period = match rolling {
            Some(seconds) => Ok((at.saturating_sub(seconds) + 1, at.saturating_add(seconds))),
            None => self.window.period(at),
        };
        let (Some(ahead), Ok((start, end))) = (self.ahead, period) else {
            return Cow::Borrowed(self);
        };
        if ahead.last_at >= end {
            return Cow::Borrowed(self);
        }
        // By now that period is there, or over.
        let mut own = self.clone();
        own.ahead = None;
        if ahead.last_at < start {
            return Cow::Owned(own);
        }
        let last_at = own.last_at.max(ahead.last_at);
        if rolling.is_some() {
            let units = ahead.used.min(limit.saturating_sub(own.used));
            match own.events.back_mut() {
                _ if units == 0 => return Cow::Owned(own),
                Some((time, sum)) if *time == last_at => *sum += units,
                _ => own.events.push_back((last_at, units)),
            }
            own.used += units;
        } else {
            let used = if own.last_at < start { 0 } else { own.used };
            own.used = used.max(ahead.used);
        }
        own.last_at = last_at;
        Cow::Owned(own)
    }
}
