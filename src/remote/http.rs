//! The smallest HTTP server that can carry the phone page. One request per
//! connection, fixed limits, and anything unusual is refused, not interpreted.
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::BTreeMap,
    io::{ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    sync::Mutex,
    time::{Duration, Instant},
};

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 16 * 1024;
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub post: bool,
    pub path: String,
    pub host: String,
    pub origin: Option<String>,
    pub bearer: Option<String>,
    /// Set by Tailscale Serve for requests from inside the private network.
    /// It removes a copy sent by the client.
    pub login: Option<String>,
    /// The tags of the copies that the browser has already.
    pub cached: Option<String>,
    /// Some proxy passed this request on, so it did not start on this computer.
    pub forwarded: bool,
    pub body: Vec<u8>,
}

pub struct Reply {
    pub status: u16,
    pub kind: &'static str,
    pub body: Cow<'static, [u8]>,
}

/// Search only positions that could not have been checked before.
pub fn head_end(raw: &[u8], checked: &mut usize) -> Option<usize> {
    let found = raw[*checked..]
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|at| *checked + at);
    *checked = found.map_or(raw.len().saturating_sub(3), |at| at + 1);
    found
}

/// Returns the status to refuse with, or None when nothing usable arrived.
pub fn read(stream: &mut TcpStream) -> Result<Request, Option<u16>> {
    let end = Instant::now() + PATIENCE;
    let mut raw = Vec::new();
    let mut chunk = [0; 4096];
    let mut more = |raw: &mut Vec<u8>| -> Result<(), Option<u16>> {
        // The deadline covers the whole request, so a client cannot hold a
        // connection by sending one byte at a time.
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Some(408));
        }
        stream.set_read_timeout(Some(left)).map_err(|_| None)?;
        match stream.read(&mut chunk) {
            // The read waits for all the time left, so this is the deadline.
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Err(Some(408))
            }
            Ok(0) | Err(_) => Err(None),
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                Ok(())
            }
        }
    };
    let mut checked = 0;
    let head = loop {
        if let Some(at) = head_end(&raw, &mut checked) {
            if at > MAX_HEAD {
                return Err(Some(431));
            }
            break at;
        }
        if raw.len() > MAX_HEAD + 3 {
            return Err(Some(431));
        }
        more(&mut raw)?;
    };
    let (mut request, length) = parse(&raw[..head]).map_err(Some)?;
    let start = head + 4;
    while raw.len() < start + length {
        more(&mut raw)?;
    }
    if raw.len() > start + length {
        return Err(Some(400));
    }
    request.body = body(raw, start);
    Ok(request)
}

/// Keep the allocation that received the request for its body.
pub fn body(mut raw: Vec<u8>, start: usize) -> Vec<u8> {
    if start == raw.len() {
        return Vec::new();
    }
    raw.drain(..start);
    raw
}

fn parse(head: &[u8]) -> Result<(Request, usize), u16> {
    let head = std::str::from_utf8(head).map_err(|_| 400u16)?;
    let mut lines = head.split("\r\n");
    let mut words = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1"), None) =
        (words.next(), words.next(), words.next(), words.next())
    else {
        return Err(400);
    };
    if target.chars().any(char::is_control) {
        return Err(400);
    }
    let mut request = Request {
        post: match method {
            "GET" => false,
            "POST" => true,
            _ => return Err(405),
        },
        // Nothing here takes a query. A home-screen launch may add one.
        path: target.split('?').next().unwrap_or("").into(),
        ..Default::default()
    };
    if !request.path.starts_with('/') || request.path.len() > 160 {
        return Err(400);
    }
    let (mut host, mut length, mut content_type) = (None, None, None);
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        // A space before the colon and a folded line are both smuggling tools.
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(400);
        }
        let value = value.trim_matches([' ', '\t']);
        // A bare line feed can hide a header, and an escape can reach a terminal.
        if value.chars().any(|c| c.is_control() && c != '\t') {
            return Err(400);
        }
        let once = |slot: &mut Option<String>| {
            slot.replace(value.to_owned())
                .map_or(Ok(()), |_| Err(400u16))
        };
        match name.to_ascii_lowercase().as_str() {
            "host" => once(&mut host)?,
            "origin" => once(&mut request.origin)?,
            "content-length" => once(&mut length)?,
            "if-none-match" => once(&mut request.cached)?,
            "tailscale-user-login" => once(&mut request.login)?,
            "authorization" => {
                let token = value.strip_prefix("Bearer ").ok_or(400u16)?;
                if request.bearer.replace(token.into()).is_some() {
                    return Err(400);
                }
            }
            "content-type" => once(&mut content_type)?,
            "transfer-encoding" | "upgrade" | "expect" => return Err(400),
            "forwarded" | "via" | "x-real-ip" | "true-client-ip" | "cf-connecting-ip" => {
                request.forwarded = true;
            }
            name if name.starts_with("x-forwarded-") => request.forwarded = true,
            _ => {}
        }
    }
    request.host = host.ok_or(400u16)?.to_ascii_lowercase();
    let length = match length {
        Some(n) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            n.parse().map_err(|_| 413u16)?
        }
        Some(_) => return Err(400),
        None => 0,
    };
    if length > MAX_BODY {
        return Err(413);
    }
    let json = content_type.is_some_and(|v| {
        v.split(';')
            .next()
            .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
    });
    // A form on another website cannot send this type without asking first.
    if request.post != json || (!request.post && length > 0) {
        return Err(400);
    }
    Ok((request, length))
}

/// Names exactly this content, so a browser can ask whether its copy is current.
/// A file of the page cannot change while this runs, so each is hashed once.
pub fn tag(file: &'static [u8]) -> &'static str {
    static TAGS: Mutex<BTreeMap<(usize, usize), &str>> = Mutex::new(BTreeMap::new());
    let mut tags = TAGS.lock().expect("page tags");
    tags.entry((file.as_ptr() as usize, file.len()))
        .or_insert_with(|| format!("\"{:x}\"", Sha256::digest(file)).leak())
}

pub fn write(stream: &mut TcpStream, reply: &Reply) {
    let reason = match reply.status {
        200 => "OK",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Refused",
    };
    // The page's own files may stay on the phone. What a factory says never does.
    let cache = match &reply.body {
        Cow::Borrowed(file) => {
            // A picture does nothing, so an old one does no harm for a day.
            let keep = if reply.kind.starts_with("image/") {
                "private, max-age=86400"
            } else {
                "no-cache"
            };
            format!("{keep}\r\netag: {}", tag(file))
        }
        Cow::Owned(_) => "no-store".to_owned(),
    };
    let head = format!(
        "HTTP/1.1 {} {reason}\r\ncontent-type: {}\r\ncontent-length: {}\r\nconnection: close\r\n\
         cache-control: {cache}\r\nx-content-type-options: nosniff\r\nx-frame-options: DENY\r\n\
         referrer-policy: no-referrer\r\ncross-origin-resource-policy: same-origin\r\n\
         content-security-policy: default-src 'none'; script-src 'self'; style-src 'self'; \
         img-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; \
         form-action 'none'; frame-ancestors 'none'\r\n\r\n",
        reply.status,
        reply.kind,
        reply.body.len()
    );
    let body: &[u8] = if reply.status == 304 {
        b""
    } else {
        &reply.body
    };
    let _ = stream.set_write_timeout(Some(PATIENCE));
    // The phone may have gone away. There is nobody to tell.
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body));
}

/// Answer a request that was not read to its end. Closing with bytes unread
/// resets the connection, and the phone can lose the reply.
pub fn refuse(stream: &mut TcpStream, reply: &Reply) {
    write(stream, reply);
    let _ = stream.shutdown(Shutdown::Write);
    let end = Instant::now() + PATIENCE;
    let mut chunk = [0; 4096];
    loop {
        // With no time left, setting the timeout fails and this ends.
        let left = end.saturating_duration_since(Instant::now());
        if stream.set_read_timeout(Some(left)).is_err()
            || !matches!(stream.read(&mut chunk), Ok(1..))
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_requests_parse_and_ambiguous_ones_are_refused() {
        let ok = |s: &str| parse(s.as_bytes()).unwrap();
        let (get, length) = ok(
            "GET /api/state?x=1 HTTP/1.1\r\nHost: Mac.example.ts.net\r\n\
             Authorization: Bearer abc\r\nTailscale-User-Login: me@example.com",
        );
        assert_eq!((get.path.as_str(), length), ("/api/state", 0));
        assert_eq!(get.host, "mac.example.ts.net");
        assert_eq!(get.bearer.as_deref(), Some("abc"));
        assert!(!get.forwarded && get.login.is_some());
        let post = "POST /api/note HTTP/1.1\r\nHost: a\r\nContent-Type: application/json\r\n";
        assert_eq!(ok(&format!("{post}Content-Length: 12")).1, 12);

        let refused = |s: &str| parse(s.as_bytes()).unwrap_err();
        let get = "GET / HTTP/1.1\r\nHost: a\r\n";
        for (head, status) in [
            ("GET / HTTP/1.1\r\n".to_owned() + "Accept: a", 400),
            ("GET / HTTP/1.0\r\nHost: a".into(), 400),
            ("GET  / HTTP/1.1\r\nHost: a".into(), 400),
            ("GET http://a/ HTTP/1.1\r\nHost: a".into(), 400),
            ("DELETE / HTTP/1.1\r\nHost: a".into(), 405),
            (format!("{get}Host: b"), 400),
            (format!("{get}Host : b"), 400),
            (format!("{get} folded: b"), 400),
            (format!("{get}Transfer-Encoding: chunked"), 400),
            (format!("{get}Content-Length: 4"), 400),
            (format!("{get}Authorization: Basic x"), 400),
            (format!("{post}Content-Length: 1\r\nContent-Length: 2"), 400),
            (format!("{post}Content-Length: +5"), 400),
            (format!("{post}Content-Length: "), 400),
            (format!("{post}Content-Length: 99999"), 413),
            (
                format!("{post}Content-Type: application/json\r\nContent-Length: 2"),
                400,
            ),
            (
                "POST / HTTP/1.1\r\nHost: a\r\nContent-Type: text/plain\r\nContent-Length: 2"
                    .into(),
                400,
            ),
        ] {
            assert_eq!(refused(&head), status, "{head}");
        }
    }

    #[test]
    fn odd_requests_are_refused_or_stay_within_limits() {
        let get = "GET /api/state?x=1 HTTP/1.1\r\nHost: 127.0.0.1:7777\r\nAuthorization: Bearer abc\r\n\
                   Tailscale-User-Login: me@example.com\r\nX-Forwarded-For: 192.0.2.1\r\nAccept: */*";
        let post = "POST /api/note HTTP/1.1\r\nHost: a.ts.net\r\nOrigin: https://a.ts.net\r\n\
                    Content-Type: application/json; charset=utf-8\r\nContent-Length: 12";
        crate::odd::each(vec![get.into(), post.into()], |head| {
            let Ok((request, length)) = parse(head) else {
                return false;
            };
            assert_eq!(request.post, head.starts_with(b"POST /"));
            assert!(request.path.starts_with('/') && request.path.len() <= 160);
            assert!(!request.path.contains(['?', ' ']));
            assert!(length <= if request.post { MAX_BODY } else { 0 });
            assert!(request.body.is_empty());
            true
        });
    }
}
