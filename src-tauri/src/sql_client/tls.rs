//! TLS 1.2/1.3 stream upgrade for PostgreSQL (`SSLRequest`) and MySQL (`CLIENT_SSL`),
//! built on existing `rustls` + `tokio-rustls` crates with zero extra Cargo dependencies.

use crate::ssh_tunnel::AsyncBiStream;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, SignatureScheme};
use std::sync::Arc;
use tokio_rustls::TlsConnector;

/// Standard `libpq` `prefer`/`require` certificate verifier: encrypts transport over TLS
/// (compatible with RDS/Supabase/self-signed database servers without requiring manual CA bundle
/// installation while still verifying TLS handshake signatures).
#[derive(Debug)]
struct DatabaseTlsEncryptOnlyVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for DatabaseTlsEncryptOnlyVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn is_loopback_host(host: &str) -> bool {
    let clean = host.trim().trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    matches!(clean.as_str(), "localhost" | "127.0.0.1" | "::1")
}

/// Upgrade an established TCP or SSH `direct-tcpip` SQL stream to TLS 1.2/1.3.
pub async fn upgrade_stream(
    stream: Box<dyn AsyncBiStream>,
    host: &str,
) -> Result<Box<dyn AsyncBiStream>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("初始化数据库 TLS 协议版本失败：{e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(DatabaseTlsEncryptOnlyVerifier { provider }))
        .with_no_client_auth();

    let clean_host = host.trim().trim_matches(|c| c == '[' || c == ']');
    let server_name = ServerName::try_from(clean_host.to_string())
        .unwrap_or_else(|_| ServerName::try_from("localhost".to_string()).expect("localhost SNI"));

    let connector = TlsConnector::from(Arc::new(config));
    let tls_stream = connector
        .connect(server_name, stream)
        .await
        .map_err(|e| format!("数据库 TLS/SSL 握手失败：{e}"))?;
    Ok(Box::new(tls_stream))
}
