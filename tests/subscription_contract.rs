//! 统一订阅目录原型契约：一份 JSON 同时描述 decoder/plugin/host，支持官方镜像合并。

use rupix_lib::core::subscription::{group_mirrors, parse, Effect, ItemType};

const GITEE: &str = r#"{
  "schema": 2,
  "id": "official-gitee",
  "label": "官方 · Gitee",
  "official": true,
  "mirror": "gitee",
  "updated": "2026-12-22",
  "items": [
    {"type":"decoder","effect":"install_decoder_dll","id":"jpeg","name":"JPEG 解码器","version":"0.3.0","abi":6,"purpose":"提供 JPEG/JPG 解码","url":"https://gitee.example/jpeg.zip"},
    {"type":"plugin","effect":"install_plugin_zip","id":"levels","name":"色阶分析","version":"0.2.1","protocol":2,"purpose":"输出直方图报告","url":"https://gitee.example/levels.zip"},
    {"type":"host","effect":"apply_host_update","id":"rupix","name":"RuPix 本体更新","version":"0.6.3","purpose":"替换宿主 exe","url":"https://gitee.example/rupix.zip"}
  ]
}"#;

const GITHUB: &str = r#"{
  "schema": 2,
  "id": "official-github",
  "label": "官方 · GitHub",
  "official": true,
  "mirror": "github",
  "updated": "2026-12-22",
  "items": [
    {"type":"decoder","effect":"install_decoder_dll","id":"jpeg","name":"JPEG 解码器","version":"0.3.0","abi":6,"purpose":"提供 JPEG/JPG 解码","url":"https://github.example/jpeg.zip"},
    {"type":"plugin","effect":"install_plugin_zip","id":"levels","name":"色阶分析","version":"0.2.1","protocol":2,"purpose":"输出直方图报告","url":"https://github.example/levels.zip"},
    {"type":"host","effect":"apply_host_update","id":"rupix","name":"RuPix 本体更新","version":"0.6.3","purpose":"替换宿主 exe","url":"https://github.example/rupix.zip"}
  ]
}"#;

#[test]
fn v2_subscription_parses_three_item_types_and_effects() {
    let sub = parse(GITEE).expect("v2 subscription");
    assert_eq!(sub.id, "official-gitee");
    assert!(sub.official);
    assert_eq!(sub.mirror.as_deref(), Some("gitee"));
    assert_eq!(sub.items.len(), 3);
    assert_eq!(sub.items[0].typ, ItemType::Decoder);
    assert_eq!(sub.items[0].effect, Effect::InstallDecoderDll);
    assert_eq!(sub.items[1].typ, ItemType::Plugin);
    assert_eq!(sub.items[1].effect, Effect::InstallPluginZip);
    assert_eq!(sub.items[2].typ, ItemType::Host);
    assert_eq!(sub.items[2].effect, Effect::ApplyHostUpdate);
}

#[test]
fn official_mirror_grouping_merges_identical_items_without_duplicates() {
    let gitee = parse(GITEE).expect("gitee");
    let github = parse(GITHUB).expect("github");
    let groups = group_mirrors(&[gitee, github]);
    assert_eq!(groups.len(), 3, "两份官方镜像应合并成三条逻辑资源");
    let jpeg = groups
        .iter()
        .find(|g| g.typ == ItemType::Decoder && g.id == "jpeg")
        .expect("jpeg group");
    assert_eq!(jpeg.endpoints.len(), 2);
    assert_eq!(jpeg.endpoints[0].mirror.as_deref(), Some("gitee"));
    assert_eq!(jpeg.endpoints[1].mirror.as_deref(), Some("github"));
}

#[test]
fn summary_json_counts_grouped_types_without_mirror_duplicates() {
    let gitee = parse(GITEE).expect("gitee");
    let github = parse(GITHUB).expect("github");
    let line = rupix_lib::core::subscription::summary_json(&[gitee, github]);
    let v = rupix_lib::core::json::parse(&line).expect("summary json");
    assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
    assert_eq!(v.get("subscriptions").and_then(|x| x.as_u64()), Some(2));
    assert_eq!(v.get("grouped").and_then(|x| x.as_u64()), Some(3));
    let by_type = v.get("byType").expect("byType");
    assert_eq!(by_type.get("decoder").and_then(|x| x.as_u64()), Some(1));
    assert_eq!(by_type.get("plugin").and_then(|x| x.as_u64()), Some(1));
    assert_eq!(by_type.get("host").and_then(|x| x.as_u64()), Some(1));
}

#[test]
fn chinese_keys_parse_with_one_download_address_and_keep_custom_fields() {
    let zh = r#"{
      "结构版本": 2,
      "标识": "community-decoders",
      "名称": "社区解码器",
      "官方": false,
      "更新日期": "2026-12-23",
      "条目": [
        {
          "类型": "decoder",
          "作用": "安装解码器",
          "标识": "png-lab",
          "名称": "PNG 实验解码器",
          "版本": "1.0.0",
          "ABI": 6,
          "说明": "科研 PNG 解码",
          "支持格式": "png;apng",
          "作者": "社区",
          "下载地址": "https://community.example/png-lab.zip",
          "自定义备注": "任意用户字段"
        }
      ]
    }"#;
    let sub = parse(zh).expect("中文键订阅应能解析");
    assert_eq!(sub.id, "community-decoders");
    assert_eq!(sub.label, "社区解码器");
    assert_eq!(sub.updated, "2026-12-23");
    assert_eq!(sub.items.len(), 1);
    let item = &sub.items[0];
    assert_eq!(item.typ, ItemType::Decoder);
    assert_eq!(item.effect, Effect::InstallDecoderDll);
    assert_eq!(item.id, "png-lab");
    assert_eq!(item.name, "PNG 实验解码器");
    assert_eq!(item.version, "1.0.0");
    assert_eq!(item.abi, Some(6));
    assert_eq!(item.url, "https://community.example/png-lab.zip");
    assert_eq!(item.purpose, "科研 PNG 解码");
    assert_eq!(
        item.fields
            .iter()
            .find(|(k, _)| k == "自定义备注")
            .map(|(_, v)| rupix_lib::core::subscription::display_value(v)),
        Some("任意用户字段".into())
    );
    assert!(
        !item.fields.iter().any(|(k, _)| k == "下载地址"),
        "下载地址供下载动作使用，不进入信息窗展示字段"
    );
}

#[test]
fn subscription_rejects_unknown_type_or_unsafe_url() {
    let bad_type = GITEE.replace("\"type\":\"decoder\"", "\"type\":\"theme\"");
    assert!(parse(&bad_type).is_err(), "未知 type 必须拒绝");
    let bad_url = GITEE.replace("https://gitee.example/jpeg.zip", "file:///C:/secret.zip");
    assert!(parse(&bad_url).is_err(), "非 http/https 地址必须拒绝");
    // m421 D1：带 user:pass@host 的凭据 URL 不能再漏检。
    let creds = "user:pw";
    let bad_creds = format!("https://{creds}@gitee.example/jpeg.zip");
    assert!(
        rupix_lib::core::subscription::safe_url(&bad_creds).is_err(),
        "带凭据的 URL 必须拒绝"
    );
    // m421 J1：解析与插件安装的 id 判据一致（1/2 字符、65+ 字符同样拒绝）。
    let short_id = GITEE.replace("\"id\":\"jpeg\"", "\"id\":\"ab\"");
    assert_ne!(short_id, GITEE, "测试替换必须真实命中");
    assert!(parse(&short_id).is_err(), "过短 id 必须在订阅解析期即拒绝");
}

#[test]
fn optional_fields_reject_wrong_types_instead_of_defaulting() {
    // m421 H3：键存在但类型不对不能静默变成空串 / false / None。
    let bad_label = GITEE.replace(r#""version":"0.3.0""#, r#""version":123"#);
    assert_ne!(bad_label, GITEE);
    assert!(parse(&bad_label).is_err());
    let with_bad_optional = GITEE.replace(r#""purpose":"提供 JPEG/JPG 解码""#, r#""purpose":123"#);
    assert_ne!(with_bad_optional, GITEE);
    assert!(
        parse(&with_bad_optional).is_err(),
        "purpose 非字符串必须拒绝"
    );
    let bad_mirror = GITEE.replace(r#""mirror": "gitee""#, r#""mirror":[]"#);
    assert_ne!(bad_mirror, GITEE);
    assert!(parse(&bad_mirror).is_err(), "mirror 非字符串必须拒绝");
}
