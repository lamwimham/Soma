use super::*;
use agent_app::catalog::{CatalogError, Translator};
use agent_core::project::ProjectStatus;

fn result(value: serde_json::Value) -> ToolOutcome {
    ToolOutcome::Result { value }
}

#[test]
fn every_bootstrap_ui_key_exists_in_the_catalog() {
    let translator = Translator::default();
    for key in UI_KEYS {
        match translator.translate_strict(key, &[]) {
            Ok(_) | Err(CatalogError::MissingArgument) => {}
            Err(error) => panic!("bootstrap key {key} is not usable: {error:?}"),
        }
    }
}

#[test]
fn bootstrap_messages_preserve_placeholder_templates() {
    let messages = bootstrap_messages(&Translator::default());
    assert_eq!(
        messages["ui.turn.stats"],
        "Rounds: {rounds} · Tool calls: {tools} · Time: {seconds}s"
    );
    assert_eq!(
        messages["ui.mcp.binary_item"],
        "Binary content ({bytes} bytes)"
    );
    assert_eq!(messages["ui.turn.stopped"], "Stopped. Nothing was sent.");
}

#[test]
fn summarizes_memory_and_skill_outcomes_from_the_catalog() {
    let translator = Translator::default();
    assert_eq!(
        tool_summary(
            &translator,
            "memory_search",
            &result(serde_json::json!({"matches": [{"content": "a"}, {"content": "b"}]}))
        ),
        "2 memory matches"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "load_skill",
            &result(serde_json::json!({"id": "cooking", "content": "Stir."}))
        ),
        "Skill loaded: cooking"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "other",
            &result(serde_json::json!({"ok": true}))
        ),
        "Tool completed."
    );
    assert_eq!(
        tool_summary(
            &translator,
            "write_file",
            &result(serde_json::json!({"path": "notes/todo.txt", "bytes": 5}))
        ),
        "File written: notes/todo.txt"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "workspace_list",
            &result(serde_json::json!({
                "path": "",
                "depth": 1,
                "entries": [{"name": "notes"}, {"name": "root.txt"}],
                "truncated": false
            }))
        ),
        "2 workspace entries"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "workspace_read",
            &result(serde_json::json!({"path": "notes/todo.txt", "content": "hi"}))
        ),
        "Read notes/todo.txt"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "workspace_glob",
            &result(serde_json::json!({
                "pattern": "**/*.py",
                "path": "",
                "matches": ["scripts/a.py", "scripts/b.py"],
                "truncated": false
            }))
        ),
        "2 file matches"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "workspace_grep",
            &result(serde_json::json!({
                "pattern": "needle",
                "matches": [{"path": "notes/todo.txt", "line": 1, "text": "needle"}],
                "truncated": false
            }))
        ),
        "1 matches"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "list_scripts",
            &result(serde_json::json!({"scripts": [{"path": "a.py"}, {"path": "b.sh"}]}))
        ),
        "2 scripts found"
    );
}

#[test]
fn summarizes_errors_with_the_stable_code() {
    let translator = Translator::default();
    assert_eq!(
        tool_summary(
            &translator,
            "memory_search",
            &ToolOutcome::Error {
                code: "permission_denied".to_owned(),
            }
        ),
        "Tool failed: permission_denied"
    );
    assert_eq!(
        tool_summary(
            &translator,
            "memory_search",
            &ToolOutcome::Error {
                code: agent_app::DUPLICATE_TOOL_CALL.to_owned(),
            }
        ),
        "Duplicate request skipped."
    );
}

#[test]
fn summarizes_and_classifies_script_exit_codes() {
    let translator = Translator::default();
    let completed = result(serde_json::json!({"path": "scripts/a.py", "exit_code": 0}));
    let failed = result(serde_json::json!({"path": "scripts/a.py", "exit_code": 1}));
    let terminated = result(serde_json::json!({"path": "scripts/a.py", "exit_code": null}));
    assert_eq!(
        tool_summary(&translator, "run_script", &completed),
        "Script completed."
    );
    assert_eq!(
        tool_summary(&translator, "run_script", &failed),
        "Script exited with code 1"
    );
    assert_eq!(
        tool_summary(&translator, "run_script", &terminated),
        "Script ended without an exit code."
    );
    assert_eq!(tool_state("run_script", &completed), "ok");
    assert_eq!(tool_state("run_script", &failed), "error");
    assert_eq!(tool_state("run_script", &terminated), "error");
    // 其他工具的结果即使带 exit_code 字段也保持原有 ok 语义。
    assert_eq!(
        tool_state(
            "write_file",
            &result(serde_json::json!({"path": "a", "exit_code": 1}))
        ),
        "ok"
    );
    assert_eq!(
        tool_state("memory_search", &result(serde_json::json!({"matches": []}))),
        "ok"
    );
    assert_eq!(
        tool_state(
            "run_script",
            &ToolOutcome::Error {
                code: "timeout".to_owned()
            }
        ),
        "error"
    );
    assert_eq!(
        tool_state(
            "run_script",
            &ToolOutcome::Error {
                code: "cancelled".to_owned()
            }
        ),
        "stopped"
    );
}

fn conversation_message(message_id: i64, body: MessageBody) -> ConversationMessage {
    ConversationMessage {
        message_id,
        execution_id: ExecutionId::from(Uuid::from_u128(1)),
        body,
        created_at: chrono::DateTime::parse_from_rfc3339("2026-12-28T09:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    }
}

#[test]
fn maps_blocks_tool_state_and_duration_in_history_views() {
    let translator = Translator::default();
    let record = ToolCallRecord {
        call_id: "call_1".to_owned(),
        name: "write_file".to_owned(),
        arguments: serde_json::json!({"path": "notes/todo.txt", "content": "hi"}),
        outcome: result(serde_json::json!({"path": "notes/todo.txt", "bytes": 2})),
        duration_ms: Some(42),
    };
    let message = conversation_message(
        2,
        MessageBody::Assistant {
            text: Some("Narration.".to_owned()),
            tool_calls: vec![record],
            blocks: vec![
                AssistantBlock::Reasoning {
                    text: "Think first.".to_owned(),
                },
                AssistantBlock::Text {
                    text: "Narration.".to_owned(),
                },
                AssistantBlock::ToolCall {
                    call_id: "call_1".to_owned(),
                },
            ],
        },
    );
    let view = serde_json::to_value(message_view(&message, &translator)).unwrap();
    assert_eq!(
        view["blocks"],
        serde_json::json!([
            {"kind": "reasoning", "text": "Think first."},
            {"kind": "text", "text": "Narration."},
            {"kind": "tool_call", "call_id": "call_1"}
        ])
    );
    assert!(view["tool_calls"][0].get("state").is_none());
    assert_eq!(view["tool_calls"][0]["duration_ms"], 42);
    assert_eq!(view["tool_calls"][0]["outcome"], "result");
    assert!(view["tool_calls"][0].get("arguments").is_none());

    let stopped = ToolCallRecord {
        call_id: "call_2".to_owned(),
        name: "run_script".to_owned(),
        arguments: serde_json::json!({}),
        outcome: ToolOutcome::Error {
            code: "cancelled".to_owned(),
        },
        duration_ms: None,
    };
    let view = serde_json::to_value(tool_view(&stopped, &translator)).unwrap();
    assert!(view.get("state").is_none());
    assert_eq!(view["outcome"], "error");
    assert!(view.get("duration_ms").is_none());

    let failed = ToolCallRecord {
        call_id: "call_3".to_owned(),
        name: "run_script".to_owned(),
        arguments: serde_json::json!({}),
        outcome: ToolOutcome::Error {
            code: "timeout".to_owned(),
        },
        duration_ms: Some(5),
    };
    let view = serde_json::to_value(tool_view(&failed, &translator)).unwrap();
    assert!(view.get("state").is_none());
    assert_eq!(view["duration_ms"], 5);
}

#[test]
fn tool_view_exposes_normalized_artifact_path_and_exit_code() {
    let translator = Translator::default();
    let write = ToolCallRecord {
        call_id: "w1".to_owned(),
        name: "write_file".to_owned(),
        arguments: serde_json::json!({"path": "notes/./todo.txt", "content": "x"}),
        outcome: result(serde_json::json!({"path": "notes/./todo.txt", "bytes": 1})),
        duration_ms: None,
    };
    let view = serde_json::to_value(tool_view(&write, &translator)).unwrap();
    assert_eq!(view["path"], "notes/todo.txt");
    assert!(view.get("exit_code").is_none());

    let run = ToolCallRecord {
        call_id: "r1".to_owned(),
        name: "run_script".to_owned(),
        arguments: serde_json::json!({"path": "scripts/demo.py"}),
        outcome: result(
            serde_json::json!({"path": "scripts/demo.py", "exit_code": 2, "stdout": "", "stderr": ""}),
        ),
        duration_ms: Some(12),
    };
    let view = serde_json::to_value(tool_view(&run, &translator)).unwrap();
    assert_eq!(view["path"], "scripts/demo.py");
    assert_eq!(view["exit_code"], 2);

    for record in [
        ToolCallRecord {
            call_id: "read".to_owned(),
            name: "workspace_read".to_owned(),
            arguments: serde_json::json!({"path": "a.txt"}),
            outcome: result(serde_json::json!({"path": "a.txt", "content": "x"})),
            duration_ms: None,
        },
        ToolCallRecord {
            call_id: "ask".to_owned(),
            name: "ask_question".to_owned(),
            arguments: serde_json::json!({"question": "Which?"}),
            outcome: result(serde_json::json!({"batch_id": "batch"})),
            duration_ms: None,
        },
        ToolCallRecord {
            call_id: "mcp".to_owned(),
            name: "mcp/tavily/tavily_search".to_owned(),
            arguments: serde_json::json!({"query": "x"}),
            outcome: result(serde_json::json!({"path": "nested.txt", "results": []})),
            duration_ms: None,
        },
        ToolCallRecord {
            call_id: "denied".to_owned(),
            name: "write_file".to_owned(),
            arguments: serde_json::json!({"path": "notes/blocked.txt", "content": "x"}),
            outcome: ToolOutcome::Error {
                code: "permission_denied".to_owned(),
            },
            duration_ms: None,
        },
    ] {
        let view = serde_json::to_value(tool_view(&record, &translator)).unwrap();
        assert!(
            view.get("path").is_none(),
            "{} must not expose an artifact path",
            record.name
        );
        assert!(
            view.get("exit_code").is_none(),
            "{} must not expose a script exit code",
            record.name
        );
    }
}

#[test]
fn legacy_messages_synthesize_blocks_when_history_has_none() {
    let translator = Translator::default();
    let message = conversation_message(
        3,
        MessageBody::Assistant {
            text: Some("Legacy reply.".to_owned()),
            tool_calls: vec![ToolCallRecord {
                call_id: "call_legacy".to_owned(),
                name: "memory_search".to_owned(),
                arguments: serde_json::json!({"query": "tea"}),
                outcome: result(serde_json::json!({"matches": []})),
                duration_ms: None,
            }],
            blocks: Vec::new(),
        },
    );
    let view = serde_json::to_value(message_view(&message, &translator)).unwrap();
    assert_eq!(
        view["blocks"],
        serde_json::json!([
            {"kind": "text", "text": "Legacy reply."},
            {"kind": "tool_call", "call_id": "call_legacy"}
        ])
    );
    assert!(view["tool_calls"][0].get("state").is_none());
    let user = conversation_message(4, MessageBody::User("Question".to_owned()));
    let user_view = serde_json::to_value(message_view(&user, &translator)).unwrap();
    assert!(user_view.get("blocks").is_none());
}

fn correlation(project: Option<&str>) -> StreamCorrelation {
    StreamCorrelation {
        request_id: "req-1".to_owned(),
        session_id: "session-1".to_owned(),
        project_id: project.map(str::to_owned),
    }
}

#[test]
fn bounds_live_tool_events_and_large_result_bodies_safely() {
    assert_eq!(bounded_text("hello", 10), ("hello".to_owned(), false));
    assert_eq!(bounded_text("a你b", 4), ("a…".to_owned(), true));
    let translator = Translator::default();
    let with_project = correlation(Some("project-1"));
    let reset = serde_json::to_value(ModelStreamEvent::reset(&with_project)).unwrap();
    assert_eq!(
        reset,
        serde_json::json!({
            "request_id": "req-1",
            "session_id": "session-1",
            "project_id": "project-1",
            "kind": "reset"
        })
    );
    let inbox = serde_json::to_value(ModelStreamEvent::reset(&correlation(None))).unwrap();
    assert!(inbox.get("project_id").is_some());
    assert!(inbox["project_id"].is_null());
    let started = serde_json::to_value(ModelStreamEvent::tool_started(
        &with_project,
        "call_1",
        "run_script",
    ))
    .unwrap();
    assert_eq!(
        started,
        serde_json::json!({
            "request_id": "req-1",
            "session_id": "session-1",
            "project_id": "project-1",
            "kind": "tool_started",
            "call_id": "call_1",
            "name": "run_script",
            "state": "running"
        })
    );
    assert!(started.get("text").is_none());
    assert!(started.get("arguments").is_none());

    let finished = serde_json::to_value(ModelStreamEvent::tool_finished(
        &with_project,
        &translator,
        "call_1",
        "write_file",
        &result(serde_json::json!({"path": "notes/todo.txt", "bytes": 2})),
        Some(42),
    ))
    .unwrap();
    assert_eq!(
        finished,
        serde_json::json!({
            "request_id": "req-1",
            "session_id": "session-1",
            "project_id": "project-1",
            "kind": "tool_finished",
            "call_id": "call_1",
            "name": "write_file",
            "state": "ok",
            "summary": "File written: notes/todo.txt",
            "outcome": "result",
            "duration_ms": 42
        })
    );
    assert!(finished.get("body").is_none());
    assert!(finished.get("value").is_none());

    let failed_script = serde_json::to_value(ModelStreamEvent::tool_finished(
        &with_project,
        &translator,
        "call_3",
        "run_script",
        &result(serde_json::json!({"path": "scripts/probe.py", "exit_code": 1})),
        Some(12),
    ))
    .unwrap();
    assert_eq!(failed_script["state"], "error");
    assert_eq!(failed_script["summary"], "Script exited with code 1");
    assert_eq!(failed_script["outcome"], "result");

    let cancelled = serde_json::to_value(ModelStreamEvent::tool_finished(
        &with_project,
        &translator,
        "call_2",
        "run_script",
        &ToolOutcome::Error {
            code: "cancelled".to_owned(),
        },
        None,
    ))
    .unwrap();
    assert_eq!(cancelled["state"], "stopped");
    assert_eq!(cancelled["outcome"], "error");
    assert!(cancelled.get("duration_ms").is_none());

    let large = ToolCallRecord {
        call_id: "call_big".to_owned(),
        name: "memory_search".to_owned(),
        arguments: serde_json::json!({}),
        outcome: result(serde_json::json!({"value": "你".repeat(4000)})),
        duration_ms: None,
    };
    let body = tool_view(&large, &translator).body.unwrap();
    assert!(body.len() <= 4000);
    assert!(body.ends_with('…'));
    assert!(std::str::from_utf8(body.as_bytes()).is_ok());
}

#[test]
fn project_view_marks_default_and_duplicate_copy_stays_stable() {
    let translator = Translator::default();
    assert_eq!(
        translator.translate("ui.project.duplicate_name", &[("name", "Trip")]),
        "Trip copy"
    );
    let agent =
        agent_core::identity::AgentDid::try_from("did:web:agent.example".to_owned()).unwrap();
    let project = Project::new(
        agent,
        "Trip",
        Some("summary"),
        vec!["jp".to_owned()],
        Some("/tmp/trip"),
        ProjectStatus::Active,
        chrono::DateTime::parse_from_rfc3339("2026-12-28T09:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc),
    )
    .unwrap();
    let project_id = project.project_id;
    let view = project_view(project, Some(project_id));
    assert_eq!(view.project_id, Uuid::from(project_id).to_string());
    assert_eq!(view.status, "active");
    assert!(view.is_default);
    let other = project_view(
        Project::new(
            agent_core::identity::AgentDid::try_from("did:web:agent.example".to_owned()).unwrap(),
            "Other",
            None,
            Vec::new(),
            None,
            ProjectStatus::Draft,
            chrono::DateTime::parse_from_rfc3339("2026-12-28T09:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
        )
        .unwrap(),
        Some(ProjectId::from(Uuid::from_u128(99))),
    );
    assert_eq!(other.status, "draft");
    assert!(!other.is_default);
}

#[test]
fn turn_view_carries_target_correlation() {
    let view = TurnView {
        request_id: "req-1".to_owned(),
        session_id: "session-1".to_owned(),
        project_id: Some("project-1".to_owned()),
        status: "completed".to_owned(),
        reply: Some("Done.".to_owned()),
        error: None,
        messages: Vec::new(),
        stats: None,
        hook_runs: Vec::new(),
    };
    let json = serde_json::to_value(view).unwrap();
    assert_eq!(json["request_id"], "req-1");
    assert_eq!(json["session_id"], "session-1");
    assert_eq!(json["project_id"], "project-1");
    let inbox = TurnView {
        request_id: "req-2".to_owned(),
        session_id: "session-2".to_owned(),
        project_id: None,
        status: "failed".to_owned(),
        reply: None,
        error: None,
        messages: Vec::new(),
        stats: None,
        hook_runs: Vec::new(),
    };
    let json = serde_json::to_value(inbox).unwrap();
    assert!(json.get("project_id").is_some());
    assert!(json["project_id"].is_null());
}

#[test]
fn turn_view_serializes_hook_runs_with_stable_fields() {
    use agent_core::hook::{HookOutcome, HookPoint, HookRunRecord, HookSource};

    let view = TurnView {
        request_id: "req-hooks".to_owned(),
        session_id: "session-hooks".to_owned(),
        project_id: None,
        status: "completed".to_owned(),
        reply: Some("Done.".to_owned()),
        error: None,
        messages: Vec::new(),
        stats: None,
        hook_runs: vec![
            HookRunRecord {
                point: HookPoint::PreToolUse,
                name: "guard".to_owned(),
                source: HookSource::User,
                duration_ms: 12,
                outcome: HookOutcome::Denied,
                decision_code: Some("hook_denied".to_owned()),
            },
            HookRunRecord {
                point: HookPoint::PostToolUse,
                name: "memory-context".to_owned(),
                source: HookSource::Builtin,
                duration_ms: 0,
                outcome: HookOutcome::Ok,
                decision_code: None,
            },
        ],
    };
    let json = serde_json::to_value(view).unwrap();
    assert_eq!(
        json["hook_runs"],
        serde_json::json!([
            {
                "point": "pre_tool_use",
                "name": "guard",
                "source": "user",
                "duration_ms": 12,
                "outcome": "denied",
                "decision_code": "hook_denied"
            },
            {
                "point": "post_tool_use",
                "name": "memory-context",
                "source": "builtin",
                "duration_ms": 0,
                "outcome": "ok"
            }
        ])
    );
}
