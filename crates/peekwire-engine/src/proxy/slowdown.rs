//! Requests that take longer than they have to, or whose connection breaks off.

use std::{
    collections::HashMap,
    io,
    pin::Pin,
    sync::{Arc, Mutex, RwLock},
    task::{Context, Poll, ready},
    time::Duration,
};

use http_body_util::{BodyExt, StreamBody};
use hudsucker::{
    Body, Error,
    futures::stream,
    hyper::{
        Uri,
        body::{Body as HttpBody, Bytes, Frame, SizeHint},
    },
};
use tokio::time::{Instant, Sleep, sleep_until};

use super::mock::fits_address;

/// The slowdowns that the proxy and the window share.
pub type SharedSlowdowns = Arc<RwLock<Vec<Slowdown>>>;

/// When the connection behind each address has passed on everything so far. Responses that arrive
/// at the same time share its speed.
pub type Lines = Arc<Mutex<HashMap<String, Instant>>>;

/// How often a slow body passes on what has arrived.
const PARTS_PER_SECOND: u64 = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct Slowdown {
    pub is_on: bool,
    /// The address it slows down, written like the one of a mock.
    pub url: String,
    /// How long a request waits before it goes on.
    pub delay: Duration,
    /// How fast responses arrive, in kilobits per second. `None` leaves them as fast as they are.
    pub speed: Option<u32>,
    /// Whether the connection breaks off after the delay, so that there is no response.
    pub cuts: bool,
}

impl Slowdown {
    /// What the ones that are for `uri` do together: the slowest delay and speed count.
    pub fn combined(list: &[Self], uri: &Uri) -> Option<Self> {
        let fitting = list
            .iter()
            .filter(|it| it.is_on && fits_address(&it.url, uri));
        fitting.cloned().reduce(|one, other| {
            let slowest = [&one, &other]
                .into_iter()
                .filter(|it| it.speed.is_some())
                .min_by_key(|it| it.speed)
                .unwrap_or(&one);
            Self {
                is_on: true,
                // The one whose connection the response shares.
                url: slowest.url.clone(),
                delay: one.delay.max(other.delay),
                speed: slowest.speed,
                cuts: one.cuts || other.cuts,
            }
        })
    }

    /// Returns a body that passes on `body` at this speed.
    pub fn throttle(&self, body: Body, lines: &Lines) -> Body {
        let Some(speed) = self.speed else {
            return body;
        };
        if body.is_end_stream() {
            return body;
        }
        let throttled = Throttled {
            body,
            waiting: Bytes::new(),
            bytes_per_second: u64::from(speed.max(1)) * 1000 / 8,
            url: self.url.clone(),
            lines: lines.clone(),
            sleep: None,
        };
        Body::from(throttled.boxed())
    }
}

/// A body that breaks off before it starts. The proxy closes the connection then, instead of
/// sending a response.
pub fn cut() -> Body {
    let error = Error::from(io::Error::from(io::ErrorKind::ConnectionReset));
    Body::from(StreamBody::new(stream::iter([Err(error)])))
}

struct Throttled {
    body: Body,
    /// What has come from the server and is not passed on yet.
    waiting: Bytes,
    bytes_per_second: u64,
    /// Whose line it uses.
    url: String,
    lines: Lines,
    /// Ends when the next part of `waiting` may go on.
    sleep: Option<Pin<Box<Sleep>>>,
}

impl Throttled {
    /// How much of `waiting` goes on at once.
    fn part(&self) -> usize {
        let part = self.bytes_per_second.div_ceil(PARTS_PER_SECOND);
        self.waiting
            .len()
            .min(part.try_into().unwrap_or(usize::MAX))
    }

    /// Takes the time on the line that `length` bytes need, after everything before them.
    fn reserve(&self, length: usize) -> Instant {
        let needed = Duration::from_secs_f64(length as f64 / self.bytes_per_second as f64);
        let now = Instant::now();
        let mut lines = self.lines.lock().unwrap();
        let free = lines.entry(self.url.clone()).or_insert(now);
        *free = now.max(*free) + needed;
        *free
    }
}

impl HttpBody for Throttled {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        if self.waiting.is_empty() {
            let frame = match ready!(Pin::new(&mut self.body).poll_frame(cx)) {
                Some(Ok(frame)) => frame,
                end => return Poll::Ready(end),
            };
            match frame.into_data() {
                Ok(data) => self.waiting = data,
                Err(other) => return Poll::Ready(Some(Ok(other))),
            }
        }
        let part = self.part();
        let mut sleep = match self.sleep.take() {
            Some(sleep) => sleep,
            None => Box::pin(sleep_until(self.reserve(part))),
        };
        if sleep.as_mut().poll(cx).is_pending() {
            self.sleep = Some(sleep);
            return Poll::Pending;
        }
        Poll::Ready(Some(Ok(Frame::data(self.waiting.split_to(part)))))
    }

    fn is_end_stream(&self) -> bool {
        self.waiting.is_empty() && self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        let waiting = self.waiting.len() as u64;
        let rest = self.body.size_hint();
        let mut hint = SizeHint::new();
        if let Some(upper) = rest.upper() {
            hint.set_upper(upper + waiting);
        }
        hint.set_lower(rest.lower() + waiting);
        hint
    }
}

#[cfg(test)]
mod tests {
    use hudsucker::futures::future::join;
    use tokio::runtime::Runtime;

    use super::*;

    fn slowdown(url: &str, delay: u64, speed: Option<u32>) -> Slowdown {
        Slowdown {
            is_on: true,
            url: url.into(),
            delay: Duration::from_millis(delay),
            speed,
            cuts: false,
        }
    }

    #[test]
    fn takes_the_slowest_of_all_that_fit() {
        let off = Slowdown {
            is_on: false,
            cuts: true,
            ..slowdown("*", 9000, Some(1))
        };
        let list = [
            slowdown("*", 840, Some(240)),
            slowdown("https://example.com/login", 5000, None),
            slowdown("https://example.com/*", 0, Some(780)),
            off,
        ];

        let combined = Slowdown::combined(&list, &Uri::from_static("https://example.com/login"));

        assert_eq!(combined, Some(slowdown("*", 5000, Some(240))));
        let other = Uri::from_static("https://other.com/");
        assert_eq!(Slowdown::combined(&list, &other), Some(list[0].clone()));
        assert_eq!(Slowdown::combined(&list[1..], &other), None);
    }

    #[test]
    fn responses_share_the_speed() {
        // 100 kilobytes per second.
        let slowdown = slowdown("*", 0, Some(800));
        let lines = Lines::default();
        let body = || slowdown.throttle(Body::from(vec![7; 20_000]), &lines);
        let started = Instant::now();

        let both = async { join(body().collect(), body().collect()).await };
        let (one, other) = Runtime::new().unwrap().block_on(both);

        assert_eq!(one.unwrap().to_bytes(), vec![7; 20_000]);
        assert_eq!(other.unwrap().to_bytes(), vec![7; 20_000]);
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(390), "{elapsed:?}");
        assert!(elapsed < Duration::from_millis(1500), "{elapsed:?}");
    }
}
