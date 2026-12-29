//! Reads the pages that scripts make, which are nearly XML.

use anyhow::{Result, bail};

#[derive(Clone, Debug, Default)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
}

pub struct Page {
    pub root: Element,
    pub script: String,
}

/// Split a page into its elements and its script.
pub fn read(source: &str) -> Result<Page> {
    let (markup, script) = match (source.find("<script>"), source.rfind("</script>")) {
        (Some(start), Some(end)) if start < end => {
            let script = source[start + 8..end].trim();
            let script = script.strip_prefix("<!--").unwrap_or(script);
            let script = script.strip_suffix("-->").unwrap_or(script);
            (format!("{}{}", &source[..start], &source[end + 9..]), script.to_owned())
        }
        _ => (source.to_owned(), String::new()),
    };
    Ok(Page { root: elements(&markup)?, script })
}

/// The elements of a text, under one without a name.
pub fn elements(source: &str) -> Result<Element> {
    let mut open = vec![Element::default()];
    let mut rest = source;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
            continue;
        }
        if rest.starts_with("<?") || rest.starts_with("<!") {
            rest = rest.find('>').map_or("", |end| &rest[end + 1..]);
            continue;
        }
        if let Some(closing) = rest.strip_prefix("</") {
            rest = closing.find('>').map_or("", |end| &closing[end + 1..]);
            if open.len() > 1 {
                close(&mut open);
            }
            continue;
        }
        let (element, is_open, after) = tag(&rest[1..])?;
        rest = after;
        open.push(element);
        if !is_open {
            close(&mut open);
        }
    }
    while open.len() > 1 {
        close(&mut open);
    }
    Ok(open.pop().unwrap_or_default())
}

fn close(open: &mut Vec<Element>) {
    if let Some(done) = open.pop()
        && let Some(parent) = open.last_mut()
    {
        parent.children.push(done);
    }
}

/// The element after a `<`, whether it stays open, and what follows it.
fn tag(source: &str) -> Result<(Element, bool, &str)> {
    let is_name = |letter: char| letter.is_alphanumeric() || matches!(letter, '-' | '_' | ':' | '.');
    let end = source.find(|letter| !is_name(letter)).unwrap_or(source.len());
    let mut element = Element { name: source[..end].to_lowercase(), ..Element::default() };
    let mut rest = &source[end..];
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            return Ok((element, false, after));
        }
        if let Some(after) = rest.strip_prefix('>') {
            return Ok((element, true, after));
        }
        let end = rest.find(|letter| !is_name(letter)).unwrap_or(rest.len());
        if end == 0 {
            if rest.is_empty() {
                bail!("the tag <{}> never ends", element.name);
            }
            // Something stray between the attributes.
            rest = &rest[rest.chars().next().map_or(1, char::len_utf8)..];
            continue;
        }
        let name = rest[..end].to_owned();
        rest = rest[end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else {
            element.attributes.push((name, String::new()));
            continue;
        };
        let after = after.trim_start();
        let quote = after.chars().next().filter(|quote| matches!(quote, '"' | '\''));
        let Some(quote) = quote else {
            bail!("the attribute {name} of <{}> has no quotes", element.name);
        };
        let Some(length) = after[1..].find(quote) else {
            bail!("the attribute {name} of <{}> never ends", element.name);
        };
        element.attributes.push((name, decoded(&after[1..=length])));
        rest = &after[length + 2..];
    }
}

fn decoded(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut plain = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        plain.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest.find(';').filter(|end| *end < 10);
        let letter = end.and_then(|end| match &rest[1..end] {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            code => {
                let code = code.strip_prefix('#')?;
                let number = match code.strip_prefix('x') {
                    Some(digits) => u32::from_str_radix(digits, 16),
                    None => code.parse(),
                };
                char::from_u32(number.ok()?)
            }
        });
        match (letter, end) {
            (Some(letter), Some(end)) => {
                plain.push(letter);
                rest = &rest[end + 1..];
            }
            _ => {
                plain.push('&');
                rest = &rest[1..];
            }
        }
    }
    plain + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_split_into_elements_and_script() {
        let page = read(
            "<manialink version=\"3\"><!-- <quad> --><frame id=\"a\"><quad image=\"x&amp;y\"/>\n<label text='a>b' /></frame>\
             <script><!-- if (1 < 2) {} --></script></manialink>",
        )
        .unwrap();
        assert_eq!(page.script.trim(), "if (1 < 2) {}");
        let frame = &page.root.children[0].children[0];
        assert_eq!(frame.attributes, [("id".into(), "a".into())]);
        assert_eq!(frame.children[0].attributes, [("image".into(), "x&y".into())]);
        assert_eq!(frame.children[1].attributes, [("text".into(), "a>b".into())]);
    }
}
