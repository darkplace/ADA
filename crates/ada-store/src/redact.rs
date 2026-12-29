//! Redaction of credentials before an event is written.
//!
//! Same recognisable forms as the legacy `src/main/events/redact`, without a regex dependency:
//! private key blocks, prefixed tokens, JWTs, `Bearer` tokens and the values of fields whose name
//! says they hold a secret. The exact value of the keyring key (legacy `registerSecret`) is not
//! tracked here; see the design of the `event-redaction` change.

use serde_json::{Map, Value};

/// What replaces a redacted span or value.
pub(crate) const MASK: &str = "[redacted]";

const PRIVATE_KEY_BEGIN: &str = "-----BEGIN ";
const PRIVATE_KEY_END: &str = "-----END ";
const PRIVATE_KEY_TAIL: &str = "PRIVATE KEY-----";

/// Field names (lowercased, without `_` or `-`) whose text value is a secret.
const SECRET_FIELDS: &[&str] = &[
    "apikey",
    "password",
    "passwd",
    "secret",
    "clientsecret",
    "token",
    "accesstoken",
    "refreshtoken",
    "idtoken",
    "authorization",
];

/// Minimum body lengths, after the prefix, so ordinary words are not taken for tokens.
const MIN_SK: usize = 20;
const MIN_GITHUB: usize = 20;
const MIN_SLACK: usize = 10;
const MIN_GOOGLE: usize = 35;
const MIN_HF: usize = 20;
const MIN_JWT_HEADER: usize = 10;
const MIN_JWT_PAYLOAD: usize = 4;
const MIN_BEARER: usize = 16;
const AWS_BODY: usize = 16;

/// Replaces every recognisable credential in `text` with [`MASK`].
pub fn redact_text(text: &str) -> String {
    scan_tokens(&strip_private_keys(text))
}

/// Redacts a JSON value in depth: strings go through [`redact_text`], object keys too, and the
/// text value of a field with a secret name is masked whatever it contains.
pub(crate) fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(redact_text(text)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(fields) => {
            let mut out = Map::with_capacity(fields.len());
            for (key, field) in fields {
                let redacted = match field {
                    Value::String(_) if is_secret_field(key) => Value::String(MASK.to_owned()),
                    other => redact_value(other),
                };
                out.insert(redact_text(key), redacted);
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

fn is_secret_field(name: &str) -> bool {
    let normal: String = name
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    SECRET_FIELDS.contains(&normal.as_str())
}

/// Masks `-----BEGIN … PRIVATE KEY----- … -----END … PRIVATE KEY-----`. A block that never closes
/// (truncated output) is masked to the end of the text: leaking half a key is worse.
fn strip_private_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = text[at..].find(PRIVATE_KEY_BEGIN) {
        let begin = at + found;
        let label_from = begin + PRIVATE_KEY_BEGIN.len();
        let Some(tail) = text[label_from..].find(PRIVATE_KEY_TAIL) else {
            break;
        };
        let label = &text[label_from..label_from + tail];
        let is_label =
            label.len() <= 30 && label.bytes().all(|b| b.is_ascii_uppercase() || b == b' ');
        if !is_label {
            out.push_str(&text[at..label_from]);
            at = label_from;
            continue;
        }
        let body_from = label_from + tail + PRIVATE_KEY_TAIL.len();
        let end = text[body_from..]
            .find(PRIVATE_KEY_END)
            .and_then(|e| {
                let from = body_from + e + PRIVATE_KEY_END.len();
                text[from..]
                    .find(PRIVATE_KEY_TAIL)
                    .map(|t| from + t + PRIVATE_KEY_TAIL.len())
            })
            .unwrap_or(text.len());
        out.push_str(&text[at..begin]);
        out.push_str(MASK);
        at = end;
    }
    out.push_str(&text[at..]);
    out
}

/// Masks prefixed tokens, JWTs and `Bearer` tokens that start at a word boundary.
fn scan_tokens(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while i < bytes.len() {
        let boundary = i == 0 || !is_word(bytes[i - 1]);
        if boundary && let Some((keep, end)) = match_at(bytes, i) {
            out.push_str(&text[copied..i]);
            out.push_str(&text[i..i + keep]);
            out.push_str(MASK);
            copied = end;
            i = end;
            continue;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// A credential starting at `i`: how many leading bytes stay (the `Bearer ` word) and where it ends.
fn match_at(b: &[u8], i: usize) -> Option<(usize, usize)> {
    if let Some(m) = bearer(b, i) {
        return Some(m);
    }
    prefixed(b, i).map(|end| (0, end))
}

fn bearer(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let word = b.get(i..i + 6)?;
    if !word.eq_ignore_ascii_case(b"bearer") {
        return None;
    }
    let gap = run(b, i + 6, |c| c == b' ' || c == b'\t');
    if gap == i + 6 {
        return None;
    }
    let end = run(b, gap, |c| {
        c.is_ascii_alphanumeric() || b"._~+/=-".contains(&c)
    });
    (end - gap >= MIN_BEARER).then_some((gap - i, end))
}

fn prefixed(b: &[u8], i: usize) -> Option<usize> {
    let rest = &b[i..];
    if rest.starts_with(b"sk-") {
        return body(b, i + 3, token_char, MIN_SK);
    }
    if rest.starts_with(b"github_pat_") {
        return body(b, i + 11, token_char, MIN_GITHUB);
    }
    if rest.starts_with(b"gh")
        && rest.get(2).is_some_and(|c| b"pousr".contains(c))
        && rest.get(3) == Some(&b'_')
    {
        return body(b, i + 4, |c| c.is_ascii_alphanumeric(), MIN_GITHUB);
    }
    if rest.starts_with(b"AKIA") {
        let end = i + 4 + AWS_BODY;
        let ok = b
            .get(i + 4..end)?
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
        return (ok && !b.get(end).is_some_and(u8::is_ascii_alphanumeric)).then_some(end);
    }
    if rest.starts_with(b"xox")
        && rest.get(3).is_some_and(|c| b"baprs".contains(c))
        && rest.get(4) == Some(&b'-')
    {
        return body(
            b,
            i + 5,
            |c| c.is_ascii_alphanumeric() || c == b'-',
            MIN_SLACK,
        );
    }
    if rest.starts_with(b"AIza") {
        return body(b, i + 4, token_char, MIN_GOOGLE);
    }
    if rest.starts_with(b"hf_") {
        return body(b, i + 3, |c| c.is_ascii_alphanumeric(), MIN_HF);
    }
    if rest.starts_with(b"eyJ") {
        return jwt(b, i);
    }
    None
}

/// `eyJ…` header, payload and signature, three base64url segments joined by dots.
fn jwt(b: &[u8], i: usize) -> Option<usize> {
    let header = run(b, i, token_char);
    if header - i < MIN_JWT_HEADER || b.get(header) != Some(&b'.') {
        return None;
    }
    let payload = run(b, header + 1, token_char);
    if payload - (header + 1) < MIN_JWT_PAYLOAD || b.get(payload) != Some(&b'.') {
        return None;
    }
    let signature = run(b, payload + 1, token_char);
    (signature > payload + 1).then_some(signature)
}

/// End of a token whose body, from `from`, is at least `min` bytes of `class`.
fn body(b: &[u8], from: usize, class: impl Fn(u8) -> bool, min: usize) -> Option<usize> {
    let end = run(b, from, class);
    (end - from >= min).then_some(end)
}

fn run(b: &[u8], from: usize, class: impl Fn(u8) -> bool) -> usize {
    let mut end = from;
    while end < b.len() && class(b[end]) {
        end += 1;
    }
    end
}

fn token_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

