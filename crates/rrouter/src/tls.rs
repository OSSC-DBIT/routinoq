//! `tcp/connectSSL`: Go `tls.Dial("tcp", addr, cfg)` where `cfg` is nil (system roots) or, if the
//! sketch passed a PEM certificate, `RootCAs` = only that certificate and TLS >= 1.2.

use std::io;
use std::sync::{Arc, OnceLock};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

pub enum Error {
    BadCert,
    Io(io::Error),
}

/// rustls with *ring* (already built in this workspace for wgd). rustls 0.23.48 deprecated the ring
/// provider only because it lacks post-quantum key exchange; classic ECDHE suites are unaffected.
#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// The system CA store (`/etc/ssl/certs` on Debian), loaded once.
fn system_roots() -> Arc<rustls::RootCertStore> {
    static ROOTS: OnceLock<Arc<rustls::RootCertStore>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let mut store = rustls::RootCertStore::empty();
            let found = rustls_native_certs::load_native_certs();
            for e in &found.errors {
                crate::warn!("Loading system CA certificates", "err" => e);
            }
            let (added, _ignored) = store.add_parsable_certificates(found.certs);
            crate::debug!("Loaded system CA certificates", "count" => added);
            Arc::new(store)
        })
        .clone()
}

fn custom_roots(pem: &str) -> Option<Arc<rustls::RootCertStore>> {
    let mut store = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem.as_bytes()) {
        let cert = cert.ok()?;
        store.add(cert).ok()?;
    }
    (!store.is_empty()).then(|| Arc::new(store))
}

pub async fn connect(host: &str, port: u64, pem: &str) -> Result<TlsStream<TcpStream>, Error> {
    let roots = if pem.is_empty() { system_roots() } else { custom_roots(pem).ok_or(Error::BadCert)? };
    let config = rustls::ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| Error::Io(io::Error::other(e)))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    let name = ServerName::try_from(host.to_string()).map_err(|e| Error::Io(io::Error::new(io::ErrorKind::InvalidInput, e)))?;
    let port = u16::try_from(port).map_err(|_| Error::Io(io::Error::new(io::ErrorKind::InvalidInput, format!("invalid port {port}"))))?;
    let tcp = TcpStream::connect((host, port)).await.map_err(Error::Io)?;
    TlsConnector::from(Arc::new(config)).connect(name, tcp).await.map_err(Error::Io)
}
