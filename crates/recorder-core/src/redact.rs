//! Redaction of secrets from text bound for logs (design decision 6).
//!
//! Applied to every formatted log line: it removes URL userinfo
//! (`rtsp://user:pass@host` becomes `rtsp://<redacted>@host`), the values of
//! password-like `key=value` parameters, and every secret registered with
//! [`register_secret`] (the vault registers each password it holds).

use std::borrow::Cow;
use std::sync::{PoisonError, RwLock};

pub const MASK: &str = "<redacted>";

static SECRETS: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// Redact `secret` wherever it appears from now on. Empty strings are ignored.
pub fn register_secret(secret: &str) {
    if secret.is_empty() {
        return;
    }
    let mut s = SECRETS.write().unwrap_or_else(PoisonError::into_inner);
    if !s.iter().any(|k| k == secret) {
        s.push(secret.to_string());
        // Longest first, so a secret containing another is masked whole.
        s.sort_by_key(|k| std::cmp::Reverse(k.len()));
    }
}

/// `text` with secrets removed; borrowed if there was nothing to remove.
pub fn redact(text: &str) -> Cow<'_, str> {
    // Userinfo first: a masked secret inside it would end the URL scan early.
    let mut out = match strip_userinfo(text) {
        Some(s) => Cow::Owned(s),
        None => Cow::Borrowed(text),
    };
    // Parameters before registered secrets: masking a short secret first
    // could break a key such as `pwd=` and let its value through.
    if let Some(s) = mask_password_params(&out) {
        out = Cow::Owned(s);
    }
    for secret in SECRETS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        if out.contains(secret.as_str()) {
            out = Cow::Owned(out.replace(secret.as_str(), MASK));
        }
    }
    out
}

/// Characters that end a URL's authority part in free text.
fn ends_authority(c: char) -> bool {
    c.is_whitespace() || "/?#\"'<>()[]{},;".contains(c)
}

fn strip_userinfo(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail.find(ends_authority).unwrap_or(tail.len());
        let authority = &tail[..end];
        match authority.rfind('@') {
            Some(at) if at > 0 => {
                out.push_str(MASK);
                out.push_str(&authority[at..]);
                changed = true;
            }
            _ => out.push_str(authority),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    changed.then_some(out)
}

const SECRET_KEYS: [&str; 5] = ["password", "passwd", "pwd", "pass", "secret"];

/// Mask `key=value` / `key: value` where key names a password. Values end at
/// whitespace, `&`, `,`, `;`, a quote or a closing bracket.
fn mask_password_params(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for key in SECRET_KEYS {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(key) {
            let start = from + pos;
            let mut i = start + key.len();
            from = i;
            // The key must be a whole word (not e.g. "bypass" or "passive").
            let before_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            let after_ok = bytes.get(i).is_none_or(|b| !b.is_ascii_alphanumeric());
            if !before_ok || !after_ok {
                continue;
            }
            if bytes.get(i) == Some(&b'"') {
                i += 1;
            }
            while bytes.get(i) == Some(&b' ') {
                i += 1;
            }
            if !matches!(bytes.get(i), Some(b'=') | Some(b':')) {
                continue;
            }
            i += 1;
            while bytes.get(i) == Some(&b' ') {
                i += 1;
            }
            let quoted = bytes.get(i) == Some(&b'"');
            if quoted {
                i += 1;
            }
            let v_start = i;
            while let Some(&b) = bytes.get(i) {
                let stop = if quoted {
                    b == b'"'
                } else {
                    b.is_ascii_whitespace() || b"&,;\"')]}".contains(&b)
                };
                if stop {
                    break;
                }
                i += 1;
            }
            if i > v_start && !text[v_start..i].starts_with(MASK) {
                spans.push((v_start, i));
            }
        }
    }
    if spans.is_empty() {
        return None;
    }
    spans.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (s, e) in spans {
        if s < at {
            continue;
        }
        out.push_str(&text[at..s]);
        out.push_str(MASK);
        at = e;
    }
    out.push_str(&text[at..]);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_userinfo_is_removed() {
        assert_eq!(
            redact("open rtsp://admin:s3cr%40t@192.168.1.5:554/ch01/0 failed"),
            "open rtsp://<redacted>@192.168.1.5:554/ch01/0 failed"
        );
        assert_eq!(
            redact("a http://u@h/x and \"rtsp://u:p@h\""),
            "a http://<redacted>@h/x and \"rtsp://<redacted>@h\""
        );
        let plain = "rtsp://192.168.1.5:554/ch01/0 user@example";
        assert!(matches!(redact(plain), Cow::Borrowed(_)), "nothing to do");
    }

    #[test]
    fn password_parameters_are_masked() {
        assert_eq!(
            redact("GET /login?user=admin&password=abc123&x=1"),
            "GET /login?user=admin&password=<redacted>&x=1"
        );
        assert_eq!(
            redact(r#"{"user":"admin","password":"p w"} pwd: zz, pass=q"#),
            r#"{"user":"admin","password":"<redacted>"} pwd: <redacted>, pass=<redacted>"#
        );
        assert_eq!(redact("bypass=1 passive: yes"), "bypass=1 passive: yes");
        assert_eq!(redact("password is required"), "password is required");
    }

    #[test]
    fn registered_secrets_are_masked_anywhere() {
        register_secret("Tr0ub4dor&3-unique");
        register_secret("");
        assert_eq!(
            redact("auth with Tr0ub4dor&3-unique, then Tr0ub4dor&3-unique"),
            "auth with <redacted>, then <redacted>"
        );
        // A secret overlapping a key must not hide the key's value.
        register_secret("sswd");
        assert_eq!(
            redact("x?passwd=other1"),
            "x?pa<redacted>=<redacted>",
            "the value is masked before the secret breaks the key"
        );
        assert_eq!(
            redact("rtsp://admin:Tr0ub4dor&3-unique@h/ch01"),
            "rtsp://<redacted>@h/ch01",
            "user name removed too"
        );
    }
}
