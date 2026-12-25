//! Requests and responses that wait for the user before they go on.

use std::sync::{Arc, RwLock};

use hudsucker::hyper::{Method, StatusCode, Uri};
use tokio::sync::oneshot;

use super::{Message, mock::fits_address};

/// The breakpoints that the proxy and the window share.
pub type SharedBreakpoints = Arc<RwLock<Vec<Breakpoint>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum StopsAt {
    Request,
    Response,
    #[default]
    Both,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Breakpoint {
    pub is_on: bool,
    pub method: Method,
    /// The address it stops, written like the one of a mock.
    pub url: String,
    pub stops_at: StopsAt,
}

impl Breakpoint {
    /// Whether it stops a request to `uri`, or the response to one, as `stage` says.
    pub fn stops(&self, stage: StopsAt, method: &Method, uri: &Uri) -> bool {
        self.is_on
            && [stage, StopsAt::Both].contains(&self.stops_at)
            && self.method == method
            && fits_address(&self.url, uri)
    }

    /// Whether it stops a request to `uri`, the response to it, or both.
    pub fn stops_any(&self, method: &Method, uri: &Uri) -> bool {
        self.stops(StopsAt::Request, method, uri) || self.stops(StopsAt::Response, method, uri)
    }
}

/// What a breakpoint holds back. It goes on unchanged when the sender is dropped.
#[derive(Debug)]
pub enum Paused {
    Request(oneshot::Sender<Decision<EditedRequest>>),
    Response {
        status: StatusCode,
        message: Message,
        sender: oneshot::Sender<Decision<EditedResponse>>,
    },
}

#[derive(Debug)]
pub enum Decision<T> {
    /// Goes on as the user edited it. A message without a body keeps the one it had.
    Change(T),
    Abort,
}

#[derive(Debug)]
pub struct EditedRequest {
    pub method: Method,
    pub uri: Uri,
    pub message: Message,
}

#[derive(Debug)]
pub struct EditedResponse {
    pub status: StatusCode,
    pub message: Message,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stops_at_the_chosen_stage() {
        let stops = |stops_at, stage| {
            let breakpoint = Breakpoint {
                is_on: true,
                method: Method::GET,
                url: "https://example.com/users/*".into(),
                stops_at,
            };
            let uri = Uri::from_static("https://example.com/users/7?page=2");
            breakpoint.stops(stage, &Method::GET, &uri)
        };

        assert!(stops(StopsAt::Request, StopsAt::Request));
        assert!(!stops(StopsAt::Request, StopsAt::Response));
        assert!(stops(StopsAt::Both, StopsAt::Request));
        assert!(stops(StopsAt::Both, StopsAt::Response));
    }
}
