//! Pure-Rust TLS connector (`rustls` + `tokio-rustls` + `webpki-roots`) for PostgreSQL.
//!
//! Supports `sslmode=disable`, `prefer`, and `require` via standard libpq connection strings,
//! plus an optional custom CA bundle path in `SEDER_POSTGRES_CA_CERT`.

use std::error::Error;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_postgres::tls::{ChannelBinding, MakeTlsConnect, TlsConnect, TlsStream};
use tokio_rustls::client::TlsStream as RustlsClientStream;
use tokio_rustls::TlsConnector;

/// Builds a `rustls::ClientConfig` trusting Mozilla's `WebPKI` root certificates plus any
/// extra PEM certificates referenced by `SEDER_POSTGRES_CA_CERT`.
pub(super) fn client_config_from_env() -> Result<Arc<ClientConfig>, Box<dyn Error + Send + Sync>> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());

    if let Ok(path) = std::env::var("SEDER_POSTGRES_CA_CERT") {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            let mut loaded = 0usize;
            for cert in CertificateDer::pem_file_iter(trimmed).map_err(|error| {
                format!("cannot read SEDER_POSTGRES_CA_CERT '{trimmed}': {error}")
            })? {
                let cert = cert.map_err(|error| {
                    format!(
                        "invalid PEM certificate in SEDER_POSTGRES_CA_CERT '{trimmed}': {error}"
                    )
                })?;
                roots.add(cert).map_err(|error| {
                    format!(
                        "cannot add certificate from SEDER_POSTGRES_CA_CERT '{trimmed}': {error}"
                    )
                })?;
                loaded += 1;
            }
            if loaded == 0 {
                return Err(format!(
                    "SEDER_POSTGRES_CA_CERT '{trimmed}' contained no PEM certificates"
                )
                .into());
            }
        }
    }

    #[expect(
        deprecated,
        reason = "rustls ring provider constructor is deprecated upstream; matches workspace crypto provider without aws-lc-rs C toolchain"
    )]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

#[derive(Clone)]
pub(super) struct RustlsMakeTlsConnect {
    config: Arc<ClientConfig>,
}

impl RustlsMakeTlsConnect {
    pub(super) fn from_env() -> Result<Self, Box<dyn Error + Send + Sync>> {
        Ok(Self {
            config: client_config_from_env()?,
        })
    }
}

pub(super) struct RustlsConnect {
    config: Arc<ClientConfig>,
    server_name: ServerName<'static>,
}

pub(super) struct RustlsStream<S>(RustlsClientStream<S>);

impl<S> MakeTlsConnect<S> for RustlsMakeTlsConnect
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type TlsConnect = RustlsConnect;
    type Error = Box<dyn Error + Send + Sync>;

    fn make_tls_connect(&mut self, domain: &str) -> Result<Self::TlsConnect, Self::Error> {
        let server_name = ServerName::try_from(domain.to_owned())
            .map_err(|error| format!("invalid PostgreSQL TLS server name '{domain}': {error}"))?;
        Ok(RustlsConnect {
            config: Arc::clone(&self.config),
            server_name,
        })
    }
}

impl<S> TlsConnect<S> for RustlsConnect
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    type Stream = RustlsStream<S>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Stream, Self::Error>> + Send>>;

    fn connect(self, stream: S) -> Self::Future {
        let connector = TlsConnector::from(self.config);
        Box::pin(async move {
            let tls_stream = connector.connect(self.server_name, stream).await?;
            Ok(RustlsStream(tls_stream))
        })
    }
}

impl<S> AsyncRead for RustlsStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buf)
    }
}

impl<S> AsyncWrite for RustlsStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

impl<S> TlsStream for RustlsStream<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    fn channel_binding(&self) -> ChannelBinding {
        ChannelBinding::none()
    }
}
