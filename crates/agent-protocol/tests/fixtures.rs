use agent_protocol::{HostCommand, HostEvent, PROTOCOL_VERSION, ToolCallId, ToolName, TurnId};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[test]
fn v1_fixtures_parse_and_preserve_event_invariants() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("v1");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .expect("fixture directory")
        .map(|entry| entry.expect("fixture entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no v1 fixtures found");

    let mut tool_names: Vec<ToolName> = Vec::new();
    let mut kinds = HashSet::new();
    for path in files {
        let content = fs::read_to_string(&path).expect("read fixture");
        let fixture: Value = serde_json::from_str(&content).expect("fixture JSON");
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("fixture stem");
        assert_eq!(fixture["version"], PROTOCOL_VERSION);
        assert_eq!(fixture["name"], stem);
        let commands = fixture["commands"].as_array().expect("commands array");
        for command in commands {
            let parsed: HostCommand =
                serde_json::from_value(command.clone()).expect("fixture command parses");
            assert!(!parsed.kind().is_empty());
        }
        let events = fixture["events"].as_array().expect("events array");
        assert!(!events.is_empty(), "{stem} must have events");

        let mut parsed_events = Vec::with_capacity(events.len());
        for event in events {
            parsed_events.push(
                serde_json::from_value::<HostEvent>(event.clone()).expect("fixture event parses"),
            );
        }
        match &parsed_events[0] {
            HostEvent::HostReady { host } => {
                assert_eq!(host.protocol_version, PROTOCOL_VERSION, "{stem}");
            }
            other => panic!("{stem}: first event must be host_ready, got {other:?}"),
        }

        let mut open_tools: HashSet<ToolCallId> = HashSet::new();
        let mut open_turns: HashSet<TurnId> = HashSet::new();
        let mut has_completed = false;
        for event in &parsed_events {
            kinds.insert(event.kind());
            match event {
                HostEvent::TurnStarted { turn_id, .. } => {
                    assert!(open_turns.insert(turn_id.clone()), "{stem}: duplicate turn");
                }
                HostEvent::Completed { turn_id, .. } => {
                    has_completed = true;
                    assert!(
                        open_turns.remove(turn_id),
                        "{stem}: completed turn without start: {turn_id}"
                    );
                }
                HostEvent::ToolCallStarted {
                    tool_call_id,
                    tool_name,
                    ..
                } => {
                    if !tool_names.contains(tool_name) {
                        tool_names.push(*tool_name);
                    }
                    assert!(
                        open_tools.insert(tool_call_id.clone()),
                        "{stem}: duplicate open tool {tool_call_id}"
                    );
                }
                HostEvent::ToolOutput { tool_call_id, .. } => {
                    assert!(
                        open_tools.contains(tool_call_id),
                        "{stem}: tool_output without open tool {tool_call_id}"
                    );
                }
                HostEvent::ToolFinished { result, .. } => {
                    assert!(
                        open_tools.remove(&result.tool_call_id),
                        "{stem}: tool_finished without open tool {}",
                        result.tool_call_id
                    );
                }
                _ => {}
            }
        }
        assert!(open_tools.is_empty(), "{stem}: unfinished tool calls");
        assert!(open_turns.is_empty(), "{stem}: unfinished turns");
        assert!(
            has_completed || stem == "approval_diff_completions",
            "{stem}"
        );
    }

    for tool in [
        ToolName::Read,
        ToolName::Glob,
        ToolName::Grep,
        ToolName::Edit,
        ToolName::Write,
        ToolName::Patch,
        ToolName::Shell,
    ] {
        assert!(tool_names.contains(&tool), "missing fixture for {tool:?}");
    }
    for kind in [
        "assistant_delta",
        "assistant_finished",
        "tool_output",
        "todo_updated",
        "context_updated",
        "file_changes_updated",
        "approval_requested",
        "approval_resolved",
        "file_completions_updated",
        "file_diff_ready",
        "file_diff_failed",
        "turn_cancelled",
        "queued_inputs_updated",
        "session_reset",
        "error",
    ] {
        assert!(kinds.contains(kind), "no fixture exercises {kind}");
    }
}
