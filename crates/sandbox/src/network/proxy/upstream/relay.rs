//! Delegate a single exact name, never client-provided SOCKS frames.
use std::net::{Ipv4Addr, SocketAddr};

use otto_http_transport::destination::filtered_relay;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::Failure;

pub(super) async fn connect(
    host: &str,
    answers: &[SocketAddr],
) -> Result<Option<TcpStream>, Failure> {
    let Some(port) = filtered_relay(host, answers).await else {
        return Ok(None);
    };
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|_| Failure::UpstreamConnectFailed)?;
    handshake(&mut stream, host)
        .await
        .map_err(|_| Failure::UpstreamConnectFailed)?;
    if filtered_relay(host, answers).await != Some(port) {
        return Err(Failure::UnverifiedTunnel);
    }
    Ok(Some(stream))
}

async fn handshake(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    host: &str,
) -> std::io::Result<()> {
    use std::io::ErrorKind::InvalidData;
    let length = u8::try_from(host.len()).map_err(|_| InvalidData)?;
    stream.write_all(&[5, 1, 0]).await?;
    let mut method = [0; 2];
    stream.read_exact(&mut method).await?;
    if method != [5, 0] {
        return Err(InvalidData.into());
    }
    let mut request = vec![5, 1, 0, 3, length];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&443u16.to_be_bytes());
    stream.write_all(&request).await?;
    let mut header = [0; 4];
    stream.read_exact(&mut header).await?;
    // BND.ADDR identifies the relay binding, not the target. Consume exactly
    // the reply so the first application bytes stay in the tunnel.
    let size = match header {
        [5, 0, 0, 1] => 4,
        [5, 0, 0, 4] => 16,
        [5, 0, 0, 3] => match stream.read_u8().await? {
            0 => return Err(InvalidData.into()),
            n => usize::from(n),
        },
        _ => return Err(InvalidData.into()),
    };
    stream.read_exact(&mut [0; 257][..size + 2]).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
