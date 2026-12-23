//! `postgresql://`, `mysql://` and `mariadb://` connection URLs, read into
//! the connection sheet's fields.
//!
//! `postgres[ql]://[user[:password]@][host][:port][/database][?param=value&…]`
//! with percent-encoding anywhere, `[…]` around an IPv6 host, and the
//! parameters `sslmode`, `sslrootcert`, `sslcert`, `sslkey`, `host`, `port`,
//! `user`, `password` and `dbname`. Others are ignored. A MySQL URL has the
//! same shape, and its TLS parameters are `ssl-mode`, `ssl-ca`, `ssl-cert`
//! and `ssl-key`, as the MySQL client spells them.

use super::{Engine, TlsMode};

/// What a URL says; a part it leaves out is `None`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UrlParts {
    /// The engine the scheme names.
    pub engine: Option<Engine>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
    pub tls_mode: Option<TlsMode>,
    pub ca_file: Option<String>,
    pub cert_file: Option<String>,
    pub key_file: Option<String>,
}

/// Reads `text` as a connection URL; the error says what is wrong with it.
pub fn parse(text: &str) -> Result<UrlParts, String> {
    let text = text.trim();
    let schemes = [
        ("postgresql://", Engine::Postgres),
        ("postgres://", Engine::Postgres),
        ("mysql://", Engine::MySql),
        ("mariadb://", Engine::MariaDb),
    ];
    let (engine, rest) = schemes
        .iter()
        .find_map(|(scheme, engine)| {
            text.get(..scheme.len())
                .filter(|start| start.eq_ignore_ascii_case(scheme))
                .map(|_| (*engine, &text[scheme.len()..]))
        })
        .ok_or("A connection URL starts with postgresql://, mysql:// or mariadb://.")?;

    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let mut parts = UrlParts {
        engine: Some(engine),
        ..UrlParts::default()
    };

    // The last `@` ends the user info, as passwords may hold an encoded one.
    let (userinfo, hostport) = match authority.rfind('@') {
        Some(at) => (Some(&authority[..at]), &authority[at + 1..]),
        None => (None, authority),
    };
    if let Some(userinfo) = userinfo {
        let (user, password) = match userinfo.split_once(':') {
            Some((user, password)) => (user, Some(password)),
            None => (userinfo, None),
        };
        parts.user = non_empty(decode(user)?);
        parts.password = password.map(decode).transpose()?;
    }

    let (host, port) = if let Some(bracketed) = hostport.strip_prefix('[') {
        let (host, after) = bracketed
            .split_once(']')
            .ok_or("An IPv6 host needs its closing ].")?;
        (host.to_string(), after.strip_prefix(':'))
    } else if hostport.contains(',') {
        return Err("Only one host is supported.".to_string());
    } else {
        match hostport.split_once(':') {
            Some((host, port)) => (decode(host)?, Some(port)),
            None => (decode(hostport)?, None),
        }
    };
    parts.host = non_empty(host);
    parts.port = port
        .filter(|port| !port.is_empty())
        .map(read_port)
        .transpose()?;
    parts.database = non_empty(decode(path)?);

    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = decode(value)?;
        match decode(key)?.as_str() {
            "sslmode" => parts.tls_mode = Some(tls_mode(&value)?),
            "ssl-mode" => parts.tls_mode = Some(mysql_ssl_mode(&value)?),
            "sslrootcert" | "ssl-ca" => parts.ca_file = non_empty(value),
            "sslcert" | "ssl-cert" => parts.cert_file = non_empty(value),
            "sslkey" | "ssl-key" => parts.key_file = non_empty(value),
            "host" => parts.host = non_empty(value),
            "port" => parts.port = Some(read_port(&value)?),
            "user" => parts.user = non_empty(value),
            "password" => parts.password = Some(value),
            "dbname" => parts.database = non_empty(value),
            _ => {}
        }
    }
    Ok(parts)
}

fn non_empty(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn read_port(text: &str) -> Result<u16, String> {
    text.parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or_else(|| format!("“{text}” isn't a port."))
}

/// libpq's `sslmode`s, as the sheet's TLS modes. `allow` tries plaintext
/// first, which no mode here does, so it reads as Prefer; `verify-ca` reads
/// as Verify full, which checks the host name too.
fn tls_mode(value: &str) -> Result<TlsMode, String> {
    Ok(match value {
        "disable" => TlsMode::Disable,
        "allow" | "prefer" => TlsMode::Prefer,
        "require" => TlsMode::Require,
        "verify-ca" | "verify-full" => TlsMode::VerifyFull,
        other => return Err(format!("“{other}” isn't an sslmode.")),
    })
}

/// The MySQL client's `--ssl-mode`s, as the sheet's TLS modes; Verify CA
/// reads as Verify full, which checks the host name too.
fn mysql_ssl_mode(value: &str) -> Result<TlsMode, String> {
    Ok(match value.to_ascii_uppercase().as_str() {
        "DISABLED" => TlsMode::Disable,
        "PREFERRED" => TlsMode::Prefer,
        "REQUIRED" => TlsMode::Require,
        "VERIFY_CA" | "VERIFY_IDENTITY" => TlsMode::VerifyFull,
        _ => return Err(format!("“{value}” isn't an ssl-mode.")),
    })
}

/// Undoes `%XX` escapes. `+` stays a plus, as in libpq.
fn decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = text
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
                .ok_or_else(|| format!("“{text}” has a broken % escape."))?;
            out.push(hex);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("“{text}” isn't UTF-8 once decoded."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_urls_name_their_engine_and_tls() {
        let parts = parse("mysql://ada:s3cr%40t@db.example.com:3307/shop?ssl-mode=VERIFY_IDENTITY&ssl-ca=%2Fca.pem").unwrap();
        assert_eq!(parts.engine, Some(Engine::MySql));
        assert_eq!(parts.host.as_deref(), Some("db.example.com"));
        assert_eq!(parts.port, Some(3307));
        assert_eq!(parts.password.as_deref(), Some("s3cr@t"));
        assert_eq!(parts.database.as_deref(), Some("shop"));
        assert_eq!(parts.tls_mode, Some(TlsMode::VerifyFull));
        assert_eq!(parts.ca_file.as_deref(), Some("/ca.pem"));
        assert_eq!(
            parse("MariaDB://me@h").unwrap().engine,
            Some(Engine::MariaDb)
        );
        assert_eq!(
            parse("postgres://h").unwrap().engine,
            Some(Engine::Postgres)
        );
        assert!(parse("mysql://h?ssl-mode=sometimes").is_err());
    }

    #[test]
    fn a_full_url_fills_every_part() {
        let parts = parse(
            "postgresql://ada:p%40ss%3Aword@db.example.com:6543/billing%20prod\
             ?sslmode=verify-full&sslrootcert=~/ca.pem&application_name=x",
        )
        .unwrap();
        assert_eq!(
            parts,
            UrlParts {
                engine: Some(Engine::Postgres),
                host: Some("db.example.com".into()),
                port: Some(6543),
                user: Some("ada".into()),
                password: Some("p@ss:word".into()),
                database: Some("billing prod".into()),
                tls_mode: Some(TlsMode::VerifyFull),
                ca_file: Some("~/ca.pem".into()),
                cert_file: None,
                key_file: None,
            }
        );
    }

    #[test]
    fn short_urls_leave_parts_out() {
        let parts = parse("postgres://localhost").unwrap();
        assert_eq!(parts.host.as_deref(), Some("localhost"));
        assert_eq!((parts.port, parts.user, parts.database), (None, None, None));
        let parts = parse("POSTGRES://me@/app").unwrap();
        assert_eq!(parts.host, None);
        assert_eq!(parts.user.as_deref(), Some("me"));
        assert_eq!(parts.database.as_deref(), Some("app"));
        // An empty password is still one.
        assert_eq!(
            parse("postgres://me:@h").unwrap().password.as_deref(),
            Some("")
        );
    }

    #[test]
    fn ipv6_hosts_and_parameters_work() {
        let parts = parse("postgresql://[::1]:5433/?dbname=app&user=me&sslmode=require").unwrap();
        assert_eq!(parts.host.as_deref(), Some("::1"));
        assert_eq!(parts.port, Some(5433));
        assert_eq!(parts.database.as_deref(), Some("app"));
        assert_eq!(parts.user.as_deref(), Some("me"));
        assert_eq!(parts.tls_mode, Some(TlsMode::Require));
    }

    #[test]
    fn mistakes_say_what_is_wrong() {
        assert!(parse("mongodb://h/db")
            .unwrap_err()
            .contains("postgresql://"));
        assert!(parse("postgres://h:99999/db").unwrap_err().contains("port"));
        assert!(parse("postgres://h/db?sslmode=maybe")
            .unwrap_err()
            .contains("sslmode"));
        assert!(parse("postgres://h1,h2/db")
            .unwrap_err()
            .contains("one host"));
        assert!(parse("postgres://h/%zz").unwrap_err().contains("% escape"));
    }
}
