//! The Trojan wire protocol: TLS + a SHA224 password hash + a SOCKS5-style
//! request header, then a raw stream. Designed to be indistinguishable from
//! ordinary HTTPS (the client sends a real TLS ClientHello to a real site and
//! the server falls back to that site for non-Trojan probes).
//!
//! Header (client → server, first application-data record):
//! `PASSWORD_HEX CRLF COMMAND ATYP ADDR PORT CRLF`, then raw bytes.

use crate::protocol::vless::Address;
use anyhow::Result;
use sha2::{Digest, Sha224};
use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

/// TCP CONNECT (a SOCKS5-style `CONNECT`).
pub const COMMAND_CONNECT: u8 = 0x01;
/// UDP ASSOCIATE (a SOCKS5-style `UDP ASSOCIATE`).
pub const COMMAND_UDP: u8 = 0x03;

const ATYP_IPV4: u8 = 0x01;
const ATYP_DOMAIN: u8 = 0x03;
const ATYP_IPV6: u8 = 0x04;
const CRLF: &[u8] = b"\r\n";

/// Lowercase hex of `SHA224(password)` — the secret the server checks.
pub fn password_hash(password: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha224::digest(password.as_bytes());
    let mut hex = String::with_capacity(2 * digest.len());
    for byte in digest {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0x0f) as usize] as char);
    }
    hex
}

/// Encode `ATYP + ADDR + PORT` (the SOCKS5 address part).
pub fn encode_address(address: &Address, port: u16) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(18);
    match address {
        Address::Ipv4(addr) => {
            out.push(ATYP_IPV4);
            out.extend_from_slice(&addr.octets());
        }
        Address::Domain(domain) => {
            if domain.len() > u8::MAX as usize {
                anyhow::bail!("Trojan domain address length must be <= 255 bytes");
            }
            out.push(ATYP_DOMAIN);
            out.push(domain.len() as u8);
            out.extend_from_slice(domain.as_bytes());
        }
        Address::Ipv6(addr) => {
            out.push(ATYP_IPV6);
            out.extend_from_slice(&addr.octets());
        }
    }
    out.extend_from_slice(&port.to_be_bytes());
    Ok(out)
}

/// The Trojan request header.
pub fn encode_header(
    password_hex: &str,
    command: u8,
    address: &Address,
    port: u16,
) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(80);
    out.extend_from_slice(password_hex.as_bytes());
    out.extend_from_slice(CRLF);
    out.push(command);
    out.extend_from_slice(&encode_address(address, port)?);
    out.extend_from_slice(CRLF);
    Ok(out)
}

/// A Trojan session over `S`: the request header is sent ahead of the first
/// write; after that the stream is raw (no response header, no padding).
pub struct TrojanStream<S> {
    inner: S,
    pending_out: Vec<u8>,
    pending_pos: usize,
    header_sent: bool,
}

impl<S> TrojanStream<S> {
    /// `header` is sent ahead of the first write.
    pub fn new(inner: S, header: Vec<u8>) -> Self {
        let header_sent = header.is_empty();
        Self {
            inner,
            pending_out: header,
            pending_pos: 0,
            header_sent,
        }
    }

    pub fn get_ref(&self) -> &S {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    pub fn into_inner(self) -> S {
        self.inner
    }

    /// `true` until the request header has left this stream.
    pub fn header_pending(&self) -> bool {
        !self.header_sent
    }

    fn poll_flush_pending(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>>
    where
        S: AsyncWrite + Unpin,
    {
        while self.pending_pos < self.pending_out.len() {
            let n = ready!(
                Pin::new(&mut self.inner).poll_write(cx, &self.pending_out[self.pending_pos..])
            )?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            self.pending_pos += n;
        }
        self.pending_out.clear();
        self.pending_pos = 0;
        self.header_sent = true;
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for TrojanStream<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_read(cx, buf)
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for TrojanStream<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        ready!(this.poll_flush_pending(cx))?;
        Pin::new(&mut this.inner).poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_flush_pending(cx))?;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        ready!(this.poll_flush_pending(cx))?;
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

/// Write one Trojan UDP frame: `ATYP ADDR PORT LENGTH CRLF PAYLOAD`.
pub async fn write_udp_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    address: &Address,
    port: u16,
    payload: &[u8],
) -> Result<()> {
    if payload.len() > u16::MAX as usize {
        anyhow::bail!("Trojan UDP payload length must be <= 65535 bytes");
    }
    writer.write_all(&encode_address(address, port)?).await?;
    writer
        .write_all(&(payload.len() as u16).to_be_bytes())
        .await?;
    writer.write_all(CRLF).await?;
    writer.write_all(payload).await?;
    Ok(())
}

/// Read one Trojan UDP frame, returning its payload. The per-packet source
/// address is discarded: ratatosk opens one connection per target, so the
/// peer of a frame is already known.
pub async fn read_udp_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>> {
    let atyp = reader.read_u8().await?;
    match atyp {
        ATYP_IPV4 => {
            let mut addr = [0u8; 4];
            reader.read_exact(&mut addr).await?;
        }
        ATYP_IPV6 => {
            let mut addr = [0u8; 16];
            reader.read_exact(&mut addr).await?;
        }
        ATYP_DOMAIN => {
            let len = reader.read_u8().await? as usize;
            let mut addr = vec![0u8; len];
            reader.read_exact(&mut addr).await?;
        }
        other => anyhow::bail!("Unsupported Trojan UDP address type: {other}"),
    }
    let _port = reader.read_u16().await?;
    let length = reader.read_u16().await? as usize;
    let mut crlf = [0u8; 2];
    reader.read_exact(&mut crlf).await?;
    let mut payload = vec![0u8; length];
    reader.read_exact(&mut payload).await?;
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn password_hash_is_lowercase_hex_sha224() {
        // SHA224("password") = d63dc919e201d7bc4c825630d2cf25fdc93d4b2f0d46706d29038d01
        assert_eq!(
            password_hash("password"),
            "d63dc919e201d7bc4c825630d2cf25fdc93d4b2f0d46706d29038d01"
        );
        assert_eq!(password_hash("password").len(), 56);
    }

    #[test]
    fn header_encodes_password_command_address() {
        let header = encode_header(
            "d63dc919e201d7bc4c825630d2cf25fdc93d4b2f0d46706d29038d01",
            COMMAND_CONNECT,
            &Address::Domain("example.com".into()),
            443,
        )
        .unwrap();
        let expect = b"d63dc919e201d7bc4c825630d2cf25fdc93d4b2f0d46706d29038d01\r\n\x01\x03\x0bexample.com\x01\xbb\r\n";
        assert_eq!(header, expect);
    }

    #[test]
    fn header_encodes_ipv4() {
        let header = encode_header(
            "abc",
            COMMAND_CONNECT,
            &Address::Ipv4(Ipv4Addr::new(1, 2, 3, 4)),
            443,
        )
        .unwrap();
        assert_eq!(header, b"abc\r\n\x01\x01\x01\x02\x03\x04\x01\xbb\r\n");
    }

    #[tokio::test]
    async fn stream_sends_header_then_relays() {
        let (client, mut server) = tokio::io::duplex(1024);
        let header =
            encode_header("secret", COMMAND_CONNECT, &Address::Domain("x".into()), 80).unwrap();
        let mut stream = TrojanStream::new(client, header.clone());

        stream.write_all(b"hello").await.unwrap();
        stream.flush().await.unwrap();

        let mut got = vec![0u8; header.len() + 5];
        server.read_exact(&mut got).await.unwrap();
        let mut expect = header;
        expect.extend_from_slice(b"hello");
        assert_eq!(got, expect);
        assert!(!stream.header_pending());
    }

    #[tokio::test]
    async fn udp_frame_roundtrips() {
        let (client, mut server) = tokio::io::duplex(1024);
        let (_reader, mut writer) = tokio::io::split(client);
        let addr = Address::Ipv4(Ipv4Addr::new(8, 8, 8, 8));
        write_udp_frame(&mut writer, &addr, 53, b"dns")
            .await
            .unwrap();
        let payload = read_udp_frame(&mut server).await.unwrap();
        assert_eq!(payload, b"dns");
    }
}
