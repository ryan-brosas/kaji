use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Header {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) user_only: bool,
    pub(super) kernel: Option<String>,
    pub(super) metadata: BTreeMap<String, String>,
    pub(super) instructions: String,
}

impl Header {
    pub(super) fn supported(&self) -> bool {
        matches!(self.kernel.as_deref(), None | Some("kaji-rust/1")) && self.metadata.is_empty()
    }
}

pub(super) fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

// Deliberately accept only plain, single-line scalars, not YAML syntax.
fn literal(value: &str) -> bool {
    value.len() <= 256
        && value.trim() == value
        && value.starts_with(char::is_alphanumeric)
        && !value
            .chars()
            .any(|c| c.is_control() || matches!(c, ':' | '#' | '\u{2028}' | '\u{2029}'))
}

fn valid_body(body: &str) -> bool {
    if body.trim().is_empty() {
        return false;
    }
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.next() != Some('\n') {
                return false;
            }
        } else if c.is_control() && !matches!(c, '\n' | '\t') {
            return false;
        }
    }
    true
}

pub(super) fn parse(text: &str) -> Option<Header> {
    if text.len() > 8192 {
        return None;
    }
    let (first, mut rest) = text.split_once('\n')?;
    if first.strip_suffix('\r').unwrap_or(first) != "---" {
        return None;
    }

    let mut fields = BTreeMap::new();
    loop {
        let (line, remaining) = rest.split_once('\n')?;
        rest = remaining;
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line == "---" {
            break;
        }
        if fields.len() == 16 {
            return None;
        }
        let (key, value) = line.split_once(": ")?;
        if !slug(key) || !literal(value) || fields.insert(key, value).is_some() {
            return None;
        }
    }

    let name = fields.remove("name")?;
    let description = fields.remove("description")?;
    if !slug(name) || !valid_body(rest) {
        return None;
    }
    let user_only = match fields.remove("disable-model-invocation") {
        None | Some("false") => false,
        Some("true") => true,
        _ => return None,
    };
    Some(Header {
        name: name.to_owned(),
        description: description.to_owned(),
        user_only,
        kernel: fields.remove("kernel").map(str::to_owned),
        metadata: fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        instructions: rest.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::{Header, parse, slug};
    use std::collections::BTreeMap;

    fn skill(header: &str, body: &str) -> String {
        format!("---\n{header}\n---\n{body}")
    }

    #[test]
    fn parses_example_skills() {
        for (text, name) in [
            (
                include_str!("../../../../examples/skills/inspect-unwrap/SKILL.md"),
                "inspect-unwrap",
            ),
            (
                include_str!(
                    "../../../../docs/planning/examples/plugins/skills/check-replay/SKILL.md"
                ),
                "check-replay",
            ),
        ] {
            let result = parse(text).unwrap();
            assert_eq!(result.name, name);
            assert!(result.user_only);
            assert!(!result.instructions.trim().is_empty());
        }
    }

    #[test]
    fn preserves_fields_and_exact_crlf_body() {
        let text = "---\r\ndescription: A guide.\r\ncustom-key: Literal value\r\nkernel: kaji-rust/1\r\nname: guide-2\r\ndisable-model-invocation: false\r\n---\r\n\r\n  Step\t1.\r\n---\r\n";
        assert_eq!(
            parse(text),
            Some(Header {
                name: "guide-2".into(),
                description: "A guide.".into(),
                user_only: false,
                kernel: Some("kaji-rust/1".into()),
                metadata: BTreeMap::from([("custom-key".into(), "Literal value".into())]),
                instructions: "\r\n  Step\t1.\r\n---\r\n".into(),
            })
        );
    }

    #[test]
    fn absent_user_only_and_kernel_have_safe_defaults() {
        let result = parse(&skill("name: guide\ndescription: A guide", "Go")).unwrap();
        assert!(!result.user_only);
        assert_eq!(result.kernel, None);
        assert!(result.metadata.is_empty());
    }

    #[test]
    fn accepts_only_bounded_ascii_slugs() {
        for s in ["a", "0", "a-1-z", &"a".repeat(64)] {
            assert!(slug(s), "expected a slug: {s}");
        }
        for s in ["", "-a", "a-", "a--b", "A", "a_b", "é", &"a".repeat(65)] {
            assert!(!slug(s), "expected an invalid slug: {s}");
        }
    }

    #[test]
    fn enforces_description_and_metadata_byte_limits() {
        let prefix = "name: guide\ndescription: ";
        assert!(parse(&skill(&format!("{prefix}{}", "é".repeat(128)), "Go")).is_some());
        assert!(parse(&skill(&format!("{prefix}{}", "é".repeat(129)), "Go")).is_none());
        let prefix = "name: guide\ndescription: Guide\nother: ";
        assert!(parse(&skill(&format!("{prefix}{}", "x".repeat(256)), "Go")).is_some());
        assert!(parse(&skill(&format!("{prefix}{}", "x".repeat(257)), "Go")).is_none());
    }

    #[test]
    fn limits_the_number_of_header_fields() {
        let mut header = "name: guide\ndescription: Guide".to_owned();
        for i in 0..14 {
            header.push_str(&format!("\nfield-{i}: Value"));
        }
        assert!(parse(&skill(&header, "Go")).is_some());
        header.push_str("\nextra: Value");
        assert!(parse(&skill(&header, "Go")).is_none());
    }

    #[test]
    fn limits_the_total_file_size() {
        let prefix = "---\nname: guide\ndescription: Guide\n---\n";
        let body = "x".repeat(8192 - prefix.len());
        assert!(parse(&format!("{prefix}{body}")).is_some());
        assert!(parse(&format!("{prefix}{body}x")).is_none());
    }

    #[test]
    fn rejects_ambiguous_or_duplicate_header_fields() {
        let prefix = "name: guide\ndescription: Guide";
        for field in [
            "name: other",
            "description: Other",
            "disable-model-invocation: false\ndisable-model-invocation: true",
            "custom: First\ncustom: Second",
            "Bad-key: Value",
            "custom: ",
            "custom:  Value",
            "custom: Value ",
            "custom: [one, two]",
            "custom: {nested: value}",
            "custom: &anchor value",
            "custom: *anchor",
            "custom: !tag value",
            "custom: |",
            "custom: >",
            "custom: Value # comment",
            "custom: Key: value",
            "custom:\n  nested: value",
            "custom: 'quoted'",
            "custom: \"quoted\"",
        ] {
            assert!(
                parse(&skill(&format!("{prefix}\n{field}"), "Go")).is_none(),
                "{field}"
            );
        }
    }

    #[test]
    fn requires_both_fields_and_literal_boolean() {
        for header in [
            "description: Guide",
            "name: guide",
            "name: Guide\ndescription: Guide",
            "name: guide\ndescription: Guide\ndisable-model-invocation: yes",
            "name: guide\ndescription: Guide\ndisable-model-invocation: True",
        ] {
            assert!(parse(&skill(header, "Go")).is_none(), "{header}");
        }
    }

    #[test]
    fn requires_delimiter_lines_and_nonblank_instructions() {
        for text in [
            " ---\nname: guide\ndescription: Guide\n---\nGo",
            "--- \nname: guide\ndescription: Guide\n---\nGo",
            "---\nname: guide\ndescription: Guide\n--- \nGo",
            "---\nname: guide\ndescription: Guide\n---",
            "---\nname: guide\ndescription: Guide\n---\n \t\r\n",
        ] {
            assert!(parse(text).is_none(), "{text:?}");
        }
    }

    #[test]
    fn rejects_controls_and_bare_carriage_returns() {
        for body in ["Go\0", "Go\u{85}", "Go\r", "Go\rNow", "Go\r\r\n"] {
            assert!(
                parse(&skill("name: guide\ndescription: Guide", body)).is_none(),
                "{body:?}"
            );
        }
        assert!(parse(&skill("name: guide\ndescription: Guide\u{2028}More", "Go")).is_none());
    }
}
