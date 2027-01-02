//! A request body whose length is known before its first byte.
//!
//! An encoder makes a [`Body`]; the client sends it as a `BodyStream` (feature `client`), which
//! reads attachment files as it goes. [`escaped_len`] measures a text file once, for
//! [`TextFile::escaped_len`](crate::TextFile::escaped_len) to declare later.

use base64::{Engine, engine::general_purpose::STANDARD};
use bytes::Bytes;

use crate::{Error, ErrorKind, Source};

pub(crate) mod escape;

#[cfg(feature = "client")]
mod stream;

pub use escape::escaped_len;
#[cfg(feature = "client")]
pub use stream::BodyStream;

/// How an attachment is written into the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    /// Base64, for the data URL of an image.
    Base64,
    /// Escaped for the inside of a JSON string, for a text file.
    JsonString,
}

/// Where an attachment is in the request, which every error about it names
/// ([`Error::part`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct At {
    /// The index of its message in `request.messages`.
    pub(crate) message: usize,
    /// The index of the part in that message's `parts`.
    pub(crate) part: usize,
}

impl At {
    /// `error`, naming this attachment.
    pub(crate) fn mark(self, error: Error) -> Error {
        error.with_part(self.message, self.part)
    }
}

/// A piece of the body: bytes that are JSON already, or an attachment encoded as it is sent.
/// The recorded size and length are checked only when a file is read, with `client`.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub(crate) enum Segment {
    Bytes(Bytes),
    Data {
        source: Source,
        /// The attachment's size when the body was built.
        size: u64,
        /// What it encodes to.
        encoded: u64,
        encoding: Encoding,
        at: At,
        /// Whether `encoded` is the length the caller declared, not one svir measured: a file
        /// that does not encode to it may be as it was, and the length wrong.
        declared: bool,
    },
}

/// A request body: a sequence of bytes whose exact length is known before the first one is sent.
///
/// Attachments are encoded while the body is read, a block at a time, so an image is never held
/// both as bytes and as base64. Cloning is cheap, and a clone produces the same bytes: a request
/// can be sent again.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "client"), allow(dead_code))]
pub struct Body {
    segments: Vec<Segment>,
    length: u64,
    block: usize,
}

impl Body {
    pub(crate) fn new(segments: Vec<Segment>, length: u64, block: usize) -> Self {
        Self {
            segments,
            length,
            block,
        }
    }

    /// Returns the exact length in bytes, for `Content-Length`: what the body yields, whole or
    /// as a stream.
    pub fn len(&self) -> u64 {
        self.length
    }

    /// Returns whether the body has no bytes. A request body always has some.
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// Returns the whole body in memory, for an HTTP client that sends a body whole.
    ///
    /// # Errors
    ///
    /// Fails with [`ErrorKind::Attachment`] for an attachment held as a file path: such a body
    /// is read with `into_stream` (feature `client`).
    ///
    /// ```
    /// use svir::openai::chat::Encoder;
    /// use svir::{Image, Message, Request};
    ///
    /// let request = Request::new("m")
    ///     .message(Message::user("What is this?").with(Image::bytes(&b"GIF89a"[..], "image/gif")));
    /// let body = Encoder::new().encode(&request)?;
    ///
    /// let length = body.len();
    /// assert_eq!(body.into_bytes()?.len() as u64, length);
    /// # Ok::<(), svir::Error>(())
    /// ```
    pub fn into_bytes(self) -> Result<Bytes, Error> {
        // Room for what is in memory already. A path is refused below, and its file may be larger
        // than any memory there is.
        let length = self.segments.iter().map(|segment| match segment {
            Segment::Bytes(bytes) => bytes.len() as u64,
            Segment::Data {
                source: Source::Bytes(_),
                encoded,
                ..
            } => *encoded,
            Segment::Data { .. } => 0,
        });
        let mut out = Vec::with_capacity(usize::try_from(length.sum::<u64>()).unwrap_or(0));

        for segment in self.segments {
            match segment {
                Segment::Bytes(bytes) => out.extend_from_slice(&bytes),
                Segment::Data {
                    source: Source::Bytes(data),
                    encoding,
                    ..
                } => encode(&data, encoding, &mut out),
                Segment::Data { at, .. } => {
                    return Err(at.mark(attachment(
                        "a file path is read only while the body streams",
                    )));
                }
            }
        }

        Ok(Bytes::from(out))
    }

    /// Returns the body as a stream of blocks (feature `client`). Files are opened and read only
    /// as the stream is polled. A file that cannot be read, or is no longer what it was when the
    /// body was built, ends the stream with [`ErrorKind::Attachment`] rather than sending bytes
    /// that disagree with [`len`](Self::len).
    #[cfg(feature = "client")]
    pub fn into_stream(self) -> BodyStream {
        BodyStream::new(self.segments, self.block)
    }
}

fn encode(block: &[u8], encoding: Encoding, out: &mut Vec<u8>) {
    match encoding {
        Encoding::Base64 => out.extend_from_slice(STANDARD.encode(block).as_bytes()),
        Encoding::JsonString => escape::escape_into(block, out),
    }
}

pub(crate) fn attachment(detail: &'static str) -> Error {
    Error::new(ErrorKind::Attachment).with_detail(detail)
}

pub(crate) fn not_utf8() -> Error {
    attachment("a text file is not UTF-8")
}

/// A text file whose escaped length, as the caller declared it, is not the one it has.
pub(crate) fn not_declared() -> Error {
    attachment("a text file is not the escaped length it declares")
}

#[cfg(feature = "client")]
pub(crate) fn unreadable(source: std::io::Error) -> Error {
    attachment("the file could not be read").with_source(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_with_a_path_is_refused_before_memory_is_taken_for_it() {
        let size = 1 << 63;
        let body = Body::new(
            vec![Segment::Data {
                source: Source::Path("huge.png".into()),
                size,
                encoded: size,
                encoding: Encoding::Base64,
                at: At {
                    message: 0,
                    part: 1,
                },
                declared: false,
            }],
            size,
            1024,
        );

        let error = body.into_bytes().unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Attachment);
        assert_eq!(error.part(), Some((0, 1)));
    }
}
