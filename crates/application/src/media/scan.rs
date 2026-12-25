//! Malware scanning of uploads through a `ClamAV` `clamd` daemon (ADR 0086).
//!
//! Uploads are scanned before anything is stored. A scanner that cannot be
//! reached, or that answers with anything unexpected, refuses the upload.

use std::time::Duration;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

/// Bytes sent per `INSTREAM` chunk.
const CHUNK: usize = 64 * 1024;
/// Time allowed for one scan, from connect to reply.
const SCAN_TIMEOUT: Duration = Duration::from_secs(60);
/// Bytes read from the reply. Replies are one short line.
const REPLY_LIMIT: u64 = 4096;

/// A `clamd` endpoint, configured as `MEDIA_SCAN=clamd://host:port`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scanner {
    address: String,
}

/// Why an upload was not clean.
#[derive(Debug, PartialEq, Eq)]
pub enum ScanError {
    /// The scanner named a signature. The name is not shown to editors.
    Infected,
    /// The scanner could not be reached or did not give a usable answer.
    Unavailable,
}

impl Scanner {
    /// Parses `clamd://host:port`.
    ///
    /// # Errors
    ///
    /// Returns a message if the scanner setting is malformed.
    pub fn parse(value: &str) -> Result<Self, String> {
        const SHAPE: &str = "MEDIA_SCAN must look like clamd://host:port";
        let address = value.trim().strip_prefix("clamd://").ok_or(SHAPE)?;
        let (host, port) = address.rsplit_once(':').ok_or(SHAPE)?;
        if host.is_empty() || host.contains('/') || port.parse::<u16>().is_err() {
            return Err(SHAPE.to_string());
        }
        Ok(Self {
            address: format!("{host}:{port}"),
        })
    }

    /// Scans the whole payload. `Ok` means the scanner found nothing.
    ///
    /// # Errors
    ///
    /// Fails if the file is infected or the scanner cannot be reached.
    pub async fn scan(&self, bytes: &[u8]) -> Result<(), ScanError> {
        timeout(SCAN_TIMEOUT, self.exchange(bytes))
            .await
            .unwrap_or(Err(ScanError::Unavailable))
    }

    async fn exchange(&self, bytes: &[u8]) -> Result<(), ScanError> {
        let mut stream = TcpStream::connect(&self.address)
            .await
            .map_err(|_| ScanError::Unavailable)?;
        stream
            .write_all(b"zINSTREAM\0")
            .await
            .map_err(|_| ScanError::Unavailable)?;
        for chunk in bytes.chunks(CHUNK) {
            let length = u32::try_from(chunk.len()).map_err(|_| ScanError::Unavailable)?;
            stream
                .write_all(&length.to_be_bytes())
                .await
                .map_err(|_| ScanError::Unavailable)?;
            stream
                .write_all(chunk)
                .await
                .map_err(|_| ScanError::Unavailable)?;
        }
        stream
            .write_all(&0u32.to_be_bytes())
            .await
            .map_err(|_| ScanError::Unavailable)?;
        let mut reply = Vec::new();
        (&mut stream)
            .take(REPLY_LIMIT)
            .read_to_end(&mut reply)
            .await
            .map_err(|_| ScanError::Unavailable)?;
        parse_reply(&String::from_utf8_lossy(&reply))
    }
}

/// `stream: OK`, `stream: <name> FOUND`, or anything else, which is unavailable.
fn parse_reply(text: &str) -> Result<(), ScanError> {
    let reply = text.trim_end_matches('\0').trim();
    let Some(body) = reply.strip_prefix("stream: ") else {
        return Err(ScanError::Unavailable);
    };
    if body == "OK" {
        Ok(())
    } else if body.ends_with(" FOUND") {
        Err(ScanError::Infected)
    } else {
        Err(ScanError::Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use tokio::{io::AsyncReadExt, net::TcpListener};

    use super::*;

    /// Serves one scan: checks the INSTREAM framing, then answers `reply`.
    async fn fake_clamd(reply: &'static str) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("clamd://{}", listener.local_addr().unwrap());
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut command = [0u8; 10];
            socket.read_exact(&mut command).await.unwrap();
            assert_eq!(&command, b"zINSTREAM\0");
            let mut received = Vec::new();
            loop {
                let mut length = [0u8; 4];
                socket.read_exact(&mut length).await.unwrap();
                let length = u32::from_be_bytes(length) as usize;
                if length == 0 {
                    break;
                }
                let mut chunk = vec![0u8; length];
                socket.read_exact(&mut chunk).await.unwrap();
                received.extend_from_slice(&chunk);
            }
            socket.write_all(reply.as_bytes()).await.unwrap();
            received
        });
        (address, handle)
    }

    #[test]
    fn parses_the_endpoint_and_refuses_other_shapes() {
        assert_eq!(
            Scanner::parse("clamd://127.0.0.1:3310").unwrap().address,
            "127.0.0.1:3310"
        );
        for bad in [
            "127.0.0.1:3310",
            "http://x:1",
            "clamd://:3310",
            "clamd://host",
            "clamd://h:port",
        ] {
            assert!(Scanner::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn replies_are_clean_infected_or_unavailable() {
        assert_eq!(parse_reply("stream: OK\0"), Ok(()));
        assert_eq!(
            parse_reply("stream: Eicar-Test-Signature FOUND\0"),
            Err(ScanError::Infected)
        );
        assert_eq!(
            parse_reply("INSTREAM size limit exceeded. ERROR\0"),
            Err(ScanError::Unavailable)
        );
        assert_eq!(parse_reply(""), Err(ScanError::Unavailable));
    }

    #[tokio::test]
    async fn sends_the_payload_in_chunks_and_reads_a_clean_reply() {
        let payload: Vec<u8> = (0..CHUNK * 2 + 17).map(|i| (i % 251) as u8).collect();
        let (address, handle) = fake_clamd("stream: OK\0").await;
        let scanner = Scanner::parse(&address).unwrap();
        assert_eq!(scanner.scan(&payload).await, Ok(()));
        assert_eq!(handle.await.unwrap(), payload);
    }

    #[tokio::test]
    async fn reports_infections_and_unreachable_scanners() {
        let (address, handle) = fake_clamd("stream: Test-Signature FOUND\0").await;
        let scanner = Scanner::parse(&address).unwrap();
        assert_eq!(scanner.scan(b"x").await, Err(ScanError::Infected));
        handle.await.unwrap();

        // Nothing listens on this port, so the scanner is unavailable.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let scanner = Scanner::parse(&format!("clamd://127.0.0.1:{port}")).unwrap();
        assert_eq!(scanner.scan(b"x").await, Err(ScanError::Unavailable));
    }
}
