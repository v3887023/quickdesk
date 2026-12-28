//! 私有 RDP 端点按证书指纹验证身份，无需安装私有 CA。握手签名由 rustls 校验。
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio_rustls::rustls::{
    self, ClientConfig, DigitallySignedStruct, Error, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{self, WebPkiSupportedAlgorithms},
    pki_types::{CertificateDer, ServerName, UnixTime},
};

#[derive(Debug)]
struct Pinned {
    algorithms: WebPkiSupportedAlgorithms,
    expected: Option<[u8; 32]>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let matches = match self.expected {
            Some(expected) => Sha256::digest(leaf.as_ref()).as_slice() == expected,
            None => super::verify(leaf.as_ref()).is_ok(),
        };
        if !matches {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(msg, cert, sig, &self.algorithms)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(msg, cert, sig, &self.algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

pub fn config(expected: Option<[u8; 32]>) -> Result<ClientConfig, Error> {
    #[allow(deprecated)]
    let provider = crypto::ring::default_provider();
    let verifier = Pinned {
        algorithms: provider.signature_verification_algorithms,
        expected,
    };
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

#[cfg(any(target_os = "android", test))]
#[derive(Debug)]
struct ProbeVerifier {
    algorithms: WebPkiSupportedAlgorithms,
    capture: Arc<std::sync::Mutex<Option<String>>>,
}

#[cfg(any(target_os = "android", test))]
impl ServerCertVerifier for ProbeVerifier {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        use std::fmt::Write as _;
        let mut hex = String::with_capacity(64);
        for byte in Sha256::digest(leaf.as_ref()) {
            let _ = write!(&mut hex, "{byte:02X}");
        }
        *self.capture.lock().expect("probe capture lock") = Some(hex);
        Err(Error::InvalidCertificate(
            rustls::CertificateError::ApplicationVerificationFailure,
        ))
    }

    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls12_signature(msg, cert, sig, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        crypto::verify_tls13_signature(msg, cert, sig, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(any(target_os = "android", test))]
pub(crate) fn probe_config(
    capture: Arc<std::sync::Mutex<Option<String>>>,
) -> Result<ClientConfig, Error> {
    #[allow(deprecated)]
    let provider = crypto::ring::default_provider();
    let verifier = ProbeVerifier {
        algorithms: provider.signature_verification_algorithms,
        capture,
    };
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.resumption = rustls::client::Resumption::disabled();
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_config_builds() {
        let capture = Arc::new(std::sync::Mutex::new(None));
        assert!(probe_config(capture).is_ok());
    }
}
