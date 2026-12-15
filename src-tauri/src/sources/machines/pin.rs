//! TLS to an agent. Its certificate is self-signed, so trust is the exact pin: the handshake
//! fails unless the certificate's SHA-256 is the one paired, before a single byte of HTTP is
//! sent. The handshake signature is still checked, so the agent must hold that key. Hunt's
//! own certificate goes along: the agent only talks to the master it was installed for.
use super::{sha256_hex, Master};
use base64::Engine;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error, SignatureScheme};
use std::sync::Arc;
use std::time::Duration;

pub const KEY_CHANGED: &str = "This machine's key changed";
pub const REFUSED: &str = "Connection refused";

#[derive(Debug)]
struct Pin { fp: Option<String>, algs: WebPkiSupportedAlgorithms }

impl ServerCertVerifier for Pin {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, Error> {
        match &self.fp {
            None => Ok(ServerCertVerified::assertion()), // pairing: the proof checks the certificate we saw
            Some(fp) if sha256_hex(cert) == *fp => Ok(ServerCertVerified::assertion()),
            Some(_) => Err(Error::General(KEY_CHANGED.into())),
        }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> { verify_tls12_signature(m, c, d, &self.algs) }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> { verify_tls13_signature(m, c, d, &self.algs) }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { self.algs.supported_schemes() }
}

/// A client pinned to `fp`, or, for pairing, one that takes any certificate and reports it
pub fn client(master: &Master, fp: Option<&str>) -> Result<reqwest::Client, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let algs = provider.signature_verification_algorithms;
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(master.cert.as_bytes()).collect::<Result<_, _>>().map_err(|e| format!("Hunt's certificate: {e}"))?;
    let signer = master_signer(master, &provider)?;
    // Hunt's certificate can be X.509 v1, so skip rustls's key-matches-certificate check.
    let me = rustls::sign::SingleCertAndKey::from(rustls::sign::CertifiedKey::new(certs, signer));
    let tls = rustls::ClientConfig::builder_with_provider(provider as Arc<CryptoProvider>)
        .with_safe_default_protocol_versions().map_err(|e| e.to_string())?
        .dangerous().with_custom_certificate_verifier(Arc::new(Pin { fp: fp.map(String::from), algs }))
        .with_client_cert_resolver(Arc::new(me));
    let b = reqwest::Client::builder().use_preconfigured_tls(tls).no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(4));
    let b = if fp.is_some() { b.pool_max_idle_per_host(2) } else { b.tls_info(true).pool_max_idle_per_host(0) };
    b.build().map_err(|e| e.to_string())
}

fn master_signer(master: &Master, provider: &CryptoProvider) -> Result<Arc<dyn rustls::sign::SigningKey>, String> {
    let key = PrivateKeyDer::from_pem_slice(normalize_key(&master.key).as_bytes()).map_err(|e| format!("Hunt's key: {e}"))?;
    let short = short_scalar(&key);
    provider.key_provider.load_private_key(key).map_err(|e| if short { "Hunt's key has a short EC scalar that couldn't be repaired".into() } else { format!("Hunt's key: {e}") })
}

pub fn sign_migration(master: &Master, agent_fp: &str, nonce: &str) -> Result<String, String> {
    let key = master_signer(master, &rustls::crypto::ring::default_provider())?;
    let signer = key.choose_scheme(&[SignatureScheme::ECDSA_NISTP256_SHA256]).ok_or("Expected a P-256 master key")?;
    let message = format!("hunt-migration-v1\n{agent_fp}\n{nonce}");
    let signature = signer.sign(message.as_bytes()).map_err(|e| e.to_string())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(signature))
}

/// Hunt's key as ring can load it: LibreSSL drops a leading zero byte from the P-256
/// scalar (1 key in 256), and ring only takes the fixed 32 bytes. Same key, padded back in
/// memory; the file is left alone. PKCS#8 or SEC1; anything else comes back unchanged.
fn normalize_key(pem: &str) -> String {
    match PrivateKeyDer::from_pem_slice(pem.as_bytes()) {
        Ok(PrivateKeyDer::Pkcs8(k)) => pad_pkcs8(k.secret_pkcs8_der()).map(|d| pem_block("PRIVATE KEY", &d)).unwrap_or_else(|| pem.into()),
        Ok(PrivateKeyDer::Sec1(k)) => pad_sec1(k.secret_sec1_der(), true).map(|d| pem_block("EC PRIVATE KEY", &d)).unwrap_or_else(|| pem.into()),
        _ => pem.into(),
    }
}

fn tlv(b: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&t, b) = b.split_first()?;
    let (&l, b) = b.split_first()?;
    let (n, b) = match l { 0..=0x7f => (l as usize, b), 0x81 => (*b.first()? as usize, &b[1..]), 0x82 => (u16::from_be_bytes([*b.first()?, *b.get(1)?]) as usize, &b[2..]), _ => return None };
    (t == tag && b.len() >= n).then(|| b.split_at(n))
}

fn enc(tag: u8, parts: &[&[u8]]) -> Option<Vec<u8>> {
    let c = parts.concat();
    let mut v = vec![tag];
    match c.len() { n if n < 0x80 => v.push(n as u8), n if n < 0x100 => v.extend([0x81, n as u8]), n if n <= 0xffff => v.extend([0x82, (n >> 8) as u8, n as u8]), _ => return None }
    v.extend(c);
    Some(v)
}

const P256: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

/// SEC1 ECPrivateKey with its scalar padded to 32 bytes; standalone it must name P-256 itself
fn pad_sec1(der: &[u8], standalone: bool) -> Option<Vec<u8>> {
    let (ec, _) = tlv(der, 0x30)?;
    let (ver, r) = tlv(ec, 0x02)?;
    let (d, rest) = tlv(r, 0x04)?;
    if d.len() >= 32 || (standalone && tlv(rest, 0xa0)?.0 != P256) { return None; }
    let d = [vec![0; 32 - d.len()], d.to_vec()].concat();
    enc(0x30, &[&enc(0x02, &[ver])?, &enc(0x04, &[&d])?, rest])
}

/// An EC key whose scalar is still under 32 bytes, for a clear error when padding didn't apply
fn short_scalar(key: &PrivateKeyDer) -> bool {
    let sec1 = match key {
        PrivateKeyDer::Sec1(k) => Some(k.secret_sec1_der()),
        PrivateKeyDer::Pkcs8(k) => tlv(k.secret_pkcs8_der(), 0x30).and_then(|(o, _)| tlv(o, 0x02)).and_then(|(_, r)| tlv(r, 0x30)).and_then(|(_, r)| tlv(r, 0x04)).map(|(i, _)| i),
        _ => None,
    };
    sec1.and_then(|d| tlv(d, 0x30)).and_then(|(ec, _)| tlv(ec, 0x02)).and_then(|(_, r)| tlv(r, 0x04)).is_some_and(|(d, _)| d.len() < 32)
}

/// PKCS#8 for P-256 whose inner SEC1 key has a short scalar, padded
fn pad_pkcs8(der: &[u8]) -> Option<Vec<u8>> {
    let alg_p256: &[u8] = &[[0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01].as_slice(), P256].concat();
    let (outer, _) = tlv(der, 0x30)?;
    let (ver, r) = tlv(outer, 0x02)?;
    let (alg, r) = tlv(r, 0x30)?;
    let (inner, tail) = tlv(r, 0x04)?;
    if alg != alg_p256 { return None; }
    let ec = pad_sec1(inner, false)?;
    enc(0x30, &[&enc(0x02, &[ver])?, &enc(0x30, &[alg])?, &enc(0x04, &[&ec])?, tail])
}

/// What went wrong, in words: the pin, a refused connection, a timeout, or the innermost cause
pub fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() { return "No answer".into(); }
    let mut chain: Vec<String> = vec![];
    let mut cur: Option<&dyn std::error::Error> = Some(e);
    while let Some(x) = cur {
        if let Some(io) = x.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::ConnectionRefused { return REFUSED.into(); }
            if io.kind() == std::io::ErrorKind::TimedOut { return "No answer".into(); }
        }
        chain.push(x.to_string());
        cur = x.source();
    }
    if chain.iter().any(|m| m.contains(KEY_CHANGED)) { return KEY_CHANGED.into(); }
    if chain.iter().any(|m| m.contains("dns error") || m.contains("failed to lookup")) { return "Can't find that host".into(); }
    chain.pop().unwrap_or_else(|| e.to_string())
}

/// sha256 of the first certificate in a PEM, hex, as the JS pins it (fingerprint256 without colons)
pub fn pem_fingerprint(pem: &str) -> Option<String> { CertificateDer::from_pem_slice(pem.as_bytes()).ok().map(|c| sha256_hex(&c)) }

/// DER to PEM with 64-character lines, as the Node app saved agentCert
pub fn pem_of(der: &[u8]) -> String { pem_block("CERTIFICATE", der) }

fn pem_block(label: &str, der: &[u8]) -> String {
    let b = base64::engine::general_purpose::STANDARD.encode(der);
    let lines: Vec<&str> = b.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};

    /// v1 like Hunt's own (plain `req -x509`), or v3 like the Go agent's (an extension makes it v3)
    fn keypair(dir: &std::path::Path, name: &str, v3: bool) -> (String, String) {
        let (k, c) = (dir.join(format!("{name}k.pem")), dir.join(format!("{name}c.pem")));
        let ext: &[&str] = if v3 { &["-addext", "basicConstraints=critical,CA:FALSE"] } else { &[] };
        let ok = Command::new("/usr/bin/openssl").args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-pkeyopt", "ec_param_enc:named_curve",
            "-nodes", "-days", "1", "-subj", &format!("/CN={name}")]).args(ext).arg("-keyout").arg(&k).arg("-out").arg(&c).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap().success();
        assert!(ok);
        (std::fs::read_to_string(k).unwrap(), std::fs::read_to_string(c).unwrap())
    }

    // throwaway LibreSSL key whose scalar came out 31 bytes (ring rejects it as is), and its cert
    const SHORT_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIGGAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBGwwagIBAQQfZhmLA2VZil62Xud4\nA4pUZRMLb+x8bk1q/WriQZ6rQaFEA0IABCrYPPaw/AI0hOh+rz02ukb0NtXYGYis\nn5vVmWFQiaz8Zs96N9ygfHwPTqUJ0CGPe44D+5OTCvmiPK42d9LAzXw=\n-----END PRIVATE KEY-----\n"; // gitleaks:allow throwaway test key
    const SHORT_CERT: &str = "-----BEGIN CERTIFICATE-----\nMIIBEjCBuAIJALvzoAejiLdWMAoGCCqGSM49BAMCMBAxDjAMBgNVBAMMBXNob3J0\nMCAXDTI2MTIxMDE2MzkyN1oYDzIxMjYxMTE2MTYzOTI3WjAQMQ4wDAYDVQQDDAVz\naG9ydDBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABCrYPPaw/AI0hOh+rz02ukb0\nNtXYGYisn5vVmWFQiaz8Zs96N9ygfHwPTqUJ0CGPe44D+5OTCvmiPK42d9LAzXww\nCgYIKoZIzj0EAwIDSQAwRgIhAKLErWAWnu8BBbw23Yr14FnNTKddlgdzyCG8QZVR\nOlnwAiEAjomA8iztmI1XZXKnRseqdph8iiqfFjmhjHF6BCMWuKA=\n-----END CERTIFICATE-----\n";
    // throwaway key with a full 32-byte scalar
    const FULL_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg/aFvXgwEJp86ZaXR\nY64FghBYcocng6f6ID9H187xbFWhRANCAAScKGvfuGX9Pc5pk8LtI/RWimRfTmqx\nJtT2VUeSisLc8yQYu/aoqCElyT7486sMcFMcjvoCh6nSXN7+KQAWLF6W\n-----END PRIVATE KEY-----\n"; // gitleaks:allow throwaway test key

    // the same short key as SEC1 (`openssl ec`), which keeps the 31 bytes too
    const SHORT_SEC1: &str = "-----BEGIN EC PRIVATE KEY-----\nMHYCAQEEH2YZiwNlWYpetl7neAOKVGUTC2/sfG5Nav1q4kGeq0GgCgYIKoZIzj0D\nAQehRANCAAQq2Dz2sPwCNITofq89NrpG9DbV2BmIrJ+b1ZlhUIms/GbPejfcoHx8\nD06lCdAhj3uOA/uTkwr5ojyuNnfSwM18\n-----END EC PRIVATE KEY-----\n"; // gitleaks:allow throwaway test key

    #[test]
    fn short_sec1_keys_get_padded() {
        let fixed = normalize_key(SHORT_SEC1);
        assert!(fixed.starts_with("-----BEGIN EC PRIVATE KEY-----"));
        let ring = rustls::crypto::ring::default_provider().key_provider;
        assert!(ring.load_private_key(PrivateKeyDer::from_pem_slice(SHORT_SEC1.as_bytes()).unwrap()).is_err());
        assert!(ring.load_private_key(PrivateKeyDer::from_pem_slice(fixed.as_bytes()).unwrap()).is_ok());
    }

    #[test]
    fn only_short_scalars_get_padded() {
        assert_eq!(normalize_key(FULL_KEY), FULL_KEY);
        let fixed = normalize_key(SHORT_KEY);
        assert_ne!(fixed, SHORT_KEY);
        let ring = rustls::crypto::ring::default_provider().key_provider;
        assert!(ring.load_private_key(PrivateKeyDer::from_pem_slice(SHORT_KEY.as_bytes()).unwrap()).is_err());
        assert!(ring.load_private_key(PrivateKeyDer::from_pem_slice(fixed.as_bytes()).unwrap()).is_ok());
    }

    #[test]
    fn master_certificate_verifies_the_migration_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let cert = dir.path().join("master.pem");
        let public = dir.path().join("public.pem");
        let message = dir.path().join("challenge");
        let signature = dir.path().join("signature");
        std::fs::write(&cert, SHORT_CERT).unwrap();
        let key = Command::new("/usr/bin/openssl").args(["x509", "-pubkey", "-noout", "-in"]).arg(&cert).output().unwrap();
        assert!(key.status.success());
        std::fs::write(&public, key.stdout).unwrap();
        let fp = "a".repeat(64);
        let nonce = "b".repeat(64);
        std::fs::write(&message, format!("hunt-migration-v1\n{fp}\n{nonce}")).unwrap();
        for pem in [SHORT_KEY, SHORT_SEC1] {
            let master = Master { fp: pem_fingerprint(SHORT_CERT).unwrap(), key: pem.into(), cert: SHORT_CERT.into(), action_key: None };
            let signed = sign_migration(&master, &fp, &nonce).unwrap();
            std::fs::write(&signature, base64::engine::general_purpose::STANDARD.decode(signed).unwrap()).unwrap();
            assert!(Command::new("/usr/bin/openssl").args(["dgst", "-sha256", "-verify"]).arg(&public)
                .arg("-signature").arg(&signature).arg(&message).output().unwrap().status.success());
        }
    }

    /// the padded key signs a real handshake for a server that demands a client certificate
    #[tokio::test(flavor = "multi_thread")]
    async fn padded_short_key_signs_a_handshake() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = std::env::temp_dir().join(format!("pinshort-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_, agent_cert) = keypair(&dir, "agent", true);
        let master = Master { fp: pem_fingerprint(SHORT_CERT).unwrap(), key: SHORT_KEY.into(), cert: SHORT_CERT.into(), action_key: None };
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(dir.join("short.pem"), SHORT_CERT).unwrap();
        let srv = Command::new("/usr/bin/openssl").args(["s_server", "-quiet", "-www", "-Verify", "1", "-verify_return_error", "-CAfile"]).arg(dir.join("short.pem"))
            .args(["-accept", &port.to_string(), "-key"]).arg(dir.join("agentk.pem")).arg("-cert").arg(dir.join("agentc.pem")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        struct Kill(std::process::Child);
        impl Drop for Kill { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }
        let _srv = Kill(srv);
        let mut up = false;
        for _ in 0..50 { if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() { up = true; break; } std::thread::sleep(Duration::from_millis(100)); }
        assert!(up);
        let r = client(&master, Some(&pem_fingerprint(&agent_cert).unwrap())).unwrap().get(format!("https://127.0.0.1:{port}/")).send().await;
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(r.unwrap().status(), 200);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn agent_connections_trust_only_the_pinned_key() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = std::env::temp_dir().join(format!("pin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // ring wants a 32-byte P-256 scalar, openssl drops leading zero bytes (about 1 key in 256): draw again
        let (agent_key, agent_cert) = (0..10).map(|_| keypair(&dir, "agent", true))
            .find(|(k, _)| rustls::crypto::ring::sign::any_supported_type(&PrivateKeyDer::from_pem_slice(k.as_bytes()).unwrap()).is_ok())
            .expect("no usable agent key in 10 draws");
        let (key, cert) = keypair(&dir, "master", false);
        let master = Master { fp: pem_fingerprint(&cert).unwrap(), key, cert, action_key: None };
        let fp = pem_fingerprint(&agent_cert).unwrap();
        // serve the agent cert from a listener this test owns from bind on, answering any request with 200
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = Arc::new(rustls::ServerConfig::builder().with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from_pem_slice(agent_cert.as_bytes()).unwrap()], PrivateKeyDer::from_pem_slice(agent_key.as_bytes()).unwrap()).unwrap());
        // stopped and joined on drop, so the listener never outlives the test
        struct Server(Arc<std::sync::atomic::AtomicBool>, Option<std::thread::JoinHandle<()>>);
        impl Drop for Server { fn drop(&mut self) { self.0.store(true, std::sync::atomic::Ordering::Relaxed); let _ = self.1.take().unwrap().join(); } }
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        listener.set_nonblocking(true).unwrap();
        let _server = Server(stop.clone(), Some(std::thread::spawn(move || while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let Ok((tcp, _)) = listener.accept() else { std::thread::sleep(Duration::from_millis(10)); continue };
            let _ = tcp.set_nonblocking(false);
            let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
            let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), tcp);
            let mut req = vec![];
            let mut buf = [0u8; 1024];
            // a client that rejects the cert aborts the handshake: just move on to the next connection
            while !req.ends_with(b"\r\n\r\n") { match tls.read(&mut buf) { Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]), _ => break } }
            let _ = tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            tls.conn.send_close_notify();
            let _ = tls.flush();
        })));
        let send = |r: reqwest::RequestBuilder| async move { tokio::time::timeout(Duration::from_secs(5), r.send()).await.expect("request timed out") };
        let url = format!("https://127.0.0.1:{port}/");
        let wrong = send(client(&master, Some(&"00".repeat(32))).unwrap().get(&url)).await.unwrap_err();
        assert_eq!(describe(&wrong), KEY_CHANGED);
        let ok = send(client(&master, Some(&fp)).unwrap().get(&url)).await.unwrap();
        assert_eq!(ok.status(), 200);
        // pairing takes any key and reports the one it saw
        let p = send(client(&master, None).unwrap().get(&url)).await.unwrap();
        let der = p.extensions().get::<reqwest::tls::TlsInfo>().and_then(|i| i.peer_certificate()).unwrap().to_vec();
        assert_eq!(sha256_hex(&der), fp);
        assert_eq!(pem_fingerprint(&pem_of(&der)), Some(fp));
        let refused = send(client(&master, Some("00")).unwrap().get("https://127.0.0.1:1/")).await.unwrap_err();
        assert_eq!(describe(&refused), REFUSED);
        let _ = std::fs::remove_dir_all(dir);
    }
}
