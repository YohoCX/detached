//! Addresses a machine gives of itself, and the same ones behind a forward.

use url::{Host, Url};

/// The port of an address that names the machine it was met on.
pub(super) fn own_port(url: &str) -> Option<u16> {
    let url = Url::parse(url).ok()?;
    let own = match url.host()? {
        Host::Domain(name) => name == "localhost" || name.ends_with(".localhost"),
        Host::Ipv4(ip) => ip.is_loopback() || ip.is_unspecified(),
        Host::Ipv6(ip) => ip.is_loopback() || ip.is_unspecified(),
    };
    (own && matches!(url.scheme(), "http" | "https")).then(|| url.port_or_known_default())?
}

/// `url` of a machine as it is reached through the forward on `local`.
pub(super) fn at_port(url: &str, local: u16) -> String {
    let Ok(mut at) = Url::parse(url) else {
        return url.into();
    };
    if at.domain().is_none() {
        at.set_host(Some("localhost")).ok();
    }
    at.set_port(Some(local)).ok();
    at.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_of_the_machine_itself_is_told_and_keeps_its_page_behind_a_forward() {
        for (url, port, there) in [
            (
                "http://localhost:5173/a?b=1#c",
                5173,
                "http://localhost:7000/a?b=1#c",
            ),
            ("http://127.0.0.1:80/", 80, "http://localhost:7000/"),
            ("https://[::1]:8443", 8443, "https://localhost:7000/"),
            ("http://0.0.0.0:3000/x", 3000, "http://localhost:7000/x"),
            (
                "http://shop.localhost/x",
                80,
                "http://shop.localhost:7000/x",
            ),
        ] {
            assert_eq!(own_port(url), Some(port), "{url}");
            assert_eq!(at_port(url, 7000), there);
        }
        for url in [
            "https://example.invalid:5173/",
            "http://localhost.example.invalid/",
            "http://192.168.0.7:3000/",
            "ftp://localhost/",
            "mailto:a@localhost",
            "/localhost",
        ] {
            assert_eq!(own_port(url), None, "{url}");
        }
    }
}
