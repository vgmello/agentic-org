//! Explicit certificate pinning for a remote human CLI session. The pin is the trust anchor;
//! TLS still authenticates possession of the pinned certificate's private key.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use sha2::{Digest, Sha256};

#[derive(Debug)]
struct PinnedCertificate {
    pin: [u8; 32],
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedCertificate {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let actual: [u8; 32] = Sha256::digest(end_entity.as_ref()).into();
        if actual != self.pin {
            return Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

pub fn pinned_client_config(pin: [u8; 32]) -> Result<ClientConfig, Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let algorithms = provider.signature_verification_algorithms;
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinnedCertificate { pin, algorithms }))
        .with_no_client_auth())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use rustls::{ClientConnection, ServerConfig, ServerConnection};
    use std::io::Cursor;

    #[test]
    fn handshake_authenticates_the_pinned_leaf_and_refuses_a_wrong_pin() {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = cert.der().clone();
        let pin = Sha256::digest(der.as_ref()).into();
        let server_config = Arc::new(
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(
                    vec![der],
                    PrivatePkcs8KeyDer::from(signing_key.serialize_der()).into(),
                )
                .unwrap(),
        );
        for (pin, expected_ok) in [(pin, true), ([0; 32], false)] {
            let mut client = ClientConnection::new(
                Arc::new(pinned_client_config(pin).unwrap()),
                ServerName::try_from("localhost").unwrap(),
            )
            .unwrap();
            let mut server = ServerConnection::new(server_config.clone()).unwrap();
            let mut client_result = Ok(());
            for _ in 0..8 {
                let mut wire = Vec::new();
                client.write_tls(&mut wire).unwrap();
                if !wire.is_empty() {
                    server.read_tls(&mut Cursor::new(&wire)).unwrap();
                    server.process_new_packets().unwrap();
                }
                wire.clear();
                server.write_tls(&mut wire).unwrap();
                if !wire.is_empty() {
                    client.read_tls(&mut Cursor::new(&wire)).unwrap();
                    client_result = client.process_new_packets().map(|_| ());
                    if client_result.is_err() {
                        break;
                    }
                }
                if !client.is_handshaking() && !server.is_handshaking() {
                    break;
                }
            }
            assert_eq!(client_result.is_ok(), expected_ok);
            if expected_ok {
                assert!(!client.is_handshaking() && !server.is_handshaking());
            }
        }
    }
}
