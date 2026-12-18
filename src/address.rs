//! The public address of the server: where the readers open it from outside.

use reqwest::Url;

pub struct Address {
    /// The scheme, the name and a port that is not the usual one, such as
    /// `https://reader.example`. A link is this and a path.
    pub origin: String,
    /// The name alone, in small letters, as a request names the server.
    pub name: String,
    /// Whether the readers come over HTTPS. A device then shows the token of
    /// its session over HTTPS only.
    pub secure: bool,
}

impl Address {
    pub fn parse(text: &str) -> Result<Address, String> {
        let url = Url::parse(text).map_err(|e| format!("{text} is not an address: {e}"))?;
        let secure = match url.scheme() {
            "https" => true,
            "http" => false,
            _ => return Err(format!("{text} is not an http or https address")),
        };
        let bare = url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none();
        let name = match url.host_str() {
            Some(name) if bare => name,
            _ => return Err(format!("{text} is more than a scheme, a name and a port")),
        };
        Ok(Address {
            origin: url.origin().ascii_serialization(),
            name: name.to_string(),
            secure,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_a_scheme_a_name_and_a_port() {
        let address = Address::parse("https://Reader.Example/").unwrap();
        assert_eq!(address.origin, "https://reader.example");
        assert_eq!(address.name, "reader.example");
        assert!(address.secure);

        let address = Address::parse("http://reader.example:8080").unwrap();
        assert_eq!(address.origin, "http://reader.example:8080");
        assert!(!address.secure);

        for text in [
            "reader.example",
            "ftp://reader.example",
            "https://reader.example/reader",
            "https://reader.example/?page=1",
            "https://someone@reader.example",
        ] {
            assert!(Address::parse(text).is_err(), "{text}");
        }
    }
}
