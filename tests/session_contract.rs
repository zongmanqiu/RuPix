//! 会话、长任务事件、面板生命周期与声明式视图模型的公开契约测试。
//!
//! 全部只走纯逻辑与现有数据投影：不起进程、不建窗、不读写用户目录、不改插件仓。

use std::collections::BTreeSet;
use std::path::PathBuf;

use rupix_lib::cli::{Headless, HeadlessCmd};
use rupix_lib::core::action::{
    ActionMode, ActionSpec, InputSpec, InputType, OutputSpec, OutputType, ParamSpec, ParamType,
};
use rupix_lib::core::ext::{Manifest, PresetSpec, SettingKind, SettingSpec};
use rupix_lib::core::ext_protocol::ReadyBlock;
use rupix_lib::core::ext_run::{RunId, RunKind, RunOutcome, RunStage};
use rupix_lib::core::json;
use rupix_lib::core::session::{
    parse_plugin_event, CancelReject, EventLedger, EventSummary, ImageSnapshot, PanelCloseReason,
    PanelDeclaration, PanelEvent, PanelLifecycle, PanelRouter, PanelSubscriptions, PluginEvent,
    Progress, ProviderStep, RegionRect, ResourceLimits, RunEvent, RunEventLog, ScriptedProvider,
    SelectionSnapshot, SessionError, SessionPermission, SessionRegistry, ViewModel, ViewModelKind,
};
use rupix_lib::extensions::run::run_builtin_event_provider;
use rupix_lib::extensions::session::{
    builtin_panel_probe, declared_view_models, form_from_settings, panel_declaration_for,
    panel_permissions, preset_choice_field, view_model_from_ready_block,
    view_model_kind_for_output, BuiltinPanelProbe,
};
use rupix_lib::extensions::Extension;

fn limits() -> ResourceLimits {
    ResourceLimits {
        max_bytes: 4 * 1024 * 1024,
        max_pixels: 8_000_000,
        timeout_ms: 30_000,
        max_events: 8,
    }
}

fn fresh_log() -> RunEventLog {
    RunEventLog::new(RunId(7), RunKind::Command, 1_000, limits())
}

fn panel_extension(caps: &[&str]) -> Extension {
    let caps = caps
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(",");
    let manifest_text = format!(
        r#"{{"schema":1,"id":"demo.panel","name":"Panel","version":"1.0.0",
            "protocol":2,"min_host":"0.1.0","kind":"panel","entry":"panel.exe",
            "capabilities":[{caps}],"platforms":["windows-x64"]}}"#
    );
    Extension {
        manifest: Manifest::parse(&manifest_text).expect("面板清单夹具必须合法"),
        dir: PathBuf::from("plugins/demo.panel"),
        enabled: true,
        blocked: false,
        isolated: false,
        command_id: None,
        display_name: "Panel".into(),
        package_name: "Panel".into(),
        run_key: "demo.panel".into(),
    }
}

fn setting_specs() -> Vec<SettingSpec> {
    vec![
        SettingSpec {
            key: "flag".into(),
            label: "开关".into(),
            kind: SettingKind::Bool,
            default: "false".into(),
            choices: Vec::new(),
            labels: Vec::new(),
            range: None,
        },
        SettingSpec {
            key: "mode".into(),
            label: "模式".into(),
            kind: SettingKind::Choice,
            default: "a".into(),
            choices: vec!["a".into(), "b".into()],
            labels: vec!["甲".into(), "乙".into()],
            range: None,
        },
        SettingSpec {
            key: "level".into(),
            label: "级别".into(),
            kind: SettingKind::Int,
            default: "1".into(),
            choices: Vec::new(),
            labels: Vec::new(),
            range: Some((0, 10)),
        },
        SettingSpec {
            key: "hotkey".into(),
            label: "热键".into(),
            kind: SettingKind::Hotkey,
            default: "Ctrl+K".into(),
            choices: Vec::new(),
            labels: Vec::new(),
            range: None,
        },
    ]
}

#[test]
fn progress_events_are_bounded_and_never_regress() {
    let id = RunId(7);
    let mut log = fresh_log();
    assert!(log.push(RunEvent::Progress {
        run_id: id,
        progress: Progress::from_counts(1, 4),
    }));
    assert_eq!(log.progress().percent(), 25);

    assert!(!log.push(RunEvent::Progress {
        run_id: id,
        progress: Progress::from_counts(0, 4),
    }));
    assert_eq!(log.progress().percent(), 25, "倒退的进度必须被忽略");

    assert!(log.push(RunEvent::Progress {
        run_id: id,
        progress: Progress::from_counts(10, 4),
    }));
    assert_eq!(log.progress().percent(), 100);
    assert!(log.progress().completed() <= log.progress().total());
}

#[test]
fn cancel_ack_is_idempotent_and_terminal_closes_the_stream() {
    let id = RunId(7);
    let mut log = fresh_log();
    let first = log.request_cancel(1_100);
    assert!(first.accepted);
    assert_eq!(first.reject, None);
    let second = log.request_cancel(1_101);
    assert!(!second.accepted);
    assert_eq!(second.reject, Some(CancelReject::AlreadyRequested));

    assert!(log.push(RunEvent::Terminal {
        run_id: id,
        outcome: RunOutcome::Cancelled,
        stage: Some(RunStage::AwaitResponse),
        elapsed_ms: 120,
    }));
    assert_eq!(
        log.terminal().map(|t| t.outcome),
        Some(RunOutcome::Cancelled)
    );
    assert!(!log.push(RunEvent::Progress {
        run_id: id,
        progress: Progress::from_counts(4, 4),
    }));
    assert!(!log.push(RunEvent::Heartbeat {
        run_id: id,
        elapsed_ms: 200,
    }));
    let late = log.request_cancel(1_300);
    assert_eq!(late.reject, Some(CancelReject::AlreadyTerminal));

    let line = EventSummary::from_log(&log)
        .expect("终态日志必须能生成摘要")
        .to_string();
    assert!(line.contains("outcome=cancelled"), "{line}");
    assert!(line.contains("stage=await_response"), "{line}");
    assert!(line.contains("elapsed_ms=120"), "{line}");
}

#[test]
fn first_terminal_wins_over_a_late_success() {
    let id = RunId(7);
    let mut log = fresh_log();
    assert!(log.push(RunEvent::Terminal {
        run_id: id,
        outcome: RunOutcome::Timeout,
        stage: Some(RunStage::AwaitResponse),
        elapsed_ms: 30_000,
    }));
    assert!(!log.push(RunEvent::Terminal {
        run_id: id,
        outcome: RunOutcome::Succeeded,
        stage: None,
        elapsed_ms: 30_100,
    }));
    assert_eq!(log.terminal().map(|t| t.outcome), Some(RunOutcome::Timeout));
}

#[test]
fn heartbeats_are_monotonic_and_due_is_derived_from_last_seen() {
    let id = RunId(7);
    let mut log = fresh_log();
    assert!(log.push(RunEvent::Heartbeat {
        run_id: id,
        elapsed_ms: 100,
    }));
    assert!(!log.push(RunEvent::Heartbeat {
        run_id: id,
        elapsed_ms: 100,
    }));
    assert!(log.push(RunEvent::Heartbeat {
        run_id: id,
        elapsed_ms: 250,
    }));
    assert!(!log.heartbeat_due(400, 300));
    assert!(log.heartbeat_due(600, 300));
}

#[test]
fn event_log_drops_oldest_events_and_counts_drops() {
    let id = RunId(7);
    let cfg = ResourceLimits {
        max_events: 3,
        ..limits()
    };
    let mut log = RunEventLog::new(id, RunKind::Command, 1_000, cfg);
    for n in 1..=5u64 {
        assert!(log.push(RunEvent::Progress {
            run_id: id,
            progress: Progress::from_counts(n, 5),
        }));
    }
    assert_eq!(log.event_count(), 3);
    assert_eq!(log.truncated(), 2);
}

#[test]
fn summary_ledger_is_bounded_and_explains_resource_limits() {
    let id = RunId(7);
    let mut log = fresh_log();
    assert!(log.push(RunEvent::Terminal {
        run_id: id,
        outcome: RunOutcome::PayloadRejected,
        stage: Some(RunStage::ValidateResponse),
        elapsed_ms: 95,
    }));
    let summary = EventSummary::from_log(&log).expect("摘要必须存在");
    let line = summary.to_string();
    assert!(line.contains("max_bytes=4194304"), "{line}");
    assert!(line.contains("timeout_ms=30000"), "{line}");

    let mut ledger = EventLedger::new(2);
    for _ in 0..3 {
        ledger.push(summary.clone());
    }
    assert_eq!(ledger.len(), 2);
    assert_eq!(ledger.dropped(), 1);
    assert!(ledger.snapshot()[0].outcome == RunOutcome::PayloadRejected);
}

#[test]
fn lease_issue_renew_revoke_and_stale_token_are_distinguished() {
    let mut registry = SessionRegistry::new(1_000, 4);
    let permissions = BTreeSet::from([SessionPermission::PublishPanelContent]);
    let token = registry
        .issue("demo.panel", permissions.clone(), 0)
        .expect("签发成功");
    assert!(registry.authorizes(token, SessionPermission::PublishPanelContent, 100));

    let renewed = registry
        .renew(token, 500, 5_000)
        .expect("续期必须换发新 token");
    assert_ne!(renewed, token, "旧 token 不能继续有效");
    assert!(!registry.authorizes(token, SessionPermission::PublishPanelContent, 500));
    assert!(registry.authorizes(renewed, SessionPermission::PublishPanelContent, 2_000));

    assert_eq!(registry.revoke(token, 500), Err(SessionError::StaleToken));
    assert_eq!(registry.revoke(renewed, 2_100), Ok(()));
    assert!(!registry.authorizes(renewed, SessionPermission::PublishPanelContent, 2_100));
    assert_eq!(
        registry.revoke(renewed, 2_200),
        Err(SessionError::NotActive)
    );
}

#[test]
fn expired_and_crashed_leases_release_all_permissions() {
    let mut registry = SessionRegistry::new(100, 2);
    let permissions = BTreeSet::from([SessionPermission::ReadCurrentImage]);
    let a = registry.issue("a", permissions.clone(), 0).expect("签发 a");
    let b = registry.issue("b", permissions, 50).expect("签发 b");
    assert!(registry.authorizes(b, SessionPermission::ReadCurrentImage, 99));
    assert_eq!(registry.reap_expired(100), vec![a.id]);
    assert!(!registry.authorizes(a, SessionPermission::ReadCurrentImage, 101));

    let c = registry
        .issue("c", BTreeSet::from([SessionPermission::ReadSelection]), 100)
        .expect("回收后可以再签发");
    assert_eq!(registry.reclaim_crashed(c, 110), Ok(()));
    assert_eq!(
        registry.reclaim_crashed(c, 120),
        Err(SessionError::NotActive)
    );
    assert!(!registry.authorizes(c, SessionPermission::ReadSelection, 120));
}

#[test]
fn registry_refuses_leases_beyond_capacity_until_a_lease_is_reaped() {
    let mut registry = SessionRegistry::new(1_000, 1);
    let first = registry.issue("a", BTreeSet::new(), 0).expect("第一份租约");
    assert_eq!(
        registry.issue("b", BTreeSet::new(), 0),
        Err(SessionError::CapacityExceeded)
    );
    assert_eq!(registry.reap_expired(2_000), vec![first.id]);
    assert!(registry.issue("b", BTreeSet::new(), 2_000).is_ok());
}

#[test]
fn panel_router_delivers_only_declared_lifecycle_and_content() {
    let declaration = PanelDeclaration {
        id: "demo.panel".into(),
        version: 1,
        subscriptions: PanelSubscriptions {
            current_image: true,
            selection: false,
            close: true,
        },
        content_types: BTreeSet::from([ViewModelKind::Text]),
    };
    let mut router = PanelRouter::new(declaration, 8);
    assert!(router.current_image(ImageSnapshot {
        generation: 1,
        path: "first.png".into(),
        width: 10,
        height: 20,
    }));
    assert!(
        !router.selection(SelectionSnapshot {
            image_generation: 1,
            rect: RegionRect {
                x: 1,
                y: 2,
                width: 3,
                height: 4,
            },
        }),
        "未订阅选区就不投递"
    );
    assert!(
        router.publish(ViewModel::Text(rupix_lib::core::session::TextViewModel {
            title: None,
            text: "hello".into(),
        }))
    );
    assert!(
        !router.publish(ViewModel::Table(rupix_lib::core::session::TableViewModel {
            title: None,
            columns: vec!["k".into()],
            rows: vec![vec!["v".into()]],
        })),
        "未声明的内容类型必须拒绝"
    );
    assert!(router.close(PanelCloseReason::ImageClosed));

    let events = router.take_events();
    assert_eq!(events.len(), 3);
    assert!(matches!(
        events[0],
        PanelEvent::Lifecycle(PanelLifecycle::CurrentImage(_))
    ));
    assert!(matches!(events[1], PanelEvent::Content(ViewModel::Text(_))));
    assert!(matches!(
        events[2],
        PanelEvent::Lifecycle(PanelLifecycle::Close(PanelCloseReason::ImageClosed))
    ));
}

#[test]
fn panel_router_ignores_stale_generations_and_events_after_close() {
    let declaration = PanelDeclaration {
        id: "demo.panel".into(),
        version: 1,
        subscriptions: PanelSubscriptions {
            current_image: true,
            selection: true,
            close: true,
        },
        content_types: BTreeSet::new(),
    };
    let mut router = PanelRouter::new(declaration, 8);
    assert!(router.current_image(ImageSnapshot {
        generation: 2,
        path: "second.png".into(),
        width: 1,
        height: 1,
    }));
    assert!(!router.current_image(ImageSnapshot {
        generation: 1,
        path: "old.png".into(),
        width: 1,
        height: 1,
    }));
    assert!(!router.selection(SelectionSnapshot {
        image_generation: 1,
        rect: RegionRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
    }));
    assert!(router.selection(SelectionSnapshot {
        image_generation: 2,
        rect: RegionRect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        },
    }));
    assert!(router.close(PanelCloseReason::PanelClosed));
    assert!(!router.current_image(ImageSnapshot {
        generation: 3,
        path: "third.png".into(),
        width: 1,
        height: 1,
    }));
    assert_eq!(router.take_events().len(), 3);
}

#[test]
fn settings_presets_and_outputs_project_to_the_open_view_model() {
    let values = vec![
        ("flag".to_string(), "true".to_string()),
        ("mode".to_string(), "b".to_string()),
        ("level".to_string(), "7".to_string()),
    ];
    let ViewModel::Form(form) = form_from_settings("参数", &setting_specs(), &values) else {
        panic!("settings 必须投影成表单");
    };
    assert_eq!(form.fields.len(), 4);
    let field = |key: &str| {
        form.fields
            .iter()
            .find(|f| f.key == key)
            .unwrap_or_else(|| panic!("缺少字段 {key}"))
    };
    assert_eq!(field("flag").value, "true");
    assert_eq!(field("mode").value, "b");
    assert_eq!(field("mode").choices[1].1, "乙");
    assert_eq!(field("level").value, "7");
    assert_eq!(field("hotkey").value, "Ctrl+K");

    let presets = vec![PresetSpec {
        value: "warm".into(),
        values: [110, 100, 90, 5, 0, -5],
        gamma: 100,
    }];
    let choice = preset_choice_field("预设", &presets);
    assert_eq!(choice.choices[0].0, "warm");
    assert_eq!(choice.choices[1].1, "自定义");

    let ViewModel::Table(table) = view_model_from_ready_block(ReadyBlock::Table {
        title: Some("结果".into()),
        rows: vec![("键".into(), "值".into())],
    }) else {
        panic!("表格输出必须投影成表格视图模型");
    };
    assert_eq!(table.columns, vec!["名称", "值"]);
    assert_eq!(table.rows, vec![vec!["键", "值"]]);

    assert_eq!(
        view_model_kind_for_output(OutputType::Text),
        Some(ViewModelKind::Text)
    );
    assert_eq!(
        view_model_kind_for_output(OutputType::Region),
        Some(ViewModelKind::Region)
    );
    assert_eq!(view_model_kind_for_output(OutputType::Json), None);
}

#[test]
fn declared_actions_and_panel_capabilities_project_declared_content_types() {
    let spec = ActionSpec {
        id: "demo.panel.inspect".into(),
        version: 1,
        title: "检查".into(),
        description: String::new(),
        mode: ActionMode::Once,
        params: vec![ParamSpec {
            key: "script".into(),
            label: "脚本".into(),
            ty: ParamType::Text,
            required: true,
            default: None,
            min: None,
            max: None,
            choices: Vec::new(),
        }],
        inputs: vec![InputSpec {
            name: "source".into(),
            ty: InputType::ImageRgba8,
            required: false,
            max_pixels: None,
            max_bytes: None,
        }],
        outputs: vec![
            OutputSpec {
                ty: OutputType::Text,
                required: true,
                multiple: false,
                max_pixels: None,
                max_bytes: None,
                media_type: String::new(),
            },
            OutputSpec {
                ty: OutputType::Image,
                required: false,
                multiple: false,
                max_pixels: None,
                max_bytes: None,
                media_type: String::new(),
            },
            OutputSpec {
                ty: OutputType::Json,
                required: false,
                multiple: false,
                max_pixels: None,
                max_bytes: None,
                media_type: String::new(),
            },
        ],
    };
    let kinds = declared_view_models(&[spec]);
    assert!(kinds.contains(&ViewModelKind::Text));
    assert!(kinds.contains(&ViewModelKind::Image));
    assert!(!kinds.contains(&ViewModelKind::Form));

    let ext = panel_extension(&["image.read", "selection.read", "ui.panel"]);
    let permissions = panel_permissions(&ext);
    assert!(permissions.contains(&SessionPermission::ReadCurrentImage));
    assert!(permissions.contains(&SessionPermission::ReadSelection));
    assert!(permissions.contains(&SessionPermission::PublishPanelContent));
    assert!(permissions.contains(&SessionPermission::RequestCancel));

    let declaration = panel_declaration_for(&ext, &kinds);
    assert_eq!(declaration.id, "demo.panel");
    assert!(declaration.subscriptions.current_image);
    assert!(declaration.subscriptions.selection);
    assert!(declaration.subscriptions.close);
    assert_eq!(declaration.content_types, kinds);
}

fn session_probe_request() -> Headless {
    Headless {
        cmd: HeadlessCmd::SessionProbe,
        path: PathBuf::new(),
        target: None,
        input_json: None,
        drive_json: None,
    }
}

#[test]
fn scripted_provider_runs_a_real_cancel_and_ignores_late_events() {
    let steps = vec![
        ProviderStep::Progress {
            completed: 25,
            total: 100,
        },
        ProviderStep::Heartbeat { elapsed_ms: 50 },
        ProviderStep::Progress {
            completed: 60,
            total: 100,
        },
        ProviderStep::Terminal {
            outcome: RunOutcome::Cancelled,
            stage: Some(RunStage::AwaitResponse),
            elapsed_ms: 90,
        },
    ];
    let mut provider = ScriptedProvider::new(RunId(99), RunKind::Command, limits(), steps);
    assert_eq!(
        provider.next(1_000).map(|event| event.run_id()),
        Some(RunId(99))
    );
    let ack = provider.request_cancel(1_100);
    assert!(ack.accepted, "活动任务必须真的接住取消请求");
    while provider.next(1_200).is_some() {}
    let summary = provider.summary().expect("脚本 provider 必须走到终态");
    assert_eq!(summary.outcome, RunOutcome::Cancelled);
    assert!(provider.next(1_300).is_none(), "终态后不能再吐事件");
    assert!(provider.log().cancel_requested());
    assert!(provider.log().truncated() == 0);
}

#[test]
fn builtin_panel_probe_declares_no_selection_and_emits_none() {
    let panel = builtin_panel_probe();
    assert!(
        !panel.declaration().subscriptions.selection,
        "宿主没有选区来源，内置面板不得声明读选区"
    );
    let mut panel = panel;
    let events = panel.run();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, PanelEvent::Lifecycle(PanelLifecycle::Selection(_)))),
        "不得投递伪造的 1×1 选区"
    );
    assert_eq!(events.len(), 3, "当前图/文本/关闭各一条");
    let text = events.iter().find_map(|event| match event {
        PanelEvent::Content(ViewModel::Text(v)) => Some(v.text.as_str()),
        _ => None,
    });
    assert!(
        text.is_some_and(|s| !s.contains("选区")),
        "面板文案也不得声称收到选区"
    );
}

#[test]
fn builtin_panel_probe_delivers_lifecycle_and_text_model() {
    let mut panel: BuiltinPanelProbe = builtin_panel_probe();
    let events = panel.run();
    assert_eq!(events.len(), 3, "当前图/文本/关闭各一条");
    assert!(events.iter().any(|event| matches!(
        event,
        PanelEvent::Lifecycle(PanelLifecycle::CurrentImage(_))
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, PanelEvent::Content(ViewModel::Text(_)))));
    assert!(panel.router().is_closed());
}

#[test]
fn session_probe_headless_response_is_machine_readable() {
    let (code, line) = rupix_lib::headless::run(&session_probe_request());
    assert_eq!(code, 0);
    assert_eq!(line.lines().count(), 1, "无头输出仍是一行 JSON");
    let v = json::parse(&line).expect("session-probe 必须是合法 JSON");
    assert_eq!(
        v.get("cmd").and_then(json::Value::as_str),
        Some("session-probe")
    );

    let provider = v.get("provider").expect("provider 字段必须存在");
    let normal = provider
        .get("normal")
        .and_then(json::Value::as_str)
        .expect("normal 摘要");
    let cancelled = provider
        .get("cancelled")
        .and_then(json::Value::as_str)
        .expect("cancelled 摘要");
    assert!(normal.contains("outcome=succeeded"), "{normal}");
    assert!(cancelled.contains("outcome=cancelled"), "{cancelled}");

    let lease = v.get("lease").expect("lease 字段必须存在");
    for key in [
        "issued",
        "renewed",
        "stale_rejected",
        "revoked",
        "expired_reaped",
        "crashed_reclaimed",
    ] {
        assert_eq!(
            lease.get(key).and_then(json::Value::as_bool),
            Some(true),
            "租约真实路径 {key} 必须为 true"
        );
    }

    let panel = v.get("panel").expect("panel 字段必须存在");
    assert_eq!(
        panel.get("event_count").and_then(json::Value::as_u64),
        Some(3)
    );
    let text = panel
        .get("text")
        .and_then(json::Value::as_str)
        .expect("内置面板文本模型");
    assert!(text.contains("内置参考面板"), "{text}");

    let models = v
        .get("viewModels")
        .and_then(json::Value::as_array)
        .expect("视图模型数组");
    let kinds: Vec<&str> = models.iter().filter_map(json::Value::as_str).collect();
    assert!(kinds.contains(&"text"));
    assert!(kinds.contains(&"table"));
}

#[test]
fn real_binary_answers_session_probe_without_a_window() {
    let exe = env!("CARGO_BIN_EXE_rupix");
    let out = std::process::Command::new(exe)
        .arg("--session-probe")
        .output()
        .expect("真 exe 必须能独立跑 session-probe");
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text.lines().count(), 1, "stdout 恰好一行 JSON");
    let v = json::parse(text.trim()).expect("真 exe 响应必须可解析");
    assert_eq!(
        v.get("cmd").and_then(json::Value::as_str),
        Some("session-probe")
    );
    assert_eq!(v.get("ok").and_then(json::Value::as_bool), Some(true));
}

#[test]
fn plugin_event_frames_are_parsed_additively() {
    let progress = parse_plugin_event(r#"{"event":"progress","completed":25,"total":100}"#)
        .expect("进度事件必须可解析");
    match progress {
        PluginEvent::Progress(p) => assert_eq!(p.percent(), 25),
        other => panic!("应是进度事件：{other:?}"),
    }
    let ack = parse_plugin_event(r#"{"event":"cancel_ack","accepted":true}"#)
        .expect("取消 ACK 必须可解析");
    match ack {
        PluginEvent::CancelAck(a) => assert!(a.accepted),
        other => panic!("应是取消 ACK：{other:?}"),
    }
    assert!(parse_plugin_event(r#"{"protocol":2,"ok":true,"text":"旧插件"}"#).is_none());
}

#[test]
fn real_provider_child_sends_multiple_frames_and_finishes() {
    let run = run_builtin_event_provider("multi_ok", None);
    assert!(
        run.result.is_ok(),
        "多帧成功路径必须完成：{:?}",
        run.result
            .as_ref()
            .err()
            .map(|failure| failure.text.clone())
    );
    let percents: Vec<u8> = run
        .events
        .iter()
        .filter_map(|event| match event {
            RunEvent::PluginProgress { progress, .. } => Some(progress.percent()),
            _ => None,
        })
        .collect();
    assert_eq!(percents, vec![20, 60], "插件进度必须单调递增");
    assert_eq!(
        run.summary.as_ref().map(|s| s.outcome),
        Some(RunOutcome::Succeeded)
    );
}

#[test]
fn real_provider_child_accepts_cancel_and_late_frames_are_ignored() {
    let run = run_builtin_event_provider("multi_cancel", Some(50));
    assert_eq!(
        run.result.as_ref().err().map(|failure| failure.outcome),
        Some(RunOutcome::Cancelled),
        "忙任务取消必须得到取消终态"
    );
    assert!(
        run.events.iter().any(|event| matches!(
            event,
            RunEvent::CancelAck { ack, .. } if ack.accepted
        )),
        "必须收到插件 ACK，实际事件：{:?}",
        run.events
    );
    let percents: Vec<u8> = run
        .events
        .iter()
        .filter_map(|event| match event {
            RunEvent::PluginProgress { progress, .. } => Some(progress.percent()),
            _ => None,
        })
        .collect();
    assert_eq!(percents, vec![20, 60], "取消 ACK 后的迟到进度必须忽略");
    assert_eq!(
        run.summary.as_ref().map(|s| s.outcome),
        Some(RunOutcome::Cancelled)
    );
}

#[test]
fn self_check_reads_the_builtin_session_summary() {
    let req = Headless {
        cmd: HeadlessCmd::SelfCheck,
        path: PathBuf::new(),
        target: None,
        input_json: None,
        drive_json: None,
    };
    let (code, line) = rupix_lib::headless::run(&req);
    assert_eq!(code, 0);
    let v = json::parse(&line).expect("self-check 必须是一行 JSON");
    let session = v.get("session").expect("self-check 必须带 session 摘要");
    let normal = session
        .get("providerSummary")
        .and_then(json::Value::as_str)
        .expect("providerSummary");
    assert!(normal.contains("outcome=succeeded"), "{normal}");
    assert_eq!(
        session.get("panelEventCount").and_then(json::Value::as_u64),
        Some(3)
    );
    assert_eq!(
        session
            .get("leaseCrashedReclaimed")
            .and_then(json::Value::as_bool),
        Some(true)
    );
}

#[test]
fn builtin_panel_lease_is_revoked_when_the_panel_closes() {
    let mut panel = builtin_panel_probe();
    assert!(panel.lease_issued());
    let events = panel.run();
    assert_eq!(events.len(), 3);
    assert!(panel.lease_revoked());
    assert!(!panel.lease_authorizes_after_close());
}

#[test]
fn builtin_panel_view_models_render_visible_in_headless_layout() {
    let mut panel = builtin_panel_probe();
    let events = panel.on_current_image("a.png", 1);
    assert_eq!(events.len(), 3, "当前图 + 文本 + 表格");
    assert_eq!(panel.views().len(), 2);
    for view in panel.views() {
        assert!(
            rupix_lib::ui::view_model::visible_height(view) > 0,
            "内置参考面板内容必须在无头布局中可见：{:?}",
            view.kind()
        );
    }
    let close = panel.on_close(PanelCloseReason::ImageClosed);
    assert_eq!(close.len(), 1);
    assert!(panel.views().is_empty());
}

#[test]
fn all_five_view_models_have_visible_native_layout() {
    let samples = vec![
        ViewModel::Text(rupix_lib::core::session::TextViewModel {
            title: Some("报告".into()),
            text: "内置参考面板".into(),
        }),
        ViewModel::Table(rupix_lib::core::session::TableViewModel {
            title: Some("订阅".into()),
            columns: vec!["项目".into(), "值".into()],
            rows: vec![vec!["当前图".into(), "a.png".into()]],
        }),
        ViewModel::Form(rupix_lib::core::session::FormViewModel {
            title: Some("参数".into()),
            fields: vec![rupix_lib::core::session::FormField {
                key: "flag".into(),
                label: "开关".into(),
                kind: rupix_lib::core::session::FormFieldKind::Bool,
                value: "true".into(),
                choices: Vec::new(),
                range: None,
            }],
        }),
        ViewModel::Image(rupix_lib::core::session::ImageViewModel {
            title: Some("预览".into()),
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
        }),
        ViewModel::Region(rupix_lib::core::session::RegionViewModel {
            title: Some("区域".into()),
            image_generation: 3,
            rect: RegionRect {
                x: 1,
                y: 2,
                width: 4,
                height: 5,
            },
            label: "标注".into(),
        }),
    ];
    for sample in samples {
        assert!(
            rupix_lib::ui::view_model::visible_height(&sample) > 0,
            "{:?} 必须可见",
            sample.kind()
        );
    }
}
