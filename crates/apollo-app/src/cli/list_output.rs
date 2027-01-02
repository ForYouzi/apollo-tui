//! Human output is opt-in by command and stdout device, never by API response alone.
use std::io::{self, IsTerminal};

use clap::{Arg, ArgAction, ArgMatches};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::api::schema::Method;

pub(super) fn arguments(mut args: Vec<Arg>) -> Vec<Arg> {
    args.push(
        Arg::new("json")
            .long("json")
            .action(ArgAction::SetTrue)
            .help("Print the full JSON response (the default when stdout is piped)"),
    );
    args
}

pub(super) fn json_requested(matches: &ArgMatches) -> bool {
    matches
        .try_get_one::<bool>("json")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false)
}

struct Table {
    kind: &'static str,
    rows: &'static str,
    columns: Vec<(&'static str, &'static str)>,
}

impl Table {
    fn for_method(method: &Method) -> Option<Self> {
        let (kind, rows, columns) = match method {
            Method::AgentList(_) | Method::AgentListScoped(_) => (
                "agent_list",
                "agents",
                vec![
                    ("PANE ID", "pane_id"),
                    ("NAME", "name"),
                    ("AGENT", "agent"),
                    ("STATUS", "agent_status"),
                ],
            ),
            Method::WorkspaceList(_) => (
                "workspace_list",
                "workspaces",
                vec![
                    ("WORKSPACE ID", "workspace_id"),
                    ("LABEL", "label"),
                    ("TABS", "tab_count"),
                    ("PANES", "pane_count"),
                    ("GROUP", "group_id"),
                ],
            ),
            Method::TabList(_) => (
                "tab_list",
                "tabs",
                vec![
                    ("TAB ID", "tab_id"),
                    ("WORKSPACE ID", "workspace_id"),
                    ("LABEL", "label"),
                    ("PANES", "pane_count"),
                ],
            ),
            Method::PaneList(_) => (
                "pane_list",
                "panes",
                vec![
                    ("PANE ID", "pane_id"),
                    ("TAB ID", "tab_id"),
                    ("LABEL", "label"),
                    ("CWD", "cwd"),
                ],
            ),
            _ => return None,
        };
        Some(Self {
            kind,
            rows,
            columns,
        })
    }

    fn write(&self, result: &Value, out: &mut impl io::Write) -> io::Result<()> {
        let invalid = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid {} response", self.kind),
            )
        };
        let rows = result[self.rows]
            .as_array()
            .filter(|_| result["type"].as_str() == Some(self.kind))
            .ok_or_else(invalid)?;
        let detached_rows: &[Value] = if self.kind == "agent_list" {
            match result.get("detached_agents") {
                None | Some(Value::Null) => &[],
                Some(value) => value.as_array().ok_or_else(invalid)?.as_slice(),
            }
        } else {
            &[]
        };
        let children: &[Value] = match result.get("children") {
            Some(value) if self.kind == "agent_list" => value.as_array().ok_or_else(invalid)?,
            _ => &[],
        };
        if rows.is_empty() && detached_rows.is_empty() && children.is_empty() {
            return writeln!(out, "No {}.", self.rows);
        }
        // Validate and measure everything before printing; never present a partial malformed response as a list.
        let mut lines = Vec::with_capacity(rows.len() + 1);
        if !rows.is_empty() {
            lines.push(self.columns.iter().map(|(title, _)| (*title).to_owned()).collect());
            for row in rows {
                let mut cells = Vec::with_capacity(self.columns.len());
                for (_, key) in &self.columns {
                    let field = if *key == "name" { shown_name(row) } else { &row[key] };
                    cells.push(match *key {
                        "tab_count" | "pane_count" => {
                            field.as_u64().ok_or_else(invalid)?.to_string()
                        }
                        "label" | "name" | "agent" | "cwd" | "group_id"
                            if field.is_null() || field.as_str() == Some("") =>
                        {
                            "-".into()
                        }
                        _ => sanitize_cell(
                            field.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)?,
                        ),
                    });
                }
                lines.push(cells);
            }
        }
        let mut detached_lines = Vec::new();
        if !detached_rows.is_empty() {
            detached_lines.push(vec![
                "TERMINAL ID".to_owned(),
                "NAME".to_owned(),
                "AGENT".to_owned(),
                "STATUS".to_owned(),
            ]);
            for row in detached_rows {
                let terminal_id = sanitize_cell(
                    row["terminal_id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid)?,
                );
                let name = match shown_name(row) {
                    Value::Null => "-".into(),
                    v if v.as_str() == Some("") => "-".into(),
                    v => sanitize_cell(v.as_str().ok_or_else(invalid)?),
                };
                let agent = match row.get("agent") {
                    None | Some(Value::Null) => "-".into(),
                    Some(v) if v.as_str() == Some("") => "-".into(),
                    Some(v) => sanitize_cell(v.as_str().ok_or_else(invalid)?),
                };
                let status = sanitize_cell(
                    row["agent_status"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or_else(invalid)?,
                );
                detached_lines.push(vec![terminal_id, name, agent, format!("detached ({status})")]);
            }
        }
        let mut child_lines = Vec::new();
        if !children.is_empty() {
            child_lines.push(["TERMINAL ID", "NAME", "FROM", "STATUS"].map(str::to_owned).into());
        }
        for child in children {
            let agent = &child["agent"];
            let names = [shown_name(agent), &agent["display_agent"], &agent["agent"]];
            let name = names.into_iter().find_map(Value::as_str).unwrap_or("-");
            let mut cells = [&agent["terminal_id"], &child["starter"]["name"], &agent["agent_status"]]
                .into_iter()
                .map(|cell| cell.as_str().map(sanitize_cell).ok_or_else(invalid));
            let mut next = || cells.next().unwrap_or_else(|| Err(invalid()));
            child_lines.push(vec![next()?, sanitize_cell(name), next()?, next()?]);
        }
        let titled = [
            ("STARTED BY AGENTS", child_lines),
            ("BACKGROUND AGENTS", detached_lines),
        ];
        let mut is_first = lines.is_empty();
        if !lines.is_empty() {
            write_table_lines(&lines, out)?;
        }
        for (title, lines) in titled.into_iter().filter(|(_, lines)| !lines.is_empty()) {
            if !std::mem::take(&mut is_first) {
                writeln!(out)?;
            }
            writeln!(out, "{title}")?;
            write_table_lines(&lines, out)?;
        }
        Ok(())
    }
}

/// What people read as the name of an agent. A server that does not tell it has only a given one.
fn shown_name(agent: &Value) -> &Value {
    let shown = &agent["names"]["agent"];
    if shown.is_null() { &agent["name"] } else { shown }
}

pub(super) fn sanitize_cell(raw: &str) -> String {
    raw.chars()
        .map(|ch| {
            if ch.is_control()
                || matches!(ch, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

fn write_table_lines(lines: &[Vec<String>], out: &mut impl io::Write) -> io::Result<()> {
    let columns = lines.first().map_or(0, Vec::len);
    let width = |i: usize| lines.iter().map(|row| row[i].width()).max().unwrap_or(0);
    let widths: Vec<_> = (0..columns).map(width).collect();
    for row in lines {
        let Some((last, cells)) = row.split_last() else { continue };
        for (cell, width) in cells.iter().zip(&widths) {
            let pad = width - cell.width() + 2;
            write!(out, "{cell}{:pad$}", "")?;
        }
        writeln!(out, "{last}")?;
    }
    Ok(())
}

pub(super) fn print(method: &Method, json: bool, response: &Value) -> io::Result<i32> {
    if !json && response.get("error").is_none() {
        if let Some(table) = Table::for_method(method).filter(|_| io::stdout().is_terminal()) {
            crate::platform::begin_cli_output();
            table.write(&response["result"], &mut io::stdout().lock())?;
            return Ok(0);
        }
    }
    super::print_response(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::EmptyParams;
    use serde_json::json;

    #[test]
    fn list_tables_match_the_resource_schemas_and_empty_messages() {
        for (method, kind, key, row, cells) in [
            (
                Method::AgentList(Default::default()),
                "agent_list",
                "agents",
                json!({"pane_id":"w1:p1","agent_status":"working"}),
                vec!["w1:p1", "-", "-", "working"],
            ),
            (
                Method::WorkspaceList(Default::default()),
                "workspace_list",
                "workspaces",
                json!({"workspace_id":"w1","label":"Build","tab_count":3,"pane_count":12,"group_id":"g-4be1"}),
                vec!["w1", "Build", "3", "12", "g-4be1"],
            ),
            (
                Method::TabList(Default::default()),
                "tab_list",
                "tabs",
                json!({"tab_id":"w1:t2","workspace_id":"w1","label":"Docs","pane_count":4}),
                vec!["w1:t2", "w1", "Docs", "4"],
            ),
            (
                Method::PaneList(Default::default()),
                "pane_list",
                "panes",
                json!({"pane_id":"w1:p3","tab_id":"w1:t2","cwd":"/work/cli"}),
                vec!["w1:p3", "w1:t2", "-", "/work/cli"],
            ),
        ] {
            let table = Table::for_method(&method).unwrap();
            let mut out = Vec::new();
            table
                .write(&json!({"type": kind, (key): []}), &mut out)
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out), format!("No {key}.\n"));
            out.clear();
            table
                .write(&json!({"type": kind, (key): [row]}), &mut out)
                .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert_eq!(
                text.lines()
                    .nth(1)
                    .unwrap()
                    .split_whitespace()
                    .collect::<Vec<_>>(),
                cells
            );
        }
    }

    #[test]
    fn list_json_flag_is_client_only_and_distinct_from_a_filter_value() {
        for group in [
            crate::cli::agent::command(),
            crate::cli::workspace_bindings::command(),
            crate::cli::tab::command(),
            crate::cli::pane::command(),
        ] {
            let matches = group
                .clone()
                .try_get_matches_from(["apollo", "list", "--json"]);
            assert!(json_requested(
                matches.unwrap().subcommand_matches("list").unwrap()
            ));
            if ["pane", "tab"].contains(&group.get_name()) {
                let m = group
                    .clone()
                    .try_get_matches_from(["apollo", "list", "--workspace", "--json"])
                    .unwrap();
                assert!(!json_requested(m.subcommand_matches("list").unwrap()));
            }
            assert!(group
                .try_get_matches_from(["apollo", "get", "w1", "--json"])
                .is_err());
        }
    }

    #[test]
    fn list_table_aligns_display_cells_and_preserves_full_ids() {
        let table = Table::for_method(&Method::AgentList(EmptyParams::default())).unwrap();
        let mut output = Vec::new();
        table.write(&json!({"type":"agent_list", "agents":[
            {"pane_id":"w1:p3","name":"文档 review","agent":"codex","agent_status":"idle"},
            {"pane_id":"w123456:p455","name":"Cafe\u{301}","agent":null,"agent_status":"working"}
        ]}), &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let rows: Vec<_> = text.lines().collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[2].starts_with("w123456:p455  Cafe\u{301}"));
        assert_eq!(
            rows[0].split_once("STATUS").unwrap().0.width(),
            rows[1].split_once("idle").unwrap().0.width()
        );
        assert_eq!(
            rows[0].split_once("STATUS").unwrap().0.width(),
            rows[2].split_once("working").unwrap().0.width()
        );
    }

    #[test]
    fn every_agent_has_the_name_that_people_read() {
        let table = Table::for_method(&Method::AgentList(EmptyParams::default())).unwrap();
        let names = |agent: &str| json!({"agent":agent, "short":"x", "given":false});
        let mut out = Vec::new();
        table.write(&json!({"type":"agent_list", "agents":[
            {"pane_id":"w1:p1","names":names("Suite · Fix the login"),"agent":"claude","agent_status":"idle"},
            {"pane_id":"w1:p2","name":"reviewer","agent":"codex","agent_status":"idle"}
        ], "detached_agents":[
            {"terminal_id":"t3","names":names("Measure it"),"agent":"codex","agent_status":"idle"}
        ], "children":[
            {"agent":{"terminal_id":"t4","names":names("tests"),"agent_status":"idle"},"starter":{"name":"Suite · Fix the login"}}
        ]}), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        for name in ["w1:p1    Suite · Fix the login", "w1:p2    reviewer", "Measure it", "tests"] {
            assert!(text.contains(name), "{name}: {text}");
        }
    }

    #[test]
    fn list_table_no_control_sequences_and_no_false_empty_response() {
        let table = Table::for_method(&Method::AgentList(EmptyParams::default())).unwrap();
        let mut out = Vec::new();
        for bad in [
            json!({"type":"agent_list"}),
            json!({"type":"wrong","agents":[]}),
            json!({"type":"agent_list","agents":[{"name":"bad"}]}),
        ] {
            assert!(table.write(&bad, &mut out).is_err());
            assert!(out.is_empty());
        }
        table.write(&json!({"type":"agent_list","agents":[{"pane_id":"w1:p3","agent_status":"idle","name":"x\n\u{1b}[3m\u{202e}y"}]}), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(!text.contains(['\u{1b}', '\u{202e}']));
    }

    #[test]
    fn list_table_says_who_started_an_agent() {
        let table = Table::for_method(&Method::AgentList(EmptyParams::default())).unwrap();
        let mut out = Vec::new();
        let list = json!({
            "type": "agent_list",
            "agents": [{"pane_id": "w1:p1", "agent_status": "idle", "name": "claude"}],
            "children": [{
                "agent": {"terminal_id": "t3", "name": "tests", "agent_status": "working"},
                "starter": {"id": "w1:p1", "name": "claude"},
            }],
        });
        table.write(&list, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let rows: Vec<_> = text.lines().skip(3).map(|row| row.split_whitespace().collect::<Vec<_>>().join(" ")).collect();
        let expected = ["STARTED BY AGENTS", "TERMINAL ID NAME FROM STATUS", "t3 tests claude working"];
        assert_eq!(rows, expected);
    }

    #[test]
    fn list_table_renders_detached_agents_with_and_without_attached_agents() {
        let table = Table::for_method(&Method::AgentList(EmptyParams::default())).unwrap();
        let mut out = Vec::new();
        table
            .write(
                &json!({
                    "type": "agent_list",
                    "agents": [],
                    "detached_agents": [{
                        "terminal_id": "term_1",
                        "name": "bg-reviewer",
                        "agent": "claude-code",
                        "agent_status": "working"
                    }]
                }),
                &mut out,
            )
            .unwrap();
        let detached_only = String::from_utf8(out).unwrap();
        assert!(!detached_only.contains("No agents."));
        assert!(detached_only.contains("BACKGROUND AGENTS"));
        assert!(detached_only.contains("term_1"));
        assert!(detached_only.contains("bg-reviewer"));
        assert!(detached_only.contains("detached (working)"));

        let mut both = Vec::new();
        table
            .write(
                &json!({
                    "type": "agent_list",
                    "agents": [{"pane_id":"w1:p1","name":"fg","agent":"codex","agent_status":"idle"}],
                    "detached_agents": [{
                        "terminal_id": "term_2",
                        "name": null,
                        "agent": "pi",
                        "agent_status": "done"
                    }]
                }),
                &mut both,
            )
            .unwrap();
        let combined = String::from_utf8(both).unwrap();
        assert!(combined.contains("w1:p1"));
        assert!(combined.contains("BACKGROUND AGENTS"));
        assert!(combined.contains("term_2"));
        assert!(combined.contains("detached (done)"));
    }
}
