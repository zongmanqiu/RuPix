//! E-02/E-03 的公开契约夹具：开发目录诊断、清单合并、自定义下载列回退。

use std::path::PathBuf;

use rupix_lib::core::config::{Config, SourceId};
use rupix_lib::extensions::{self, dev};

fn scratch(name: &str) -> PathBuf {
    let dir = rupix_lib::core::paths::test_scratch_root().join(format!("rupix-ecosystem-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[test]
fn config_reads_and_writes_developer_keys() {
    let dir = scratch("config");
    let path = dir.join("rupix.ini");
    std::fs::write(
        &path,
        "plugin_index_custom=https://a.example/p.json;https://b.example/q.json\nplugin_dev_dirs=dev-one;dev-two\n",
    )
    .expect("write ini");
    let c = Config::load_from(&path);
    assert_eq!(c.plugin_index_custom.len(), 2);
    assert_eq!(
        c.plugin_dev_dirs,
        vec![PathBuf::from("dev-one"), PathBuf::from("dev-two")]
    );
    assert_eq!(
        c.download_source,
        SourceId::Gitee,
        "自定义源不改变官方来源开关"
    );
    c.save_to_path(&path);
    let text = std::fs::read_to_string(&path).expect("read back");
    assert!(text.contains("plugin_index_custom=https://a.example/p.json;https://b.example/q.json"));
    assert!(text.contains("plugin_dev_dirs=dev-one;dev-two"));
}

#[test]
fn dev_diagnostics_report_missing_dir_and_bad_manifest_without_panicking() {
    let missing_root = scratch("missing");
    std::fs::remove_dir_all(&missing_root).expect("remove missing root");
    let bad_root = scratch("badmanifest");
    let bad_plugin = bad_root.join("bad.plugin");
    std::fs::create_dir_all(&bad_plugin).expect("bad plugin dir");
    std::fs::write(bad_plugin.join("manifest.json"), "{bad").expect("bad json");
    let cfg = Config {
        plugin_dev_dirs: vec![missing_root, bad_root],
        ..Config::default()
    };
    let d = dev::diagnostics(&cfg);
    assert_eq!(d.len(), 2);
    assert!(d.iter().all(|x| !x.ok));
    assert!(d.iter().any(|x| x.message.contains("目录不存在")));
    assert!(d.iter().any(|x| x.message.contains("manifest 读不出")));
}

#[test]
fn dev_directory_discovery_reads_manifest_and_marks_source() {
    let root = scratch("devdir");
    let plugin = root.join("dev.sample");
    std::fs::create_dir_all(&plugin).expect("plugin dir");
    std::fs::write(
        plugin.join("manifest.json"),
        r#"{"schema":1,"id":"dev.sample","name":"开发样本","version":"0.2.0","protocol":2,
             "min_host":"0.1.0","kind":"command","entry":"dev.exe","platforms":["windows-x64"]}"#,
    )
    .expect("manifest");
    std::fs::write(plugin.join("dev.exe"), b"stub").expect("entry");
    let found = extensions::discover_in(&root, &[], &[]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].run_key, "dev.sample");
    assert_eq!(found[0].manifest.version, "0.2.0");

    let cfg = Config {
        plugin_dev_dirs: vec![root.clone()],
        ..Config::default()
    };
    assert!(dev::is_dev(&cfg, &found[0]));
    assert!(dev::source_label(&cfg, &found[0]).is_some());
    assert!(dev::diagnostics(&cfg)[0].ok);
}

#[test]
fn custom_catalog_merges_by_id_version_and_falls_back_to_url() {
    let base = extensions::parse_catalog(
        r#"[{"id":"a.one","name":"A","version":"1.0.0","protocol":1,"kind":"command","file":"a.zip","size":1,
             "gitee":"https://gitee.com/example/releases/a.zip"}]"#,
        &[],
    )
    .expect("base catalog");
    let extra = extensions::parse_catalog(
        r#"[{"id":"a.one","name":"A2","version":"1.1.0","protocol":1,"kind":"command","url":"https://example.invalid/a.zip","source":"社区目录"},
             {"id":"b.two","name":"B","version":"0.1.0","protocol":1,"kind":"command","url":"https://example.invalid/b.zip","source":"实验室"}]"#,
        &[],
    )
    .expect("custom catalog");
    assert_eq!(extra.len(), 2);
    assert_eq!(
        extra[0].download_url(SourceId::Gitee),
        Some("https://example.invalid/a.zip")
    );
    assert_eq!(extra[0].source_label, "社区目录");

    let merged = extensions::merge_catalogs(base, extra);
    assert_eq!(merged.len(), 2, "同 id 高版本替换，不出现两行");
    let a = merged.iter().find(|e| e.id == "a.one").expect("a.one");
    assert_eq!(a.version, "1.1.0");
    assert_eq!(
        a.download_url(SourceId::Gitee),
        Some("https://example.invalid/a.zip")
    );
    let b = merged.iter().find(|e| e.id == "b.two").expect("b.two");
    assert_eq!(b.source_label, "实验室");
}

#[test]
fn selected_mirror_wins_over_custom_url_when_present() {
    let list = extensions::parse_catalog(
        r#"[{"id":"c.three","name":"C","version":"1.0.0","protocol":1,"kind":"command",
             "gitee":"https://gitee.com/example/releases/c.zip","github":"https://github.com/example/releases/c.zip",
             "url":"https://example.invalid/c.zip"}]"#,
        &[],
    )
    .expect("catalog");
    assert_eq!(
        list[0].download_url(SourceId::Github),
        Some("https://github.com/example/releases/c.zip")
    );
}
