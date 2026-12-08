use std::borrow::Cow;

use crate::Request;

/// Returns an iterator over the percent-decoded `name=value` pairs in the
/// request's query string. Follows the `application/x-www-form-urlencoded' rules.
pub fn query_pairs<'a>(
    request: &'a Request,
) -> impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)> + 'a {
    request
        .uri()
        .query()
        .unwrap_or("")
        .split('&')
        .filter(|segment| !segment.is_empty())
        .map(|segment| match segment.split_once('=') {
            Some((name, value)) => (decode(name), decode(value)),
            None => (decode(segment), Cow::Borrowed("")),
        })
}

/// Returns the percent-decoded value of the first query parameter named `name`,
/// decoded as described on [`query_pairs`].
pub fn query_param<'a>(request: &'a Request, name: &str) -> Option<Cow<'a, str>> {
    query_pairs(request)
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// Decodes one `name` or `value` segment: `%XX` escapes become the byte they
/// name and `+` becomes a space.
///
/// A `%` not followed by two hex digits is passed through as a literal `%`
/// rather than reported as an error, which is what clients expect from the
/// malformed escapes that turn up in real query strings. Decoded bytes that do
/// not form valid UTF-8 are replaced with U+FFFD for the same reason: a query
/// string is attacker-controlled, and one bad byte should not fail the request.
///
/// Nothing is allocated for a segment with no `%` and no `+`.
fn decode(input: &str) -> Cow<'_, str> {
    if !input.bytes().any(|byte| byte == b'%' || byte == b'+') {
        return Cow::Borrowed(input);
    }

    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' => match (
                hex_digit(bytes.get(index + 1)),
                hex_digit(bytes.get(index + 2)),
            ) {
                (Some(high), Some(low)) => {
                    decoded.push(high << 4 | low);
                    index += 3;
                }
                _ => {
                    decoded.push(b'%');
                    index += 1;
                }
            },
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }

    // Taking `decoded` by value keeps the valid-UTF-8 case to a single
    // allocation; only the lossy path has to build a second string.
    Cow::Owned(match String::from_utf8(decoded) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

fn hex_digit(byte: Option<&u8>) -> Option<u8> {
    match byte? {
        digit @ b'0'..=b'9' => Some(digit - b'0'),
        letter @ b'a'..=b'f' => Some(letter - b'a' + 10),
        letter @ b'A'..=b'F' => Some(letter - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{query_pairs, query_param};
    use crate::Request;
    use std::borrow::Cow;

    fn request(uri: &str) -> Request {
        let mut request = Request::new(Vec::new());
        *request.uri_mut() = uri.parse().unwrap();
        request
    }

    fn pairs(uri: &str) -> Vec<(String, String)> {
        query_pairs(&request(uri))
            .map(|(name, value)| (name.into_owned(), value.into_owned()))
            .collect()
    }

    #[test]
    fn decodes_query_pairs() {
        let cases: &[(&str, &[(&str, &str)])] = &[
            ("/search", &[]),
            ("/search?q=plain", &[("q", "plain")]),
            ("/search?q=1&page=2", &[("q", "1"), ("page", "2")]),
            // `%XX` escapes, in names as well as values.
            (
                "/events?since=2026-02-05T12%3A34%3A56Z",
                &[("since", "2026-02-05T12:34:56Z")],
            ),
            ("/search?sort%5Fby=name", &[("sort_by", "name")]),
            // Hex digits are case-insensitive, and a multi-byte character
            // arrives as one escape per byte.
            ("/search?q=%E2%9c%93", &[("q", "✓")]),
            // `+` is a space, in names as well as values.
            ("/search?q=a+b", &[("q", "a b")]),
            ("/search?a+b=c+d", &[("a b", "c d")]),
            // Present-but-empty, and no `=` at all.
            ("/search?q=", &[("q", "")]),
            ("/search?verbose", &[("verbose", "")]),
            // Empty segments are skipped.
            ("/search?&q=1&&page=2&", &[("q", "1"), ("page", "2")]),
            // Malformed escapes pass through unchanged.
            ("/search?q=%", &[("q", "%")]),
            ("/search?q=%2", &[("q", "%2")]),
            ("/search?q=%zz", &[("q", "%zz")]),
            ("/search?q=100%25x", &[("q", "100%x")]),
            // Bytes that are not valid UTF-8 once decoded are replaced, and the
            // valid bytes around them survive.
            ("/search?q=%FF", &[("q", "\u{fffd}")]),
            ("/search?q=a%FFb", &[("q", "a\u{fffd}b")]),
        ];

        for (uri, expected) in cases {
            let expected: Vec<(String, String)> = expected
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect();
            assert_eq!(pairs(uri), expected, "uri: {uri}");
        }
    }

    #[test]
    fn query_param_takes_the_first_match() {
        let request = request("/search?q=first&q=second");

        assert_eq!(query_param(&request, "q").unwrap(), "first");
    }

    #[test]
    fn query_param_is_none_when_absent() {
        assert!(query_param(&request("/search"), "q").is_none());
        assert!(query_param(&request("/search?page=1"), "q").is_none());
    }

    #[test]
    fn query_param_borrows_when_nothing_to_decode() {
        let request = request("/search?q=plain");

        assert!(matches!(query_param(&request, "q"), Some(Cow::Borrowed(_))));
    }
}
