//! gRPC over a Unix socket, as much of it as this driver needs: one HTTP/2
//! connection, requests with one answer, and signal streams. The framing is
//! the `h2` crate's; a gRPC message is five bytes (uncompressed flag and
//! length) and its protobuf.

use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use bytes::{Buf as _, BufMut as _, Bytes, BytesMut};
use h2::client::{ResponseFuture, SendRequest};
use h2::{RecvStream, SendStream};
use prost::Message;

/// Answers here are ids and short texts; more than this is not Pinnacle.
const MAX_MESSAGE: usize = 1 << 20;
const PREFIX: usize = 5;

#[derive(Clone)]
pub struct Client {
    requests: SendRequest<Bytes>,
}

impl Client {
    /// Connects; the connection's own task joins `tasks`.
    pub async fn connect(socket: &Path, tasks: &mut tokio::task::JoinSet<()>) -> Result<Self> {
        let connect = async {
            let stream = tokio::net::UnixStream::connect(socket).await.with_context(|| format!("pinnacle: connecting to {}", socket.display()))?;
            h2::client::handshake(stream).await.context("pinnacle: HTTP/2 handshake")
        };
        let (requests, connection) = tokio::time::timeout(crate::REQUEST_TIMEOUT, connect).await.context("pinnacle: no answer")??;
        tasks.spawn(async move {
            if let Err(err) = connection.await {
                tracing::debug!("pinnacle: {err}");
            }
        });
        Ok(Self { requests })
    }

    async fn open(&self, path: &str) -> Result<(ResponseFuture, SendStream<Bytes>)> {
        let request = http::Request::post(format!("http://pinnacle{path}")).header("content-type", "application/grpc").header("te", "trailers").body(()).context("pinnacle: request")?;
        let mut requests = self.requests.clone().ready().await?;
        Ok(requests.send_request(request, false)?)
    }

    /// Sends one request without waiting for its answer, so many can be on
    /// their way at once.
    pub async fn ask<A: Message + Default>(&self, path: &str, request: &impl Message) -> Result<Answer<A>> {
        let (response, mut body) = self.open(path).await?;
        body.send_data(frame(request), true)?;
        Ok(Answer { response, answer: std::marker::PhantomData })
    }

    /// One request and its answer.
    pub async fn call<A: Message + Default>(&self, path: &str, request: &impl Message) -> Result<A> {
        self.ask(path, request).await?.get().await.with_context(|| format!("pinnacle: {path}"))
    }

    /// Opens a two-way stream.
    pub async fn stream(&self, path: &str) -> Result<Stream> {
        let (response, requests) = self.open(path).await?;
        Ok(Stream { response: Some(response), requests, messages: None })
    }
}

pub struct Answer<A> {
    response: ResponseFuture,
    answer: std::marker::PhantomData<A>,
}

impl<A: Message + Default> Answer<A> {
    pub async fn get(self) -> Result<A> {
        tokio::time::timeout(crate::REQUEST_TIMEOUT, async {
            let mut messages = Messages::new(self.response.await?)?;
            let message = messages.next().await?.ok_or_else(|| anyhow!("no answer"))?;
            Ok(A::decode(message)?)
        })
        .await
        .context("no answer in time")?
    }
}

/// A stream whose requests ask for one message each.
pub struct Stream {
    response: Option<ResponseFuture>,
    requests: SendStream<Bytes>,
    messages: Option<Messages>,
}

impl Stream {
    /// Sends `request`, then waits for the next message; `None` when the
    /// server ended the stream.
    pub async fn next<A: Message + Default>(&mut self, request: &impl Message) -> Result<Option<A>> {
        self.requests.send_data(frame(request), false)?;
        let messages = match (&mut self.messages, self.response.take()) {
            (Some(messages), _) => messages,
            (slot, Some(response)) => slot.insert(Messages::new(response.await?)?),
            (None, None) => bail!("the stream failed before"),
        };
        Ok(messages.next().await?.map(A::decode).transpose()?)
    }
}

/// The messages of one answer's body.
struct Messages {
    body: RecvStream,
    buffer: BytesMut,
}

impl Messages {
    fn new(response: http::Response<RecvStream>) -> Result<Self> {
        ensure!(response.status().is_success(), "HTTP {}", response.status());
        status(response.headers())?;
        Ok(Self { body: response.into_body(), buffer: BytesMut::new() })
    }

    async fn next(&mut self) -> Result<Option<Bytes>> {
        loop {
            if let Some(message) = take(&mut self.buffer)? {
                return Ok(Some(message));
            }
            let Some(chunk) = self.body.data().await else {
                if let Some(trailers) = self.body.trailers().await? {
                    status(&trailers)?;
                }
                ensure!(self.buffer.is_empty(), "the answer was cut short");
                return Ok(None);
            };
            let chunk = chunk?;
            self.body.flow_control().release_capacity(chunk.len())?;
            self.buffer.extend_from_slice(&chunk);
        }
    }
}

/// An error status, from the headers or the trailers.
fn status(headers: &http::HeaderMap) -> Result<()> {
    let Some(code) = headers.get("grpc-status").filter(|code| code.as_bytes() != b"0") else { return Ok(()) };
    let message = headers.get("grpc-message").map(|m| String::from_utf8_lossy(m.as_bytes()).into_owned()).unwrap_or_default();
    bail!("gRPC status {}: {message}", String::from_utf8_lossy(code.as_bytes()))
}

fn frame(message: &impl Message) -> Bytes {
    let len = message.encoded_len();
    let mut out = BytesMut::with_capacity(PREFIX + len);
    out.put_u8(0);
    out.put_u32(u32::try_from(len).unwrap_or(u32::MAX));
    // A `BytesMut` grows as needed: encoding into it can't fail.
    let _ = message.encode(&mut out);
    out.freeze()
}

/// The next whole message in `buffer`.
fn take(buffer: &mut BytesMut) -> Result<Option<Bytes>> {
    let Some(&[flag, a, b, c, d]) = buffer.first_chunk::<PREFIX>() else { return Ok(None) };
    ensure!(flag == 0, "a compressed message, which wasn't asked for");
    let len = u32::from_be_bytes([a, b, c, d]) as usize;
    ensure!(len <= MAX_MESSAGE, "a message of {len} bytes");
    if buffer.len() < PREFIX + len {
        return Ok(None);
    }
    buffer.advance(PREFIX);
    Ok(Some(buffer.split_to(len).freeze()))
}

#[cfg(test)]
mod tests {
    use super::super::messages::{Id, Ids};
    use super::*;

    #[test]
    fn messages_survive_any_split_and_oversized_ones_are_refused() {
        let wire = [frame(&Id { id: 300 }), frame(&Id { id: 0 }), frame(&Ids { ids: vec![1, 2] })].concat();
        let mut buffer = BytesMut::new();
        let mut seen = Vec::new();
        for byte in wire {
            buffer.extend_from_slice(&[byte]);
            while let Some(message) = take(&mut buffer).unwrap() {
                seen.push(message.to_vec());
            }
        }
        assert_eq!(seen, [vec![0x08, 0xac, 0x02], vec![], vec![0x0a, 2, 1, 2]]);
        assert!(take(&mut BytesMut::from(&[1, 0, 0, 0, 0][..])).is_err());
        assert!(take(&mut BytesMut::from(&[0, 0xff, 0, 0, 0][..])).is_err());
    }

    #[test]
    fn an_error_status_is_an_error() {
        let mut headers = http::HeaderMap::new();
        assert!(status(&headers).is_ok());
        headers.insert("grpc-status", "0".parse().unwrap());
        assert!(status(&headers).is_ok());
        headers.insert("grpc-status", "12".parse().unwrap());
        headers.insert("grpc-message", "unimplemented".parse().unwrap());
        assert_eq!(status(&headers).unwrap_err().to_string(), "gRPC status 12: unimplemented");
    }
}
