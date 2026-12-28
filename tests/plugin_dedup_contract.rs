//! 插件去重契约：一个已安装插件包在「已安装插件」视图里只占一行。
//!
//! schema 2 的一枚插件包会按命令展开成多个 `Extension`（菜单/热键需要），
//! 但设置页的「已安装插件」卡片按**包身份**计数与展示，不能把同一 `manifest.id`
//! 的多个命令画成几行同名条目。

use std::path::{Path, PathBuf};

use rupix_lib::core::paths::test_scratch_root;
use rupix_lib::extensions::{dedup_packages, discover_in};

fn scratch(name: &str) -> PathBuf {
    let dir = test_scratch_root().join(format!("rupix-dedup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn write_manifest(root: &Path, dir_name: &str, body: &str) {
    let dir = root.join(dir_name);
    std::fs::create_dir_all(&dir).expect("plugin dir");
    std::fs::write(dir.join("manifest.json"), body).expect("manifest");
    std::fs::write(dir.join("entry.exe"), b"stub").expect("entry");
}

/// 随包发布的 `analyze` 同形：schema 2，一包两个命令。
const ANALYZE_V2: &str = r#"{
    "schema": 2, "id": "analyze", "name": "图片分析", "version": "0.1.1",
    "protocol": 2, "min_host": "0.4.0", "platforms": ["windows-x64"],
    "commands": [
        {"id": "levels", "name": "色阶分析", "kind": "command",
         "entry": "entry.exe", "capabilities": ["image.read"]},
        {"id": "channels", "name": "通道调色", "kind": "editor",
         "entry": "entry.exe", "capabilities": ["image.read", "image.write"]}
    ]
}"#;

#[test]
fn schema2_package_appears_once_in_installed_view() {
    let root = scratch("schema2");
    write_manifest(&root, "analyze", ANALYZE_V2);

    let expanded = discover_in(&root, &[], &[]);
    assert_eq!(expanded.len(), 2, "发现层必须保留两个命令供菜单/热键使用");
    let packages = dedup_packages(expanded);
    assert_eq!(
        packages.len(),
        1,
        "一枚插件包在已安装视图里只能显示一行，实际 {} 行",
        packages.len()
    );
    assert_eq!(packages[0].manifest.id, "analyze");
    assert_eq!(packages[0].manifest.version, "0.1.1");
    assert_eq!(packages[0].manifest.name, "图片分析");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn duplicate_package_identity_across_roots_keeps_one_winner() {
    let official = scratch("official");
    let dev = scratch("dev");
    write_manifest(&official, "analyze", ANALYZE_V2);
    // 开发目录里多出一枚同 id、版本更高且命令集不同的副本。
    write_manifest(
        &dev,
        "analyze",
        r#"{
            "schema": 2, "id": "analyze", "name": "图片分析", "version": "0.2.0",
            "protocol": 2, "min_host": "0.4.0", "platforms": ["windows-x64"],
            "commands": [
                {"id": "levels", "name": "色阶分析", "kind": "command",
                 "entry": "entry.exe", "capabilities": ["image.read"]},
                {"id": "channels", "name": "通道调色", "kind": "editor",
                 "entry": "entry.exe", "capabilities": ["image.read", "image.write"]},
                {"id": "extra", "name": "附加命令", "kind": "command",
                 "entry": "entry.exe", "capabilities": []}
            ]
        }"#,
    );

    let mut expanded = discover_in(&official, &[], &[]);
    expanded.extend(discover_in(&dev, &[], &[]));
    let packages = dedup_packages(expanded);
    assert_eq!(
        packages.len(),
        1,
        "跨目录同 id 只保留一份胜者，实际 {} 行",
        packages.len()
    );
    assert_eq!(packages[0].manifest.version, "0.2.0", "版本高者赢");
    assert_eq!(packages[0].dir, dev.join("analyze"));

    let _ = std::fs::remove_dir_all(&official);
    let _ = std::fs::remove_dir_all(&dev);
}

#[test]
fn distinct_packages_are_all_kept_in_stable_order() {
    let root = scratch("distinct");
    write_manifest(&root, "analyze", ANALYZE_V2);
    write_manifest(
        &root,
        "com.example.ocr",
        r#"{"schema":1,"id":"com.example.ocr","name":"OCR","version":"1.0.0",
            "protocol":1,"min_host":"0.0.1","kind":"command","entry":"entry.exe",
            "capabilities":[],"platforms":["windows-x64"]}"#,
    );

    let packages = dedup_packages(discover_in(&root, &[], &[]));
    let ids: Vec<&str> = packages.iter().map(|e| e.manifest.id.as_str()).collect();
    assert_eq!(ids, vec!["analyze", "com.example.ocr"]);

    let _ = std::fs::remove_dir_all(&root);
}
