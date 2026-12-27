//! What Machines asks of Linux and Windows: a key and certificate of Hunt's own without the openssl
//! command, random bytes, this computer's name, and where ssh is.
use super::pin;

/// Hunt's P-256 key and the certificate it signs for itself, as PEM. For 20 years, like the ones openssl makes on a Mac
pub(super) fn identity(name: &str) -> Result<(String, String), rcgen::Error> {
    use rcgen::{CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ECDSA_P256_SHA256};
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let mut p = CertificateParams::default();
    p.distinguished_name = DistinguishedName::new();
    p.distinguished_name.push(DnType::CommonName, name);
    p.not_before = std::time::SystemTime::now().into();
    p.not_after = p.not_before + std::time::Duration::from_secs(7300 * 86_400);
    let cert = p.self_signed(&key)?;
    Ok((pin::pem_block("PRIVATE KEY", &key.serialize_der()), pin::pem_of(cert.der())))
}

pub(super) fn fill(b: &mut [u8]) {
    use ring::rand::SecureRandom;
    ring::rand::SystemRandom::new().fill(b).expect("the system gives random bytes");
}

#[cfg(target_os = "linux")]
pub(super) fn hostname() -> String { std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().into() }
#[cfg(windows)]
pub(super) fn hostname() -> String { std::env::var("COMPUTERNAME").unwrap_or_default() }

pub(super) fn ssh() -> String { crate::util::find_bin("ssh").unwrap_or_else(|| "ssh".into()) }

#[cfg(test)]
#[test]
fn an_identity_the_agent_and_our_client_take() {
    let (key, cert) = identity("hunt-master x").unwrap();
    let master = super::Master { fp: pin::pem_fingerprint(&cert).unwrap(), key, cert, action_key: None };
    pin::client(&master, None).unwrap();
    assert!(identity("hunt-master x").unwrap().0 != master.key && !hostname().is_empty() && super::random_hex(32) != super::random_hex(32));
}
