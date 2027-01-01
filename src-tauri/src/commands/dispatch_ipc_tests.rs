use super::*;
use agent_infra::mcp::{McpPromptMessage, McpRemoteSkillFile};
use chrono::TimeZone;

fn record(outcome: Option<ToolOutcome>) -> DispatchRecord {
    DispatchRecord {
        attempt: agent_core::conversation::ToolAttempt {
            execution_id: ExecutionId::from(Uuid::from_u128(1)),
            call_id: "call_1".to_owned(),
            tool_name: "echo".to_owned(),
            started_at: chrono::Utc.timestamp_opt(1_800_000_000, 0).unwrap(),
        },
        outcome,
    }
}

#[test]
fn maps_resolutions_to_stable_tool_outcomes() {
    assert_eq!(
        resolution_outcome(DispatchResolution::Completed {
            value: serde_json::json!({"ok": true})
        }),
        ToolOutcome::Result {
            value: serde_json::json!({"ok": true})
        }
    );
    assert_eq!(
        resolution_outcome(DispatchResolution::NotExecuted),
        ToolOutcome::Error {
            code: "not_executed".to_owned()
        }
    );
    assert_eq!(
        resolution_outcome(DispatchResolution::Unknown),
        ToolOutcome::Error {
            code: "unknown_outcome".to_owned()
        }
    );
}

#[test]
fn maps_dispatch_records_with_optional_outcome() {
    let pending = dispatch_view(record(None));
    assert_eq!(pending.call_id, "call_1");
    assert!(pending.outcome.is_none());
    let confirmed = dispatch_view(record(Some(ToolOutcome::Error {
        code: "unknown_outcome".to_owned(),
    })));
    assert_eq!(
        confirmed.outcome,
        Some(serde_json::json!({"kind": "error", "code": "unknown_outcome"}))
    );
}

#[test]
fn maps_mcp_capability_read_views() {
    let server_id = McpServerId::try_from("echo").unwrap();
    let resource = mcp_resource_view(McpResourceContent {
        server_id: server_id.clone(),
        uri: "doc://guide".to_owned(),
        items: vec![
            McpResourceItem::Text {
                uri: "doc://guide".to_owned(),
                mime_type: Some("text/plain".to_owned()),
                text: "hello".to_owned(),
            },
            McpResourceItem::Binary {
                uri: "doc://blob".to_owned(),
                mime_type: None,
                bytes: 8,
            },
            McpResourceItem::Unsupported,
        ],
        truncated: true,
    });
    assert_eq!(resource.server_id, "echo");
    assert!(resource.truncated);
    assert_eq!(resource.items.len(), 3);
    assert_eq!(resource.items[0].kind, "text");
    assert_eq!(resource.items[0].text.as_deref(), Some("hello"));
    assert_eq!(resource.items[1].kind, "binary");
    assert_eq!(resource.items[1].bytes, Some(8));
    assert_eq!(resource.items[2].kind, "unsupported");

    let prompt = mcp_prompt_view(McpPromptResult {
        server_id: server_id.clone(),
        name: "summarize".to_owned(),
        messages: vec![McpPromptMessage {
            role: "user".to_owned(),
            text: "topic".to_owned(),
        }],
        truncated: false,
    });
    assert_eq!(prompt.name, "summarize");
    assert_eq!(prompt.messages[0].role, "user");
    assert_eq!(prompt.messages[0].text, "topic");

    let manifest = McpRemoteSkill {
        server_id: server_id.clone(),
        name: "notes".to_owned(),
        description: "Remote notes".to_owned(),
        version: "1.0.0".to_owned(),
        digest: "deadbeef".to_owned(),
        files: vec![McpRemoteSkillFile {
            path: "guide.md".to_owned(),
            digest: Some("cafebabe".to_owned()),
        }],
    };
    let loaded = mcp_loaded_skill_view(McpLoadedRemoteSkill {
        skill: manifest,
        instructions: "read me".to_owned(),
        truncated: false,
    });
    assert_eq!(loaded.skill.name, "notes");
    assert_eq!(loaded.instructions, "read me");
    assert_eq!(loaded.skill.files.len(), 1);

    let file = mcp_skill_file_view(McpRemoteSkillFileContent {
        server_id,
        skill: "notes".to_owned(),
        path: "guide.md".to_owned(),
        digest: Some("cafebabe".to_owned()),
        text: "content".to_owned(),
        truncated: true,
    });
    assert_eq!(file.skill, "notes");
    assert!(file.truncated);
}

fn temporary_open_directory(label: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("soma-open-{label}-{}", Uuid::now_v7()));
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

#[test]
fn validates_open_with_application_bundles_and_launch_arguments() {
    let directory = temporary_open_directory("bundle");
    let app = directory.join("Preview.app");
    std::fs::create_dir_all(&app).unwrap();
    let fake_app = directory.join("Fake.app");
    std::fs::write(&fake_app, b"not a bundle").unwrap();
    let plain_directory = directory.join("Documents");
    std::fs::create_dir_all(&plain_directory).unwrap();

    assert_eq!(
        validate_application_bundle(&app).unwrap(),
        std::fs::canonicalize(&app).unwrap()
    );
    assert!(validate_application_bundle(&fake_app).is_err());
    assert!(validate_application_bundle(&plain_directory).is_err());
    assert!(validate_application_bundle(&directory.join("Missing.app")).is_err());
    assert!(validate_application_bundle(Path::new("Preview.app")).is_err());
    assert!(validate_application_bundle(Path::new("")).is_err());

    let target = Path::new("/Users/example/workspace/a b.pdf");
    assert_eq!(
        open_launch_args(target, None),
        vec![OsString::from("/Users/example/workspace/a b.pdf")]
    );
    assert_eq!(
        open_launch_args(target, Some(&app)),
        vec![
            OsString::from("-a"),
            app.as_os_str().to_os_string(),
            target.as_os_str().to_os_string(),
        ]
    );
    let _ = std::fs::remove_dir_all(&directory);
}

#[test]
fn maps_context_checkpoint_with_bounded_summary() {
    let created_at = chrono::Utc.timestamp_opt(1_800_000_000, 0).unwrap();
    let checkpoint = |summary: String| agent_core::conversation::CompactionCheckpoint {
        checkpoint_id: Uuid::from_u128(7),
        previous_checkpoint_id: None,
        execution_id: None,
        shadowed_from_message_id: 2,
        shadowed_to_message_id: 9,
        summary_bytes: summary.len() as u32,
        summary,
        model: "deepseek-chat".to_owned(),
        prompt_version: 3,
        input_tokens: Some(1200),
        output_tokens: Some(180),
        created_at,
    };

    let short = context_checkpoint_view(checkpoint("Summary text".to_owned()));
    assert_eq!(short.checkpoint_id, Uuid::from_u128(7).to_string());
    assert_eq!(short.shadowed_from_message_id, 2);
    assert_eq!(short.shadowed_to_message_id, 9);
    assert_eq!(short.summary, "Summary text");
    assert!(!short.summary_truncated);
    assert_eq!(short.model, "deepseek-chat");
    assert_eq!(short.prompt_version, 3);
    assert_eq!(short.input_tokens, Some(1200));
    assert_eq!(short.output_tokens, Some(180));
    assert_eq!(short.created_at, created_at.to_rfc3339());

    let long = "é".repeat(MAX_CONTEXT_SUMMARY_BYTES);
    let truncated = context_checkpoint_view(checkpoint(long));
    assert!(truncated.summary_truncated);
    assert!(truncated.summary.len() <= MAX_CONTEXT_SUMMARY_BYTES);
    assert!(truncated.summary.ends_with('…'));
    assert!(truncated.summary.chars().all(|ch| ch == 'é' || ch == '…'));
    assert!(truncated.summary.is_char_boundary(truncated.summary.len()));
}

#[test]
fn maps_terminal_snapshot_status_and_metadata() {
    let snapshot = TerminalSnapshot {
        terminal_id: "019fb000-0000-7000-8000-000000000001".to_owned(),
        status: agent_host::TerminalStatus::Exited,
        exit_code: Some(0),
        signal: None,
        data: "hello\r\n".to_owned(),
        next_cursor: 7,
        truncated: true,
        has_more: false,
        cols: 100,
        rows: 30,
    };
    let view = terminal_snapshot_view(snapshot);
    assert_eq!(view.status, "exited");
    assert_eq!(view.exit_code, Some(0));
    assert_eq!(view.next_cursor, 7);
    assert!(view.truncated);
    assert_eq!((view.cols, view.rows), (100, 30));
}

#[test]
fn lists_installed_applications_sorted_and_bounded() {
    let directory = temporary_open_directory("apps");
    std::fs::create_dir_all(directory.join("Beta.app")).unwrap();
    std::fs::create_dir_all(directory.join("alpha.app")).unwrap();
    std::fs::create_dir_all(directory.join("Containing/Inner.app")).unwrap();
    std::fs::write(directory.join("Fake.app"), b"file").unwrap();
    std::fs::write(directory.join("notes.txt"), b"text").unwrap();

    let apps = collect_open_with_applications(&[directory.clone(), directory.clone()]);
    assert_eq!(
        apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
        vec!["alpha", "Beta"]
    );
    assert!(apps.iter().all(|app| app.path.ends_with(".app")));
    let _ = std::fs::remove_dir_all(&directory);
}
