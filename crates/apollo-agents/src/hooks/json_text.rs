//! Changes of a JSON file that keep its form.

use std::collections::BTreeSet;

use jsonc_parser::ast::Value as Node;
use jsonc_parser::common::{Range, Ranged};
use jsonc_parser::{CollectOptions, ParseOptions, parse_to_ast};
use serde_json::Value;

/// JSON without comments and without anything else that is only allowed elsewhere.
const STRICT: ParseOptions = ParseOptions {
    allow_comments: false,
    allow_loose_object_property_names: false,
    allow_trailing_commas: false,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

/// Gives a JSON text another value. What is the same in both keeps its form, its place and its
/// numbers as they were written. What is new looks like what is beside it.
pub(super) fn rewrite_json(text: &str, wanted: &Value) -> Result<String, String> {
    let parsed = parse_to_ast(text, &CollectOptions::default(), &STRICT);
    let root = match parsed.map_err(|error| error.to_string())?.value {
        Some(root @ Node::Object(_)) if wanted.is_object() => root,
        _ => return Err("the settings are no JSON object".to_owned()),
    };
    let range = root.range();
    let form = Form::of(text, &root);
    let after = [
        &text[..range.start],
        &form.changed(&root, wanted, form.unit.is_some())?,
        &text[range.end..],
    ]
    .concat();
    if serde_json::from_str::<Value>(&after).ok().as_ref() != Some(wanted) {
        return Err("the settings can't be changed safely".to_owned());
    }
    Ok(after)
}

struct Form<'a> {
    text: &'a str,
    line_break: &'static str,
    /// What one level is moved by. `None`: all is on one line.
    unit: Option<&'a str>,
}

/// A part of an object or a list, and what comes there now.
type Part = (Range, Option<String>);

impl<'a> Form<'a> {
    fn of(text: &'a str, root: &Node<'_>) -> Self {
        let range = root.range();
        let first = match root {
            Node::Object(object) => object.properties.first().map(|first| first.range().start),
            _ => None,
        };
        let gap = first.map(|first| &text[range.start + 1..first]);
        Self {
            text,
            line_break: if text.contains("\r\n") { "\r\n" } else { "\n" },
            unit: match gap.map(|gap| gap.rsplit_once('\n')) {
                // An empty file.
                None => Some("  "),
                Some(gap) => gap.map(|(_, unit)| unit),
            },
        }
    }

    /// The space at the start of the line where this is.
    fn indent_at(&self, at: usize) -> &'a str {
        let start = self.text[..at].rfind('\n').map_or(0, |at| at + 1);
        let line = &self.text[start..];
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    }

    /// `spread`: what stands around this has a line for each part.
    fn changed(&self, old: &Node<'_>, wanted: &Value, spread: bool) -> Result<String, String> {
        let range = old.range();
        let same = &self.text[range.start..range.end];
        if serde_json::from_str::<Value>(same).ok().as_ref() == Some(wanted) {
            return Ok(same.to_owned());
        }
        match (old, wanted) {
            (Node::Object(object), Value::Object(wanted)) => {
                let first = object.properties.first();
                let lines = first.is_some_and(|first| {
                    self.text[range.start..first.range().start].contains('\n')
                });
                let mut names = BTreeSet::new();
                let mut parts = Vec::new();
                for property in &object.properties {
                    let name = property.name.as_str();
                    if !names.insert(name) {
                        return Err(format!("duplicate key {name:?}"));
                    }
                    let start = property.value.range().start;
                    let part = match wanted.get(name) {
                        Some(wanted) => {
                            let value = self.changed(&property.value, wanted, lines)?;
                            Some(format!(
                                "{}{value}",
                                &self.text[property.range().start..start]
                            ))
                        }
                        None => None,
                    };
                    parts.push((property.range(), part));
                }
                let colon = first
                    .map(|first| &self.text[first.name.range().end..first.value.range().start]);
                let mut new: Vec<_> = wanted
                    .iter()
                    .filter(|(name, _)| !names.contains(name.as_str()))
                    .collect();
                new.sort_unstable_by_key(|(name, _)| *name);
                let new = new
                    .into_iter()
                    .map(|(name, value)| (Some(name.as_str()), value));
                Ok(self.container(range, parts, new.collect(), colon, spread))
            }
            (Node::Array(array), Value::Array(wanted)) => {
                // What isn't wanted any more goes, and what is new comes behind it.
                let mut left = wanted.iter().peekable();
                let mut parts = Vec::new();
                for element in &array.elements {
                    let range = element.range();
                    let text = &self.text[range.start..range.end];
                    let value = serde_json::from_str::<Value>(text).ok();
                    let part = match left.peek() {
                        Some(wanted) if value.as_ref() == Some(wanted) => Some(text.to_owned()),
                        Some(wanted) if is_part_of(wanted, value.as_ref()) => {
                            Some(self.changed(element, wanted, false)?)
                        }
                        _ => None,
                    };
                    if part.is_some() {
                        left.next();
                    }
                    parts.push((range, part));
                }
                let new = left.map(|value| (None, value)).collect();
                Ok(self.container(range, parts, new, None, spread))
            }
            _ => Ok(printed(wanted, None, "")),
        }
    }

    fn container(
        &self,
        range: Range,
        parts: Vec<Part>,
        new: Vec<(Option<&str>, &Value)>,
        colon: Option<&str>,
        spread: bool,
    ) -> String {
        let text = self.text;
        let unit = self.unit.unwrap_or("  ");
        let end = range.end - 1;
        let indent = self.indent_at(range.start);
        let (mut before, mut behind) = match (parts.first(), parts.last()) {
            (Some((first, _)), Some((last, _))) => (
                text[range.start + 1..first.start].to_owned(),
                text[last.end..end].to_owned(),
            ),
            _ if spread => (
                format!("{}{indent}{unit}", self.line_break),
                format!("{}{indent}", self.line_break),
            ),
            _ => Default::default(),
        };
        if new.is_empty() && parts.iter().all(|(_, part)| part.is_none()) {
            before.clear();
            behind.clear();
        }
        // What is between two parts, behind the comma.
        let between = match parts.as_slice() {
            [(first, _), (second, _), ..] => text[first.end..second.start]
                .split_once(',')
                .map_or("", |(_, gap)| gap),
            _ => before.as_str(),
        }
        .to_owned();
        let lines = between.rfind('\n').map(|at| {
            let start = if between[..at].ends_with('\r') {
                at - 1
            } else {
                at
            };
            &between[start..]
        });

        let mut out = text[range.start..=range.start].to_owned();
        out.push_str(&before);
        let mut any = false;
        let mut last_end = None;
        for (range, part) in &parts {
            if let Some(part) = part {
                if let Some(end) = last_end.filter(|_| any) {
                    out.push_str(&text[end..range.start]);
                }
                out.push_str(part);
                any = true;
            }
            last_end = Some(range.end);
        }
        for (name, value) in new {
            if any {
                out.push(',');
                out.push_str(&between);
            }
            any = true;
            if let Some(name) = name {
                out.push_str(&Value::from(name).to_string());
                out.push_str(colon.unwrap_or(if lines.is_some() { ": " } else { ":" }));
            }
            out.push_str(&printed(value, lines, unit));
        }
        out.push_str(&behind);
        out.push_str(&text[end..range.end]);
        out
    }
}

/// Whether a list entry is an old one that lost some of its commands.
fn is_part_of(wanted: &Value, old: Option<&Value>) -> bool {
    let without = |value: &Value| {
        let mut value = value.clone();
        let commands = value.get_mut("hooks").map(Value::take);
        commands.map(|commands| (value, commands))
    };
    let (Some((wanted, left)), Some((old, all))) = (without(wanted), old.and_then(without)) else {
        return false;
    };
    let (Some(left), Some(all)) = (left.as_array(), all.as_array()) else {
        return false;
    };
    wanted == old && left.len() < all.len() && left.iter().all(|command| all.contains(command))
}

/// A new value. `line`: the line break and the indent of the line where it is, or all on one line.
/// The names are in order: how a map of serde_json has them depends on the program around this.
fn printed(value: &Value, line: Option<&str>, unit: &str) -> String {
    let inner = line.map(|line| format!("{line}{unit}"));
    let join = |parts: Vec<String>, open: char, close: char| {
        if parts.is_empty() {
            return format!("{open}{close}");
        }
        let (first, last) = (inner.as_deref().unwrap_or(""), line.unwrap_or(""));
        let parts = parts.join(&format!(",{first}"));
        format!("{open}{first}{parts}{last}{close}")
    };
    match value {
        Value::Object(values) => {
            let mut values: Vec<_> = values.iter().collect();
            values.sort_unstable_by_key(|(name, _)| *name);
            let colon = if line.is_some() { ": " } else { ":" };
            let parts = values.into_iter().map(|(name, value)| {
                let value = printed(value, inner.as_deref(), unit);
                format!("{}{colon}{value}", Value::from(name.as_str()))
            });
            join(parts.collect(), '{', '}')
        }
        Value::Array(values) => {
            let parts = values
                .iter()
                .map(|value| printed(value, inner.as_deref(), unit));
            join(parts.collect(), '[', ']')
        }
        value => value.to_string(),
    }
}

/// A new file.
pub(super) fn json_file(value: &Value) -> String {
    format!("{}\n", printed(value, Some("\n"), "  "))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::examples::Memory;
    use super::super::*;
    use super::*;

    const SETTINGS: &str = "/home/me/.claude/settings.json";
    const COMMAND: &str = "bash '/home/me/.claude/hooks/apollo-agent-state.sh' session";
    const ENTRY: &str = r#"{"hooks":[{"command":"bash '/home/me/.claude/hooks/apollo-agent-state.sh' session","timeout":10,"type":"command"}],"matcher":"^(startup|resume|clear|compact|fork)$"}"#;

    type Do = fn(Agent, &Machine, &dyn Files) -> Result<Plan, String>;

    /// The settings of Claude Code after a plan.
    fn after(what: Do, settings: &str) -> Result<String, String> {
        let machine = Machine {
            os: Os::Linux,
            home: "/home/me".to_owned(),
            env: BTreeMap::new(),
        };
        let mut disk = Memory::with(&[(SETTINGS, settings)]);
        let plan = what(Agent::Claude, &machine, &disk)?;
        disk.carry_out(&plan);
        Ok(disk.text(SETTINGS).to_owned())
    }

    #[test]
    fn what_is_new_has_the_form_of_what_is_there() {
        let before = concat!(
            "{\r\n",
            "    \"zeta\" : {\"escaped\":\"\\u0061\", \"number\":1e+02},\r\n",
            "    \"hooks\" : {\r\n",
            "        \"Notification\" : [{\"matcher\":\"keep\",\"hooks\":[]}]\r\n",
            "    },\r\n",
            "    \"alpha\" : 1\r\n",
            "}\r\n\r\n",
        );
        let after = after(install, before).unwrap();
        let new = concat!(
            ",\r\n",
            "        \"SessionStart\" : [\r\n",
            "            {\r\n",
            "                \"hooks\": [\r\n",
            "                    {\r\n",
        );
        let at = after.find(new).unwrap();
        assert_eq!(&after[..at], &before[..at]);
        assert!(after.ends_with(&before[at..]));
        assert!(!after.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn a_line_stays_a_line() {
        let spread = "{\"hooks\":{\"SessionStart\":[{\n  \"matcher\":\"keep\",\n  \"hooks\":[{\"command\":\"echo\"}]\n}@]}}";
        for (before, new) in [
            (
                "{\"zeta\":{\"escaped\":\"\\u0061\",\"n\":1e+02},\"alpha\":1@}\r\n",
                format!(",\"hooks\":{{\"SessionStart\":[{ENTRY}]}}"),
            ),
            (
                "{\"hooks\":{\"Notification\":[{\"matcher\":\"keep\",\"hooks\":[]}]@}, \"alpha\":1}",
                format!(",\"SessionStart\":[{ENTRY}]"),
            ),
            (
                "{\"hooks\":{\"SessionStart\":[{\"hooks\":[{\"command\":\"echo\"}]}@]}}",
                format!(",{ENTRY}"),
            ),
            (
                "{\"zeta\":{\n  \"x\":1\n},\"alpha\":1@}",
                format!(",\"hooks\":{{\"SessionStart\":[{ENTRY}]}}"),
            ),
            (spread, format!(",{ENTRY}")),
            (
                "{ \"alpha\" : 1@ }",
                format!(", \"hooks\" : {{\"SessionStart\":[{ENTRY}]}}"),
            ),
        ] {
            let was = before.replace('@', "");
            let installed = after(install, &was).unwrap();
            assert_eq!(installed, before.replace('@', &new));
            // Again, there is nothing to change.
            assert_eq!(after(install, &installed).unwrap(), installed);
            let removed = after(remove, &installed).unwrap();
            let empty =
                [",\"hooks\":{}", ", \"hooks\" : {}"].map(|empty| before.replace('@', empty));
            assert!(removed == was || empty.contains(&removed), "{removed}");
        }
    }

    #[test]
    fn an_empty_object_gets_lines() {
        let wanted = json!({"a": {"b": [1, {"c": null}]}, "d": []});
        let text = "{\n  \"a\": {\n    \"b\": [\n      1,\n      {\n        \"c\": null\n      }\n    ]\n  },\n  \"d\": []\n}\n";
        assert_eq!(rewrite_json("{}\n", &wanted).unwrap(), text);
        assert_eq!(json_file(&wanted), text);
        assert_eq!(rewrite_json(text, &json!({})).unwrap(), "{}\n");
        let wanted = json!({"a": {}, "d": [2]});
        assert_eq!(
            rewrite_json("{\n\t\"a\": {},\n\t\"d\": []\n}", &wanted).unwrap(),
            "{\n\t\"a\": {},\n\t\"d\": [\n\t\t2\n\t]\n}"
        );
    }

    #[test]
    fn a_hook_that_is_right_stays_where_it_is() {
        let text = format!(
            "{{\"hooks\":{{\"SessionStart\":[{ENTRY},{{\"hooks\":[{{\"command\":\"echo\"}}]}}]}},\"escaped\":\"\\u0061\"}}  \r\n\r\n"
        );
        assert_eq!(after(install, &text).unwrap(), text);
    }

    #[test]
    fn a_hook_between_those_of_the_person_goes_alone() {
        let ours = serde_json::to_string(COMMAND).unwrap();
        let theirs = r#"{  "type" : "command", "command" : "echo keep", "timeout" : 3  }"#;
        let text = |hooks: &str| {
            [
                "{\n    \"before\" : \"\\u0061\",\n    \"hooks\" : {\n        \"SessionStart\" : [{\n",
                "            \"matcher\" : \"*\",\n            \"hooks\" : [\n                ",
                hooks,
                "\n            ]\n        }]\n    },\n    \"after\" : 1e+02\n}\n\n",
            ]
            .concat()
        };
        let ours = format!("{{\"type\":\"command\",\"command\":{ours},\"timeout\":10}}");
        for mixed in [
            format!("{ours},\n                {theirs}"),
            format!("{theirs},\n                {ours}"),
        ] {
            assert_eq!(after(remove, &text(&mixed)).unwrap(), text(theirs));
        }
        // Installing moves it into a group of its own, with the sources of Claude Code.
        let installed = after(install, &text(&format!("{ours},\n{theirs}"))).unwrap();
        assert!(installed.contains(theirs));
        let settings: Value = serde_json::from_str(&installed).unwrap();
        let groups = settings["hooks"]["SessionStart"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["hooks"].as_array().unwrap().len(), 1);
        assert_eq!(groups[1], serde_json::from_str::<Value>(ENTRY).unwrap());
    }

    #[test]
    fn settings_that_cannot_be_changed_safely_are_not() {
        for (text, why) in [
            (
                r#"{"alpha": 1, "alpha": 2, "hooks": {}}"#,
                "duplicate key \"alpha\"",
            ),
            ("[]", "must be a JSON object"),
            (r#"{"hooks": []}"#, "must be a JSON object"),
            (r#"{"hooks":{"SessionStart":{}}}"#, "must be an array"),
            ("{\"a\": 1,}", "failed to parse"),
        ] {
            let error = after(install, text).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    #[cfg(feature = "screen")]
    fn claude_starts_the_hook_only_for_its_own_sources() {
        let settings: Value = serde_json::from_str(&after(install, "{}").unwrap()).unwrap();
        let matcher = &settings["hooks"]["SessionStart"][0]["matcher"];
        let matcher = regex::Regex::new(matcher.as_str().unwrap()).unwrap();
        for source in ["startup", "resume", "clear", "compact", "fork"] {
            assert!(matcher.is_match(source), "{source}");
        }
        // Grok reads the settings of Claude Code too.
        for source in ["new", "load", "", "future-source", "startup-extra"] {
            assert!(!matcher.is_match(source), "{source}");
        }
    }
}
