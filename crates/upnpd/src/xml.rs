//! A tiny, strict XML reader for SOAP requests from untrusted LAN clients. It knows elements,
//! attributes, text, CDATA, comments and processing instructions, and nothing else: a DOCTYPE
//! (and with it every entity definition, so no entity expansion of any kind) is an error, only the
//! five predefined entities and numeric character references are decoded, and input size, depth,
//! element count and name lengths are capped. Tags must nest properly.

pub const MAX_INPUT: usize = 16 * 1024;
pub const MAX_DEPTH: usize = 16;
pub const MAX_ELEMENTS: usize = 256;
pub const MAX_NAME: usize = 64;
pub const MAX_ATTRS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Element(Element),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Element {
    /// qualified name as written ("s:Envelope")
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    /// The name without its prefix ("Envelope").
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }
    pub fn prefix(&self) -> Option<&str> {
        self.name.split_once(':').map(|(p, _)| p)
    }
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
    pub fn elements(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            Node::Text(_) => None,
        })
    }
    /// All text directly inside this element (CDATA included), concatenated.
    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|n| match n {
                Node::Text(t) => Some(t.as_str()),
                Node::Element(_) => None,
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlError(pub String);

impl std::fmt::Display for XmlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "XML: {}", self.0)
    }
}

fn err<T>(s: &str) -> Result<T, XmlError> {
    Err(XmlError(s.into()))
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == ':'
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '.' | '-')
}

/// Decode the predefined entities and numeric character references; anything else is an error.
pub fn unescape(s: &str) -> Result<String, XmlError> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i + 1..];
        let Some(end) = tail.find(';').filter(|&e| e <= 10) else { return err("unterminated entity") };
        let ent = &tail[..end];
        let c = match ent {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32).ok_or_else(|| XmlError("bad character reference".into()))?
            }
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32).ok_or_else(|| XmlError("bad character reference".into()))?,
            _ => return err("unknown entity (only the five predefined ones are allowed)"),
        };
        if c == '\0' {
            return err("NUL character reference");
        }
        out.push(c);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

struct Parser<'a> {
    s: &'a str,
    pos: usize,
    elements: usize,
    max_elements: usize,
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.pos..]
    }
    fn eat(&mut self, lit: &str) -> bool {
        if self.rest().starts_with(lit) {
            self.pos += lit.len();
            true
        } else {
            false
        }
    }
    fn skip_ws(&mut self) {
        let t = self.rest();
        self.pos += t.len() - t.trim_start_matches([' ', '\t', '\r', '\n']).len();
    }
    fn until(&mut self, lit: &str, what: &str) -> Result<&'a str, XmlError> {
        let t = self.rest();
        let Some(i) = t.find(lit) else { return Err(XmlError(format!("unterminated {what}"))) };
        self.pos += i + lit.len();
        Ok(&t[..i])
    }
    fn name(&mut self) -> Result<String, XmlError> {
        let t = self.rest();
        let mut chars = t.char_indices();
        match chars.next() {
            Some((_, c)) if name_start(c) => {}
            _ => return err("expected a name"),
        }
        let end = chars.find(|(_, c)| !name_char(*c)).map_or(t.len(), |(i, _)| i);
        if end > MAX_NAME {
            return err("name too long");
        }
        self.pos += end;
        Ok(t[..end].to_string())
    }

    /// Skip comments, processing instructions and whitespace between top-level items.
    fn misc(&mut self) -> Result<(), XmlError> {
        loop {
            self.skip_ws();
            if self.eat("<?") {
                self.until("?>", "processing instruction")?;
            } else if self.eat("<!--") {
                self.until("-->", "comment")?;
            } else if self.rest().starts_with("<!") {
                return err("DOCTYPE and other declarations are not allowed");
            } else {
                return Ok(());
            }
        }
    }

    fn element(&mut self, depth: usize) -> Result<Element, XmlError> {
        if depth > MAX_DEPTH {
            return err("nested too deeply");
        }
        self.elements += 1;
        if self.elements > self.max_elements {
            return err("too many elements");
        }
        if !self.eat("<") {
            return err("expected an element");
        }
        let name = self.name()?;
        let mut el = Element { name, ..Default::default() };
        loop {
            self.skip_ws();
            if self.eat("/>") {
                return Ok(el);
            }
            if self.eat(">") {
                break;
            }
            let an = self.name()?;
            self.skip_ws();
            if !self.eat("=") {
                return err("expected = after an attribute name");
            }
            self.skip_ws();
            let q = if self.eat("\"") {
                "\""
            } else if self.eat("'") {
                "'"
            } else {
                return err("attribute value must be quoted");
            };
            let raw = self.until(q, "attribute value")?;
            if raw.contains('<') {
                return err("'<' in an attribute value");
            }
            if el.attrs.iter().any(|(n, _)| *n == an) {
                return err("duplicate attribute");
            }
            el.attrs.push((an, unescape(raw)?));
            if el.attrs.len() > MAX_ATTRS {
                return err("too many attributes");
            }
        }
        // content
        loop {
            let t = self.rest();
            let lt = t.find('<').ok_or_else(|| XmlError(format!("unterminated element <{}>", el.name)))?;
            if lt > 0 {
                el.children.push(Node::Text(unescape(&t[..lt])?));
                self.pos += lt;
            }
            if self.eat("</") {
                let close = self.name()?;
                self.skip_ws();
                if !self.eat(">") {
                    return err("expected > after a closing tag");
                }
                if close != el.name {
                    return Err(XmlError(format!("</{close}> does not close <{}>", el.name)));
                }
                return Ok(el);
            } else if self.eat("<![CDATA[") {
                let c = self.until("]]>", "CDATA section")?;
                el.children.push(Node::Text(c.to_string()));
            } else if self.eat("<!--") {
                self.until("-->", "comment")?;
            } else if self.eat("<?") {
                self.until("?>", "processing instruction")?;
            } else if self.rest().starts_with("<!") {
                return err("declarations are not allowed inside elements");
            } else {
                let child = self.element(depth + 1)?;
                el.children.push(Node::Element(child));
            }
        }
    }
}

/// Parse a document: optional BOM, XML declaration, comments, one root element.
pub fn parse(input: &str) -> Result<Element, XmlError> {
    parse_limited(input, MAX_INPUT, MAX_ELEMENTS)
}

/// `parse` with other size limits (the tests read our own, larger description documents).
pub fn parse_limited(input: &str, max_input: usize, max_elements: usize) -> Result<Element, XmlError> {
    if input.len() > max_input {
        return err("document too large");
    }
    let s = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut p = Parser { s, pos: 0, elements: 0, max_elements };
    p.misc()?;
    let root = p.element(1)?;
    p.misc()?;
    if !p.rest().is_empty() {
        return err("content after the root element");
    }
    Ok(root)
}

/// Escape text for an XML element or attribute value.
pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '&' => o.push_str("&amp;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_soap_envelope() {
        let doc = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n<!-- hi -->\n<s:Envelope xmlns:s='http://schemas.xmlsoap.org/soap/envelope/' a=\"1 &amp; 2\">\
                   <s:Body><u:X xmlns:u=\"urn:x\"><A>1</A><B/><C>a &lt;b&gt; &#65;&#x42;<![CDATA[<raw>&amp;]]></C></u:X></s:Body></s:Envelope>\n";
        let r = parse(doc).unwrap();
        assert_eq!((r.name.as_str(), r.local(), r.prefix()), ("s:Envelope", "Envelope", Some("s")));
        assert_eq!(r.attr("a"), Some("1 & 2"));
        let body = r.elements().next().unwrap();
        let action = body.elements().next().unwrap();
        assert_eq!(action.attr("xmlns:u"), Some("urn:x"));
        let args: Vec<(&str, String)> = action.elements().map(|e| (e.local(), e.text())).collect();
        assert_eq!(args, vec![("A", "1".into()), ("B", String::new()), ("C", "a <b> AB<raw>&amp;".into())]);
    }

    #[test]
    fn refuses_dangerous_or_broken_input() {
        for (bad, why) in [
            ("<!DOCTYPE x [<!ENTITY a \"aaaa\">]><x>&a;</x>", "doctype / entity definitions"),
            ("<x>&a;</x>", "unknown entity"),
            ("<x>&#0;</x>", "NUL"),
            ("<x>&#xD800;</x>", "surrogate"),
            ("<x>&amp</x>", "unterminated entity"),
            ("<x><y></x></y>", "bad nesting"),
            ("<x>", "unterminated"),
            ("<x a=1/>", "unquoted attribute"),
            ("<x a='1' a='2'/>", "duplicate attribute"),
            ("<x a='<'/>", "< in attribute"),
            ("<x/><y/>", "two roots"),
            ("text", "no element"),
            ("<x><!ENTITY a 'b'></x>", "declaration inside"),
            ("<1x/>", "bad name"),
            ("<x><!-- never closed </x>", "unterminated comment"),
        ] {
            assert!(parse(bad).is_err(), "{why}: {bad}");
        }
        let deep = "<a>".repeat(MAX_DEPTH + 1) + &"</a>".repeat(MAX_DEPTH + 1);
        assert!(parse(&deep).is_err());
        let ok_depth = "<a>".repeat(MAX_DEPTH) + &"</a>".repeat(MAX_DEPTH);
        assert!(parse(&ok_depth).is_ok());
        let many = format!("<r>{}</r>", "<a/>".repeat(MAX_ELEMENTS));
        assert!(parse(&many).is_err());
        assert!(parse(&format!("<r>{}</r>", "x".repeat(MAX_INPUT))).is_err());
        let long = format!("<{} />", "n".repeat(MAX_NAME + 1));
        assert!(parse(&long).is_err());
    }

    #[test]
    fn random_input_never_panics() {
        let alphabet = ['<', '>', '/', '!', '?', '-', '[', ']', '&', ';', '#', 'x', 'a', ':', '=', '"', '\'', ' ', 'é', '\u{feff}'];
        let mut x = 0xDEAD_BEEFu32;
        for len in 0..600 {
            let s: String = (0..len % 97)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    alphabet[x as usize % alphabet.len()]
                })
                .collect();
            let _ = parse(&s);
            let _ = unescape(&s);
        }
    }

    #[test]
    fn escaping() {
        assert_eq!(escape("a<b>&\"c'\u{1}"), "a&lt;b&gt;&amp;&quot;c&apos;");
        assert_eq!(unescape(&escape("x < y & \"z\"")).unwrap(), "x < y & \"z\"");
    }
}
