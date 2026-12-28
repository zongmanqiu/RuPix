//! 统一下载目录契约：旧三份清单归一、官方镜像合并、安装状态标记与来源标签。

use rupix_lib::core::download::{
    from_subscriptions, normalize_legacy_decoders, normalize_legacy_plugins,
    normalize_legacy_update, DownloadItem, DownloadKind, InstalledSet, SubscriptionSource,
};
use rupix_lib::core::subscription::{group_mirrors, parse as parse_subscription, Effect, ItemType};

const DECODERS_JSON: &str = r#"[
  {
    "id": "common",
    "name": "Common Raster Set",
    "version": "0.2.8",
    "abi": 6,
    "size": 2323968,
    "released": "2026-11-25",
    "desc": "常见位图合集：照片、截图、图标",
    "formats": "jpg;png",
    "author": "RuPix",
    "license": "AGPL-3.0",
    "gitee": "https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip",
    "github": "https://github.com/zongmanqiu/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip"
  },
  {
    "id": "modern",
    "name": "Modern Formats",
    "version": "0.3.5",
    "abi": 6,
    "size": 7754752,
    "released": "2026-11-25",
    "desc": "现代格式：HEIC/AVIF/JXL",
    "formats": "heic;avif;jxl",
    "author": "RuPix",
    "license": "AGPL-3.0",
    "gitee": "https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/modern_0.3.5/modern_0.3.5.zip",
    "github": "https://github.com/zongmanqiu/RuPix-Decoders/releases/download/modern_0.3.5/modern_0.3.5.zip"
  }
]"#;

const PLUGINS_JSON: &str = r#"[
  {
    "id": "analyze",
    "name": "图片分析",
    "version": "0.1.1",
    "protocol": 2,
    "min_host": "0.4.0",
    "kind": "command",
    "description": "色阶分析与通道调色",
    "capabilities": ["image.read"],
    "released": "2026-12-16",
    "author": "RuPix",
    "license": "MIT",
    "file": "analyze_0.1.1.zip",
    "size": 207916,
    "gitee": "https://gitee.com/qiuzongman/RuPix-Plugins/releases/download/analyze_0.1.1/analyze_0.1.1.zip",
    "github": "https://github.com/zongmanqiu/RuPix-Plugins/releases/download/analyze_0.1.1/analyze_0.1.1.zip"
  }
]"#;

const UPDATE_JSON: &str = r###"{
  "version": "0.6.3",
  "published": "2026-12-22",
  "notes": "## RuPix 0.6.3\n\n统一下载目录。",
  "urls": {
    "gitee": "https://gitee.com/qiuzongman/RuPix/releases/download/0.6.3/RuPix_0.6.3.zip",
    "github": "https://github.com/zongmanqiu/RuPix/releases/download/0.6.3/RuPix_0.6.3.zip"
  }
}"###;

const CUSTOM_SUB: &str = r#"{
  "schema": 2,
  "id": "community-sub",
  "label": "社区订阅",
  "official": false,
  "updated": "2026-12-22",
  "items": [
    {"type":"decoder","effect":"install_decoder_dll","id":"custom-dec","name":"自定义解码器","version":"1.0.0","abi":5,"purpose":"实验格式","url":"https://community.example/custom-dec.zip"}
  ]
}"#;

#[test]
fn legacy_three_catalogs_normalize_into_one_download_list() {
    let d = normalize_legacy_decoders(DECODERS_JSON).expect("decoders");
    let p = normalize_legacy_plugins(PLUGINS_JSON).expect("plugins");
    let h = normalize_legacy_update(UPDATE_JSON).expect("update");
    let all = [d, p, h].concat();
    let items = from_subscriptions(&all, &InstalledSet::default());
    assert!(items.iter().any(|i| i.kind == DownloadKind::Decoder));
    assert!(items.iter().any(|i| i.kind == DownloadKind::Plugin));
    assert!(items.iter().any(|i| i.kind == DownloadKind::Host));
}

#[test]
fn legacy_decoders_split_into_two_official_mirror_subscriptions() {
    let subs = normalize_legacy_decoders(DECODERS_JSON).expect("decoders");
    assert_eq!(subs.len(), 2);
    assert_eq!(subs[0].id, "official-decoders-gitee");
    assert_eq!(subs[0].label, "RuPix 解码器(Gitee)");
    assert_eq!(subs[1].id, "official-decoders-github");
    assert_eq!(subs[1].label, "RuPix 解码器(GitHub)");
    for sub in &subs {
        assert!(sub.official);
        assert_eq!(sub.items.len(), 2);
        for item in &sub.items {
            assert_eq!(item.typ, ItemType::Decoder);
            assert_eq!(item.effect, Effect::InstallDecoderDll);
            assert_eq!(item.abi, Some(6));
            assert_eq!(
                item.purpose,
                if item.id == "common" {
                    "常见位图合集：照片、截图、图标"
                } else {
                    "现代格式：HEIC/AVIF/JXL"
                }
            );
            assert!(item.url.starts_with("https://"));
        }
    }
    assert_eq!(subs[0].mirror.as_deref(), Some("gitee"));
    assert_eq!(subs[1].mirror.as_deref(), Some("github"));
    assert!(subs[0].items[0].url.contains("gitee.com"));
    assert!(subs[1].items[0].url.contains("github.com"));
    let groups = group_mirrors(&subs);
    assert_eq!(groups.len(), 2, "两镜同条目必须合并成一行");
    assert!(groups.iter().all(|g| g.official && g.endpoints.len() == 2));
}

#[test]
fn legacy_plugins_split_into_two_official_mirror_subscriptions() {
    let subs = normalize_legacy_plugins(PLUGINS_JSON).expect("plugins");
    assert_eq!(subs.len(), 2);
    assert_eq!(subs[0].mirror.as_deref(), Some("gitee"));
    assert_eq!(subs[1].mirror.as_deref(), Some("github"));
    for sub in &subs {
        assert!(sub.official);
        assert_eq!(sub.items.len(), 1);
        let item = &sub.items[0];
        assert_eq!(item.typ, ItemType::Plugin);
        assert_eq!(item.effect, Effect::InstallPluginZip);
        assert_eq!(item.protocol, Some(2));
        assert_eq!(item.purpose, "色阶分析与通道调色");
    }
    assert!(subs[0].items[0].url.contains("gitee.com"));
    assert!(subs[1].items[0].url.contains("github.com"));
}

#[test]
fn legacy_update_normalizes_into_host_mirrors() {
    let subs = normalize_legacy_update(UPDATE_JSON).expect("update");
    assert_eq!(subs.len(), 2);
    assert_eq!(subs[0].mirror.as_deref(), Some("gitee"));
    assert_eq!(subs[1].mirror.as_deref(), Some("github"));
    assert_eq!(subs[0].updated, "2026-12-22");
    for sub in &subs {
        assert!(sub.official);
        assert_eq!(sub.items.len(), 1);
        let item = &sub.items[0];
        assert_eq!(item.typ, ItemType::Host);
        assert_eq!(item.effect, Effect::ApplyHostUpdate);
        assert_eq!(item.version, "0.6.3");
        assert_eq!(item.purpose, "替换宿主 rupix.exe，不改动用户数据");
    }
    assert!(subs[0].items[0].url.contains("gitee.com"));
    assert!(subs[1].items[0].url.contains("github.com"));
}

#[test]
fn from_subscriptions_merges_mirrors_marks_installed_and_keeps_source() {
    let all = [
        normalize_legacy_decoders(DECODERS_JSON).expect("decoders"),
        normalize_legacy_plugins(PLUGINS_JSON).expect("plugins"),
        normalize_legacy_update(UPDATE_JSON).expect("update"),
        vec![parse_subscription(CUSTOM_SUB).expect("custom")],
    ]
    .concat();
    let installed = InstalledSet {
        decoders: vec!["common_0.2.8".into()],
        plugins: vec!["analyze".into()],
        host_version: "0.6.3".into(),
    };
    let items = from_subscriptions(&all, &installed);
    assert_eq!(items.len(), 5, "官方两镜合并 + 自定义条目 = 5 行");
    let by_id = |kind: DownloadKind, id: &str| -> &DownloadItem {
        items
            .iter()
            .find(|i| i.kind == kind && i.id == id)
            .unwrap_or_else(|| panic!("missing item {id}"))
    };
    let common = by_id(DownloadKind::Decoder, "common");
    assert_eq!(common.endpoints.len(), 2);
    assert_eq!(common.version, "0.2.8");
    assert_eq!(common.purpose, "常见位图合集：照片、截图、图标");
    assert!(common.official);
    assert!(common.installed);
    assert_eq!(common.source, "RuPix 解码器");

    let modern = by_id(DownloadKind::Decoder, "modern");
    assert!(!modern.installed, "版本不同不算已安装同版本");

    assert!(by_id(DownloadKind::Plugin, "analyze").installed);
    assert!(by_id(DownloadKind::Host, "rupix").installed);
    let host = by_id(DownloadKind::Host, "rupix");
    assert_eq!(host.endpoints.len(), 2);
    assert_eq!(host.purpose, "替换宿主 rupix.exe，不改动用户数据");

    let custom = by_id(DownloadKind::Decoder, "custom-dec");
    assert_eq!(custom.source, "社区订阅");
    assert!(!custom.official);
    assert!(!custom.installed);
    assert_eq!(custom.endpoints.len(), 1);
}

#[test]
fn download_endpoints_have_concrete_source_names() {
    let all = [
        normalize_legacy_decoders(DECODERS_JSON).expect("decoders"),
        normalize_legacy_update(UPDATE_JSON).expect("update"),
    ]
    .concat();
    let items = from_subscriptions(&all, &InstalledSet::default());
    let common = items
        .iter()
        .find(|i| i.kind == DownloadKind::Decoder && i.id == "common")
        .expect("common");
    assert_eq!(common.source, "RuPix 解码器");
    assert_eq!(common.endpoints[0].label, "RuPix 解码器(Gitee)");
    assert_eq!(common.endpoints[1].label, "RuPix 解码器(GitHub)");
    let host = items
        .iter()
        .find(|i| i.kind == DownloadKind::Host)
        .expect("host");
    assert_eq!(host.source, "RuPix 更新");
    assert_eq!(host.endpoints[0].label, "RuPix 更新(Gitee)");
    assert_eq!(host.endpoints[1].label, "RuPix 更新(GitHub)");
}

#[test]
fn normalize_legacy_rejects_missing_required_fields_and_broken_json() {
    assert!(normalize_legacy_decoders("not json").is_err());
    assert!(normalize_legacy_plugins("{}").is_err());
    assert!(normalize_legacy_update("[]").is_err());
    assert!(normalize_legacy_decoders(&DECODERS_JSON.replace("\"abi\": 6", "\"abi\": 0")).is_err());
    let no_abi = DECODERS_JSON.replace("\"abi\": 6,", "");
    assert!(normalize_legacy_decoders(&no_abi).is_err(), "abi 必填");
    let no_protocol = PLUGINS_JSON.replace("\"protocol\": 2,", "");
    assert!(
        normalize_legacy_plugins(&no_protocol).is_err(),
        "protocol 必填"
    );
    let bad_url = DECODERS_JSON.replace("https://gitee.com/", "file:///C:/secret/");
    assert!(
        normalize_legacy_decoders(&bad_url).is_err(),
        "非 http/https 地址必须拒绝"
    );
    let no_urls = UPDATE_JSON.replace("https://gitee.com/", "file:///C:/secret/");
    assert!(normalize_legacy_update(&no_urls).is_err());
}

#[test]
fn subscription_source_model_carries_mirror_and_enabled_state() {
    let official = SubscriptionSource {
        id: "official-gitee".into(),
        label: "官方 · Gitee".into(),
        official: true,
        mirror: Some("gitee".into()),
        enabled: true,
        url: "https://raw.giteeusercontent.com/example/subscriptions.json".into(),
    };
    assert!(official.official && official.enabled);
    assert_eq!(official.mirror.as_deref(), Some("gitee"));
}

// 计划写的是 core::download::SubscriptionStore；core/download.rs 不在本任务写范围，
// 实际实现落在 extensions::remote，测试调用真实路径。
#[test]
fn official_sources_are_split_by_repository_and_category() {
    use rupix_lib::extensions::remote::SubscriptionStore;

    let official = SubscriptionStore::official_sources();
    let labels: Vec<_> = official.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "RuPix 解码器(Gitee)",
            "RuPix 解码器(GitHub)",
            "RuPix 插件(Gitee)",
            "RuPix 插件(GitHub)",
        ]
    );

    let subs = [
        normalize_legacy_decoders(DECODERS_JSON).expect("decoders"),
        normalize_legacy_plugins(PLUGINS_JSON).expect("plugins"),
        normalize_legacy_update(UPDATE_JSON).expect("update"),
    ]
    .concat();
    let items = from_subscriptions(&subs, &InstalledSet::default());
    let dec_gitee =
        rupix_lib::ui::settings::filter_download_items(&items, "official-decoders-gitee", "");
    assert!(!dec_gitee.is_empty());
    assert!(dec_gitee.iter().all(|i| i.kind == DownloadKind::Decoder));
    assert!(dec_gitee
        .iter()
        .all(|i| { i.endpoints.len() == 1 && i.endpoints[0].mirror.as_deref() == Some("gitee") }));
    let plug_github =
        rupix_lib::ui::settings::filter_download_items(&items, "official-plugins-github", "");
    assert!(!plug_github.is_empty());
    assert!(plug_github.iter().all(|i| i.kind == DownloadKind::Plugin));
    assert!(plug_github
        .iter()
        .all(|i| { i.endpoints.len() == 1 && i.endpoints[0].mirror.as_deref() == Some("github") }));
}

#[test]
fn official_sources_are_locked_and_custom_sources_follow_config() {
    use rupix_lib::core::config::Config;
    use rupix_lib::extensions::remote::SubscriptionStore;

    let mut cfg = Config::default();
    let official = SubscriptionStore::official_sources();
    assert_eq!(official.len(), 4);
    assert!(official.iter().all(|s| s.official));
    assert_eq!(official[0].id, "official-decoders-gitee");
    assert_eq!(official[0].label, "RuPix 解码器(Gitee)");
    assert_eq!(official[1].id, "official-decoders-github");
    assert_eq!(official[1].label, "RuPix 解码器(GitHub)");
    assert!(official.iter().all(|s| s.enabled));
    assert!(
        !SubscriptionStore::custom_sources(&Config {
            subscription_disabled: official.iter().map(|s| s.id.clone()).collect(),
            ..Config::default()
        })
        .iter()
        .any(|s| s.official),
        "官方两条来源不进自定义列表，禁用表不能动官方源"
    );
    cfg.subscription_custom = vec!["https://community.example/sub.json".into()];
    let all = SubscriptionStore::custom_sources(&cfg);
    assert_eq!(all.len(), 1);
    assert!(!all[0].official && all[0].enabled);
    assert_eq!(all[0].url, "https://community.example/sub.json");
}

#[test]
fn local_json_import_saves_under_subscriptions_and_loads_without_http() {
    use rupix_lib::core::config::Config;
    use rupix_lib::ui::settings::{import_local_json, load_local_subscriptions};

    let docs = rupix_lib::core::paths::test_scratch_root()
        .join(format!("download-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&docs);
    std::fs::create_dir_all(&docs).expect("临时 docs 目录");

    let source = docs.join("incoming.json");
    std::fs::write(&source, CUSTOM_SUB).expect("写待导入订阅");
    let path_str = source.to_string_lossy().into_owned();
    let mut cfg = Config::default();
    let key = import_local_json(&path_str, &mut cfg, &docs).expect("导入合法 v2 订阅");
    assert!(
        key.starts_with("local:"),
        "本地导入登记为 local:<hash>：{key}"
    );
    let hash = key.trim_start_matches("local:");
    let saved = docs
        .join("subscriptions")
        .join(format!("local-{hash}.json"));
    assert_eq!(
        std::fs::read_to_string(&saved).expect("落盘本地订阅文件"),
        CUSTOM_SUB
    );
    assert_eq!(cfg.subscription_custom, vec![key.clone()]);
    assert_eq!(
        import_local_json(&path_str, &mut cfg, &docs).expect("重复导入应幂等"),
        key,
        "同一内容重复导入不得增加重复条目"
    );
    assert_eq!(cfg.subscription_custom.len(), 1);

    let subs = load_local_subscriptions(&cfg, Some(&docs));
    assert_eq!(subs.len(), 1, "本地订阅读取不走 HTTP");
    assert_eq!(subs[0].label, "社区订阅");
    let items = from_subscriptions(&subs, &InstalledSet::default());
    assert!(items.iter().any(|i| i.id == "custom-dec" && !i.official));

    std::fs::write(&source, "not json").expect("写坏 JSON");
    assert!(
        import_local_json(&path_str, &mut cfg, &docs).is_err(),
        "坏 JSON 必须被 core::subscription::parse 拒绝"
    );
    assert_eq!(cfg.subscription_custom, vec![key]);
    assert!(import_local_json(
        &docs.join("missing.json").to_string_lossy(),
        &mut cfg,
        &docs
    )
    .is_err());

    let _ = std::fs::remove_dir_all(&docs);
}

#[test]
fn subscription_crud_adds_and_deletes_custom_and_official_cannot_be_deleted() {
    use rupix_lib::core::config::Config;
    use rupix_lib::extensions::remote::SubscriptionStore;
    use rupix_lib::ui::settings::{add_custom_subscription, remove_subscription};

    let mut cfg = Config::default();
    let a = "https://a.example/subscription.json";
    let b = "https://b.example/subscription.json";
    add_custom_subscription(&mut cfg, a).expect("添加 A");
    add_custom_subscription(&mut cfg, b).expect("添加 B");
    add_custom_subscription(&mut cfg, a).expect("重复添加幂等");
    assert_eq!(cfg.subscription_custom, vec![a, b]);
    assert!(add_custom_subscription(&mut cfg, "file:///C:/secret.json").is_err());

    let sources = SubscriptionStore::custom_sources(&cfg);
    let id_a = sources[0].id.clone();
    let id_b = sources[1].id.clone();
    assert!(sources.iter().all(|s| s.enabled));
    cfg.subscription_disabled = vec![id_a.clone()];
    remove_subscription(&mut cfg, &id_a).expect("删除 A 同时清理禁用残留");
    assert_eq!(cfg.subscription_custom, vec![b]);
    assert!(cfg.subscription_disabled.is_empty());

    let official = SubscriptionStore::official_sources();
    for s in &official {
        assert!(
            remove_subscription(&mut cfg, &s.id).is_err(),
            "官方源不可删除"
        );
    }
    assert!(remove_subscription(&mut cfg, &id_b).is_ok());
    assert!(cfg.subscription_custom.is_empty());
    assert_eq!(SubscriptionStore::official_sources().len(), 4);
}

const MINIMAL_OFFICIAL_CACHE: &str = r#"{
  "schema": 2, "id": "cache", "label": "缓存", "official": true, "updated": "2026-12-22",
  "items": [
    {"type":"decoder","effect":"install_decoder_dll","id":"common","name":"Common Raster Set","version":"0.2.8","abi":6,"purpose":"常见位图合集","url":"https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip"}
  ]
}"#;

#[test]
fn download_page_loads_four_official_caches_and_never_reads_update_json() {
    use rupix_lib::core::config::Config;
    use rupix_lib::ui::settings::load_local_subscriptions;

    let docs = rupix_lib::core::paths::test_scratch_root()
        .join(format!("download-four-caches-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&docs);
    let dir = docs.join("subscriptions");
    std::fs::create_dir_all(&dir).expect("建临时订阅缓存目录");
    for name in [
        "official-decoders-gitee.json",
        "official-decoders-github.json",
        "official-plugins-gitee.json",
        "official-plugins-github.json",
        "official-update-gitee.json",
        "official-update-github.json",
    ] {
        std::fs::write(dir.join(name), MINIMAL_OFFICIAL_CACHE).expect("写官方缓存");
    }
    std::fs::write(docs.join("decoders.json"), DECODERS_JSON).expect("写旧解码器清单");
    std::fs::write(docs.join("plugins.json"), PLUGINS_JSON).expect("写旧插件清单");
    std::fs::write(docs.join("update.json"), UPDATE_JSON).expect("写本体更新清单");

    let subs = load_local_subscriptions(&Config::default(), Some(&docs));
    let ids: Vec<_> = subs.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "official-decoders-gitee",
            "official-decoders-github",
            "official-plugins-gitee",
            "official-plugins-github",
        ],
        "下载页只读四份官方缓存，update 两份与 update.json 都不订阅"
    );
    assert!(subs.iter().all(|s| s.official));

    std::fs::remove_file(dir.join("official-plugins-github.json")).expect("制造缓存缺失走 legacy");
    let legacy = load_local_subscriptions(&Config::default(), Some(&docs));
    assert_eq!(legacy.len(), 4, "legacy 只归一解码器与插件两清单");
    assert!(
        !legacy.iter().any(|s| s.id.contains("update")),
        "legacy 路径也不得读 update.json"
    );
    let items = from_subscriptions(&legacy, &InstalledSet::default());
    assert!(
        !items.iter().any(|i| i.kind == DownloadKind::Host),
        "本体更新不进下载页目录"
    );

    let _ = std::fs::remove_dir_all(&docs);
}

#[test]
fn download_items_keep_all_legacy_fields_and_search_formats() {
    use rupix_lib::core::subscription::display_value;

    let subs = normalize_legacy_decoders(DECODERS_JSON).expect("decoders");
    let items = from_subscriptions(&subs, &InstalledSet::default());
    let common = items
        .iter()
        .find(|i| i.kind == DownloadKind::Decoder && i.id == "common")
        .expect("common");
    let field = |key: &str| {
        common
            .fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| display_value(v))
    };
    assert_eq!(field("支持格式"), Some("jpg;png".into()));
    assert_eq!(field("作者"), Some("RuPix".into()));
    assert_eq!(field("许可证"), Some("AGPL-3.0".into()));
    assert_eq!(field("大小"), Some("2.22 MB".into()));
    assert_eq!(field("发行时间"), Some("2026-11-25".into()));
    assert_eq!(field("ABI 版本"), Some("6".into()));
    assert_eq!(field("gitee"), None);
    assert_eq!(field("github"), None);
    assert_eq!(field("下载地址"), None, "下载地址不进信息窗字段");
    assert!(common.endpoints[0].url.contains("gitee.com"));

    let found =
        rupix_lib::ui::settings::filter_download_items(&items, "official-decoders-gitee", "png");
    assert_eq!(
        found.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["common"],
        "搜索 png 必须命中 formats 字段里的格式后缀"
    );
}

#[test]
fn download_action_uses_selected_source_address_while_info_hides_urls() {
    let subs = normalize_legacy_decoders(DECODERS_JSON).expect("decoders");
    let items = from_subscriptions(&subs, &InstalledSet::default());
    let one = |source: &str| {
        let list = rupix_lib::ui::settings::filter_download_items(&items, source, "");
        let common = list.iter().find(|i| i.id == "common").expect("common");
        assert_eq!(common.endpoints.len(), 1, "每个来源视图只保留一条下载地址");
        assert!(
            !common
                .fields
                .iter()
                .any(|(k, _)| matches!(k.as_str(), "下载地址" | "url" | "gitee" | "github")),
            "信息窗字段不含任何下载入口"
        );
        common.endpoints[0].url.clone()
    };
    assert!(one("official-decoders-gitee").contains("gitee.com"));
    assert!(one("official-decoders-github").contains("github.com"));
}

#[test]
fn official_source_label_comes_from_parsed_json_not_hardcoded() {
    use rupix_lib::core::config::Config;
    use rupix_lib::ui::settings::load_local_subscriptions;

    let docs = rupix_lib::core::paths::test_scratch_root()
        .join(format!("official-label-{}", std::process::id()));
    let dir = docs.join("subscriptions");
    let _ = std::fs::remove_dir_all(&docs);
    std::fs::create_dir_all(&dir).expect("临时订阅目录");
    let sample = r#"{
      "schema": 2, "id": "from-json", "label": "解码器主镜像(JSON)",
      "official": true, "mirror": "gitee", "updated": "2026-12-23",
      "items": [{"type":"decoder","effect":"install_decoder_dll","id":"common","name":"Common","version":"0.2.8","abi":6,"url":"https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip"}]
    }"#;
    for name in [
        "official-decoders-gitee.json",
        "official-decoders-github.json",
        "official-plugins-gitee.json",
        "official-plugins-github.json",
    ] {
        std::fs::write(dir.join(name), sample).expect("写官方订阅 JSON");
    }
    let subs = load_local_subscriptions(&Config::default(), Some(&docs));
    assert_eq!(subs.len(), 4);
    assert!(
        subs.iter().all(|s| s.label == "解码器主镜像(JSON)"),
        "来源名称必须取订阅 JSON 的 label/名称：{:?}",
        subs.iter().map(|s| s.label.as_str()).collect::<Vec<_>>()
    );
    let _ = std::fs::remove_dir_all(&docs);
}

#[test]
fn user_defined_subscription_fields_are_preserved_and_searchable() {
    use rupix_lib::core::subscription::display_value;

    let rich = r#"{
      "schema": 2,
      "id": "rich-sub",
      "label": "自定义富信息订阅",
      "updated": "2026-12-22",
      "items": [
        {
          "type": "decoder",
          "effect": "install_decoder_dll",
          "id": "rich-dec",
          "name": "富信息解码器",
          "version": "1.2.3",
          "abi": 6,
          "url": "https://community.example/rich-dec.zip",
          "formats": "png;avif;jxl",
          "author": "社区作者",
          "x_custom_flag": true,
          "x_rating": 5,
          "x_tags": ["科研", "遥感"]
        }
      ]
    }"#;
    let sub = parse_subscription(rich).expect("合法 v2 自定义字段");
    let items = from_subscriptions(&[sub], &InstalledSet::default());
    let item = &items[0];
    let field = |key: &str| {
        item.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| display_value(v))
    };
    assert_eq!(field("formats"), Some("png;avif;jxl".into()));
    assert_eq!(field("author"), Some("社区作者".into()));
    assert_eq!(field("x_custom_flag"), Some("true".into()));
    assert_eq!(field("x_rating"), Some("5".into()));
    assert_eq!(field("x_tags"), Some("科研, 遥感".into()));
    let found = rupix_lib::ui::settings::filter_download_items(&items, "rich-sub", "avif");
    assert_eq!(found.len(), 1);
    let found_by_custom =
        rupix_lib::ui::settings::filter_download_items(&items, "rich-sub", "遥感");
    assert_eq!(found_by_custom.len(), 1, "搜索也应覆盖用户自定义字段");
}

#[test]
fn oversized_local_subscription_is_rejected_before_parsing() {
    use rupix_lib::core::config::Config;
    use rupix_lib::ui::settings::import_local_json;

    let docs = rupix_lib::core::paths::test_scratch_root()
        .join(format!("download-oversize-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&docs);
    std::fs::create_dir_all(&docs).expect("临时 docs 目录");
    let source = docs.join("huge.json");
    // 内容本身是合法 v2 订阅，只在末尾垫超过 1 MiB 的空白：
    // 与在线抓取的 MAX_SUBSCRIPTION_BYTES 同口径，避免同步读取大文件卡死 UI 线程。
    let payload = format!(
        r#"{{"结构版本":2,"标识":"huge","名称":"超大","条目":[]}}{}"#,
        " ".repeat(1 << 20)
    );
    std::fs::write(&source, payload).expect("写超大本地订阅");
    let mut cfg = Config::default();
    let r = import_local_json(&source.to_string_lossy(), &mut cfg, &docs);
    assert!(r.is_err(), "超过 1 MiB 的本地订阅必须在解析前拒绝");
    assert!(cfg.subscription_custom.is_empty());
    let _ = std::fs::remove_dir_all(&docs);
}

#[test]
fn subscription_url_rejects_empty_host_and_whitespace() {
    use rupix_lib::ui::settings::add_custom_subscription;

    let bad = [
        "https://:443/sub.json",
        "https://exa mple.com/sub.json",
        "https://example.com/sub .json",
    ];
    for url in bad {
        assert!(
            parse_subscription(&format!(
                r#"{{"结构版本":2,"标识":"bad","名称":"坏地址","条目":[{{"类型":"解码器","作用":"安装解码器","标识":"d","名称":"D","版本":"1.0.0","ABI":6,"下载地址":"{url}"}}]}}"#
            ))
            .is_err(),
            "订阅 JSON 下载地址不得接受非法主机/空白：{url:?}"
        );
        let mut cfg = rupix_lib::core::config::Config::default();
        assert!(
            add_custom_subscription(&mut cfg, url).is_err(),
            "自定义订阅同样不得接受非法主机/空白：{url:?}"
        );
    }
}

#[test]
fn installed_decoder_id_accepts_uppercase_dll_and_strips_only_last_suffix() {
    use rupix_lib::ui::settings::installed_decoder_id;

    assert_eq!(
        installed_decoder_id("common_0.2.8.dll"),
        Some("common_0.2.8".into())
    );
    assert_eq!(
        installed_decoder_id("common_0.2.8.DLL"),
        Some("common_0.2.8".into()),
        "Windows 文件名大小写不敏感，.DLL 也必须识别为已安装"
    );
    assert_eq!(
        installed_decoder_id("common_0.2.8.dll.dll"),
        Some("common_0.2.8.dll".into()),
        "只剥最后一个扩展名，不做 trim_end_matches 的反复剥离"
    );
    assert_eq!(installed_decoder_id("readme.txt"), None);
    assert_eq!(installed_decoder_id(".dll"), None);
}
