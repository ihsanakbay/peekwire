//! Finds JSON Web Tokens in requests and responses and tells what they say.

use std::{
    collections::BTreeSet,
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use regex::bytes::Regex;
use serde_json::{Map, Value};

use crate::{
    proxy::Message,
    time::{clock_time, local_date},
};

/// How much of a body is searched. It is searched again whenever the detail pane changes.
const MAX_SEARCHED: usize = 1024 * 1024;
const MAX_TOKENS: usize = 20;
/// The start of the year 10000. Dates after it cannot be written the usual way.
const LAST_DATE: f64 = 253_402_300_800.;
/// The claims that are points in time.
const TIMES: [&str; 4] = ["auth_time", "exp", "iat", "nbf"];

/// Three parts of base64, of which the first two are JSON objects. Those start with `eyJ`.
pub static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"eyJ[\w-]+\.eyJ[\w-]+\.[\w-]*").unwrap());

pub struct Token {
    /// The header it was in, or the body.
    place: String,
    algorithm: String,
    claims: Map<String, Value>,
}

impl Token {
    pub fn parse(token: &[u8], place: &str) -> Option<Self> {
        let mut parts = token.split(|it| *it == b'.').map(|part| {
            let json = BASE64_URL_SAFE_NO_PAD.decode(part).ok()?;
            serde_json::from_slice::<Map<String, Value>>(&json).ok()
        });
        let (header, claims) = (parts.next()??, parts.next()??);
        Some(Self {
            place: place.to_string(),
            algorithm: header.get("alg")?.as_str()?.to_string(),
            claims,
        })
    }

    pub fn expires(&self) -> Option<SystemTime> {
        self.claims.get("exp").and_then(time)
    }

    /// Whether it was still good at `sent`, and all its claims.
    fn fields(&self, sent: SystemTime) -> impl Iterator<Item = (String, String)> {
        let status = match self.expires() {
            None => "Does not say when it expires".to_string(),
            Some(expires) if expires <= sent => {
                format!(
                    "Had expired when it was sent, at {}",
                    date_and_time(expires)
                )
            }
            Some(expires) => format!("Valid until {}", date_and_time(expires)),
        };
        let facts = [
            ("Token in", self.place.clone()),
            ("Status", status),
            ("Signature", format!("{}, not checked", self.algorithm)),
        ];
        let claims = self.claims.iter().map(|(name, value)| {
            let text = match value {
                Value::String(text) => text.clone(),
                value => value.to_string(),
            };
            let date = TIMES
                .contains(&name.as_str())
                .then(|| time(value))
                .flatten();
            let text = match date {
                Some(date) => format!("{} ({text})", date_and_time(date)),
                None => text,
            };
            (name.clone(), text)
        });
        facts
            .map(|(name, value)| (name.to_string(), value))
            .into_iter()
            .chain(claims)
    }
}

/// What the tokens in `message`, which was sent at `sent`, say.
pub fn token_fields(message: &Message, sent: SystemTime) -> Vec<(String, String)> {
    let headers = message.headers.iter();
    let headers = headers.map(|(name, value)| (name.as_str(), value.as_bytes()));
    let body = message.body.as_deref().unwrap_or_default();
    let body = ("body", &body[..body.len().min(MAX_SEARCHED)]);
    let mut seen = BTreeSet::new();
    headers
        .chain([body])
        .flat_map(|(place, text)| TOKEN.find_iter(text).map(move |it| (place, it.as_bytes())))
        .filter(|(_, token)| seen.insert(*token))
        .filter_map(|(place, token)| Token::parse(token, place))
        .take(MAX_TOKENS)
        .flat_map(|it| it.fields(sent).collect::<Vec<_>>())
        .collect()
}

fn time(seconds: &Value) -> Option<SystemTime> {
    let seconds = seconds.as_f64().filter(|it| *it < LAST_DATE)?;
    UNIX_EPOCH.checked_add(Duration::try_from_secs_f64(seconds).ok()?)
}

fn date_and_time(time: SystemTime) -> String {
    // Without the milliseconds.
    format!("{} {}", local_date(time), &clock_time(time)[..8])
}

#[cfg(test)]
mod tests {
    use hudsucker::hyper::{
        HeaderMap,
        header::{AUTHORIZATION, COOKIE},
    };

    use super::*;

    const EXPIRES: u64 = 1_766_480_592;

    fn token(header: &str, claims: &str) -> String {
        let [header, claims] = [header, claims].map(|it| BASE64_URL_SAFE_NO_PAD.encode(it));
        format!("{header}.{claims}.c2lnbmF0dXJl")
    }

    fn message(authorization: String, body: String) -> Message {
        let headers = [
            (AUTHORIZATION, authorization.parse().unwrap()),
            (COOKIE, "a=1".parse().unwrap()),
        ];
        Message {
            headers: HeaderMap::from_iter(headers),
            body: Some(body.into()),
            is_arriving: false,
        }
    }

    fn value<'a>(fields: &'a [(String, String)], name: &str) -> &'a str {
        &fields.iter().find(|it| it.0 == name).unwrap().1
    }

    #[test]
    fn tells_what_a_token_says() {
        let claims = format!(r#"{{"sub":"7","exp":{EXPIRES},"admin":true}}"#);
        let token = token(r#"{"alg":"HS256"}"#, &claims);
        let message = message(
            format!("Bearer {token}"),
            format!(r#"{{"again":"{token}"}}"#),
        );
        let before = UNIX_EPOCH + Duration::from_secs(EXPIRES - 1);

        let fields = token_fields(&message, before);

        // The one in the body is the same.
        assert_eq!(fields.iter().filter(|it| it.0 == "Token in").count(), 1);
        assert_eq!(value(&fields, "Token in"), "authorization");
        assert!(value(&fields, "Status").starts_with("Valid until 2025-12-23 "));
        assert_eq!(value(&fields, "sub"), "7");
        assert_eq!(value(&fields, "admin"), "true");
        assert!(value(&fields, "exp").ends_with(&format!("({EXPIRES})")));

        let fields = token_fields(&message, before + Duration::from_secs(1));
        assert!(value(&fields, "Status").starts_with("Had expired"));
    }

    #[test]
    fn leaves_out_what_only_looks_like_a_token() {
        let odd = token(r#"{"alg":"HS256"}"#, r#"{"exp":1e300}"#);
        let texts = ["eyJhbGciOi.eyJub3Q.x", "Bearer abc"].map(String::from);
        for text in texts {
            assert!(token_fields(&message(text, String::new()), UNIX_EPOCH).is_empty());
        }
        let fields = token_fields(&message("none".into(), odd), UNIX_EPOCH);
        assert_eq!(value(&fields, "Token in"), "body");
        assert_eq!(value(&fields, "Status"), "Does not say when it expires");
    }
}
