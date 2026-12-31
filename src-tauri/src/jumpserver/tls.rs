//! One server identity for both login and Koko. A pin is an explicit, per-login
//! trust decision for a private certificate, never a global "ignore TLS" switch.
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};
use url::Url;

pub(super) fn gateway(value: &str) -> Result<Url, String> {
    let value = value.trim();
    let origin = Url::parse(value).map_err(|_| "JMS_GATEWAY")?;
    if origin.scheme() != "https"
        || origin.host().is_none()
        || origin.port() == Some(0)
        || !origin.username().is_empty()
        || origin.password().is_some()
        || origin.query().is_some()
        || origin.fragment().is_some()
        || origin.path() != "/"
        || value.contains(['\\', '@'])
        || value.chars().any(char::is_whitespace)
    {
        return Err("JMS_GATEWAY".into());
    }
    Ok(origin)
}

#[derive(Debug)]
struct PinnedLeaf {
    fingerprint: [u8; 32],
    provider: Arc<CryptoProvider>,
}

fn parse_pin(value: &str) -> Result<[u8; 32], String> {
    let hex = value.replace([':', ' '], "");
    if hex.len() != 64 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("JMS_FINGERPRINT".into());
    }
    let mut bytes = [0; 32];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(|_| "JMS_FINGERPRINT")?;
    }
    Ok(bytes)
}

impl ServerCertVerifier for PinnedLeaf {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if Sha256::digest(leaf.as_ref())[..] != self.fingerprint {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        let (_, _, _, start, end) = crate::host_ops::parse_x509_der(leaf.as_ref())
            .map_err(|_| Error::InvalidCertificate(rustls::CertificateError::BadEncoding))?;
        let now = now.as_secs() as i64;
        if now < start.timestamp() {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::NotValidYet,
            ));
        }
        if now > end.timestamp() {
            return Err(Error::InvalidCertificate(rustls::CertificateError::Expired));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls12_signature(
            msg,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        rustls::crypto::verify_tls13_signature(
            msg,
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

pub(super) fn config(fingerprint: &str) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|_| "JMS_TLS")?;
    let builder = if fingerprint.trim().is_empty() {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        builder.with_root_certificates(roots)
    } else {
        let leaf = PinnedLeaf {
            fingerprint: parse_pin(fingerprint.trim())?,
            provider,
        };
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(leaf))
    };
    Ok(Arc::new(builder.with_no_client_auth()))
}

pub(super) fn http(config: &ClientConfig) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .https_only(true)
        .no_proxy()
        .use_preconfigured_tls(config.clone())
        .redirect(reqwest::redirect::Policy::none())
        .cookie_store(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| "JMS_TLS".into())
}

// Never return a transport error directly: it may include URL parameters.
pub(super) fn network_error(err: reqwest::Error) -> String {
    use std::error::Error;
    if err.is_timeout() {
        return "JMS_TIMEOUT".into();
    }
    let mut cause = err.source();
    while let Some(e) = cause {
        if e.is::<rustls::Error>() || e.to_string().to_ascii_lowercase().contains("certificate") {
            return "JMS_TLS".into();
        }
        cause = e.source();
    }
    "JMS_NETWORK".into()
}
