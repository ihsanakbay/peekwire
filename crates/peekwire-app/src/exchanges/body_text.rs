//! Turns captured bodies into text for the detail view.

use std::{borrow::Cow, str};

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use hudsucker::hyper::{HeaderMap, header::CONTENT_TYPE};
use rune_kit::FoldRange;

/// Every fold has a button, and thousands of them slow the window down.
const MAX_FOLDS: usize = 500;

pub struct BodyText {
    pub text: String,
    pub is_json: bool,
}

/// `charset` is the one from [`charset`], for a body that has headers.
pub fn body_text(body: &[u8], charset: Option<&'static Encoding>) -> BodyText {
    match decode(body, charset) {
        Some(text) => match format_json(&text) {
            Some(text) => BodyText {
                text,
                is_json: true,
            },
            None => plain(text),
        },
        None => plain(format!("Binary data, {}", format_size(body.len()))),
    }
}

/// The charset that the content type names, when it is another one than UTF-8.
pub fn charset(headers: &HeaderMap) -> Option<&'static Encoding> {
    let kind = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    let label = kind.split(';').skip(1).find_map(|it| {
        let (name, label) = it.split_once('=')?;
        let is_charset = name.trim().eq_ignore_ascii_case("charset");
        is_charset.then(|| label.trim().trim_matches('"'))
    })?;
    Encoding::for_label(label.as_bytes()).filter(|it| *it != UTF_8)
}

/// The text of `body`, or `None` when it is not text.
pub fn decode<'a>(body: &'a [u8], charset: Option<&'static Encoding>) -> Option<Cow<'a, str>> {
    let is_utf16 = |it: &&'static Encoding| [UTF_16LE, UTF_16BE].contains(it);
    let marked = || Encoding::for_bom(body).map(|it| it.0);
    // Comes first, because UTF-16 can pass for UTF-8 with empty characters in it.
    let utf16 = charset
        .filter(is_utf16)
        .or_else(|| marked().filter(is_utf16));
    // Many servers name another charset than the one they use, so UTF-8 comes before the rest.
    if utf16.is_none()
        && let Ok(text) = str::from_utf8(body)
    {
        return Some(Cow::Borrowed(text));
    }
    let (text, _, has_errors) = utf16.or(charset)?.decode(body);
    (!has_errors).then_some(text)
}

pub fn plain(text: impl Into<String>) -> BodyText {
    BodyText {
        text: text.into(),
        is_json: false,
    }
}

pub fn header_fields(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes());
            (name.to_string(), value.into_owned())
        })
        .collect()
}

/// One `name: value` per line.
pub fn fields_text(fields: &[(String, String)]) -> String {
    let lines: Vec<_> = fields
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    lines.join("\n")
}

/// The decoded `name=value` pairs of a URL's query.
pub fn query_fields(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode_query(name), decode_query(value))
        })
        .collect()
}

fn decode_query(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        let escaped = match (first, tail) {
            (b'%', [high, low, ..]) => hex_digit(*high).zip(hex_digit(*low)),
            _ => None,
        };
        match (first, escaped) {
            (_, Some((high, low))) => {
                bytes.push(high << 4 | low);
                rest = &tail[2..];
            }
            (b'+', None) => bytes.push(b' '),
            (byte, None) => bytes.push(*byte),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex_digit(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|digit| digit as u8)
}

pub fn format_size(bytes: usize) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

/// Indents `text`, or returns `None` when it is not JSON.
///
/// Only whitespace changes. Printing a parsed `Value` would reorder keys and rewrite numbers,
/// hiding what was really on the wire.
fn format_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text).ok()?;

    let mut output = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = text.chars().peekable();

    while let Some(char) = chars.next() {
        if in_string {
            output.push(char);
            match char {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match char {
            '"' => {
                in_string = true;
                output.push(char);
            }
            '{' | '[' => {
                output.push(char);
                while chars.next_if(|next| next.is_ascii_whitespace()).is_some() {}
                if let Some(close) = chars.next_if(|next| matches!(next, '}' | ']')) {
                    output.push(close);
                } else {
                    depth += 1;
                    new_line(&mut output, depth);
                }
            }
            '}' | ']' => {
                depth -= 1;
                new_line(&mut output, depth);
                output.push(char);
            }
            ',' => {
                output.push(char);
                new_line(&mut output, depth);
            }
            ':' => output.push_str(": "),
            _ if char.is_ascii_whitespace() => {}
            _ => output.push(char),
        }
    }
    Some(output)
}

/// The objects and arrays in the text that `format_json` made. Their last line stays in sight.
/// Leaves out the innermost levels when there would be too many.
pub fn json_folds(text: &str) -> Vec<FoldRange> {
    let mut levels: Vec<Vec<FoldRange>> = Vec::new();
    let mut open = Vec::new();
    for (line, content) in text.lines().enumerate() {
        // A string cannot be mistaken for one of these: it has quotes around it.
        if content.trim_start().starts_with(['}', ']'])
            && let Some(start) = open.pop()
        {
            levels[open.len()].push(FoldRange::expanded(start, line - 1));
        }
        if content.ends_with(['{', '[']) {
            open.push(line);
            levels.resize_with(levels.len().max(open.len()), Vec::new);
        }
    }
    let mut len = 0;
    levels
        .into_iter()
        .take_while(|level| {
            len += level.len();
            len <= MAX_FOLDS
        })
        .flatten()
        .collect()
}

fn new_line(output: &mut String, depth: usize) {
    output.push('\n');
    output.push_str(&"  ".repeat(depth));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indents_json() {
        let body = body_text(br#"{"b":[1, 2],"a":{},"c":[ ]}"#, None);

        assert!(body.is_json);
        assert_eq!(
            body.text,
            "{\n  \"b\": [\n    1,\n    2\n  ],\n  \"a\": {},\n  \"c\": []\n}"
        );
    }

    #[test]
    fn folds_objects_and_arrays() {
        let body = body_text(br#"{"b":[1, 2],"a":{},"s":"{","c":[{"d":"]"}]}"#, None);

        let mut folds = json_folds(&body.text);
        folds.sort_by_key(|it| it.start_line);
        assert_eq!(
            folds,
            [(0, 11), (1, 3), (7, 10), (8, 9)].map(|(start, end)| FoldRange::expanded(start, end))
        );
    }

    #[test]
    fn folds_only_the_outer_levels_of_long_json() {
        let body = body_text(
            format!("[{}[1]]", "[1],".repeat(MAX_FOLDS)).as_bytes(),
            None,
        );

        assert_eq!(json_folds(&body.text).len(), 1);
    }

    #[test]
    fn keeps_numbers_and_strings_as_sent() {
        let body = body_text(
            br#"{"n":1.10,"id":12345678901234567890123,"s":"a\"{,: }"}"#,
            None,
        );

        assert_eq!(
            body.text,
            "{\n  \"n\": 1.10,\n  \"id\": 12345678901234567890123,\n  \"s\": \"a\\\"{,: }\"\n}"
        );
    }

    #[test]
    fn decodes_queries() {
        let fields = query_fields("q=caf%C3%A9+au%20lait&empty=&flag&bad=100%&&a=b=c");

        let expected = [
            ("q", "café au lait"),
            ("empty", ""),
            ("flag", ""),
            ("bad", "100%"),
            ("a", "b=c"),
        ];
        assert_eq!(
            fields,
            expected.map(|(name, value)| (name.to_string(), value.to_string()))
        );
    }

    #[test]
    fn shows_other_bodies_without_changes() {
        assert_eq!(body_text(b"a=1&b=2", None).text, "a=1&b=2");
        assert!(!body_text(b"a=1&b=2", None).is_json);
        assert_eq!(body_text(&[0xff, 0xd8], None).text, "Binary data, 2 B");
    }

    #[test]
    fn reads_text_in_the_charset_of_its_headers() {
        let charset_of = |kind: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(CONTENT_TYPE, kind.parse().unwrap());
            charset(&headers)
        };
        let turkish = charset_of("text/html; charset=ISO-8859-9");
        // "ışık" and "{"ad":"Çağrı"}".
        assert_eq!(body_text(b"\xfd\xfe\xfdk", turkish).text, "ışık");
        let json = body_text(b"{\"ad\":\"\xc7a\xf0r\xfd\"}", turkish);
        assert!(json.is_json && json.text.contains("Çağrı"), "{}", json.text);
        assert_eq!(body_text(b"\xfd\xfe\xfdk", None).text, "Binary data, 4 B");

        // A server that names the wrong charset.
        assert_eq!(body_text("ışık".as_bytes(), turkish).text, "ışık");
        assert_eq!(charset_of("text/html; charset=\"utf-8\""), None);
        assert_eq!(charset_of("text/html"), None);
        assert_eq!(charset_of("text/html; charset=klingon"), None);

        let utf16 = charset_of("text/plain; charset=utf-16le");
        assert_eq!(body_text(b"o\0k\0", utf16).text, "ok");
        // Says with its first bytes what it is.
        assert_eq!(body_text(b"\xff\xfeo\0k\0", None).text, "ok");
        // Japanese text that breaks off in the middle of a character.
        let japanese = charset_of("text/plain; charset=shift_jis");
        assert_eq!(body_text(b"\x82\xa0", japanese).text, "あ");
        assert_eq!(body_text(b"\x82", japanese).text, "Binary data, 1 B");
    }
}
