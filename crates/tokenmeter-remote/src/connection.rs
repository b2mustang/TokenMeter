//! What a desktop needs to know about a report server, as one line of text.
use std::fmt;
use std::net::Ipv6Addr;

use sha2::{Digest, Sha256};

const SCHEME: &str = "tokenmeter://";
const LONGEST_HOST: usize = 253;

fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<[u8; 32]> {
    let digit = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if text.len() != 64 || !text.bytes().all(digit) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

/// The secret of one person. Its `Debug` form is redacted.
#[derive(Clone, Eq, PartialEq)]
pub struct Key([u8; 32]);

impl Key {
    pub fn generate() -> Option<Self> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).ok()?;
        Some(Self(bytes))
    }

    pub fn parse(text: &str) -> Option<Self> {
        from_hex(text).map(Self)
    }

    pub fn expose(&self) -> String {
        hex(&self.0)
    }

    /// All that the server keeps. The key is random and long, so nobody can find
    /// it from this.
    pub fn digest(&self) -> String {
        hex(&Sha256::digest(self.0).into())
    }
}

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(redacted)")
    }
}

/// The SHA-256 digest of a certificate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    pub fn of(certificate: &[u8]) -> Self {
        Self(Sha256::digest(certificate).into())
    }

    pub fn parse(text: &str) -> Option<Self> {
        from_hex(text).map(Self)
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex(&self.0))
    }
}

/// A host name or an IP address, and a port.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Address {
    host: String,
    port: u16,
}

impl Address {
    pub fn new(host: &str, port: u16) -> Option<Self> {
        let name = |b: u8| b.is_ascii_alphanumeric() || b"-._".contains(&b);
        let is_name = (1..=LONGEST_HOST).contains(&host.len())
            && host.bytes().all(name)
            && host.starts_with(|c: char| c.is_ascii_alphanumeric());
        let valid = port != 0 && (is_name || host.parse::<Ipv6Addr>().is_ok());
        valid.then(|| Self {
            host: host.into(),
            port,
        })
    }

    /// Read the form that `Display` writes, such as `server:1` or `[::1]:1`.
    pub fn parse(text: &str) -> Option<Self> {
        let (host, port) = text.rsplit_once(':')?;
        let plain = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
        let address = Self::new(plain.unwrap_or(host), port.parse().ok()?)?;
        (address.to_string() == text).then_some(address)
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.host.contains(':') {
            true => write!(f, "[{}]:{}", self.host, self.port),
            false => write!(f, "{}:{}", self.host, self.port),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Connection {
    pub address: Address,
    pub certificate: Fingerprint,
    pub key: Key,
}

impl Connection {
    /// The code that an administrator gives to one person. It has the key.
    pub fn code(&self) -> String {
        let key = self.key.expose();
        format!("{SCHEME}{}/{}/{key}", self.address, self.certificate)
    }

    /// Read a code that a person pasted.
    pub fn parse(code: &str) -> Option<Self> {
        let mut parts = code.trim().strip_prefix(SCHEME)?.split('/');
        let connection = Self {
            address: Address::parse(parts.next()?)?,
            certificate: Fingerprint::parse(parts.next()?)?,
            key: Key::parse(parts.next()?)?,
        };
        parts.next().is_none().then_some(connection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_read_back_exactly_or_not_at_all() {
        let key = Key::generate().unwrap();
        for host in ["reports.example", "10.0.0.5", "fd00::5", "server_1"] {
            let connection = Connection {
                address: Address::new(host, 8443).unwrap(),
                certificate: Fingerprint::of(b"synthetic"),
                key: key.clone(),
            };
            let code = connection.code();
            assert_eq!(Connection::parse(&format!(" {code}\n")), Some(connection));
            for bad in [
                code.replace("tokenmeter:", "https:"),
                code.replace(":8443", ":0"),
                code.replace(":8443", ":08443"),
                code.replace(":8443", ""),
                code.replace(host, "user@host"),
                code.replace(host, ""),
                format!("{code}/"),
                code[..code.len() - 1].to_owned(),
                code.to_uppercase(),
            ] {
                assert_eq!(Connection::parse(&bad), None, "{bad}");
            }
        }
        assert_eq!(format!("{key:?}"), "Key(redacted)");
        assert_ne!(key.digest(), key.expose());
    }
}
