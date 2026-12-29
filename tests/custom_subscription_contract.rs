//! 非官方订阅源真实文件契约：磁盘上的 v2 订阅 JSON 经「导入 / 在线抓取 → 加载 → 过滤 → 下载命令」
//! 全链路可用。夹具是可以直接拖进设置页的真实 JSON，不只是测试里的字符串常量。

use std::path::{Path, PathBuf};
use std::time::Duration;

use rupix_lib::core::config::Config;
use rupix_lib::core::download::{from_subscriptions, InstalledSet};
use rupix_lib::core::subscription::display_value;
use rupix_lib::ui::settings::{
    filter_download_items, import_local_json, load_local_subscriptions, row_download_command,
    start_add_online_subscription, DownloadCommand,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/subscriptions")
        .join(name)
}

fn temp_docs(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("rupix-sub-fixture-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("建临时 docs");
    p
}

/// 本地导入的社区解码器订阅：三条条目（含同 id 两版本）应按非官方源加载，
/// 自定义字段原样进入信息窗与搜索，下载命令的版本 / 地址来自同一行。
#[test]
fn local_community_decoder_file_drives_the_whole_download_list() {
    let docs = temp_docs("local-dec");
    let mut cfg = Config::default();
    let key = import_local_json(
        fixture("community-decoders.json").to_str().unwrap(),
        &mut cfg,
        &docs,
    )
    .expect("本地社区订阅应能导入");
    assert!(key.starts_with("local:"), "导入键: {key}");
    assert!(cfg.subscription_custom.contains(&key));
    let cached = docs
        .join("subscriptions")
        .join(format!("local-{}.json", &key[6..]));
    assert!(cached.is_file(), "导入缓存缺失: {}", cached.display());

    let subs = load_local_subscriptions(&cfg, Some(&docs));
    assert_eq!(subs.len(), 1, "应只有一条非官方源");
    let sub = &subs[0];
    assert!(!sub.official, "自定义 JSON 不得被标成官方");
    assert_eq!(sub.label, "社区解码器测试源");
    assert_eq!(sub.items.len(), 3);

    // `load_local_subscriptions` 已把来源 id 写回 sub.id，直接用它免得另猜哈希规则。
    let source_id = sub.id.clone();
    let items = from_subscriptions(&subs, &InstalledSet::default());
    assert_eq!(items.len(), 3);
    assert!(items.iter().all(|i| !i.official));

    // 搜索覆盖用户自定义字段（不是只搜核心字段）。
    let found = filter_download_items(&items, &source_id, "非官方测试字段B");
    assert_eq!(found.len(), 1, "搜索应命中自定义字段");
    assert_eq!(found[0].id, "lab-png");
    assert_eq!(found[0].version, "1.1.0-beta");
    let note = found[0]
        .fields
        .iter()
        .find(|(k, _)| k == "自定义备注")
        .map(|(_, v)| display_value(v));
    assert_eq!(note.as_deref(), Some("非官方测试字段B"));

    let cmd = row_download_command(&found[0], &source_id).expect("解码器行应有下载命令");
    assert_eq!(
        cmd,
        DownloadCommand::InstallDecoder(
            "lab-png".into(),
            "1.1.0-beta".into(),
            "https://community.example/lab-png_1.1.0-beta.zip".into()
        ),
        "版本与下载地址必须来自同一行"
    );
}

fn serve_once(body: &'static str) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("本地回环监听");
    let addr = listener.local_addr().expect("本地端口");
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://{addr}/subscription.json")
}

fn wait_for_custom_cache(docs: &Path) -> PathBuf {
    for _ in 0..200 {
        if let Ok(rd) = std::fs::read_dir(docs.join("subscriptions")) {
            if let Some(entry) = rd.flatten().find(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with("custom-") && n.ends_with(".json")
            }) {
                return entry.path();
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("在线订阅缓存 5 秒内未落盘");
}

/// 在线社区插件订阅：本地回环服务真实 JSON 文件，走后台抓取 → 缓存 → 加载，
/// 插件协议版本与自定义字段都要保住。
#[test]
fn online_community_plugin_file_loads_via_real_http() {
    let url = serve_once(include_str!(
        "fixtures/subscriptions/community-plugins.json"
    ));
    let docs = temp_docs("online");
    start_add_online_subscription(&url, Some(docs.clone())).expect("发起在线订阅抓取");

    let cache = wait_for_custom_cache(&docs);
    let text = std::fs::read_to_string(&cache).expect("缓存应可读");
    assert!(text.contains("社区插件测试源"), "缓存应保留订阅名称");

    let mut cfg = Config::default();
    cfg.subscription_custom.push(url.clone());
    let subs = load_local_subscriptions(&cfg, Some(&docs));
    assert_eq!(subs.len(), 1, "在线订阅应加载成一条非官方源");
    let sub = &subs[0];
    assert!(!sub.official);
    assert_eq!(sub.label, "社区插件测试源");
    assert_eq!(sub.items.len(), 1);
    let item = &sub.items[0];
    assert_eq!(item.id, "lab-histogram");
    assert_eq!(item.protocol, Some(2), "插件协议版本必须保住");
    assert_eq!(
        item.url,
        "https://community.example/lab-histogram_2.3.1.zip"
    );
    assert!(
        item.fields
            .iter()
            .any(|(k, v)| k == "category" && display_value(v) == "分析"),
        "自定义字段应在缓存回写后仍原样保留"
    );
}

/// 不兼容的订阅文件要被导入口拒绝，且不得污染配置或留下缓存。
#[test]
fn incompatible_community_file_is_rejected_without_polluting_config() {
    let docs = temp_docs("invalid");
    let mut cfg = Config::default();
    let err = import_local_json(
        fixture("invalid-schema.json").to_str().unwrap(),
        &mut cfg,
        &docs,
    )
    .unwrap_err();
    assert!(err.contains("schema"), "错误信息: {err}");
    assert!(cfg.subscription_custom.is_empty(), "不得写进订阅源列表");
    assert!(!docs.join("subscriptions").exists(), "解析失败不得落盘");
}
