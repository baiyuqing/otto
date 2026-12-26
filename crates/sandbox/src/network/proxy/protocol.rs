//! Parse exactly one authenticated tunnel handshake, preserving buffered tunnel bytes.

use std::io;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::network::normalize_host;

const HTTP_HEAD_LIMIT: usize = 8 * 1024;
const USERNAME: &[u8] = b"otto";

type Client = BufReader<TcpStream>;

pub(super) struct Request {
    pub(super) protocol: Protocol,
    pub(super) host: String,
    pub(super) port: u16,
}

#[derive(Clone, Copy)]
pub(super) enum Protocol {
    Http,
    Socks,
}

pub(super) enum Reply {
    Denied,
    Failed,
    Connected,
}

impl Protocol {
    pub(super) async fn reply(self, client: &mut Client, reply: Reply) -> io::Result<()> {
        match self {
            Self::Http => {
                http_reply(
                    client,
                    match reply {
                        Reply::Denied => HttpReply::Denied,
                        Reply::Failed => HttpReply::Failed,
                        Reply::Connected => HttpReply::Connected,
                    },
                )
                .await
            }
            Self::Socks => {
                socks_reply(
                    client,
                    match reply {
                        Reply::Denied => 2,
                        Reply::Failed => 1,
                        Reply::Connected => 0,
                    },
                )
                .await
            }
        }
    }
}

pub(super) async fn read(client: &mut Client, token: &str) -> io::Result<Request> {
    // The caller provides one deadline for the whole exchange, including writes.
    match client.fill_buf().await?.first() {
        Some(5) => read_socks(client, token).await,
        Some(byte) if http_token(*byte) => read_http(client, token).await,
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

fn credentials_match(username: &[u8], password: &[u8], token: &str) -> bool {
    username == USERNAME
        && password.len() == token.len()
        && password
            .iter()
            .zip(token.bytes())
            .fold(0, |diff, (&a, b)| diff | (a ^ b))
            == 0
}

#[derive(Clone, Copy)]
enum HttpReply {
    BadRequest,
    MethodNotAllowed,
    AuthenticationRequired,
    TooLarge,
    Denied,
    Failed,
    Connected,
}

async fn http_reply(client: &mut Client, reply: HttpReply) -> io::Result<()> {
    let message: &[u8] = match reply {
        HttpReply::BadRequest => b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        HttpReply::MethodNotAllowed => b"HTTP/1.1 405 Method Not Allowed\r\nAllow: CONNECT\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        HttpReply::AuthenticationRequired => b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"otto\"\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        HttpReply::TooLarge => b"HTTP/1.1 431 Request Header Fields Too Large\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        HttpReply::Denied => b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        HttpReply::Failed => b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
        HttpReply::Connected => b"HTTP/1.1 200 Connection Established\r\n\r\n",
    };
    client.write_all(message).await
}

async fn read_http(client: &mut Client, token: &str) -> io::Result<Request> {
    let mut head = Vec::new();
    let result = loop {
        let remaining = HTTP_HEAD_LIMIT - head.len();
        if remaining == 0 {
            break Err(HttpReply::TooLarge);
        }
        let buf = client.fill_buf().await?;
        if buf.is_empty() {
            break Err(HttpReply::BadRequest);
        }
        let buf = &buf[..buf.len().min(remaining)];
        let count = buf
            .iter()
            .position(|&b| b == b'\n')
            .map_or(buf.len(), |i| i + 1);
        head.extend_from_slice(&buf[..count]);
        client.consume(count);
        if head.ends_with(b"\r\n\r\n") {
            break parse_http(&head, token);
        }
        if head.ends_with(b"\n") && !head.ends_with(b"\r\n") {
            break Err(HttpReply::BadRequest);
        }
    };
    match result {
        Ok(request) => Ok(request),
        Err(reply) => {
            http_reply(client, reply).await?;
            Err(io::ErrorKind::InvalidData.into())
        }
    }
}

fn parse_http(head: &[u8], token: &str) -> Result<Request, HttpReply> {
    use HttpReply::{AuthenticationRequired, BadRequest, MethodNotAllowed};

    let text = std::str::from_utf8(head).map_err(|_| BadRequest)?;
    let mut lines = text
        .strip_suffix("\r\n\r\n")
        .ok_or(BadRequest)?
        .split("\r\n");
    let mut start = lines.next().ok_or(BadRequest)?.split(' ');
    let (Some(method), Some(target), Some(version), None) =
        (start.next(), start.next(), start.next(), start.next())
    else {
        return Err(BadRequest);
    };
    if !matches!(version, "HTTP/1.0" | "HTTP/1.1")
        || method.is_empty()
        || !method.bytes().all(http_token)
        || target.is_empty()
    {
        return Err(BadRequest);
    }
    if method != "CONNECT" {
        return Err(MethodNotAllowed);
    }
    let (host, port) = authority(target).ok_or(BadRequest)?;
    let mut host_seen = false;
    let mut length_seen = false;
    let mut auth = None;
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(BadRequest)?;
        if name.is_empty()
            || !name.bytes().all(http_token)
            || value.bytes().any(|b| b.is_ascii_control() && b != b'\t')
        {
            return Err(BadRequest);
        }
        let value = value.trim_matches([' ', '\t']);
        if name.eq_ignore_ascii_case("Host") {
            let matches_target = if value.contains(':') {
                authority(value).is_some_and(|(h, p)| h == host && p == port)
            } else {
                normalize_host(value).is_some_and(|h| h == host)
            };
            if host_seen || !matches_target {
                return Err(BadRequest);
            }
            host_seen = true;
        } else if name.eq_ignore_ascii_case("Proxy-Authorization") {
            if auth.replace(value).is_some() {
                return Err(BadRequest);
            }
        } else if name.eq_ignore_ascii_case("Content-Length") {
            if length_seen || value != "0" {
                return Err(BadRequest);
            }
            length_seen = true;
        } else if name.eq_ignore_ascii_case("Transfer-Encoding") {
            return Err(BadRequest);
        }
    }
    if version == "HTTP/1.1" && !host_seen {
        return Err(BadRequest);
    }
    if !auth.is_some_and(|value| http_credentials(value, token)) {
        return Err(AuthenticationRequired);
    }
    Ok(Request {
        protocol: Protocol::Http,
        host,
        port,
    })
}

fn authority(target: &str) -> Option<(String, u16)> {
    let (host, port) = target.split_once(':')?;
    if port.is_empty() || port.starts_with('0') || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((normalize_host(host)?, port.parse().ok()?))
}

fn http_token(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

fn http_credentials(value: &str, token: &str) -> bool {
    let Some((scheme, encoded)) = value.split_once(' ') else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("Basic") {
        return false;
    }
    let Ok(decoded) = STANDARD.decode(encoded.trim_start_matches(' ')) else {
        return false;
    };
    let mut fields = decoded.splitn(2, |&byte| byte == b':');
    match (fields.next(), fields.next()) {
        (Some(username), Some(password)) => credentials_match(username, password, token),
        _ => false,
    }
}

async fn read_socks(client: &mut Client, token: &str) -> io::Result<Request> {
    let _version = client.read_u8().await?; // Already identified as SOCKS5.
    let mut buffer = [0; 255];
    let methods = read_socks_field(client, &mut buffer).await?;
    if !methods.contains(&2) {
        client.write_all(&[5, 0xff]).await?;
        return Err(io::ErrorKind::InvalidData.into());
    }
    client.write_all(&[5, 2]).await?;

    let auth_version = client.read_u8().await?;
    let authenticated = if auth_version == 1 {
        let mut username_buffer = [0; 255];
        let username = read_socks_field(client, &mut username_buffer).await?;
        let password = read_socks_field(client, &mut buffer).await?;
        !username.is_empty() && !password.is_empty() && credentials_match(username, password, token)
    } else {
        false
    };
    client.write_all(&[1, u8::from(!authenticated)]).await?;
    if !authenticated {
        return Err(io::ErrorKind::PermissionDenied.into());
    }

    let mut header = [0; 4];
    client.read_exact(&mut header).await?;
    let status = match header {
        [5, 1, 0, 3] => {
            let domain = read_socks_field(client, &mut buffer).await?;
            let host = std::str::from_utf8(domain).ok().and_then(normalize_host);
            let port = client.read_u16().await?;
            if let Some(host) = host.filter(|_| port != 0) {
                return Ok(Request {
                    protocol: Protocol::Socks,
                    host,
                    port,
                });
            }
            1
        }
        [5, command, 0, _] if command != 1 => 7,
        [5, 1, 0, _] => 8,
        _ => 1,
    };
    socks_reply(client, status).await?;
    Err(io::ErrorKind::InvalidData.into())
}

async fn read_socks_field<'a>(
    client: &mut Client,
    buffer: &'a mut [u8; 255],
) -> io::Result<&'a [u8]> {
    let count = usize::from(client.read_u8().await?);
    client.read_exact(&mut buffer[..count]).await?;
    Ok(&buffer[..count])
}

async fn socks_reply(client: &mut Client, status: u8) -> io::Result<()> {
    // Do not disclose the upstream bind address or local interface details.
    client.write_all(&[5, status, 0, 1, 0, 0, 0, 0, 0, 0]).await
}
