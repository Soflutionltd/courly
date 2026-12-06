//! Bounds on what an agent can ask of the Service: how often a tool may be
//! called, how many rows a call may return, and how much text a single
//! answer may carry. An agent reading whole mailboxes must not saturate the
//! Service nor flood its own context.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::catalog::Risk;

/// Calls per tool per minute.
pub(crate) const READS_PER_MINUTE: usize = 60;
pub(crate) const WRITES_PER_MINUTE: usize = 10;
pub(crate) const SENDS_PER_MINUTE: usize = 3;
/// Sends agents may carry out in an hour, all together, before every
/// further send waits for the user's approval.
pub(crate) const SENDS_PER_HOUR: u32 = 10;
const WINDOW: Duration = Duration::from_secs(60);

/// Rows a list tool returns when the agent does not say, and at most.
pub(crate) const DEFAULT_LIST_LIMIT: u32 = 25;
pub(crate) const MAX_LIST_LIMIT: u32 = 100;
/// Conversations one write call may touch.
pub(crate) const MAX_THREADS_PER_CALL: usize = 100;
/// Messages of one conversation returned per `get_thread` call.
pub(crate) const MAX_THREAD_MESSAGES: usize = 25;
/// Characters of one body or extracted text returned per call.
pub(crate) const DEFAULT_BODY_CHARS: usize = 20_000;
pub(crate) const MAX_BODY_CHARS: usize = 50_000;
/// Characters of each message body inside a `get_thread` answer.
pub(crate) const THREAD_BODY_CHARS: usize = 6_000;
/// Serialized size of one tool answer. The per-field bounds above keep
/// every tool under it; this is the backstop.
pub(crate) const MAX_RESPONSE_BYTES: usize = 512 * 1024;
/// Largest draft body an agent may write.
pub(crate) const MAX_DRAFT_CHARS: usize = 200_000;
/// Recipients of one draft, all fields together.
pub(crate) const MAX_DRAFT_RECIPIENTS: usize = 100;

/// How long until the next call of a throttled tool is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RetryAfter(pub Duration);

/// Sliding one-minute window per tool.
pub(crate) struct RateLimiter {
    calls: Mutex<HashMap<&'static str, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub(crate) fn new() -> Self {
        Self {
            calls: Mutex::new(HashMap::new()),
        }
    }

    /// Record a call of `tool` at `now`, or refuse it when the tool already
    /// reached its per-minute allowance.
    pub(crate) fn admit(
        &self,
        tool: &'static str,
        risk: Risk,
        now: Instant,
    ) -> Result<(), RetryAfter> {
        let allowance = match risk {
            Risk::Read => READS_PER_MINUTE,
            Risk::Write => WRITES_PER_MINUTE,
            Risk::Sensitive => SENDS_PER_MINUTE,
        };
        let mut calls = self
            .calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let window = calls.entry(tool).or_default();
        while window
            .front()
            .is_some_and(|at| now.duration_since(*at) >= WINDOW)
        {
            window.pop_front();
        }
        if window.len() >= allowance {
            let oldest = window.front().copied().unwrap_or(now);
            return Err(RetryAfter(
                WINDOW.saturating_sub(now.duration_since(oldest)),
            ));
        }
        window.push_back(now);
        Ok(())
    }
}

/// Clamp a requested row count to `1..=MAX_LIST_LIMIT`.
pub(crate) fn list_limit(requested: Option<u32>) -> u32 {
    requested
        .unwrap_or(DEFAULT_LIST_LIMIT)
        .clamp(1, MAX_LIST_LIMIT)
}

/// Clamp a requested text length to `1..=MAX_BODY_CHARS`.
pub(crate) fn body_chars(requested: Option<usize>) -> usize {
    requested
        .unwrap_or(DEFAULT_BODY_CHARS)
        .clamp(1, MAX_BODY_CHARS)
}

/// A window of a long text and, when more follows, the offset to ask for next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextSlice {
    pub text: String,
    pub total_chars: usize,
    pub next_offset: Option<usize>,
}

/// `max_chars` characters of `text` starting at character `offset`. Counts
/// characters, never bytes, so a multi-byte character is never cut.
pub(crate) fn slice_text(text: &str, offset: usize, max_chars: usize) -> TextSlice {
    let total_chars = text.chars().count();
    let window: String = text.chars().skip(offset).take(max_chars).collect();
    let end = offset.saturating_add(window.chars().count());
    TextSlice {
        text: window,
        total_chars,
        next_offset: (end < total_chars).then_some(end),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_body_comes_back_in_windows_with_the_next_offset() {
        let text = "é".repeat(25);
        let first = slice_text(&text, 0, 10);
        assert_eq!(first.text.chars().count(), 10);
        assert_eq!((first.total_chars, first.next_offset), (25, Some(10)));
        let last = slice_text(&text, 20, 10);
        assert_eq!(last.text.chars().count(), 5);
        assert_eq!(last.next_offset, None);
        let past = slice_text(&text, 99, 10);
        assert_eq!((past.text.as_str(), past.next_offset), ("", None));
    }

    #[test]
    fn requested_sizes_are_clamped_to_the_bounds() {
        assert_eq!(list_limit(None), DEFAULT_LIST_LIMIT);
        assert_eq!(list_limit(Some(0)), 1);
        assert_eq!(list_limit(Some(10_000)), MAX_LIST_LIMIT);
        assert_eq!(body_chars(None), DEFAULT_BODY_CHARS);
        assert_eq!(body_chars(Some(usize::MAX)), MAX_BODY_CHARS);
    }

    #[test]
    fn a_tool_is_refused_past_its_allowance_then_admitted_once_the_window_moves() {
        let limiter = RateLimiter::new();
        let start = Instant::now();
        for _ in 0..WRITES_PER_MINUTE {
            limiter
                .admit("set_flags", Risk::Write, start)
                .expect("within allowance");
        }
        let refused = limiter.admit("set_flags", Risk::Write, start + Duration::from_secs(10));
        assert_eq!(refused, Err(RetryAfter(Duration::from_secs(50))));
        limiter
            .admit("get_thread", Risk::Read, start)
            .expect("another tool has its own window");
        limiter
            .admit("set_flags", Risk::Write, start + Duration::from_secs(61))
            .expect("window moved");
    }

    #[test]
    fn reads_have_a_larger_allowance_than_writes() {
        let limiter = RateLimiter::new();
        let now = Instant::now();
        for _ in 0..READS_PER_MINUTE {
            limiter
                .admit("get_message", Risk::Read, now)
                .expect("within allowance");
        }
        assert!(limiter.admit("get_message", Risk::Read, now).is_err());
    }
}
