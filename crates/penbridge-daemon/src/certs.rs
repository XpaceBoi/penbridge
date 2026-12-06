//! Local Root CA, LAN TLS certificate generation, and iPadOS `.mobileconfig` profile builder.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use rcgen::{
    date_time_ymd, BasicConstraints, CertificateParams, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::ServerConfig;

pub struct TlsMaterial {
    pub server_config: Arc<ServerConfig>,
    pub ca_der: Vec<u8>,
    pub ca_pem: String,
    pub reused_ca: bool,
    pub ca_cert_path: PathBuf,
}

fn config_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".config").join("penbridge"))
        .unwrap_or_else(|| PathBuf::from("/tmp/penbridge"))
}

pub fn load_or_create_tls(san_hosts: &[String]) -> Result<TlsMaterial, String> {
    let dir = config_dir();
    let _ = fs::create_dir_all(&dir);
    let ca_cert_path = dir.join("ca.pem");
    let ca_key_path = dir.join("ca.key");
    let ca_der_path = dir.join("ca.der");

    let reused_ca = ca_cert_path.exists() && ca_key_path.exists() && ca_der_path.exists();
    let (ca_cert, ca_key, ca_der, ca_pem) = if reused_ca {
        let key_pem = fs::read_to_string(&ca_key_path).map_err(|e| e.to_string())?;
        let ca_pem = fs::read_to_string(&ca_cert_path).map_err(|e| e.to_string())?;
        let ca_der = fs::read(&ca_der_path).map_err(|e| e.to_string())?;
        let key_pair = KeyPair::from_pem(&key_pem).map_err(|e| e.to_string())?;
        let params = ca_params();
        let cert = params.self_signed(&key_pair).map_err(|e| e.to_string())?;
        (cert, key_pair, ca_der, ca_pem)
    } else {
        let key_pair = KeyPair::generate().map_err(|e| e.to_string())?;
        let params = ca_params();
        let cert = params.self_signed(&key_pair).map_err(|e| e.to_string())?;
        let ca_pem = cert.pem();
        let ca_der = cert.der().to_vec();
        let _ = fs::write(&ca_cert_path, &ca_pem);
        let _ = fs::write(&ca_key_path, key_pair.serialize_pem());
        let _ = fs::write(&ca_der_path, &ca_der);
        (cert, key_pair, ca_der, ca_pem)
    };

    let mut sans = vec![
        "localhost".to_string(),
        "127.0.0.1".to_string(),
        "penbridge.local".to_string(),
    ];
    for h in san_hosts {
        if !sans.contains(h) {
            sans.push(h.clone());
        }
    }

    let mut leaf_params = CertificateParams::new(sans).map_err(|e| e.to_string())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "PenBridge Host");
    dn.push(DnType::OrganizationName, "PenBridge");
    leaf_params.distinguished_name = dn;
    leaf_params.not_before = date_time_ymd(2025, 1, 1);
    leaf_params.not_after = date_time_ymd(2027, 3, 1); // < 825 days for Apple TLS rules
    leaf_params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyEncipherment,
    ];
    leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];

    let leaf_key = KeyPair::generate().map_err(|e| e.to_string())?;
    let leaf_cert = leaf_params
        .signed_by(&leaf_key, &ca_cert, &ca_key)
        .map_err(|e| e.to_string())?;

    let cert_chain = vec![
        CertificateDer::from(leaf_cert.der().to_vec()),
        CertificateDer::from(ca_cert.der().to_vec()),
    ];
    let priv_key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));

    let _ = rustls::crypto::ring::default_provider().install_default();
    let server_config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, priv_key)
        .map_err(|e| format!("TLS config error: {e}"))?;

    Ok(TlsMaterial {
        server_config: Arc::new(server_config),
        ca_der,
        ca_pem,
        reused_ca,
        ca_cert_path,
    })
}

fn ca_params() -> CertificateParams {
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, "PenBridge Local Root CA");
    dn.push(DnType::OrganizationName, "PenBridge");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.not_before = date_time_ymd(2025, 1, 1);
    params.not_after = date_time_ymd(2035, 1, 1);
    params.key_usages = vec![
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::CrlSign,
    ];
    params
}

/// Builds an Apple `.mobileconfig` XML profile so iPadOS installs the local Root CA in one tap.
pub fn build_ios_mobileconfig(ca_der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(ca_der);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>PayloadContent</key>
    <array>
        <dict>
            <key>PayloadCertificateFileName</key>
            <string>PenBridge-Root-CA.cer</string>
            <key>PayloadContent</key>
            <data>{b64}</data>
            <key>PayloadDescription</key>
            <string>Trusts PenBridge local HTTPS streaming from your Linux laptop.</string>
            <key>PayloadDisplayName</key>
            <string>PenBridge Local Root CA</string>
            <key>PayloadIdentifier</key>
            <string>dev.penbridge.ca.cert</string>
            <key>PayloadType</key>
            <string>com.apple.security.root</string>
            <key>PayloadUUID</key>
            <string>5E4B2F90-19A1-4D8C-A4F1-7B2E9D10C101</string>
            <key>PayloadVersion</key>
            <integer>1</integer>
        </dict>
    </array>
    <key>PayloadDescription</key>
    <string>Installs the local PenBridge CA certificate for fullscreen iPadOS PWA and WebCodecs streaming.</string>
    <key>PayloadDisplayName</key>
    <string>PenBridge Local HTTPS Trust</string>
    <key>PayloadIdentifier</key>
    <string>dev.penbridge.profile</string>
    <key>PayloadRemovalDisallowed</key>
    <false/>
    <key>PayloadType</key>
    <string>Configuration</string>
    <key>PayloadUUID</key>
    <string>5E4B2F90-19A1-4D8C-A4F1-7B2E9D10C100</string>
    <key>PayloadVersion</key>
    <integer>1</integer>
</dict>
</plist>
"#
    )
}
