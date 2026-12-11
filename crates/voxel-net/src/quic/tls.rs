//! TLS 1.3 configuration for direct-IP sessions with ephemeral identities.

use super::{NetError, QuicClient, QuicServer};
use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::{
    client::danger::{
        HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
    },
    crypto::{CryptoProvider, ring},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
};
use std::sync::Arc;

const ALPN: &[u8] = b"voxel-horizon/1";

/// Accepts ephemeral server identities while still checking handshake signatures.
#[derive(Debug)]
struct LanVerifier(Arc<CryptoProvider>);

impl ServerCertVerifier for LanVerifier {
    /// Direct-IP sessions have no CA or preconfigured server identity.
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    /// Delegates signature verification to the explicitly selected provider.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }
    /// Checks possession of the private key during the QUIC TLS handshake.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }
    /// Advertises signature algorithms supported by this provider.
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

impl QuicServer {
    /// Generates a fresh keypair for this listener and permits one client control stream.
    pub(super) fn tls_config() -> Result<quinn::ServerConfig, NetError> {
        let identity =
            rcgen::generate_simple_self_signed(vec!["localhost".into()])
                .map_err(NetError::transport)?;
        let key =
            PrivatePkcs8KeyDer::from(identity.signing_key.serialize_der());
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(NetError::transport)?
        .with_no_client_auth()
        .with_single_cert(vec![identity.cert.der().clone()], key.into())
        .map_err(NetError::transport)?;
        tls.alpn_protocols.push(ALPN.to_vec());
        let mut config = quinn::ServerConfig::with_crypto(Arc::new(
            QuicServerConfig::try_from(tls).map_err(NetError::transport)?,
        ));
        let mut transport = quinn::TransportConfig::default();
        transport
            .max_concurrent_bidi_streams(1u8.into())
            .max_concurrent_uni_streams(0u8.into());
        config.transport_config(Arc::new(transport));
        Ok(config)
    }
}

impl QuicClient {
    /// Configures direct-IP authentication and bounds incoming terrain streams.
    pub(super) fn tls_config() -> Result<quinn::ClientConfig, NetError> {
        let provider = Arc::new(ring::default_provider());
        let mut tls =
            rustls::ClientConfig::builder_with_provider(Arc::clone(&provider))
                .with_protocol_versions(&[&rustls::version::TLS13])
                .map_err(NetError::transport)?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(LanVerifier(
                    provider,
                )))
                .with_no_client_auth();
        tls.alpn_protocols.push(ALPN.to_vec());
        let mut config = quinn::ClientConfig::new(Arc::new(
            QuicClientConfig::try_from(tls).map_err(NetError::transport)?,
        ));
        let mut transport = quinn::TransportConfig::default();
        transport
            .max_concurrent_bidi_streams(0u8.into())
            .max_concurrent_uni_streams(super::BULK_LIMIT.into());
        config.transport_config(Arc::new(transport));
        Ok(config)
    }
}
