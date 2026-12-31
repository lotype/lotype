//! Minimal zero-dependency HTML tokenizer and entity decoder.

#[derive(Debug, Clone)]
pub(super) enum Token<'a> {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    End(String),
    Text(&'a str),
}

pub(super) fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "br" | "hr"
            | "img"
            | "input"
            | "meta"
            | "link"
            | "base"
            | "area"
            | "col"
            | "colgroup"
            | "embed"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_skip(name: &str) -> bool {
    matches!(
        name,
        "script" | "style" | "head" | "title" | "noscript" | "template" | "svg"
    )
}

pub(super) fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "div"
            | "section"
            | "article"
            | "main"
            | "header"
            | "footer"
            | "aside"
            | "figure"
            | "figcaption"
            | "nav"
            | "ul"
            | "ol"
            | "li"
            | "blockquote"
            | "pre"
            | "hr"
            | "table"
            | "thead"
            | "tbody"
            | "tfoot"
            | "tr"
            | "td"
            | "th"
    )
}

pub(super) fn heading_level(name: &str) -> Option<usize> {
    match name {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn flush_text<'a>(input: &'a str, end: usize, start: &mut usize, tokens: &mut Vec<Token<'a>>) {
    if *start < end {
        tokens.push(Token::Text(&input[*start..end]));
    }
    *start = end;
}

pub(super) fn tokenize(input: &str) -> Vec<Token<'_>> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    let mut text_start = 0;

    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"<!--") {
            flush_text(input, i, &mut text_start, &mut tokens);
            i = match find_bytes(&bytes[i + 4..], b"-->") {
                Some(rel) => i + 4 + rel + 3,
                None => bytes.len(),
            };
            text_start = i;
            continue;
        }
        if bytes.get(i + 1).is_some_and(|&b| b == b'!' || b == b'?') {
            flush_text(input, i, &mut text_start, &mut tokens);
            i = match find_tag_end(bytes, i + 2) {
                Some(end) => end + 1,
                None => bytes.len(),
            };
            text_start = i;
            continue;
        }
        if bytes.get(i + 1) == Some(&b'/') {
            if let Some((name, end)) = parse_end_tag(input, i) {
                flush_text(input, i, &mut text_start, &mut tokens);
                tokens.push(Token::End(name));
                i = end + 1;
                text_start = i;
                continue;
            }
            i += 1;
            continue;
        }
        if let Some(tag) = parse_start_tag(input, i) {
            flush_text(input, i, &mut text_start, &mut tokens);
            if is_raw_skip(&tag.name) && !tag.self_closing {
                i = skip_raw_element(input, tag.end + 1, &tag.name);
            } else {
                let closed = tag.self_closing || is_void(&tag.name);
                tokens.push(Token::Start {
                    name: tag.name,
                    attrs: tag.attrs,
                    self_closing: closed,
                });
                i = tag.end + 1;
            }
            text_start = i;
            continue;
        }
        i += 1;
    }
    flush_text(input, bytes.len(), &mut text_start, &mut tokens);
    tokens
}

struct StartTag {
    name: String,
    attrs: Vec<(String, String)>,
    self_closing: bool,
    end: usize,
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_tag_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn parse_end_tag(input: &str, lt: usize) -> Option<(String, usize)> {
    let bytes = input.as_bytes();
    let mut i = lt + 2;
    let name_start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        i += 1;
    }
    if i == name_start || !bytes[name_start].is_ascii_alphabetic() {
        return None;
    }
    let name = input[name_start..i].to_ascii_lowercase();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    (bytes.get(i) == Some(&b'>')).then_some((name, i))
}

fn parse_start_tag(input: &str, lt: usize) -> Option<StartTag> {
    let bytes = input.as_bytes();
    let mut i = lt + 1;
    if !bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let name_start = i;
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-' || bytes[i] == b':')
    {
        i += 1;
    }
    let name = input[name_start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        if bytes[i] == b'>' {
            return Some(StartTag {
                name,
                attrs,
                self_closing: false,
                end: i,
            });
        }
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>') {
            return Some(StartTag {
                name,
                attrs,
                self_closing: true,
                end: i + 1,
            });
        }
        let attr_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && !matches!(bytes[i], b'=' | b'>' | b'/')
        {
            i += 1;
        }
        if i == attr_start {
            i += 1;
            continue;
        }
        let key = input[attr_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if bytes.get(i) == Some(&b'=') {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if let Some(&q @ (b'"' | b'\'')) = bytes.get(i) {
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let raw = &input[vstart..i];
                if i < bytes.len() {
                    i += 1;
                }
                decode_entities(raw)
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                decode_entities(&input[vstart..i])
            }
        } else {
            String::new()
        };
        attrs.push((key, val));
    }
    None
}

fn skip_raw_element(input: &str, mut i: usize, tag: &str) -> usize {
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<'
            && bytes.get(i + 1) == Some(&b'/')
            && let Some((name, end)) = parse_end_tag(input, i)
            && name == tag
        {
            return end + 1;
        }
        i += 1;
    }
    bytes.len()
}

pub(super) fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&idx| idx <= 12)
            && let Some(decoded) = decode_entity(&after[..semi])
        {
            out.push_str(&decoded);
            rest = &after[semi + 1..];
            continue;
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(num) = entity.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix(['x', 'X']) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        return char::from_u32(code).map(|c| c.to_string());
    }
    let s = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "lsquo" => "‘",
        "rsquo" => "’",
        "ldquo" => "“",
        "rdquo" => "”",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "times" => "×",
        "divide" => "÷",
        "minus" => "−",
        "plusmn" => "±",
        "rarr" => "→",
        "larr" => "←",
        "uarr" => "↑",
        "darr" => "↓",
        "bull" => "•",
        "middot" => "·",
        _ => return None,
    };
    Some(s.to_owned())
}
