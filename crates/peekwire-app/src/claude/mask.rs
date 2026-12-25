//! Takes passwords, tokens and the like out of what Claude sees.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

use crate::{
    exchanges::jwt::{self, Token},
    time::utc_time,
};

const HIDDEN: &str = "[hidden]";
/// What the name of a secret has in it, in lowercase and without separators.
const SECRETS: [&str; 20] = [
    "accesskey",
    "apikey",
    "assertion",
    "authoriz",
    "cookie",
    "credential",
    "csrf",
    "jwt",
    "nonce",
    "otp",
    "passcode",
    "passphrase",
    "passwd",
    "password",
    "privatekey",
    "pwd",
    "secret",
    "session",
    "signature",
    "token",
];
/// Names that are too short to look for inside of others.
const SHORT_SECRETS: [&str; 5] = ["auth", "codeverifier", "pin", "sid", "xauth"];

static JWT: LazyLock<Regex> = LazyLock::new(|| Regex::new(jwt::TOKEN.as_str()).unwrap());
static CREDENTIALS_IN_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"://[^/\s@]+@").unwrap());
/// `Bearer abc`, in a header or anywhere else.
static SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer|basic|digest)\s+([\w.~+/=-]{6,})").unwrap());
/// The name of a field of a query, a form, a cookie, a header, or of JSON that is cut off or
/// damaged.
static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([\w.%\[\]-]+)["']?\s*[=:]\s*"#).unwrap());
/// What follows it. The end of a text in quotes can be missing.
static VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(?:"(?:[^"\\]|\\.)*"?|'[^']*'?|\[[^\]]*\]?|[^\s&"'<>;,}\]]+)"#).unwrap()
});
static ELEMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<([\w:.-]+)([^<>]*)>([^<]+)</").unwrap());

pub fn is_secret(name: &str) -> bool {
    let name: String = name
        .chars()
        .filter(|it| it.is_alphanumeric())
        .map(|it| it.to_ascii_lowercase())
        .collect();
    SHORT_SECRETS.contains(&name.as_str()) || SECRETS.iter().any(|it| name.contains(it))
}

/// The value of a header or of another field with a name.
pub fn field(name: &str, value: &str) -> String {
    if !is_secret(name) {
        return text(value);
    }
    // Which kind it is and when it expires helps, and gives nothing away.
    let masked = tokens(value);
    if let Some((scheme, rest)) = masked.split_once(' ')
        && scheme.chars().all(char::is_alphabetic)
    {
        let is_token = rest.starts_with("[JWT") && rest.ends_with(']');
        return format!("{scheme} {}", if is_token { rest } else { HIDDEN });
    }
    let is_token = masked.starts_with("[JWT") && masked.ends_with(']');
    if is_token { masked } else { HIDDEN.to_string() }
}

/// Text of any kind, such as an address or a body.
pub fn text(text: &str) -> String {
    let text = tokens(text);
    let text = CREDENTIALS_IN_URL.replace_all(&text, format!("://{HIDDEN}@"));
    let text = SCHEME.replace_all(&text, |found: &Captures| {
        // An ordinary word can follow too, as in “basic training”.
        let is_word = found[2].chars().all(|it| it.is_ascii_lowercase());
        match is_word {
            true => found[0].to_string(),
            false => format!("{} {HIDDEN}", &found[1]),
        }
    });
    let text = ELEMENT.replace_all(&text, |found: &Captures| match is_secret(&found[1]) {
        true => format!("<{}{}>{HIDDEN}</", &found[1], &found[2]),
        false => found[0].to_string(),
    });
    fields(&text)
}

/// Hides the values of the fields with secret names.
fn fields(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = NAME.captures(rest) {
        let end = found.get_match().end();
        masked += &rest[..found.get_match().start()];
        // What a login hands over, and the keys and signatures of an address. Elsewhere these are
        // an error's code or the name of a setting, which helps.
        let is_login_code = ["code", "key", "sig"].contains(&&found[1])
            && found[0].ends_with('=')
            && (masked.is_empty() || masked.ends_with(['?', '&']));
        masked += &found[0];
        rest = &rest[end..];
        // Another field can begin in the value of one that is not secret, such as in an address.
        let is_done = ["[hidden]", "[JWT"].iter().any(|it| rest.starts_with(it));
        if (is_secret(&found[1]) || is_login_code)
            && !is_done
            && let Some(value) = VALUE.find(rest)
        {
            masked += HIDDEN;
            rest = &rest[value.end()..];
        }
    }
    masked + rest
}

/// A body, formatted if it is JSON.
pub fn body(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(mut value) if value.is_object() || value.is_array() => {
            json(&mut value, false);
            format!("{value:#}")
        }
        _ => text(body),
    }
}

fn json(value: &mut Value, is_hidden: bool) {
    match value {
        Value::Object(fields) => {
            // As in `{"name": "password", "value": "…"}`.
            let names = ["name", "key"].into_iter().filter_map(|it| fields.get(it));
            let is_named = names.filter_map(Value::as_str).any(is_secret);
            for (name, value) in fields {
                let is_value = is_named && name == "value";
                json(value, is_hidden || is_value || is_secret(name));
            }
        }
        Value::Array(values) => values.iter_mut().for_each(|it| json(it, is_hidden)),
        Value::String(content) if is_hidden => *content = field("secret", content),
        Value::Number(_) if is_hidden => *value = HIDDEN.into(),
        // It can have JSON of its own in it.
        Value::String(content) => *content = self::body(content),
        _ => {}
    }
}

/// Replaces every JSON Web Token with when it expires.
fn tokens(text: &str) -> String {
    let replaced = JWT.replace_all(text, |found: &Captures| {
        let expires = Token::parse(found[0].as_bytes(), "").and_then(|it| it.expires());
        match expires {
            Some(expires) => format!("[JWT, expires {}]", utc_time(expires)),
            None => "[JWT]".to_string(),
        }
    });
    replaced.into_owned()
}

#[cfg(test)]
mod tests {
    use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};

    use super::*;

    fn token() -> String {
        let [header, claims] = [r#"{"alg":"HS256"}"#, r#"{"sub":"7","exp":1766480592}"#]
            .map(|it| BASE64_URL_SAFE_NO_PAD.encode(it));
        format!("{header}.{claims}.c2lnbmF0dXJl")
    }

    #[test]
    fn hides_secret_headers() {
        assert_eq!(field("Authorization", "Bearer abc"), "Bearer [hidden]");
        assert_eq!(field("X-Api-Key", "abc"), "[hidden]");
        assert_eq!(field("set-cookie", "a=1; Path=/"), "[hidden]");
        assert_eq!(field("accept", "text/html"), "text/html");
        assert_eq!(field("x-author", "Ada"), "Ada");
        assert_eq!(
            field("authorization", &format!("Bearer {}", token())),
            "Bearer [JWT, expires 2025-12-23T09:03:12.000Z]"
        );
        assert_eq!(field("cookie", &format!("a=1; b={}", token())), "[hidden]");
    }

    #[test]
    fn hides_secrets_in_addresses_and_forms() {
        assert_eq!(
            text("https://ada:pw@example.com/cb?code=abc&page=2&access_token=x%2Fy#top"),
            "https://[hidden]@example.com/cb?code=[hidden]&page=2&access_token=[hidden]"
        );
        assert_eq!(
            text("https://maps.example.com/api?key=AIzaSyA1&zoom=2&sig=abc"),
            "https://maps.example.com/api?key=[hidden]&zoom=2&sig=[hidden]"
        );
        assert_eq!(text(r#"{"key": "theme"}"#), r#"{"key": "theme"}"#);
        assert_eq!(
            text("user=ada&user%5Bpassword%5D=hunter2"),
            "user=ada&user%5Bpassword%5D=[hidden]"
        );
        assert_eq!(
            text(&format!("https://example.com/verify/{}/now", token())),
            "https://example.com/verify/[JWT, expires 2025-12-23T09:03:12.000Z]/now"
        );
    }

    #[test]
    fn hides_secrets_in_json() {
        let secret = r#"{
            "user": {"name": "Ada", "passwordHash": "s3cret-1"},
            "pin": 1234,
            "tokens": ["s3cret-2", {"value": "s3cret-3"}],
            "fields": [{"name": "password", "value": "s3cret-4"}],
            "embedded": "{\"client_secret\": \"s3cret-5\", \"page\": 2}",
            "link": "https://example.com/?token=s3cret-6",
            "log": "sent Bearer s3cret-7",
            "error": {"code": 40}
        }"#;

        let masked = body(secret);

        assert!(!masked.contains("s3cret"), "{masked}");
        assert!(!masked.contains("1234"), "{masked}");
        assert!(masked.contains(r#""name": "Ada""#), "{masked}");
        assert!(masked.contains(r#"\"page\": 2"#), "{masked}");
        assert!(masked.contains(r#""code": 40"#), "{masked}");
    }

    #[test]
    fn hides_secrets_in_text_that_is_no_json() {
        for damaged in [
            r#"{"password": "s3cret"#,
            r#"{"password": "a \" s3cret", "#,
            r#"{"a": 1} {"api_key": "s3cret"}"#,
            r#"{"tokens": ["a", "s3cret"], "#,
            "<login><password kind=\"plain\">s3cret</password></login>",
            "Authorization: Basic S3cret==",
            "password: s3cret",
        ] {
            let masked = body(damaged);
            assert!(!masked.to_lowercase().contains("s3cret"), "{masked}");
        }
        assert_eq!(body("basic training: page=2"), "basic training: page=2");
    }
}
