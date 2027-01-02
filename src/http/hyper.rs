//! The built-in backend: hyper, a pooled client, and nothing svir does not need.
//!
//! hyper follows no redirects and knows no proxies, which is what svir wants by default.

use std::{
    error::Error as StdError,
    fmt, io,
    pin::{Pin, pin},
    task::{Context, Poll},
    time::Duration,
};

use bytes::Bytes;
use futures_core::Stream;
use hyper::{
    Request, Uri,
    body::{Body, Frame, Incoming, SizeHint},
    header::{HeaderName, HeaderValue},
};
use hyper_util::{
    client::legacy::{
        Client,
        connect::{HttpConnector, capture_connection},
    },
    rt::TokioExecutor,
};

use super::{Backend, HttpRequest, HttpResponse, Method};
use crate::{Error, ErrorKind, body::BodyStream};

#[cfg(any(feature = "tls-ring", feature = "tls-aws-lc"))]
type Connector = hyper_rustls::HttpsConnector<HttpConnector>;
#[cfg(not(any(feature = "tls-ring", feature = "tls-aws-lc")))]
type Connector = HttpConnector;

/// The crypto provider, always given explicitly: rustls has no default one in a build that has
/// both ring and aws-lc-rs, and svir does not rely on one either way.
#[cfg(feature = "tls-aws-lc")]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::aws_lc_rs::default_provider()
}

#[cfg(all(feature = "tls-ring", not(feature = "tls-aws-lc")))]
// Deprecated for its lack of post-quantum key exchange, not for a replacement: rustls has no
// other way to its ring provider, the one that needs no C toolchain (D34).
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// The built-in HTTP backend: a pooled hyper client, with rustls when the `tls-ring` or
/// `tls-aws-lc` feature is on.
///
/// It is what a client uses unless the builder is given another backend.
pub struct Hyper {
    client: Client<Connector, SizedBody>,
    connect_timeout: Duration,
}

impl Hyper {
    pub(crate) fn new(connect_timeout: Duration) -> Result<Self, Error> {
        let mut http = HttpConnector::new();
        // Shared between the addresses of the host, so that a dead one leaves time for the rest.
        http.set_connect_timeout(Some(connect_timeout));
        http.set_nodelay(true);
        http.enforce_http(false);

        #[cfg(any(feature = "tls-ring", feature = "tls-aws-lc"))]
        let connector = hyper_rustls::HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(provider())
            .map_err(|source| {
                Error::new(ErrorKind::Config)
                    .with_detail("TLS could not be set up")
                    .with_source(source)
            })?
            .https_or_http()
            .enable_all_versions()
            .wrap_connector(http);
        #[cfg(not(any(feature = "tls-ring", feature = "tls-aws-lc")))]
        let connector = http;

        Ok(Self {
            client: Client::builder(TokioExecutor::new()).build(connector),
            connect_timeout,
        })
    }
}

impl fmt::Debug for Hyper {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hyper").finish_non_exhaustive()
    }
}

impl Backend for Hyper {
    type Body = HyperBody;

    async fn send(&self, request: HttpRequest) -> Result<HttpResponse<HyperBody>, Error> {
        let invalid = |what: &'static str| Error::new(ErrorKind::Config).with_detail(what);
        let uri: Uri = request
            .url
            .parse()
            .map_err(|_| invalid("the URL is not valid"))?;
        let mut builder = Request::builder().uri(uri).method(match request.method {
            Method::Get => hyper::Method::GET,
            Method::Post => hyper::Method::POST,
        });
        for (name, value) in &request.headers {
            let header = HeaderName::from_bytes(name.as_bytes())
                .ok()
                .zip(HeaderValue::from_str(value).ok());
            let Some((name, mut value)) = header else {
                return Err(invalid("a header is not valid"));
            };
            value.set_sensitive(!super::is_plain(name.as_str()));
            builder = builder.header(name, value);
        }
        let body = match request.body {
            Some(body) => SizedBody {
                stream: Some(body.stream),
                remaining: body.length,
            },
            None => SizedBody {
                stream: None,
                remaining: 0,
            },
        };
        let mut request = builder
            .body(body)
            .map_err(|_| invalid("the request is not valid"))?;

        // hyper says here when it has a connection to send the request on. Until then it looks up
        // the host, connects, and shakes hands, and nothing of the request has left.
        let connection = capture_connection(&mut request);
        let mut answer = pin!(self.client.request(request));

        let response = match tokio::time::timeout(self.connect_timeout, answer.as_mut()).await {
            Ok(response) => response,
            // Connected in time. How long the answer takes is for the idle timeout.
            Err(_) if connection.connection_metadata().is_some() => answer.await,
            Err(_) => return Err(connect_timed_out().with_unsent()),
        }
        .map_err(|error| failed(&error))?;

        let (parts, incoming) = response.into_parts();
        let headers = parts
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();

        let body = HyperBody {
            incoming: Some(incoming),
        };
        Ok(HttpResponse::new(parts.status.as_u16(), headers, body))
    }
}

/// The body of a response from [`Hyper`]: its data frames, as they arrive.
pub struct HyperBody {
    incoming: Option<Incoming>,
}

impl Stream for HyperBody {
    type Item = Result<Bytes, Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            let Some(incoming) = self.incoming.as_mut() else {
                return Poll::Ready(None);
            };
            match Pin::new(incoming).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(frame))) => {
                    // Trailers carry nothing svir reads.
                    if let Ok(data) = frame.into_data() {
                        return Poll::Ready(Some(Ok(data)));
                    }
                }
                Poll::Ready(Some(Err(error))) => {
                    self.incoming = None;
                    return Poll::Ready(Some(Err(failed(&error))));
                }
                Poll::Ready(None) => {
                    self.incoming = None;
                    return Poll::Ready(None);
                }
            }
        }
    }
}

impl fmt::Debug for HyperBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HyperBody").finish_non_exhaustive()
    }
}

/// A request body with a length hyper can put in `Content-Length`.
struct SizedBody {
    stream: Option<BodyStream>,
    remaining: u64,
}

impl Body for SizedBody {
    type Data = Bytes;
    type Error = Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Error>>> {
        let Some(stream) = self.stream.as_mut() else {
            return Poll::Ready(None);
        };
        match Pin::new(stream).poll_next(cx) {
            Poll::Ready(Some(Ok(bytes))) => {
                self.remaining = self.remaining.saturating_sub(bytes.len() as u64);
                Poll::Ready(Some(Ok(Frame::data(bytes))))
            }
            Poll::Ready(Some(Err(error))) => {
                self.stream = None;
                Poll::Ready(Some(Err(error)))
            }
            Poll::Ready(None) => {
                self.stream = None;
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.stream.is_none()
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.remaining)
    }
}

fn connect_timed_out() -> Error {
    Error::new(ErrorKind::Timeout).with_detail("connecting to the model server timed out")
}

/// Maps a hyper failure. A failure of the request body itself, such as an attachment that
/// changed, keeps its own kind, detail, and part; a timed-out connect is a timeout; the rest is
/// transport, described by those of its causes whose words are not the server's: they name no URL
/// and no header, and repeat nothing it sent (D19). A failure to connect is marked as never
/// having reached the server.
fn failed(error: &(dyn StdError + 'static)) -> Error {
    let unsent = error
        .downcast_ref::<hyper_util::client::legacy::Error>()
        .is_some_and(hyper_util::client::legacy::Error::is_connect);

    let mut timed_out = false;
    // Below a hyper error the connection is open, and a cause may quote the other side.
    let mut connected = false;
    let mut causes = String::new();
    let mut cause: Option<&(dyn StdError + 'static)> = Some(error);
    while let Some(current) = cause {
        if let Some(own) = current.downcast_ref::<Error>() {
            let mut copy = Error::new(own.kind());
            if let Some(detail) = own.detail() {
                copy = copy.with_detail(detail.to_owned());
            }
            if let Some((message, part)) = own.part() {
                copy = copy.with_part(message, part);
            }

            return copy;
        }

        if let Some(io) = current.downcast_ref::<io::Error>() {
            timed_out |= io.kind() == io::ErrorKind::TimedOut;
        }

        connected |= current.is::<hyper::Error>();
        let message = described(current, connected).unwrap_or_default();

        // Some errors print their cause themselves; it is not said twice.
        if !causes.ends_with(&message) {
            if !causes.is_empty() {
                causes.push_str(": ");
            }
            causes.push_str(&message);
        }
        cause = current.source();
    }

    let mapped = if timed_out {
        connect_timed_out()
    } else {
        Error::new(ErrorKind::Transport).with_detail(causes)
    };
    if unsent { mapped.with_unsent() } else { mapped }
}

/// What one cause of a failure says, or `None` when its words may be the server's: HTTP/2 lets a
/// server close a connection with a text of its own, which the HTTP/2 error prints.
fn described(cause: &(dyn StdError + 'static), connected: bool) -> Option<String> {
    if let Some(io) = cause.downcast_ref::<io::Error>() {
        let inner = io.get_ref().map(|inner| inner as &(dyn StdError + 'static));

        return Some(match inner.and_then(tls_failure) {
            Some(tls) => tls,
            // One that wraps another error prints it.
            None if connected && inner.is_some() => io.kind().to_string(),
            None => io.to_string(),
        });
    }
    if let Some(tls) = tls_failure(cause) {
        return Some(tls);
    }

    (!connected || cause.is::<hyper::Error>()).then(|| cause.to_string())
}

/// What a TLS failure says, without the names in the server's certificate or the host's.
#[cfg(any(feature = "tls-ring", feature = "tls-aws-lc"))]
fn tls_failure(cause: &(dyn StdError + 'static)) -> Option<String> {
    use rustls::{CertificateError, Error as Tls};

    let refused = |why: &str| format!("the server's certificate is not accepted: {why}");

    Some(match cause.downcast_ref::<Tls>()? {
        Tls::InvalidCertificate(certificate) => refused(match certificate {
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
                "it is for another name"
            }
            CertificateError::UnknownIssuer => "its issuer is not known",
            CertificateError::Expired | CertificateError::ExpiredContext { .. } => "it has expired",
            CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => {
                "it is not valid yet"
            }
            CertificateError::Revoked => "it is revoked",
            _ => "it is not valid",
        }),
        other => other.to_string(),
    })
}

#[cfg(not(any(feature = "tls-ring", feature = "tls-aws-lc")))]
fn tls_failure(_: &(dyn StdError + 'static)) -> Option<String> {
    None
}

#[cfg(all(test, any(feature = "tls-ring", feature = "tls-aws-lc")))]
mod tests {
    use rustls::{CertificateError, pki_types::ServerName};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    /// Every cause of `error`, as it prints itself.
    fn causes(error: &(dyn StdError + 'static)) -> String {
        let mut causes = error.to_string();
        let mut cause = error.source();
        while let Some(current) = cause {
            causes.push_str(&format!(": {current}"));
            cause = current.source();
        }

        causes
    }

    #[tokio::test]
    async fn the_text_a_server_closes_http2_with_is_not_shown() {
        const TEXT: &[u8] = b"words of the server";

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut frames = vec![0, 0, 0, 4, 0, 0, 0, 0, 0];
            // GOAWAY: no stream was processed, "enhance your calm", and a text.
            frames.extend([0, 0, 8 + TEXT.len() as u8, 7, 0, 0, 0, 0, 0]);
            frames.extend([0, 0, 0, 0, 0, 0, 0, 11]);
            frames.extend(TEXT);
            socket.write_all(&frames).await.unwrap();

            let mut rest = Vec::new();
            let _ = socket.read_to_end(&mut rest).await;
        });

        let client = Client::builder(TokioExecutor::new())
            .http2_only(true)
            .build(HttpConnector::new());
        let request = Request::get(format!("http://{address}/"))
            .body(SizedBody {
                stream: None,
                remaining: 0,
            })
            .unwrap();
        let error = client.request(request).await.unwrap_err();
        assert!(causes(&error).contains("words of the server"));

        let error = failed(&error);
        assert_eq!(error.kind(), ErrorKind::Transport);
        assert!(error.to_string().contains("http2 error"), "{error}");
        assert!(!format!("{error} {error:?}").contains("words"), "{error:?}");
    }

    #[tokio::test]
    async fn a_handshake_the_server_never_answers_is_a_connect_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _open = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });

        let client = crate::Client::openai(format!("https://{address}"))
            .connect_timeout(Duration::from_millis(50))
            .build()
            .unwrap();
        let request = crate::Request::new("m").user("hi");
        let error = tokio::time::timeout(Duration::from_secs(10), client.complete(&request))
            .await
            .expect("the connect timeout ends the call")
            .unwrap_err();

        assert_eq!(error.kind(), ErrorKind::Timeout);
        assert!(error.is_unsent(), "no request reached the server");
    }

    #[tokio::test]
    async fn a_slow_answer_is_not_a_slow_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let limit = Duration::from_millis(250);
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::time::sleep(2 * limit).await;
            socket
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();

            // A socket closed with the request unread resets the connection, and Windows then drops
            // the answer that arrived before.
            let mut rest = Vec::new();
            let _ = socket.read_to_end(&mut rest).await;
        });

        let request = HttpRequest {
            method: Method::Get,
            url: format!("http://{address}/"),
            headers: Vec::new(),
            body: None,
        };
        let response = Hyper::new(limit).unwrap().send(request).await.unwrap();
        assert_eq!(response.status, 204);
    }

    #[test]
    fn a_refused_certificate_is_told_without_its_names() {
        let refused = rustls::Error::InvalidCertificate(CertificateError::NotValidForNameContext {
            expected: ServerName::try_from("models.internal").unwrap(),
            presented: vec!["DnsName(\"elsewhere.example\")".to_owned()],
        });
        let error = failed(&io::Error::other(refused));

        assert_eq!(
            error.detail(),
            Some("the server's certificate is not accepted: it is for another name")
        );
    }

    #[test]
    fn a_failure_of_the_system_is_told_as_it_is() {
        let refused = io::Error::from(io::ErrorKind::ConnectionRefused);
        assert_eq!(failed(&refused).detail(), Some("connection refused"));

        let late = io::Error::from(io::ErrorKind::TimedOut);
        assert_eq!(failed(&late).kind(), ErrorKind::Timeout);
    }
}
