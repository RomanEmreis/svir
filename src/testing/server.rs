//! The script played over a socket: an HTTP server on loopback.

use std::{
    collections::VecDeque,
    fmt, io,
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use hyper::header::{CONTENT_LENGTH, TRANSFER_ENCODING};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

use super::{
    Received, Shared, lock,
    reply::{Action, Piece, Reply, Response},
    scripted::BEYOND,
};

/// How much of the request is read at a time.
const READ_BLOCK: usize = 4096;

/// The end of the head of an HTTP message.
const HEAD_END: &[u8] = b"\r\n\r\n";

/// The end of a line, and of a chunk's size or data.
const LINE_END: &[u8] = b"\r\n";

/// The replies left, shared by the connections.
type Replies = Arc<Mutex<VecDeque<Reply>>>;

/// The tasks of the server, stopped when it is dropped.
type Tasks = Arc<Mutex<Vec<JoinHandle<()>>>>;

/// An HTTP server on loopback that answers each request with the next [`Reply`] of its script.
///
/// Each request gets its own connection: the server answers with `connection: close` and no
/// `Content-Length`, and ends the body by closing the connection. A request beyond the script
/// gets a response with status 500. The server records the requests it receives, and stops when
/// it is dropped. It needs a tokio runtime, and serves plain HTTP: a client reaches it on
/// loopback without [`allow_http`](crate::ClientBuilder::allow_http).
///
/// ```
/// use std::time::Duration;
/// use svir::prelude::*;
/// use svir::testing::{Answer, MockServer, Reply};
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// // The answer begins, then the server goes quiet.
/// let server = MockServer::start([Reply::openai(&Answer::new().text("Hel").truncated()).stall()])
///     .await?;
/// let client = Client::openai(server.url())
///     .idle_timeout(Duration::from_millis(100))
///     .build()?;
///
/// let error = client.complete(Request::new("m").user("Hi")).await.unwrap_err();
/// assert_eq!(error.kind(), ErrorKind::Timeout);
/// assert!(server.closed_within(Duration::from_secs(1)).await);
/// # Ok(())
/// # }
/// ```
pub struct MockServer {
    url: String,
    replies: Replies,
    shared: Shared,
    tasks: Tasks,
}

impl MockServer {
    /// Starts a server on a free port of `127.0.0.1` that plays `replies`, one per request, in
    /// order.
    ///
    /// # Errors
    ///
    /// Fails when no port can be bound on loopback.
    pub async fn start(replies: impl IntoIterator<Item = Reply>) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        let url = format!("http://{}", listener.local_addr()?);
        let replies: Replies = Arc::new(Mutex::new(replies.into_iter().collect()));
        let shared = Shared::default();
        let tasks = Tasks::default();

        let accept = tokio::spawn(accept(
            listener,
            replies.clone(),
            shared.clone(),
            tasks.clone(),
        ));
        lock(&tasks).push(accept);

        Ok(Self {
            url,
            replies,
            shared,
            tasks,
        })
    }

    /// Adds `reply` at the end of the script: for a reply that names the server's own URL, or a
    /// test that decides the next reply as it goes.
    pub fn push(&self, reply: Reply) {
        lock(&self.replies).push_back(reply);
    }

    /// Returns the server's origin, such as `http://127.0.0.1:52811`: the base URL for a client.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns how many replies of the script are still to be played.
    pub fn remaining(&self) -> usize {
        lock(&self.replies).len()
    }

    /// Returns the requests received so far, in order. A refused connection was never read.
    pub fn requests(&self) -> Vec<Received> {
        self.shared.requests()
    }

    /// Returns how many responses the client closed before they were over: a stalled response,
    /// or one that never got its headers, always is.
    pub fn closed(&self) -> usize {
        self.shared.closed()
    }

    /// Waits up to `limit` for the client to close a response before it was over, and says
    /// whether it did.
    pub async fn closed_within(&self, limit: Duration) -> bool {
        self.shared.closed_within(limit).await
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        for task in lock(&self.tasks).drain(..) {
            task.abort();
        }
    }
}

impl fmt::Debug for MockServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MockServer")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

async fn accept(listener: TcpListener, replies: Replies, shared: Shared, tasks: Tasks) {
    while let Ok((socket, _)) = listener.accept().await {
        let connection = tokio::spawn(serve(socket, replies.clone(), shared.clone()));
        lock(&tasks).push(connection);
    }
}

/// Answers the one request of a connection.
async fn serve(mut socket: TcpStream, replies: Replies, shared: Shared) {
    // The reply is taken as the connection comes, so that a refusal needs no request.
    let reply = lock(&replies).pop_front();

    if matches!(
        &reply,
        Some(Reply {
            action: Action::Refuse
        })
    ) {
        return;
    }

    let Some(request) = read_request(&mut socket).await else {
        return;
    };
    shared.received(request);

    let response = match reply.map(|reply| reply.action) {
        Some(Action::Respond(response)) => response,
        Some(Action::Hang) => return wait_for_close(&mut socket, &shared).await,
        Some(Action::Refuse) => return,
        None => Response {
            status: BEYOND,
            headers: Vec::new(),
            pieces: Vec::new(),
            stall: false,
        },
    };

    if respond(&mut socket, &response).await.is_err() {
        shared.close();
        return;
    }

    if response.stall {
        return wait_for_close(&mut socket, &shared).await;
    }

    let _ = socket.shutdown().await;
}

/// Sends a response: its head, then its body piece by piece.
async fn respond(socket: &mut TcpStream, response: &Response) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {} Scripted\r\n", response.status);
    for (name, value) in &response.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("connection: close\r\n\r\n");
    socket.write_all(head.as_bytes()).await?;
    socket.flush().await?;

    for piece in &response.pieces {
        match piece {
            Piece::Bytes(bytes) => {
                socket.write_all(bytes).await?;
                socket.flush().await?;
            }
            // The client may let go during the wait: watch for it, not only for the next write.
            Piece::Wait(duration) => {
                if tokio::time::timeout(*duration, closed(socket))
                    .await
                    .is_ok()
                {
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
            }
        }
    }

    Ok(())
}

/// Keeps the connection open, sending nothing, until the client closes it.
async fn wait_for_close(socket: &mut TcpStream, shared: &Shared) {
    closed(socket).await;

    shared.close();
}

/// Resolves when the client closes the connection. Anything it sends is read past.
async fn closed(socket: &mut TcpStream) {
    let mut block = [0; READ_BLOCK];
    loop {
        match socket.read(&mut block).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// Reads one request: its head, and its body by `Content-Length` or chunked.
async fn read_request(socket: &mut TcpStream) -> Option<Received> {
    let mut buffer = Vec::new();
    let mut block = [0; READ_BLOCK];
    let head_end = loop {
        if let Some(at) = find(&buffer, HEAD_END) {
            break at + HEAD_END.len();
        }
        let read = socket.read(&mut block).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&block[..read]);
    };

    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();

    let value = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let length = value(CONTENT_LENGTH.as_str()).and_then(|length| length.parse::<usize>().ok());
    let chunked =
        value(TRANSFER_ENCODING.as_str()).is_some_and(|coding| coding.contains("chunked"));

    let mut body = buffer.split_off(head_end);
    if let Some(length) = length {
        while body.len() < length {
            let read = socket.read(&mut block).await.ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&block[..read]);
        }
    } else if chunked {
        // The end is the last chunk at a chunk boundary: its bytes may also occur inside a chunk.
        body = loop {
            let (data, complete) = dechunk(&body);
            if complete {
                break data;
            }
            let read = socket.read(&mut block).await.ok()?;
            if read == 0 {
                break data;
            }
            body.extend_from_slice(&block[..read]);
        };
    }

    Some(Received {
        method,
        path,
        headers,
        body: body.into(),
    })
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// The data of a chunked body as far as it has arrived, and whether the body is complete: its
/// last chunk and trailers have arrived, or it is malformed, and what follows is not read.
fn dechunk(mut rest: &[u8]) -> (Vec<u8>, bool) {
    let mut data = Vec::new();
    loop {
        let Some(at) = find(rest, LINE_END) else {
            return (data, false);
        };

        // A chunk extension follows the size after `;`.
        let line = &rest[..at];
        let digits = line.split(|&byte| byte == b';').next().unwrap_or_default();
        let Some(size) = std::str::from_utf8(digits)
            .ok()
            .and_then(|digits| usize::from_str_radix(digits.trim(), 16).ok())
        else {
            return (data, true);
        };
        let start = at + LINE_END.len();

        if size == 0 {
            // Trailers, if any, end with an empty line.
            let trailers = &rest[start..];
            let complete = trailers.starts_with(LINE_END) || find(trailers, HEAD_END).is_some();
            return (data, complete);
        }

        let Some(end) = start.checked_add(size) else {
            return (data, true);
        };
        let (Some(chunk), Some(after)) = (rest.get(start..end), rest.get(end..)) else {
            return (data, false);
        };
        if after.len() < LINE_END.len() {
            return (data, false);
        }
        if !after.starts_with(LINE_END) {
            return (data, true);
        }

        data.extend_from_slice(chunk);
        rest = &after[LINE_END.len()..];
    }
}

#[cfg(test)]
mod tests {
    use super::dechunk;

    #[test]
    fn a_chunked_body_is_its_chunks_joined() {
        assert_eq!(
            dechunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"),
            (b"abcde".to_vec(), true)
        );
        assert_eq!(
            dechunk(b"3;ext=1\r\nabc\r\n0\r\nx-sum: 1\r\n\r\n"),
            (b"abc".to_vec(), true)
        );
    }

    #[test]
    fn a_chunked_body_is_complete_only_at_its_last_chunk() {
        // A chunk of 16 bytes that begin with a line end holds what looks like the last chunk.
        assert_eq!(dechunk(b"10\r\n\r\n"), (Vec::new(), false));
        assert_eq!(dechunk(b"3\r\nabc\r\n0\r\n"), (b"abc".to_vec(), false));
        assert_eq!(dechunk(b"3\r\nabc"), (Vec::new(), false));
        assert_eq!(dechunk(b"3\r\nabc\r"), (Vec::new(), false));
        assert_eq!(dechunk(b"3\r\nab"), (Vec::new(), false));
    }

    #[test]
    fn a_malformed_chunked_body_ends_where_it_breaks() {
        assert_eq!(dechunk(b"2\r\nab\r\nzz\r\n"), (b"ab".to_vec(), true));
        assert_eq!(dechunk(b"2\r\nabXY"), (Vec::new(), true));
    }
}
