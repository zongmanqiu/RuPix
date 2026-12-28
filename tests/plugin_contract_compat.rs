//! A-05 兼容夹具：旧 schema/protocol 清单在新宿主解析层继续可读；坏边界必须拒绝。

use rupix_lib::core::ext::{
    Kind, Manifest, COMMANDS_SCHEMA_VERSION, PROTOCOL_VERSION, SCHEMA_VERSION,
};

const SCHEMA1: &str = include_str!("fixtures/plugin_contract/schema1-protocol1-command.json");
const SCHEMA2: &str = include_str!("fixtures/plugin_contract/schema2-protocol2-commands.json");

#[test]
fn legacy_schema1_protocol1_command_still_parses_unchanged() {
    let m = Manifest::parse(SCHEMA1).expect("schema1 fixture must stay readable");
    assert_eq!(m.schema, SCHEMA_VERSION);
    assert_eq!(m.protocol, 1);
    assert_eq!(m.kind, Kind::Command);
    assert_eq!(m.entry, "run.exe");
    assert!(m.commands.is_empty());
    assert_eq!(
        PROTOCOL_VERSION, 2,
        "addition of protocol2 must not raise the lower protocol"
    );
}

#[test]
fn schema2_protocol2_multi_command_with_gamma_parses_through_same_host() {
    let m = Manifest::parse(SCHEMA2).expect("schema2/protocol2 fixture must parse");
    assert_eq!(m.schema, COMMANDS_SCHEMA_VERSION);
    assert_eq!(m.protocol, 2);
    assert_eq!(m.commands.len(), 2);
    assert_eq!(m.commands[0].id, "levels");
    assert_eq!(m.commands[1].id, "channels");
    assert_eq!(m.commands[1].kind, Kind::Editor);
    let channels = &m.commands[1];
    assert_eq!(
        channels
            .preview
            .as_ref()
            .and_then(|p| p.gamma_key.as_deref()),
        Some("gamma")
    );
    assert_eq!(
        channels
            .presets
            .iter()
            .find(|p| p.value == "shadow")
            .map(|p| p.gamma),
        Some(180)
    );
}

#[test]
fn incompatible_or_malformed_old_envelopes_are_rejected_not_guessed() {
    for (label, text) in [
        (
            "schema3",
            SCHEMA1.replacen("\"schema\": 1", "\"schema\": 3", 1),
        ),
        (
            "protocol3",
            SCHEMA1.replacen("\"protocol\": 1", "\"protocol\": 3", 1),
        ),
        (
            "absolute entry",
            SCHEMA1.replacen("run.exe", "C:/tmp/run.exe", 1),
        ),
        (
            "parent traversal",
            SCHEMA1.replacen("run.exe", "../run.exe", 1),
        ),
    ] {
        assert!(Manifest::parse(&text).is_err(), "{label} must be rejected");
    }
    let empty_commands = r#"{"schema":2,"id":"contract.empty","name":"Empty","version":"1.0.0","protocol":2,"min_host":"0.4.0","platforms":["windows-x64"],"commands":[]}"#;
    assert!(
        Manifest::parse(empty_commands).is_err(),
        "schema2 empty commands must be rejected"
    );
}

#[test]
fn unknown_capability_or_preview_type_is_rejected() {
    let cap = SCHEMA1.replacen("\"image.read\"", "\"image.read\", \"future.unknown\"", 1);
    assert!(Manifest::parse(&cap).is_err());
    let bad_gamma = SCHEMA2.replacen(
        "\"type\": \"int\", \"default\": \"100\", \"min\": 30",
        "\"type\": \"text\", \"default\": \"100\", \"min\": 30",
        1,
    );
    assert!(Manifest::parse(&bad_gamma).is_err());
}
