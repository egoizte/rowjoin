//! TLS for the drivers, from the settings of the "SSH/SSL" tab: what to check in the
//! server certificate, which authorities to trust, and which certificate to present.

use crate::config::{ConnectionConfig, SslMode, TlsFiles};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use native_tls::{Certificate, Identity, TlsConnector};
use std::path::Path;

/// Connector for PostgreSQL (`postgres-native-tls`).
pub fn connector(cfg: &ConnectionConfig, key_password: &str) -> Result<TlsConnector, String> {
    let mut b = TlsConnector::builder();
    match cfg.ssl {
        // Like sslmode=prefer/require in libpq: encrypt, but do not verify the certificate.
        SslMode::Disable | SslMode::Prefer | SslMode::Require => {
            b.danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true);
        }
        SslMode::VerifyCa => {
            b.danger_accept_invalid_hostnames(true);
        }
        SslMode::VerifyFull => {}
    }
    if cfg.ssl.verifies() {
        let roots = root_certs(&cfg.tls.ca_file)?;
        if roots.is_empty() && !cfg.tls.system_roots {
            return Err(t!("tls-no-trust"));
        }
        for c in roots {
            b.add_root_certificate(c);
        }
        b.disable_built_in_roots(!cfg.tls.system_roots);
    }
    if let Some(id) = identity(&cfg.tls, key_password)? {
        b.identity(id);
    }
    b.build().map_err(|e| t!("tls-setup-failed", error = e.to_string()))
}

/// TLS options for MySQL. `None` means no encryption. `via_tunnel` means the driver connects to 127.0.0.1 over SSH.
pub fn mysql_opts(cfg: &ConnectionConfig, key_password: &str, via_tunnel: bool) -> Result<Option<mysql::SslOpts>, String> {
    let base = mysql::SslOpts::default();
    let opts = match cfg.ssl {
        SslMode::Disable => return Ok(None),
        SslMode::Prefer | SslMode::Require => base.with_danger_accept_invalid_certs(true).with_danger_skip_domain_validation(true),
        SslMode::VerifyCa | SslMode::VerifyFull => {
            // The MySQL driver checks the name against the address it connected to, which over a tunnel is 127.0.0.1.
            if cfg.ssl == SslMode::VerifyFull && via_tunnel {
                return Err(t!("tls-mysql-full-over-ssh"));
            }
            let ca = cfg.tls.ca_file.trim();
            if !ca.is_empty() {
                root_certs(ca)?; // Fail with a clear error right away, not deep inside the driver.
            }
            base.with_root_cert_path((!ca.is_empty()).then(|| std::path::PathBuf::from(ca)))
                .with_danger_skip_domain_validation(cfg.ssl == SslMode::VerifyCa)
        }
    };
    let cert = cfg.tls.client_cert.trim();
    if cert.is_empty() {
        return Ok(Some(opts));
    }
    if !cfg.tls.is_pkcs12() {
        return Err(t!("tls-mysql-needs-pkcs12"));
    }
    std::fs::metadata(cert).map_err(|e| t!("tls-file-read-failed", file = cert.to_string(), error = e.to_string()))?;
    let id = mysql::ClientIdentity::new(std::path::PathBuf::from(cert)).with_password(key_password.to_string());
    Ok(Some(opts.with_client_identity(Some(id))))
}

/// Trusted CA certificates from a file (any number of PEM blocks, or a single DER). An empty path means none of our own.
pub fn root_certs(path: &str) -> Result<Vec<Certificate>, String> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = read(path)?;
    let bad = |e: native_tls::Error| t!("tls-ca-bad", file = path.to_string(), error = e.to_string());
    match std::str::from_utf8(&bytes).ok().filter(|s| s.contains("-----BEGIN")) {
        Some(text) => {
            let certs: Vec<Certificate> =
                pem_blocks(text, "CERTIFICATE").iter().map(|b| Certificate::from_pem(b.as_bytes())).collect::<Result<_, _>>().map_err(bad)?;
            if certs.is_empty() {
                return Err(t!("tls-ca-empty", file = path.to_string()));
            }
            Ok(certs)
        }
        None => Ok(vec![Certificate::from_der(&bytes).map_err(bad)?]),
    }
}

/// Client certificate: a password-protected PKCS#12, or a PEM certificate with a PEM key (the key may be in the same file).
pub fn identity(tls: &TlsFiles, key_password: &str) -> Result<Option<Identity>, String> {
    let cert_path = tls.client_cert.trim();
    if cert_path.is_empty() {
        return Ok(None);
    }
    let bytes = read(cert_path)?;
    let pem = std::str::from_utf8(&bytes).ok().filter(|s| s.contains("-----BEGIN"));
    let Some(cert_pem) = pem.filter(|_| !tls.is_pkcs12()) else {
        return Identity::from_pkcs12(&bytes, key_password)
            .map(Some)
            .map_err(|e| t!("tls-pkcs12-bad", file = cert_path.to_string(), error = e.to_string()));
    };
    let certs = pem_blocks(cert_pem, "CERTIFICATE");
    if certs.is_empty() {
        return Err(t!("tls-client-cert-empty", file = cert_path.to_string()));
    }
    let key_path = Some(tls.client_key.trim()).filter(|k| !k.is_empty()).unwrap_or(cert_path);
    let key_text = String::from_utf8(read(key_path)?).map_err(|_| t!("tls-key-not-pem", file = key_path.to_string()))?;
    let key = pkcs8_pem(&key_text).map_err(|e| format!("{key_path}: {e}"))?;
    Identity::from_pkcs8(certs.join("\n").as_bytes(), key.as_bytes()).map(Some).map_err(|e| t!("tls-client-key-bad", error = e.to_string()))
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(Path::new(path)).map_err(|e| t!("tls-file-read-failed", file = path.to_string(), error = e.to_string()))
}

/// Whole PEM blocks of the requested type, header and footer included.
fn pem_blocks(text: &str, label: &str) -> Vec<String> {
    let (begin, end) = (format!("-----BEGIN {label}-----"), format!("-----END {label}-----"));
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(&begin) {
        let Some(j) = rest[i..].find(&end) else { break };
        out.push(rest[i..i + j + end.len()].to_string());
        rest = &rest[i + j + end.len()..];
    }
    out
}

/// The body of a PEM block, without headers (`Proc-Type:` etc.), in DER.
fn pem_der(block: &str) -> Result<Vec<u8>, String> {
    let body: String = block.lines().filter(|l| !l.starts_with("-----") && !l.contains(':')).map(str::trim).collect();
    B64.decode(body).map_err(|e| e.to_string())
}

/// A key in PKCS#8 PEM — the only form Windows (schannel) accepts.
/// PKCS#1 (`RSA PRIVATE KEY`) is repacked; encrypted and EC keys produce a clear error.
pub fn pkcs8_pem(text: &str) -> Result<String, String> {
    if let Some(k) = pem_blocks(text, "PRIVATE KEY").into_iter().next() {
        return Ok(k);
    }
    if !pem_blocks(text, "ENCRYPTED PRIVATE KEY").is_empty() {
        return Err(t!("tls-key-encrypted"));
    }
    if let Some(rsa) = pem_blocks(text, "RSA PRIVATE KEY").into_iter().next() {
        if rsa.contains("ENCRYPTED") {
            return Err(t!("tls-key-encrypted"));
        }
        let der = pem_der(&rsa)?;
        return Ok(to_pem("PRIVATE KEY", &pkcs1_to_pkcs8(&der)));
    }
    if !pem_blocks(text, "EC PRIVATE KEY").is_empty() {
        return Err(t!("tls-key-ec"));
    }
    Err(t!("tls-key-unknown"))
}

/// PrivateKeyInfo ::= SEQUENCE { version 0, AlgorithmIdentifier { rsaEncryption, NULL }, OCTET STRING pkcs1 }
fn pkcs1_to_pkcs8(pkcs1: &[u8]) -> Vec<u8> {
    const RSA_ALG: [u8; 15] = [0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00];
    let mut body = vec![0x02, 0x01, 0x00];
    body.extend_from_slice(&RSA_ALG);
    body.extend(der_tlv(0x04, pkcs1));
    der_tlv(0x30, &body)
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let n = content.len();
    if n < 0x80 {
        out.push(n as u8);
    } else {
        let bytes: Vec<u8> = n.to_be_bytes().into_iter().skip_while(|b| *b == 0).collect();
        out.push(0x80 | bytes.len() as u8);
        out.extend(bytes);
    }
    out.extend_from_slice(content);
    out
}

fn to_pem(label: &str, der: &[u8]) -> String {
    let b64 = B64.encode(der);
    let lines: Vec<&str> = b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    format!("-----BEGIN {label}-----\n{}\n-----END {label}-----\n", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn der_lengths_short_and_long_form() {
        assert_eq!(der_tlv(0x04, &[1, 2]), vec![0x04, 2, 1, 2]);
        let long = vec![0u8; 300];
        let t = der_tlv(0x04, &long);
        assert_eq!(&t[..4], &[0x04, 0x82, 0x01, 0x2c]);
        assert_eq!(t.len(), 304);
    }

    #[test]
    fn pem_blocks_are_found_by_label() {
        let text = "junk\n-----BEGIN CERTIFICATE-----\nAAA=\n-----END CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----\nBBB=\n-----END PRIVATE KEY-----\n-----BEGIN CERTIFICATE-----\nCCC=\n-----END CERTIFICATE-----";
        let certs = pem_blocks(text, "CERTIFICATE");
        assert_eq!(certs.len(), 2);
        assert!(certs[1].contains("CCC="));
        // "PRIVATE KEY" is not confused with "RSA PRIVATE KEY" or "ENCRYPTED PRIVATE KEY".
        assert_eq!(pem_blocks(text, "PRIVATE KEY").len(), 1);
        assert!(pem_blocks("-----BEGIN RSA PRIVATE KEY-----\nx\n-----END RSA PRIVATE KEY-----", "PRIVATE KEY").is_empty());
    }

    #[test]
    fn encrypted_and_ec_keys_are_explained() {
        assert!(pkcs8_pem("-----BEGIN ENCRYPTED PRIVATE KEY-----\nAA==\n-----END ENCRYPTED PRIVATE KEY-----").is_err());
        assert!(
            pkcs8_pem("-----BEGIN RSA PRIVATE KEY-----\nProc-Type: 4,ENCRYPTED\nDEK-Info: AES-128-CBC,00\n\nAA==\n-----END RSA PRIVATE KEY-----")
                .is_err()
        );
        assert!(pkcs8_pem("-----BEGIN EC PRIVATE KEY-----\nAA==\n-----END EC PRIVATE KEY-----").is_err());
        assert!(pkcs8_pem("no key here").is_err());
    }

    /// A PKCS#1 key and a self-signed certificate (created with openssl for the test): after repacking
    /// into PKCS#8, Windows accepts them as a client certificate.
    #[test]
    fn pkcs1_key_becomes_a_usable_client_identity() {
        let key = include_str!("testdata/client-pkcs1.key");
        let cert = include_str!("testdata/client.crt");
        let pkcs8 = pkcs8_pem(key).unwrap();
        assert!(pkcs8.starts_with("-----BEGIN PRIVATE KEY-----"));
        // The same repacking that `openssl pkcs8 -topk8 -nocrypt` does.
        // (openssl wrote the file with CRLF — compare ignoring line endings.)
        assert_eq!(pkcs8.trim(), include_str!("testdata/client-pkcs8.key").replace("\r\n", "\n").trim());
        let dir = std::env::temp_dir().join(format!("rowjoin-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (c, k) = (dir.join("c.crt"), dir.join("c.key"));
        std::fs::write(&c, cert).unwrap();
        std::fs::write(&k, key).unwrap();
        let tls = TlsFiles { client_cert: c.display().to_string(), client_key: k.display().to_string(), ..Default::default() };
        assert!(identity(&tls, "").unwrap().is_some());
        // The CA certificate is read from the same file.
        assert_eq!(root_certs(&c.display().to_string()).unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
