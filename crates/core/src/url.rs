//! Connection strings (`scheme://user:password@hosts/…`).

/// The user and password of a connection string, encoded as drivers expect them.
///
/// A password is often pasted as it is (`p%a,ss`), while drivers want it percent-encoded
/// (`p%25a%2Css`): an unencoded `%` is read as an escape, which either fails or turns into a
/// different character, and the login is refused. Each part is decoded when it is a valid
/// encoding of readable text, and taken literally otherwise; then it is encoded again. So both
/// the raw and the encoded forms reach the server as the same password.
pub fn encode_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    // The password may contain `@`, `/` or `?`: the hosts begin after the last `@`.
    let Some(at) = rest.rfind('@') else {
        return url.to_owned();
    };
    let (userinfo, hosts) = (&rest[..at], &rest[at + 1..]);
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user, Some(password)),
        None => (userinfo, None),
    };
    let part = |text: &str| encode(&percent_decode(text).unwrap_or_else(|| text.to_owned()));
    match password {
        Some(password) => format!("{scheme}://{}:{}@{hosts}", part(user), part(password)),
        None => format!("{scheme}://{}@{hosts}", part(user)),
    }
}

/// `None` if `text` is not a valid percent-encoding of text without control characters.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).ok()?;
    (!decoded.chars().any(char::is_control)).then_some(decoded)
}

/// Percent-encodes everything but letters, digits and `-._~`.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_with_special_characters_raw_or_encoded() {
        let encoded = "mongodb://oscar:ab%2512%2Ccd@db.example:27017/tienda?authSource=admin";
        // Pasted as it is, or already encoded: the same password reaches the driver.
        assert_eq!(
            encode_userinfo("mongodb://oscar:ab%12,cd@db.example:27017/tienda?authSource=admin"),
            encoded
        );
        assert_eq!(encode_userinfo(encoded), encoded);
        assert_eq!(
            encode_userinfo("mongodb://oscar:ab%,cd@db.example/"),
            "mongodb://oscar:ab%25%2Ccd@db.example/"
        );
        // An `@` in the password: the hosts begin after the last one.
        assert_eq!(
            encode_userinfo("mongodb+srv://ana:p@ss/w?rd@cluster.example/"),
            "mongodb+srv://ana:p%40ss%2Fw%3Frd@cluster.example/"
        );
        // The same for PostgreSQL and Redis, also with an empty user.
        assert_eq!(
            encode_userinfo("postgresql://ana:p%,x@h:5432/d"),
            "postgresql://ana:p%25%2Cx@h:5432/d"
        );
        assert_eq!(
            encode_userinfo("redis://:p%,x@h:6379"),
            "redis://:p%25%2Cx@h:6379"
        );
        // Without user, nothing changes.
        assert_eq!(
            encode_userinfo("mongodb://localhost:27017/tienda"),
            "mongodb://localhost:27017/tienda"
        );
    }
}
