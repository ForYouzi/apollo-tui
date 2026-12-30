//! Edits of the settings of agents. They leave everything of the person as it is.

use super::command::hook_command;
use crate::agent::Os;

const HERMES_PLUGIN_INSTALL_NAME: &str = "apollo-agent-state";
pub(super) const KIMI_CONFIG_BLOCK_BEGIN: &str = "# >>> apollo kimi integration";
pub(super) const KIMI_CONFIG_BLOCK_END: &str = "# <<< apollo kimi integration";

/// A question of Kimi is a tool, and it waits for the person while that runs.
pub(super) const KIMI_HOOK_EVENTS: [(&str, Option<&str>, &str); 12] = [
    ("SessionStart", None, "session"),
    ("UserPromptSubmit", None, "working"),
    ("PreToolUse", Some("^(?!AskUserQuestion$).*$"), "working"),
    ("PreToolUse", Some("^AskUserQuestion$"), "blocked"),
    ("PostToolUse", Some("^AskUserQuestion$"), "working"),
    ("PostToolUseFailure", Some("^AskUserQuestion$"), "working"),
    ("SubagentStart", None, "working"),
    ("PreCompact", None, "working"),
    ("PermissionRequest", None, "blocked"),
    ("PermissionResult", None, "working"),
    ("Stop", None, "idle"),
    ("Interrupt", None, "idle"),
];

pub(super) fn ensure_hermes_plugin_enabled(content: &str) -> String {
    update_hermes_enabled_plugin(content, true)
}

pub(super) fn remove_hermes_plugin_enabled(content: &str) -> String {
    update_hermes_enabled_plugin(content, false)
}

/// Edits supported flat `plugins` and mapped `plugins.enabled` sequences.
/// Unrelated sibling entries and comments are retained, and repeating the same
/// enable or disable operation leaves the result unchanged.
pub(super) fn update_hermes_enabled_plugin(content: &str, enabled: bool) -> String {
    let trailing_newline = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let Some(plugins_index) = top_level_yaml_key_index(&lines, "plugins") else {
        if !enabled {
            return content.to_string();
        }
        let mut result = content.trim_end_matches('\n').to_string();
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str("plugins:\n  enabled:\n    - apollo-agent-state\n");
        return result;
    };

    let plugins_end =
        next_top_level_yaml_key_index(&lines, plugins_index + 1).unwrap_or(lines.len());
    let first_child =
        (plugins_index + 1..plugins_end).find(|&index| yaml_indent(&lines[index]).is_some());
    // A list under disabled (or another mapping member) is not the flat plugins
    // list. Classify the owner's first child before looking for sequence items.
    let flat_sequence =
        first_child.is_some_and(|index| yaml_list_item_value(&lines[index]).is_some());
    let mapping_indent = first_child
        .and_then(|index| yaml_indent(&lines[index]))
        .filter(|&indent| indent > 0)
        .unwrap_or(2);
    let enabled_index = (!flat_sequence)
        .then(|| {
            (plugins_index + 1..plugins_end)
                .find(|&index| yaml_key_at_indent(&lines[index], mapping_indent) == Some("enabled"))
        })
        .flatten();
    let plugins_flow = yaml_key_value_at_indent(&lines[plugins_index], 0, "plugins")
        .and_then(yaml_flow_sequence_items);

    let (key_index, key_indent, key, flow_items) = if let Some(index) = enabled_index {
        let items = yaml_key_value_at_indent(&lines[index], mapping_indent, "enabled")
            .and_then(yaml_flow_sequence_items);
        (index, mapping_indent, "enabled", items)
    } else if flat_sequence || plugins_flow.is_some() {
        (plugins_index, 0, "plugins", plugins_flow)
    } else {
        if enabled {
            let indent = " ".repeat(mapping_indent);
            lines.insert(plugins_index + 1, format!("{indent}enabled:"));
            lines.insert(
                plugins_index + 2,
                format!("{indent}  - {HERMES_PLUGIN_INSTALL_NAME}"),
            );
            return join_yaml_lines(lines, trailing_newline);
        }
        return content.to_string();
    };

    if let Some(mut items) = flow_items {
        let contains_plugin = items
            .iter()
            .any(|item| yaml_scalar_value(item) == HERMES_PLUGIN_INSTALL_NAME);
        match (enabled, contains_plugin) {
            (true, true) | (false, false) => return content.to_string(),
            (true, false) => items.insert(0, HERMES_PLUGIN_INSTALL_NAME.to_string()),
            (false, true) => {
                items.retain(|item| yaml_scalar_value(item) != HERMES_PLUGIN_INSTALL_NAME)
            }
        }
        let comment = yaml_inline_comment(&lines[key_index]);
        let header = strip_yaml_inline_comment(&lines[key_index]).trim_end();
        let content = yaml_key_value_at_indent(header, key_indent, key)
            .map(yaml_node_content)
            .unwrap_or_default();
        let prefix = header[..header.len() - content.len()].trim_end();
        let replacement = yaml_sequence_lines(prefix, key_indent, &items, comment);
        // Only the header belongs to a flow sequence. Keep following comments.
        lines.splice(key_index..key_index + 1, replacement);
    } else {
        let sequence = YamlBlockSequence::new(&lines, key_index, key_indent, plugins_end);
        let matches: Vec<_> = sequence
            .items
            .iter()
            .filter(|item| {
                yaml_list_item_matches_at_indent(
                    &lines[(*item).clone()],
                    sequence.indent,
                    HERMES_PLUGIN_INSTALL_NAME,
                )
            })
            .cloned()
            .collect();
        match (enabled, matches.is_empty()) {
            (true, false) | (false, true) => return content.to_string(),
            (true, true) => lines.insert(
                key_index + 1,
                format!(
                    "{}- {HERMES_PLUGIN_INSTALL_NAME}",
                    " ".repeat(sequence.indent)
                ),
            ),
            (false, false) => {
                // Preserve both node properties and the sequence type, so aliases
                // still refer to an empty list and reinstall can reuse the header.
                if matches.len() == sequence.items.len()
                    && yaml_key_value_at_indent(&lines[key_index], key_indent, key)
                        .is_some_and(|value| yaml_node_content(value).is_empty())
                {
                    lines[key_index] = with_yaml_inline_comment(
                        format!(
                            "{} []",
                            strip_yaml_inline_comment(&lines[key_index]).trim_end()
                        ),
                        yaml_inline_comment(&lines[key_index]),
                    );
                }
                for item in matches.into_iter().rev() {
                    for index in item.rev() {
                        // Remove the indicator and scalar, retaining standalone
                        // comments and blank lines surrounding the matched item.
                        if yaml_indent(&lines[index]).is_some() {
                            lines.remove(index);
                        }
                    }
                }
            }
        }
    }
    join_yaml_lines(lines, trailing_newline)
}

/// Direct items of one block sequence, including YAML's indentless form.
/// Sibling keys bound the range before indentation or membership is inferred.
struct YamlBlockSequence {
    indent: usize,
    items: Vec<std::ops::Range<usize>>,
}

impl YamlBlockSequence {
    /// Finds direct items before the next sibling or ancestor key.
    /// Empty sequences default to two spaces beyond the owner key.
    fn new(lines: &[String], key_index: usize, key_indent: usize, parent_end: usize) -> Self {
        let start = key_index + 1;
        let end = (start..parent_end)
            .find(|&index| {
                yaml_indent(&lines[index]).is_some_and(|indent| {
                    indent < key_indent
                        || indent == key_indent && yaml_list_item_value(&lines[index]).is_none()
                })
            })
            .unwrap_or(parent_end);
        let indent = (start..end)
            .find(|&index| yaml_indent(&lines[index]).is_some())
            .and_then(|index| yaml_indent(&lines[index]))
            .unwrap_or(key_indent + 2);
        let starts: Vec<_> = (start..end)
            .filter(|&index| yaml_list_item_value_at_indent(&lines[index], indent).is_some())
            .collect();
        let items = starts
            .iter()
            .enumerate()
            .map(|(index, &start)| start..starts.get(index + 1).copied().unwrap_or(end))
            .collect();
        Self { indent, items }
    }
}

/// Renders parsed flow items under the existing key and node properties.
/// Empty sequences stay inline as `[]`, retaining the header comment.
fn yaml_sequence_lines(
    header: &str,
    indent: usize,
    items: &[String],
    comment: Option<&str>,
) -> Vec<String> {
    let padding = " ".repeat(indent);
    if items.is_empty() {
        return vec![with_yaml_inline_comment(format!("{header} []"), comment)];
    }
    let mut lines = vec![with_yaml_inline_comment(header.to_string(), comment)];
    lines.extend(items.iter().map(|item| format!("{padding}  - {item}")));
    lines
}

fn with_yaml_inline_comment(mut line: String, comment: Option<&str>) -> String {
    if let Some(comment) = comment {
        line.push(' ');
        line.push_str(comment.trim_end());
    }
    line
}

pub(super) fn top_level_yaml_key_index(lines: &[String], key: &str) -> Option<usize> {
    lines
        .iter()
        .position(|line| yaml_key_at_indent(line, 0) == Some(key))
}

pub(super) fn next_top_level_yaml_key_index(lines: &[String], start: usize) -> Option<usize> {
    lines[start..]
        .iter()
        .position(|line| yaml_indent(line) == Some(0) && yaml_key_name(line).is_some())
        .map(|offset| start + offset)
}

pub(super) fn yaml_key_at_indent(line: &str, indent: usize) -> Option<&str> {
    if yaml_indent(line)? != indent {
        return None;
    }
    yaml_key_name(line)
}

pub(super) fn yaml_key_value_at_indent<'a>(
    line: &'a str,
    indent: usize,
    key: &str,
) -> Option<&'a str> {
    if yaml_indent(line)? != indent {
        return None;
    }
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let (line_key, value) = trimmed.split_once(':')?;
    (line_key.trim() == key).then_some(value.trim())
}

pub(super) fn yaml_key_name(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
        return None;
    }
    let (key, _) = trimmed.split_once(':')?;
    let key = key.trim();
    (!key.is_empty()).then_some(key)
}

pub(super) fn yaml_indent(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    Some(line.len() - trimmed.len())
}

pub(super) fn yaml_list_item_value(line: &str) -> Option<&str> {
    let value = line.trim().strip_prefix('-')?;
    // A bare indicator is still a list item; its value may be on the next line.
    (value.is_empty() || value.starts_with(' ')).then(|| value.trim())
}

pub(super) fn yaml_list_item_value_at_indent(line: &str, indent: usize) -> Option<&str> {
    if yaml_indent(line)? != indent {
        return None;
    }
    yaml_list_item_value(line)
}

/// Matches a direct scalar, either inline or below a bare indicator. Additional
/// content makes it a multiline scalar or collection, not the requested plugin.
fn yaml_list_item_matches_at_indent(lines: &[String], indent: usize, value: &str) -> bool {
    let Some(item) = lines
        .first()
        .and_then(|line| yaml_list_item_value_at_indent(line, indent))
    else {
        return false;
    };
    let mut continuation = lines[1..].iter().filter(|line| yaml_indent(line).is_some());
    let scalar = if strip_yaml_inline_comment(item).is_empty() {
        let Some(line) = continuation.next() else {
            return false;
        };
        if yaml_indent(line).is_none_or(|depth| depth <= indent) {
            return false;
        }
        line.trim()
    } else {
        item
    };
    continuation.next().is_none() && yaml_scalar_value(scalar) == value
}

/// Separates leading anchor/tag properties from a node's actual content.
fn yaml_node_content(value: &str) -> &str {
    let mut value = strip_yaml_inline_comment(value).trim();
    while value.starts_with('&') || value.starts_with('!') {
        value = value
            .find(char::is_whitespace)
            .map(|index| value[index..].trim_start())
            .unwrap_or_default();
    }
    value
}

pub(super) fn yaml_flow_sequence_items(value: &str) -> Option<Vec<String>> {
    let value = yaml_node_content(value);
    let inner = value.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }

    let mut items = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut escaped = false;

    for ch in inner.chars() {
        if let Some(quote_char) = quote {
            current.push(ch);
            if quote_char == '"' && ch == '\\' && !escaped {
                escaped = true;
                continue;
            }
            if ch == quote_char && !escaped {
                quote = None;
            }
            escaped = false;
            continue;
        }

        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            ',' => {
                items.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(ch),
        }
    }

    if quote.is_some() {
        return None;
    }

    items.push(current.trim().to_string());
    Some(items)
}

pub(super) fn yaml_scalar_value(value: &str) -> String {
    let value = strip_yaml_inline_comment(value).trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let quoted = (bytes[0] == b'"' && bytes[value.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[value.len() - 1] == b'\'');
        if quoted {
            return value[1..value.len() - 1].to_string();
        }
    }
    value.to_string()
}

pub(super) fn strip_yaml_inline_comment(value: &str) -> &str {
    match yaml_inline_comment(value) {
        Some(comment) => value[..value.len() - comment.len()].trim_end(),
        None => value,
    }
}

pub(super) fn yaml_inline_comment(value: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;

    for (index, ch) in value.char_indices() {
        if let Some(quote_char) = quote {
            if quote_char == '"' && ch == '\\' && !escaped {
                escaped = true;
                continue;
            }
            if ch == quote_char && !escaped {
                quote = None;
            }
            escaped = false;
            continue;
        }

        match ch {
            '"' | '\'' => quote = Some(ch),
            '#' if index == 0 || value[..index].ends_with(char::is_whitespace) => {
                return Some(&value[index..]);
            }
            _ => {}
        }
    }

    None
}

pub(super) fn join_yaml_lines(lines: Vec<String>, trailing_newline: bool) -> String {
    let mut result = lines.join("\n");
    if trailing_newline || result.is_empty() {
        result.push('\n');
    }
    result
}

pub(super) fn build_codex_config_with_hooks(content: &str) -> String {
    let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
    let trailing_newline = content.ends_with('\n');
    let mut in_top_level_features = false;
    let mut features_header_index = None;
    let mut hooks_index = None;
    let mut deprecated_hooks_indexes = Vec::new();

    for (index, line) in lines.iter().enumerate() {
        if let Some(header) = toml_table_header(line) {
            in_top_level_features = header == "[features]";
            if in_top_level_features && features_header_index.is_none() {
                features_header_index = Some(index);
            }
            continue;
        }

        if !in_top_level_features {
            continue;
        }

        if is_toml_key(line, "codex_hooks") {
            deprecated_hooks_indexes.push(index);
        } else if is_toml_key(line, "hooks") {
            hooks_index = Some(index);
        }
    }

    if let Some(index) = hooks_index {
        lines[index] = "hooks = true".to_string();
    }

    for index in deprecated_hooks_indexes.into_iter().rev() {
        lines.remove(index);
    }

    if hooks_index.is_none() {
        if let Some(index) = features_header_index {
            lines.insert(index + 1, "hooks = true".to_string());
            return join_toml_lines(lines, trailing_newline);
        }

        let mut result = content.trim_end_matches('\n').to_string();
        if !result.is_empty() {
            result.push('\n');
            result.push('\n');
        }
        result.push_str("[features]\nhooks = true\n");
        return result;
    }

    join_toml_lines(lines, trailing_newline)
}

pub(super) fn build_kimi_config_with_hooks(content: &str, os: Os, hook_path: &str) -> String {
    let mut result = remove_kimi_config_block(content)
        .trim_end_matches('\n')
        .to_string();
    if !result.is_empty() {
        result.push('\n');
        result.push('\n');
    }

    result.push_str(KIMI_CONFIG_BLOCK_BEGIN);
    result.push('\n');
    for (event, matcher, action) in KIMI_HOOK_EVENTS {
        result.push_str(&kimi_hook_table(event, matcher, os, hook_path, action));
    }
    result.push_str(KIMI_CONFIG_BLOCK_END);
    result.push('\n');
    result
}

pub(super) fn kimi_hook_table(
    event: &str,
    matcher: Option<&str>,
    os: Os,
    hook_path: &str,
    action: &str,
) -> String {
    let command = hook_command(os, hook_path, Some(action));
    let matcher = matcher
        .map(|matcher| format!("matcher = {}\n", toml_basic_string(matcher)))
        .unwrap_or_default();
    format!(
        "[[hooks]]\nevent = {}\n{matcher}command = {}\ntimeout = 10\n\n",
        toml_basic_string(event),
        toml_basic_string(&command)
    )
}

pub(super) fn remove_kimi_config_block(content: &str) -> String {
    let trailing_newline = content.ends_with('\n');
    let mut lines = Vec::new();
    let mut in_block = false;
    let mut removed_block = false;

    for line in content.lines() {
        if line.trim() == KIMI_CONFIG_BLOCK_BEGIN {
            in_block = true;
            removed_block = true;
            continue;
        }
        if in_block {
            if line.trim() == KIMI_CONFIG_BLOCK_END {
                in_block = false;
            }
            continue;
        }
        lines.push(line.to_string());
    }

    if !removed_block {
        return content.to_string();
    }

    let mut result = join_toml_lines(lines, trailing_newline);
    while result.ends_with("\n\n") {
        result.pop();
    }
    if result == "\n" {
        String::new()
    } else {
        result
    }
}

pub(super) fn toml_basic_string(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for ch in value.chars() {
        match ch {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\u{08}' => result.push_str("\\b"),
            '\t' => result.push_str("\\t"),
            '\n' => result.push_str("\\n"),
            '\u{0c}' => result.push_str("\\f"),
            '\r' => result.push_str("\\r"),
            ch if ch <= '\u{1f}' || ch == '\u{7f}' => {
                result.push_str(&format!("\\u{:04X}", ch as u32));
            }
            ch => result.push(ch),
        }
    }
    result.push('"');
    result
}

pub(super) fn join_toml_lines(lines: Vec<String>, trailing_newline: bool) -> String {
    let mut result = lines.join("\n");
    if trailing_newline || result.is_empty() {
        result.push('\n');
    }
    result
}

pub(super) fn toml_table_header(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') || !trimmed.starts_with('[') {
        return None;
    }

    let header_end = if trimmed.starts_with("[[") {
        trimmed.find("]]").map(|index| index + 2)?
    } else {
        trimmed.find(']').map(|index| index + 1)?
    };
    let header = &trimmed[..header_end];
    let rest = trimmed[header_end..].trim_start();
    if !rest.is_empty() && !rest.starts_with('#') {
        return None;
    }

    Some(header)
}

pub(super) fn is_toml_key(line: &str, key: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.starts_with('#') || !trimmed.starts_with(key) {
        return false;
    }

    trimmed[key.len()..].trim_start().starts_with('=')
}
