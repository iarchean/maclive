use url::Url;

/// Extracts the first clean `http://` or `https://` URL (or bare `domain.tld/path` URL)
/// embedded inside pasted share text, such as:
/// - `"【4K 60FPS SGY 起风了-哔哩哔哩】 https://bili2233.cn/WJhOgrB"`
/// - `"4.61 复制打开抖音，看看【某某】 https://v.douyin.com/iYabc123/ 05/12"`
/// - `"Check this out: (https://youtu.be/dQw4w9WgXcQ?si=abc)."`
/// - `"[Lofi Girl](https://www.youtube.com/watch?v=jfKfPfyJRdk)"`
pub fn extract_url_from_text(raw: &str) -> Option<String> {
    if raw.trim().is_empty() {
        return None;
    }

    // Pass 1: Explicit http:// or https:// URL anywhere in the text.
    if let Some(url) = extract_explicit_http_url(raw) {
        return Some(url);
    }

    // Don't rewrite inputs that already specify another scheme (rtmp://, rtsp://, file://, etc.)
    if has_non_http_scheme(raw) {
        return None;
    }

    // Pass 2: Bare `domain.tld/path` (e.g. "bili2233.cn/WJhOgrB" or "【标题】 youtu.be/abc12345678").
    extract_bare_url(raw)
}

/// Normalizes user-provided room/video input (from QuickOpen paste, CLI args, or resolver calls).
/// If the input contains a URL wrapped in share text, extracts and returns the clean URL;
/// otherwise returns the trimmed input unchanged (preserving `bili:6`, `BV1...`, `yt:...`, etc.).
pub fn normalize_room_input(raw: &str) -> String {
    if let Some(url) = extract_url_from_text(raw) {
        return url;
    }
    raw.trim().to_string()
}

fn is_url_stop_char(c: char) -> bool {
    if c.is_whitespace() || c.is_control() {
        return true;
    }
    matches!(
        c,
        '"' | '\''
            | '<'
            | '>'
            | '`'
            | '\\'
            | '\u{3000}'..='\u{303F}' // CJK symbols & punctuation (【】「」《》、。)
            | '\u{FF01}'..='\u{FF60}' // Fullwidth punctuation (（），。！？；：)
            | '\u{2018}'..='\u{201F}' // Curly quotes
            | '\u{2026}' // …
            | '\u{2014}' // —
            | '\u{00B7}' // ·
    )
}

fn trim_trailing_url_punct(raw: &str) -> &str {
    let mut s = raw;
    loop {
        let prev_len = s.len();
        s = s.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?'));

        for (open, close) in [('(', ')'), ('[', ']'), ('{', '}')] {
            while s.ends_with(close) {
                let opens = s.chars().filter(|&c| c == open).count();
                let closes = s.chars().filter(|&c| c == close).count();
                if closes > opens {
                    s = &s[..s.len() - close.len_utf8()];
                } else {
                    break;
                }
            }
        }

        if s.len() == prev_len {
            break;
        }
    }
    s
}

fn normalize_http_scheme(candidate: &str) -> String {
    let b = candidate.as_bytes();
    if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        format!("https://{}", &candidate[8..])
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        format!("http://{}", &candidate[7..])
    } else {
        candidate.to_string()
    }
}

fn is_valid_http_url(candidate: &str) -> bool {
    let Ok(parsed) = Url::parse(candidate) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    match parsed.host_str() {
        Some(host) => host.contains('.') || host.eq_ignore_ascii_case("localhost"),
        None => false,
    }
}

fn extract_explicit_http_url(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &raw[i..];
        let rest_bytes = rest.as_bytes();
        let scheme_len = if rest_bytes.len() >= 8
            && rest_bytes[..8].eq_ignore_ascii_case(b"https://")
        {
            Some(8)
        } else if rest_bytes.len() >= 7 && rest_bytes[..7].eq_ignore_ascii_case(b"http://") {
            Some(7)
        } else {
            None
        };

        if let Some(slen) = scheme_len {
            let mut end = slen;
            for (offset, ch) in rest[slen..].char_indices() {
                if is_url_stop_char(ch) {
                    break;
                }
                end = slen + offset + ch.len_utf8();
            }
            let slice = trim_trailing_url_punct(&rest[..end]);
            let normalized = normalize_http_scheme(slice);
            if is_valid_http_url(&normalized) {
                return Some(normalized);
            }
            i += end.max(1);
            continue;
        }

        // Advance by one UTF-8 character.
        let ch_len = rest.chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        i += ch_len;
    }
    None
}

fn has_non_http_scheme(raw: &str) -> bool {
    let trimmed = raw.trim();
    if let Some(pos) = trimmed.find("://") {
        let scheme = &trimmed[..pos];
        !scheme.is_empty()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
            && !scheme.eq_ignore_ascii_case("http")
            && !scheme.eq_ignore_ascii_case("https")
    } else {
        false
    }
}

fn is_valid_bare_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let Some(tld) = labels.last() else {
        return false;
    };
    if !(2..=12).contains(&tld.len()) || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    labels.iter().all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

fn extract_bare_url(raw: &str) -> Option<String> {
    let mut start = 0usize;
    let mut iter = raw.char_indices().peekable();
    while let Some((idx, ch)) = iter.next() {
        if is_url_stop_char(ch) {
            if idx > start {
                if let Some(found) = try_parse_bare_token(&raw[start..idx]) {
                    return Some(found);
                }
            }
            start = idx + ch.len_utf8();
        }
    }
    if start < raw.len() {
        return try_parse_bare_token(&raw[start..]);
    }
    None
}

fn try_parse_bare_token(raw_token: &str) -> Option<String> {
    let token = raw_token.trim_start_matches(|c: char| matches!(c, '(' | '[' | '{'));
    let token = trim_trailing_url_punct(token);
    if token.is_empty() || token.contains('@') && token.find('@') < token.find('/') {
        return None;
    }
    let slash = token.find('/')?;
    if slash == 0 || slash + 1 >= token.len() {
        return None;
    }
    let host = &token[..slash];
    if !is_valid_bare_host(host) {
        return None;
    }
    let candidate = format!("https://{token}");
    if is_valid_http_url(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_bilibili_ios_share_text() {
        let raw = "【4K 60FPS SGY 起风了-哔哩哔哩】 https://bili2233.cn/WJhOgrB";
        assert_eq!(
            normalize_room_input(raw),
            "https://bili2233.cn/WJhOgrB"
        );
    }

    #[test]
    fn extracts_douyin_noisy_share_text() {
        let raw = "4.61 复制打开抖音，看看【某某的作品】太绝了 https://v.douyin.com/iYabc123/ 05/12 r@R.kC oqE:/";
        assert_eq!(
            normalize_room_input(raw),
            "https://v.douyin.com/iYabc123/"
        );
    }

    #[test]
    fn trims_trailing_cjk_and_markdown_punctuation() {
        assert_eq!(
            normalize_room_input("快来看（https://youtu.be/jfKfPfyJRdk?si=abc）。"),
            "https://youtu.be/jfKfPfyJRdk?si=abc"
        );
        assert_eq!(
            normalize_room_input("[Lofi Girl](https://www.youtube.com/watch?v=jfKfPfyJRdk)"),
            "https://www.youtube.com/watch?v=jfKfPfyJRdk"
        );
        assert_eq!(
            normalize_room_input("【虎牙直播】https://m.huya.com/10188！"),
            "https://m.huya.com/10188"
        );
        // Balanced parentheses inside a URL are preserved
        assert_eq!(
            normalize_room_input("看这个 https://example.com/live_(hd) 挺好的"),
            "https://example.com/live_(hd)"
        );
    }

    #[test]
    fn extracts_bare_domain_without_scheme() {
        assert_eq!(
            normalize_room_input("【4K】 bili2233.cn/WJhOgrB"),
            "https://bili2233.cn/WJhOgrB"
        );
        assert_eq!(
            normalize_room_input("youtu.be/jfKfPfyJRdk"),
            "https://youtu.be/jfKfPfyJRdk"
        );
    }

    #[test]
    fn preserves_plain_room_ids_prefixes_and_non_http_schemes() {
        assert_eq!(normalize_room_input("  6  "), "6");
        assert_eq!(normalize_room_input("bili:24158116"), "bili:24158116");
        assert_eq!(normalize_room_input("BV1qUsU6cEhM"), "BV1qUsU6cEhM");
        assert_eq!(normalize_room_input("yt:jfKfPfyJRdk"), "yt:jfKfPfyJRdk");
        assert_eq!(normalize_room_input("DANK1NG"), "DANK1NG");
        assert_eq!(
            normalize_room_input("rtmp://live.example.com/app/stream"),
            "rtmp://live.example.com/app/stream"
        );
    }
}
