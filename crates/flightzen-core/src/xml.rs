//! A small, strict XML reader for dictionary import (XTCE).
//!
//! It reads elements, attributes, text and CDATA into a tree, and skips the
//! XML declaration, processing instructions, comments and a DOCTYPE. It is
//! not a validating parser and does not fetch anything: external entities and
//! DTDs are never expanded, so it is safe on untrusted files.
//!
//! Namespace prefixes are dropped from element and attribute names
//! (`xtce:Parameter` becomes `Parameter`), which is what dictionary formats
//! need. Only the five predefined entities and numeric character references
//! are decoded.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

/// Deepest element nesting accepted; deeper input is rejected, not recursed.
pub const MAX_DEPTH: usize = 256;

/// One XML element.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Element {
    /// Local name (namespace prefix removed).
    pub name: String,
    /// Attributes in document order, local names, values unescaped.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// Concatenated character data directly inside this element, trimmed.
    pub text: String,
    /// 1-based line of the start tag.
    pub line: usize,
}

impl Element {
    /// The value of an attribute by local name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    /// The first child element with this name.
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    /// All child elements with this name.
    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// Follows a path of child names, taking the first match at each step.
    pub fn path(&self, names: &[&str]) -> Option<&Element> {
        names.iter().try_fold(self, |e, n| e.child(n))
    }

    /// Every element in this subtree with this name, in document order.
    pub fn descendants_named<'a>(&'a self, name: &str, out: &mut Vec<&'a Element>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            }
            c.descendants_named(name, out);
        }
    }
}

/// A parse error with the 1-based line where it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

struct Reader<'a> {
    s: &'a str,
    pos: usize,
    line: usize,
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
}

impl<'a> Reader<'a> {
    fn err<T>(&self, message: impl Into<String>) -> Result<T, XmlError> {
        Err(XmlError {
            line: self.line,
            message: message.into(),
        })
    }

    fn rest(&self) -> &'a str {
        &self.s[self.pos..]
    }

    fn advance(&mut self, n: usize) {
        let taken = &self.s[self.pos..self.pos + n];
        self.line += taken.bytes().filter(|&b| b == b'\n').count();
        self.pos += n;
    }

    /// Advances past `end`, returning the text before it.
    fn until(&mut self, end: &str, what: &str) -> Result<&'a str, XmlError> {
        match self.rest().find(end) {
            Some(i) => {
                let body = &self.rest()[..i];
                self.advance(i + end.len());
                Ok(body)
            }
            None => self.err(format!("unterminated {what}")),
        }
    }

    fn skip_ws(&mut self) {
        let n = self.rest().len() - self.rest().trim_start().len();
        self.advance(n);
    }

    fn name(&mut self) -> Result<&'a str, XmlError> {
        let r = self.rest();
        let n = r
            .char_indices()
            .find(|&(_, c)| !is_name_char(c))
            .map_or(r.len(), |(i, _)| i);
        if n == 0 {
            return self.err("expected a name");
        }
        let name = &r[..n];
        self.advance(n);
        Ok(name)
    }

    /// Skips a DOCTYPE, including an internal subset in brackets.
    fn skip_doctype(&mut self) -> Result<(), XmlError> {
        let mut depth = 0usize;
        for (i, c) in self.rest().char_indices() {
            match c {
                '[' => depth += 1,
                ']' => depth = depth.saturating_sub(1),
                '>' if depth == 0 => {
                    self.advance(i + 1);
                    return Ok(());
                }
                _ => {}
            }
        }
        self.err("unterminated DOCTYPE")
    }

    /// Skips declarations, comments and processing instructions; returns
    /// true if one was skipped.
    fn skip_misc(&mut self) -> Result<bool, XmlError> {
        let r = self.rest();
        if r.starts_with("<!--") {
            self.advance(4);
            self.until("-->", "comment")?;
        } else if r.starts_with("<?") {
            self.advance(2);
            self.until("?>", "processing instruction")?;
        } else if r.starts_with("<!DOCTYPE") || r.starts_with("<!doctype") {
            self.skip_doctype()?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }
}

/// Decodes the predefined entities and numeric character references.
fn unescape(raw: &str, line: usize) -> Result<String, XmlError> {
    if !raw.contains('&') {
        return Ok(raw.to_string());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let Some(end) = rest.find(';') else {
            return Err(XmlError {
                line,
                message: "`&` without a closing `;`".into(),
            });
        };
        let ent = &rest[..end];
        let c = match ent {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => {
                let n = if let Some(h) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(h, 16).ok()
                } else if let Some(d) = ent.strip_prefix('#') {
                    d.parse().ok()
                } else {
                    None
                };
                n.and_then(char::from_u32)
            }
        };
        match c {
            Some(c) => out.push(c),
            None => {
                return Err(XmlError {
                    line,
                    message: format!("unknown entity `&{ent};`"),
                })
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Parses an XML document and returns its root element.
pub fn parse(text: &str) -> Result<Element, XmlError> {
    let mut r = Reader {
        s: text.strip_prefix('\u{feff}').unwrap_or(text),
        pos: 0,
        line: 1,
    };
    // Prolog.
    loop {
        r.skip_ws();
        if !r.skip_misc()? {
            break;
        }
    }
    if !r.rest().starts_with('<') {
        return r.err("expected the root element");
    }
    // Open elements; the root is built in place and moved out at the end.
    let mut stack: Vec<Box<Element>> = Vec::new();
    let mut root: Option<Element> = None;
    loop {
        if stack.is_empty() && root.is_some() {
            break;
        }
        if r.rest().is_empty() {
            return r.err("unexpected end of document: unclosed element");
        }
        if r.rest().starts_with("<![CDATA[") {
            r.advance(9);
            let line = r.line;
            let body = r.until("]]>", "CDATA section")?;
            match stack.last_mut() {
                Some(top) => top.text.push_str(body),
                None => {
                    return Err(XmlError {
                        line,
                        message: "CDATA outside the root element".into(),
                    })
                }
            }
            continue;
        }
        if r.skip_misc()? {
            continue;
        }
        if r.rest().starts_with("</") {
            r.advance(2);
            let name = r.name()?;
            r.skip_ws();
            if !r.rest().starts_with('>') {
                return r.err(format!("expected `>` after `</{name}`"));
            }
            r.advance(1);
            let Some(mut done) = stack.pop() else {
                return r.err(format!("closing tag `</{name}>` with nothing open"));
            };
            if done.name != local(name) {
                return r.err(format!("`</{name}>` closes `<{}>`", done.name));
            }
            done.text = done.text.trim().to_string();
            match stack.last_mut() {
                Some(parent) => parent.children.push(*done),
                None => root = Some(*done),
            }
            continue;
        }
        if r.rest().starts_with('<') {
            r.advance(1);
            let line = r.line;
            let name = local(r.name()?).to_string();
            let mut attrs = Vec::new();
            let self_closing = loop {
                r.skip_ws();
                let rest = r.rest();
                if rest.starts_with("/>") {
                    r.advance(2);
                    break true;
                }
                if rest.starts_with('>') {
                    r.advance(1);
                    break false;
                }
                let key = local(r.name()?).to_string();
                r.skip_ws();
                if !r.rest().starts_with('=') {
                    return r.err(format!("attribute `{key}` has no value"));
                }
                r.advance(1);
                r.skip_ws();
                let q = match r.rest().chars().next() {
                    Some(q @ ('"' | '\'')) => q,
                    _ => return r.err(format!("attribute `{key}` value must be quoted")),
                };
                r.advance(1);
                let aline = r.line;
                let raw = r.until(if q == '"' { "\"" } else { "'" }, "attribute value")?;
                if raw.contains('<') {
                    return r.err(format!("`<` in attribute `{key}`"));
                }
                attrs.push((key, unescape(raw, aline)?));
            };
            let el = Element {
                name,
                attrs,
                children: Vec::new(),
                text: String::new(),
                line,
            };
            if self_closing {
                match stack.last_mut() {
                    Some(parent) => parent.children.push(el),
                    None => root = Some(el),
                }
            } else {
                if stack.len() >= MAX_DEPTH {
                    return r.err(format!("elements nested deeper than {MAX_DEPTH}"));
                }
                stack.push(Box::new(el));
            }
            continue;
        }
        // Character data up to the next tag.
        let line = r.line;
        let n = r.rest().find('<').unwrap_or(r.rest().len());
        let raw = &r.rest()[..n];
        r.advance(n);
        match stack.last_mut() {
            Some(top) => top.text.push_str(&unescape(raw, line)?),
            None if raw.trim().is_empty() => {}
            None => {
                return Err(XmlError {
                    line,
                    message: "text outside the root element".into(),
                })
            }
        }
    }
    // Epilog: only whitespace, comments and processing instructions.
    loop {
        r.skip_ws();
        if r.rest().is_empty() {
            break;
        }
        if !r.skip_misc()? {
            return r.err("content after the root element");
        }
    }
    root.ok_or(XmlError {
        line: r.line,
        message: "no root element".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tree_attributes_text_and_prefixes() {
        let doc = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- comment -->
<!DOCTYPE x [ <!ENTITY e "no"> ]>
<xtce:SpaceSystem xmlns:xtce="http://www.omg.org/space/xtce" name="KZ &amp; co">
  <xtce:LongDescription>a &lt;b&gt; &#65;&#x42;</xtce:LongDescription>
  <Unit description='deg'>degC</Unit>
  <Empty/>
  <Raw><![CDATA[1 < 2]]></Raw>
</xtce:SpaceSystem>
"#;
        let root = parse(doc).unwrap();
        assert_eq!(root.name, "SpaceSystem");
        assert_eq!(root.attr("name"), Some("KZ & co"));
        assert_eq!(root.attr("xtce"), Some("http://www.omg.org/space/xtce"));
        assert_eq!(root.child("LongDescription").unwrap().text, "a <b> AB");
        assert_eq!(root.child("Unit").unwrap().attr("description"), Some("deg"));
        assert_eq!(root.child("Raw").unwrap().text, "1 < 2");
        assert_eq!(root.child("Empty").unwrap().line, 7);
        assert_eq!(root.children.len(), 4);
    }

    #[test]
    fn rejects_malformed_input_without_panicking() {
        for bad in [
            "",
            "text",
            "<a>",
            "<a></b>",
            "<a x=1/>",
            "<a x=\"1/>",
            "<a>&unknown;</a>",
            "<a>&amp</a>",
            "<a/><b/>",
            "</a>",
            "<a><!-- x</a>",
            "<a><![CDATA[x</a>",
            "<",
            "<a x=\"<\"/>",
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn depth_is_limited() {
        let mut s = String::new();
        for _ in 0..(MAX_DEPTH + 1) {
            s.push_str("<a>");
        }
        assert!(parse(&s).unwrap_err().message.contains("deeper"));
    }

    #[test]
    fn reports_lines() {
        let e = parse("<a>\n\n<b></c></a>").unwrap_err();
        assert_eq!(e.line, 3);
    }
}
