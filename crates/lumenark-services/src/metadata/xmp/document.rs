//! Finding and replacing properties in the text of an XMP document.

use std::ops::Range;

use roxmltree::{Document, Node};

pub(super) const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

/// A property, as its namespace and its name. An empty name stands for all of the namespace.
pub(super) type Property = (&'static str, &'static str);

/// The properties of the photo. XMP allows several descriptions of the same thing.
pub(super) struct Properties<'a> {
    rdf: Node<'a, 'a>,
    descriptions: Vec<Node<'a, 'a>>,
}

impl<'a> Properties<'a> {
    /// `None` if the document does not contain XMP.
    pub fn new(document: &'a Document<'a>) -> Option<Self> {
        let rdf = document
            .descendants()
            .find(|n| n.has_tag_name((RDF, "RDF")))?;
        let descriptions = rdf
            .children()
            .filter(|n| n.has_tag_name((RDF, "Description")));
        Some(Self {
            rdf,
            descriptions: descriptions.collect(),
        })
    }

    pub fn element(&self, property: Property) -> Option<Node<'a, 'a>> {
        let children = self.descriptions.iter().flat_map(Node::children);
        children
            .into_iter()
            .find(|node| node.has_tag_name(property))
    }

    /// A single value without trimming or treating an empty value as absent.
    pub fn raw_value(&self, property: Property) -> Option<&'a str> {
        if let Some(attribute) = self.descriptions.iter().find_map(|n| n.attribute(property)) {
            return Some(attribute);
        }
        Some(self.element(property)?.text().unwrap_or_default())
    }

    /// Every value of a property, across attributes, elements, and descriptions. Used where
    /// accepting only the first of duplicates could discard data.
    pub fn raw_values(&self, property: Property) -> Vec<&'a str> {
        let mut values = Vec::new();
        for description in &self.descriptions {
            values.extend(
                description
                    .attributes()
                    .filter(|attribute| {
                        attribute.namespace() == Some(property.0) && attribute.name() == property.1
                    })
                    .map(|attribute| attribute.value()),
            );
            values.extend(
                description
                    .children()
                    .filter(|node| node.has_tag_name(property))
                    .map(|node| node.text().unwrap_or_default()),
            );
        }
        values
    }

    /// A single value. XMP allows attributes and elements for them.
    pub fn value(&self, property: Property) -> Option<&'a str> {
        self.raw_value(property)
            .map(str::trim)
            .filter(|text| !text.is_empty())
    }

    pub fn number(&self, property: Property) -> Option<f32> {
        let number: f32 = self.value(property)?.parse().ok()?;
        number.is_finite().then_some(number)
    }

    /// Whether there is anything of a namespace.
    pub fn has_namespace(&self, namespace: &str) -> bool {
        self.descriptions.iter().any(|node| {
            let mut attributes = node.attributes();
            let mut children = node.children();
            attributes.any(|a| a.namespace() == Some(namespace))
                || children.any(|child| child.tag_name().namespace() == Some(namespace))
        })
    }

    /// A text that can have translations.
    pub fn text(&self, property: Property) -> Option<&'a str> {
        const LANGUAGE: (&str, &str) = ("http://www.w3.org/XML/1998/namespace", "lang");
        let element = self.element(property)?;
        let items = element.descendants();
        let mut items: Vec<_> = items.filter(|n| n.has_tag_name((RDF, "li"))).collect();
        items.sort_by_key(|item| item.attribute(LANGUAGE) != Some("x-default"));
        let text = items.iter().find_map(|item| item.text().map(str::trim));
        let text = text.or_else(|| self.value(property));
        text.filter(|text| !text.is_empty())
    }

    /// The texts in a list.
    pub fn list(&self, property: Property) -> Vec<&'a str> {
        let Some(element) = self.element(property) else {
            return Vec::new();
        };
        let items = element
            .descendants()
            .filter(|n| n.has_tag_name((RDF, "li")));
        let texts = items.filter_map(|item| item.text().map(str::trim));
        texts.filter(|text| !text.is_empty()).collect()
    }

    /// Replace properties in the text that this was read from. Everything else stays exactly as
    /// it is, because it belongs to other applications.
    ///
    /// `added` are attributes and elements for a new description.
    pub fn replace(&self, text: &str, removed: &[Property], added: &NewProperties) -> String {
        let is_removed = |namespace: Option<&str>, name: &str| {
            removed
                .iter()
                .any(|(ns, n)| namespace == Some(ns) && (n.is_empty() || *n == name))
        };
        let mut ranges = Vec::new();
        for node in &self.descriptions {
            let is_about = |namespace, name| namespace == Some(RDF) && name == "about";
            let attributes = node.attributes();
            let (own, others): (Vec<_>, Vec<_>) = attributes
                .filter(|a| !is_about(a.namespace(), a.name()))
                .partition(|a| is_removed(a.namespace(), a.name()));
            let elements = node.children().filter(Node::is_element);
            let (own_elements, other_elements): (Vec<_>, Vec<_>) =
                elements.partition(|e| is_removed(e.tag_name().namespace(), e.tag_name().name()));
            let is_only_own = others.is_empty() && other_elements.is_empty();
            if is_only_own && !(own.is_empty() && own_elements.is_empty()) {
                ranges.push(node.range());
            } else {
                ranges.extend(own.iter().map(roxmltree::Attribute::range));
                ranges.extend(own_elements.iter().map(Node::range));
            }
        }

        let about = self
            .descriptions
            .iter()
            .find_map(|n| n.attribute((RDF, "about")));
        let description = added.description(about.unwrap_or_default(), &self.prefix());
        let mut result = String::with_capacity(text.len() + description.len());
        let end = self.end_of_content(text);
        let mut position = 0;
        ranges.sort_by_key(|range| range.start);
        for Range { start, end } in ranges {
            // With the space before it, or each change would leave more of it.
            result.push_str(text[position..start].trim_end());
            position = end;
        }
        result.push_str(text[position..end.max(position)].trim_end());
        result.push_str("\n  ");
        result.push_str(&description);
        if end == self.rdf.range().end {
            // There were no descriptions, and no end tag.
            return format!("{}{}", result, &text[end..]);
        }
        let rest = &text[end.max(position)..];
        let space = rest.len() - rest.trim_start().len();
        result.push_str(if space == 0 { "\n" } else { &rest[..space] });
        result.push_str(rest.trim_start());
        result
    }

    /// The prefix that the document uses for RDF, with a colon.
    fn prefix(&self) -> String {
        let prefix = self.rdf.lookup_prefix(RDF).unwrap_or_default();
        if prefix.is_empty() {
            String::new()
        } else {
            format!("{prefix}:")
        }
    }

    /// Where the end tag of the RDF element starts.
    fn end_of_content(&self, text: &str) -> usize {
        let range = self.rdf.range();
        let tag = text[range.clone()].rfind("</");
        tag.map_or(range.end, |tag| range.start + tag)
    }

    /// Whether something can be added without changing the structure.
    pub fn is_open(&self, text: &str) -> bool {
        self.end_of_content(text) < self.rdf.range().end
    }
}

/// Properties to write.
#[derive(Default)]
pub(super) struct NewProperties {
    /// Prefixes and their namespaces.
    pub namespaces: Vec<(&'static str, &'static str)>,
    pub values: Vec<(&'static str, String)>,
    pub lists: Vec<(&'static str, Vec<String>)>,
    /// Texts that can have translations.
    pub translated: Vec<(&'static str, String)>,
    /// Lists with an order.
    pub sequences: Vec<(&'static str, Vec<String>)>,
    /// Like values, for long texts.
    pub texts: Vec<(&'static str, String)>,
}

impl NewProperties {
    pub fn add_namespace(&mut self, prefix: &'static str, namespace: &'static str) {
        if !self.namespaces.contains(&(prefix, namespace)) {
            self.namespaces.push((prefix, namespace));
        }
    }

    fn description(&self, about: &str, rdf: &str) -> String {
        let mut xml = format!("<{rdf}Description");
        // Attributes without a prefix do not belong to the default namespace.
        let attribute = if rdf.is_empty() { "r:" } else { rdf };
        if rdf.is_empty() {
            xml += &format!(" xmlns:r=\"{RDF}\"");
        }
        xml += &format!(" {attribute}about=\"{}\"", escape(about));
        for (prefix, namespace) in &self.namespaces {
            xml += &format!("\n    xmlns:{prefix}=\"{namespace}\"");
        }
        for (name, value) in &self.values {
            xml += &format!("\n    {name}=\"{}\"", escape(value));
        }
        xml += ">\n";
        for (name, text) in &self.translated {
            let text = escape(text);
            let item = format!("<{rdf}li xml:lang=\"x-default\">{text}</{rdf}li>");
            xml += &format!("   <{name}><{rdf}Alt>{item}</{rdf}Alt></{name}>\n");
        }
        let lists = self.lists.iter().map(|list| ("Bag", list));
        let lists = lists.chain(self.sequences.iter().map(|list| ("Seq", list)));
        for (kind, (name, items)) in lists {
            xml += &format!("   <{name}>\n    <{rdf}{kind}>\n");
            for item in items {
                xml += &format!("     <{rdf}li>{}</{rdf}li>\n", escape(item));
            }
            xml += &format!("    </{rdf}{kind}>\n   </{name}>\n");
        }
        for (name, text) in &self.texts {
            xml += &format!("   <{name}>{}</{name}>\n", escape(text));
        }
        xml + &format!("  </{rdf}Description>")
    }
}

fn escape(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => result.push_str("&amp;"),
            '<' => result.push_str("&lt;"),
            '>' => result.push_str("&gt;"),
            '"' => result.push_str("&quot;"),
            // Without this, attributes would lose them.
            '\n' | '\r' | '\t' => result.push_str(&format!("&#{};", u32::from(c))),
            // XML cannot contain others.
            c if c.is_control() => result.push(' '),
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => result.push(c),
        }
    }
    result
}
