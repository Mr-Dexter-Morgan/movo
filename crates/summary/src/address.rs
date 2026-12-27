//! The address of a server. Compared by its origin (scheme, host, port): a key and the user's consent belong to one.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadAddress {
    /// not an address, or with a user name, a question or a fragment in it
    Unreadable,
    /// `http` to another computer: everybody on the way could read the text and the key
    NotSecure,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    scheme: &'static str,
    host: String,
    port: u16,
    /// starts with `/`, never ends with it; "" for none
    path: String,
}

const LONGEST: usize = 200;

impl Address {
    /// What the user typed. Without a scheme it is `http` on this PC and `https` elsewhere; without a path, `/v1`.
    pub fn parse(typed: &str) -> Result<Address, BadAddress> {
        let t = typed.trim();
        if t.is_empty() || t.chars().count() > LONGEST || t.contains(['?', '#', '@', '\\']) || !t.chars().all(|c| c.is_ascii_graphic()) {
            return Err(BadAddress::Unreadable);
        }
        let (scheme, rest) = match t.split_once("://") {
            Some((s, r)) if s.eq_ignore_ascii_case("https") => (Some("https"), r),
            Some((s, r)) if s.eq_ignore_ascii_case("http") => (Some("http"), r),
            Some(_) => return Err(BadAddress::Unreadable),
            None => (None, t),
        };
        let (place, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
        let port_at = if place.starts_with('[') { place.find(']').ok_or(BadAddress::Unreadable)? + 1 } else { place.find(':').unwrap_or(place.len()) };
        let (host, port) = place.split_at(port_at);
        let host = host.to_ascii_lowercase();
        let named = !host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c));
        let v6 = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok());
        if !named && !v6 {
            return Err(BadAddress::Unreadable);
        }
        let local = here(&host);
        let scheme = scheme.unwrap_or(if local { "http" } else { "https" });
        let port = match port.strip_prefix(':') {
            Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => p.parse().ok().filter(|p| *p > 0).ok_or(BadAddress::Unreadable)?,
            None if port.is_empty() => if scheme == "https" { 443 } else { 80 },
            _ => return Err(BadAddress::Unreadable),
        };
        if scheme == "http" && !local {
            return Err(BadAddress::NotSecure);
        }
        if path.split('/').any(|p| p == "." || p == "..") {
            return Err(BadAddress::Unreadable);
        }
        let path = path.trim_end_matches('/');
        let path = path.strip_suffix("/chat/completions").unwrap_or(path);
        Ok(Address { scheme, host, port, path: if path.is_empty() { "/v1".into() } else { path.into() } })
    }

    pub fn origin(&self) -> String {
        let usual = if self.scheme == "https" { 443 } else { 80 };
        let port = if self.port == usual { String::new() } else { format!(":{}", self.port) };
        format!("{}://{}{port}", self.scheme, self.host)
    }

    /// The host, with the port when it is not the usual one.
    pub fn host(&self) -> String {
        self.origin().split_once("://").map(|(_, h)| h.to_string()).unwrap_or_default()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// On this PC. Says nothing of where a program there sends the text on.
    pub fn local(&self) -> bool {
        here(&self.host)
    }

    /// `path` under the address («/models»).
    pub(crate) fn at(&self, path: &str) -> String {
        format!("{}{}{path}", self.origin(), self.path)
    }

    /// `path` from the root of the same origin.
    pub(crate) fn root(&self, path: &str) -> String {
        self.origin() + path
    }
}

impl std::fmt::Display for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.at(""))
    }
}

fn here(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost") || host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).and_then(|h| h.parse::<std::net::Ipv6Addr>().ok()).is_some_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_as_it_is_meant() {
        for (typed, full, origin, local) in [
            ("https://Example.com", "https://example.com/v1", "https://example.com", false),
            (" example.com:8443/api/v1/ ", "https://example.com:8443/api/v1", "https://example.com:8443", false),
            ("https://example.com:443/v1/chat/completions", "https://example.com/v1", "https://example.com", false),
            ("localhost:1234", "http://localhost:1234/v1", "http://localhost:1234", true),
            ("HTTP://127.0.0.1:4000/v1", "http://127.0.0.1:4000/v1", "http://127.0.0.1:4000", true),
            ("http://[::1]:8080", "http://[::1]:8080/v1", "http://[::1]:8080", true),
            ("https://127.0.0.1", "https://127.0.0.1/v1", "https://127.0.0.1", true),
        ] {
            let a = Address::parse(typed).unwrap();
            assert_eq!((a.to_string().as_str(), a.origin().as_str(), a.local()), (full, origin, local), "{typed}");
            assert_eq!(Address::parse(&a.to_string()), Ok(a), "read again it is the same");
        }
    }

    #[test]
    fn what_could_lead_elsewhere_is_refused() {
        for bad in ["", "https://", "ftp://a.com", "https://user@a.com", "https://user:pass@a.com", "https://a.com?x=1", "https://a.com/#x", "https://a.com:0", "https://a.com:70000", "https://a.com:", "https://a.com:80a", "https://a.com\\@b.com", "https://a b.com", "https://приклад.укр", "https://a.com/../x", "https://[::1", "file:///C:/x"] {
            assert_eq!(Address::parse(bad), Err(BadAddress::Unreadable), "{bad}");
        }
        assert_eq!(Address::parse(&format!("https://a.com/{}", "x".repeat(200))), Err(BadAddress::Unreadable));
        for open in ["http://a.com", "http://192.168.1.5:1234", "http://localhost.a.com", "http://127.0.0.1.a.com", "http://0.0.0.0:1234", "http://[::2]"] {
            assert_eq!(Address::parse(open), Err(BadAddress::NotSecure), "{open}");
        }
    }
}
