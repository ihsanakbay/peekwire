//! Passes WebSocket connections on and reads the messages in them.

use std::{io, time::SystemTime};

use hudsucker::{
    Body,
    futures::future::try_join,
    hyper::{Request, Response, StatusCode, body::Bytes, upgrade},
    hyper_util::{
        client::legacy::{self, Client, connect::HttpConnector},
        rt::TokioIo,
    },
};
use hyper_rustls::HttpsConnector;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy_bidirectional, split};

pub type HttpClient = Client<HttpsConnector<HttpConnector>, Body>;

/// Larger messages pass through without being kept.
const MAX_MESSAGE: usize = 1024 * 1024;

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct WebSocketMessage {
    /// Whether the app sent it, and not the server.
    pub is_from_app: bool,
    /// Whether it closes the connection. `data` is the reason then: a code of two bytes and a text.
    pub closes: bool,
    pub data: Bytes,
    pub at: SystemTime,
}

/// Returns the server's own answer to the app, so that it learns which protocol the server chose or
/// why it refused. After that both sides talk to each other directly, and `record` gets every
/// message that passes.
pub async fn connect(
    client: &HttpClient,
    mut request: Request<Body>,
    record: Option<impl Fn(WebSocketMessage) + Send + Sync + 'static>,
) -> Result<Response<Body>, legacy::Error> {
    let app = upgrade::on(&mut request);
    let mut response = client.request(request).await?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        let server = upgrade::on(&mut response);
        tokio::spawn(async move {
            let (Ok(app), Ok(server)) = (app.await, server.await) else {
                return;
            };
            let (mut app, mut server) = (TokioIo::new(app), TokioIo::new(server));
            // Both end with an error when one side is gone, and then the other is closed too.
            let Some(record) = record else {
                let _ = copy_bidirectional(&mut app, &mut server).await;
                return;
            };
            let record = |is_from_app| {
                let record = &record;
                move |closes, data| {
                    record(WebSocketMessage {
                        is_from_app,
                        closes,
                        data,
                        at: SystemTime::now(),
                    });
                }
            };
            let (from_app, to_app) = split(app);
            let (from_server, to_server) = split(server);
            let _ = try_join(
                pass_on(from_app, to_server, record(true)),
                pass_on(from_server, to_app, record(false)),
            )
            .await;
        });
    }
    Ok(response.map(Body::from))
}

/// Hands everything `from` sends to `to` as it is, and the messages in it to `report`, which also
/// learns whether a message closes the connection.
async fn pass_on(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    mut report: impl FnMut(bool, Bytes),
) -> io::Result<()> {
    let mut frames = Frames::default();
    let mut bytes = vec![0; 16 * 1024];
    loop {
        let length = from.read(&mut bytes).await?;
        if length == 0 {
            return to.shutdown().await;
        }
        to.write_all(&bytes[..length]).await?;
        to.flush().await?;
        frames.add(&bytes[..length], &mut report);
    }
}

/// The start of a frame, which is what a message is sent in. A long message can take several.
struct Frame {
    /// Whether the message ends with it.
    is_last: bool,
    opcode: u8,
    /// What an app scrambles the content with.
    mask: Option<[u8; 4]>,
    /// How many bytes come before the content.
    header: usize,
    /// How long the content is.
    length: u64,
}

impl Frame {
    /// `None` until enough of it has arrived.
    fn start(bytes: &[u8]) -> Option<Self> {
        let (first, second) = (*bytes.first()?, *bytes.get(1)?);
        let (length, mut header) = match second & 0x7f {
            126 => (
                u16::from_be_bytes(bytes.get(2..4)?.try_into().ok()?).into(),
                4,
            ),
            127 => (u64::from_be_bytes(bytes.get(2..10)?.try_into().ok()?), 10),
            length => (length.into(), 2),
        };
        let mut mask = None;
        if second & 0x80 != 0 {
            mask = Some(bytes.get(header..header + 4)?.try_into().ok()?);
            header += 4;
        }
        Some(Self {
            is_last: first & 0x80 != 0,
            opcode: first & 0x0f,
            mask,
            header,
            length,
        })
    }
}

/// Puts together the messages in what one side sends.
#[derive(Default)]
struct Frames {
    /// The start of a frame that has not arrived completely.
    buffer: Vec<u8>,
    /// How much of a frame that is too large is still to come.
    skipped: u64,
    /// The message that the frames so far belong to, unless it is too large.
    message: Option<Vec<u8>>,
}

impl Frames {
    /// Hands the messages that are complete with `bytes` to `report`.
    fn add(&mut self, bytes: &[u8], mut report: impl FnMut(bool, Bytes)) {
        self.buffer.extend_from_slice(bytes);
        loop {
            let skipped = usize::try_from(self.skipped).unwrap_or(usize::MAX);
            let skipped = skipped.min(self.buffer.len());
            self.buffer.drain(..skipped);
            self.skipped -= skipped as u64;
            let Some(frame) = Frame::start(&self.buffer) else {
                return;
            };
            if frame.length > MAX_MESSAGE as u64 {
                self.buffer.drain(..frame.header);
                self.skipped = frame.length;
                self.message = None;
                continue;
            }
            let end = frame.header + frame.length as usize;
            if self.buffer.len() < end {
                return;
            }
            let mut content: Vec<u8> = self.buffer.drain(..end).skip(frame.header).collect();
            if let Some(mask) = frame.mask {
                for (index, byte) in content.iter_mut().enumerate() {
                    *byte ^= mask[index % 4];
                }
            }
            match frame.opcode {
                TEXT | BINARY => self.message = Some(content),
                CONTINUATION => {
                    if let Some(message) = &mut self.message {
                        message.extend(content);
                    }
                }
                CLOSE => {
                    report(true, content.into());
                    continue;
                }
                // Pings and their answers only keep the connection open.
                _ => continue,
            }
            if self
                .message
                .as_ref()
                .is_some_and(|it| it.len() > MAX_MESSAGE)
            {
                self.message = None;
            }
            if frame.is_last
                && let Some(message) = self.message.take()
            {
                report(false, message.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `frames` reports for `parts`, which arrive one after the other.
    fn messages(frames: &mut Frames, parts: &[&[u8]]) -> Vec<(bool, Vec<u8>)> {
        let mut messages = Vec::new();
        for part in parts {
            frames.add(part, |closes, data: Bytes| {
                messages.push((closes, data.to_vec()))
            });
        }
        messages
    }

    #[test]
    fn reads_what_an_app_scrambled() {
        let frame = b"\x81\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58";

        let messages = messages(&mut Frames::default(), &[frame]);

        assert_eq!(messages, [(false, b"Hello".to_vec())]);
    }

    #[test]
    fn puts_a_message_together_that_arrives_in_pieces() {
        // A ping comes between the two frames of the message.
        let parts: [&[u8]; 3] = [b"\x01\x03H", b"el\x89\x00\x80", b"\x02lo\x81\x02ok"];

        let messages = messages(&mut Frames::default(), &parts);

        assert_eq!(
            messages,
            [(false, b"Hello".to_vec()), (false, b"ok".to_vec())]
        );
    }

    #[test]
    fn reports_why_a_connection_is_closed() {
        let messages = messages(&mut Frames::default(), &[b"\x88\x06\x03\xe8done"]);

        assert_eq!(messages, [(true, b"\x03\xe8done".to_vec())]);
    }

    #[test]
    fn leaves_out_a_message_that_is_too_large() {
        let mut frames = Frames::default();
        let length = MAX_MESSAGE as u64 + 1;
        let mut large = vec![0x82, 127];
        large.extend(length.to_be_bytes());
        large.extend(vec![0; length as usize]);
        let (start, rest) = large.split_at(100);

        let messages = messages(&mut frames, &[start, rest, b"\x81\x02ok"]);

        assert_eq!(messages, [(false, b"ok".to_vec())]);
        assert!(frames.buffer.is_empty());
    }
}
