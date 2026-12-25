//! Keeps a copy of a body while it passes through.

use std::{
    mem,
    pin::Pin,
    task::{Context, Poll},
};

use http_body_util::BodyExt;
use hudsucker::{
    Body, Error,
    hyper::body::{Body as HttpBody, Bytes, Frame, SizeHint},
};
use tokio::sync::oneshot;

use super::handler::{MAX_CAPTURED_BODY, error_chain};

/// The body, `None` if it was too large to keep, or why it broke off.
pub type Recorded = Result<Option<Bytes>, String>;

/// Returns a body that passes on `body` as it arrives, and the recording of it. The recording is
/// ready once the body ends, breaks off or is no longer read.
pub fn record(body: Body) -> (Body, oneshot::Receiver<Recording>) {
    let (sender, recorded) = oneshot::channel();
    let recording = Recording {
        body,
        copy: Ok(Some(Vec::new())),
        sender: Some(sender),
    };
    (Body::from(recording.boxed()), recorded)
}

pub struct Recording {
    body: Body,
    copy: Result<Option<Vec<u8>>, String>,
    /// Gets the recording when it is dropped.
    sender: Option<oneshot::Sender<Self>>,
}

impl Recording {
    /// What has passed so far.
    pub fn copy(mut self) -> Recorded {
        // Without the spare room that it grew by.
        mem::replace(&mut self.copy, Ok(None))
            .map(|it| it.map(|bytes| bytes.into_boxed_slice().into()))
    }

    /// Reads what nobody else has read, up to the size that is kept.
    pub async fn finish(mut self) -> Recorded {
        // After the last byte of a body, hyper can leave it open until the next request on the
        // same connection, when the response was sent first. The length tells that it is over.
        while matches!(self.copy, Ok(Some(_)))
            && !self.is_end_stream()
            && let Some(Ok(_)) = self.frame().await
        {}
        self.copy()
    }
}

impl HttpBody for Recording {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        let polled = Pin::new(&mut self.body).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(frame))) => {
                if let (Some(data), Ok(copy)) = (frame.data_ref(), &mut self.copy)
                    && let Some(bytes) = copy
                {
                    if (bytes.len() + data.len()) as u64 > MAX_CAPTURED_BODY {
                        *copy = None;
                    } else {
                        bytes.extend_from_slice(data);
                    }
                }
            }
            Poll::Ready(Some(Err(error))) => self.copy = Err(error_chain(error)),
            _ => {}
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(Self {
                body: mem::replace(&mut self.body, Body::empty()),
                copy: mem::replace(&mut self.copy, Ok(None)),
                sender: None,
            });
        }
    }
}
