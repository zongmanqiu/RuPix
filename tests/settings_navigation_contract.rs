//! 设置页「扩展 / 下载」重构的导航、卡片与扩展页布局契约。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use rupix_lib::core::config::Config;
use rupix_lib::core::download::{
    from_subscriptions, normalize_legacy_decoders, normalize_legacy_plugins, InstalledSet,
    SubscriptionSource,
};
use rupix_lib::ui::settings::{
    about_page, download_page, download_signals, extensions_page, filter_download_items,
    options_page, shortcuts::shortcuts_ui, shortcuts_page, test_handles, Card,
};
use windui::core::Tree;
use windui::event::{MouseButton, PointerEvent, PointerKind};
use windui::geometry::{Color, Point, Rect, Size};
use windui::render::{Canvas, Paint};
use windui::spec::Align;
use windui::text::{NullTextEngine, TextStyle};

#[test]
fn navigation_has_extensions_and_downloads_in_order() {
    let labels = rupix_lib::ui::settings::nav_labels_for_test();
    assert_eq!(labels, ["选项", "快捷键", "扩展", "下载", "关于"]);
}

#[test]
fn card_registry_registers_two_download_cards_and_keeps_installed_ids() {
    let ids = Card::ALL.map(|c| c.id());
    assert_eq!(
        ids,
        [
            "options.appearance",
            "options.window",
            "options.browse",
            "options.system",
            "keys.keyboard",
            "keys.mouse",
            "keys.plugins",
            "decoders.installed",
            "decoders.preferred",
            "plugins.installed",
            "plugins.audit",
            "download.subscriptions",
            "download.catalog",
        ]
    );
    assert_eq!(Card::DownloadSubscriptions.id(), "download.subscriptions");
    assert_eq!(Card::DownloadCatalog.id(), "download.catalog");
}

/// `NullTextEngine` 按 `字数 × 字号 × 0.6` 估算无内缩 Label 的宽度，
/// 于是无头树里可以直接读出卡片标题文案而不必依赖窗口或 DirectWrite。
fn null_text_width(text: &str) -> i32 {
    (text.chars().count() as f32 * 13.0 * 0.6).ceil() as i32
}

#[test]
fn extensions_page_shows_four_sections_without_download_card() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let ui = extensions_page(&cfg, &h).fill();
    let mut tree = Tree::new();
    let root = ui.build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);

    let inner = tree.get(root).expect("扩展页滚动根").children[0];
    let zones = tree.get(inner).expect("扩展页内容列").children.clone();
    assert_eq!(zones.len(), 4, "扩展页应恰好四区（两张下载卡已迁出）");

    let titles = [
        "已安装解码器",
        "首选解码器",
        "已安装插件",
        "运行记录 · 自检",
    ];
    for (i, (&zone, title)) in zones.iter().zip(titles.iter()).enumerate() {
        let node = tree.get(zone).expect("区");
        assert!(node.bounds.h > 0, "第 {i} 区高度塌成 0");
        assert_eq!(
            node.children.len(),
            2,
            "第 {i} 区应是「标题条 + 正文」两张卡"
        );
        let header = node.children[0];
        assert_eq!(
            tree.get(header).expect("标题条").children.len(),
            3,
            "第 {i} 区标题条应与其余卡同款：标题 + 弹性间隔 + 折叠箭头"
        );
        let label = tree.get(header).expect("标题条").children[0];
        let width = tree.get(label).expect("标题文本").bounds.w;
        assert_eq!(
            width,
            null_text_width(title),
            "第 {i} 区标题应为「{title}」，实测宽度 {width}"
        );
        assert_ne!(
            width,
            null_text_width("可下载"),
            "扩展页不得出现「可下载」标题"
        );
        let body = node.children[1];
        assert!(
            tree.get(body).expect("正文").bounds.h > 0,
            "第 {i} 区正文高度塌成 0：内容看不见"
        );
    }

    // 「运行记录 · 自检」的「刷新」按钮在正文里，不在标题条里。
    let audit = tree.get(zones[3]).expect("运行记录卡");
    let audit_header = audit.children[0];
    let audit_body = audit.children[1];
    assert!(
        !widths_in(&tree, audit_header).contains(&btn_label_width("刷新")),
        "「刷新」按钮不得留在标题条里"
    );
    assert!(
        widths_in(&tree, audit_body).contains(&btn_label_width("刷新")),
        "「刷新」按钮应在运行记录卡正文内"
    );

    // 折叠是活开关：和其余卡一样，收起后只剩标题条高，整页内容高度随之下降。
    let header_h = tree.get(audit_header).expect("运行记录标题条").bounds.h;
    let expanded_h = audit.bounds.h;
    let expanded_content_h = tree.get(root).expect("页面").content_h;
    h.card(Card::PluginsAudit).set(false);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    assert_eq!(
        tree.get(zones[3]).expect("运行记录卡").bounds.h,
        header_h,
        "收起「运行记录 · 自检」后卡片应只剩标题条那么高"
    );
    assert!(
        tree.get(root).expect("页面").content_h < expanded_content_h,
        "收起运行记录卡后整页内容高度应下降"
    );
    h.card(Card::PluginsAudit).set(true);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    assert_eq!(
        tree.get(zones[3]).expect("运行记录卡").bounds.h,
        expanded_h,
        "再展开「运行记录 · 自检」应回到原高"
    );
}

#[test]
fn factory_reset_moves_from_shortcuts_to_options_system_with_two_step_confirm() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();

    // 快捷键页不再有「恢复默认」按钮。
    let (capturing, texts) = shortcuts_ui();
    let mut tree = Tree::new();
    let root = shortcuts_page(&h, cfg.clone(), capturing, texts)
        .fill()
        .build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        !canvas.0.iter().any(|(t, _)| t == "恢复默认"),
        "快捷键页的「恢复默认」按钮应已删除"
    );

    // 整份恢复默认落在「选项 ▸ 系统」卡，先点只出确认条，取消即收起。
    // 收起前三张卡，让系统卡落进 480 高视口内（否则页末按钮在滚动区外，点不到）。
    h.card_browse.set(false);
    h.card_appearance.set(false);
    h.card_window.set(false);
    let mut tree = Tree::new();
    let root = options_page(&h, cfg).fill().build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        canvas.0.iter().any(|(t, _)| t == "恢复默认设置"),
        "选项 ▸ 系统应有「恢复默认设置」行"
    );
    assert!(
        !canvas.0.iter().any(|(t, _)| t == "确认恢复"),
        "未点「恢复默认…」前不该出现确认条"
    );

    click_button_text(&mut tree, "恢复默认…");
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        canvas.0.iter().any(|(t, _)| t == "确认恢复"),
        "点击后应出现二步确认条"
    );

    click_button_text(&mut tree, "取消");
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        !canvas.0.iter().any(|(t, _)| t == "确认恢复"),
        "取消后确认条应收起"
    );
}

#[test]
fn about_source_dropdown_fits_its_short_labels() {
    let h = test_handles();
    let mut tree = Tree::new();
    let root = about_page(&h).fill().build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut rects = Vec::new();
    bounds_in(&tree, root, &mut rects);
    // 「Gitee / GitHub」只有短标签，下拉按内容自然宽（≈90px），不该占 CONTROL_GROUP_W(200)。
    assert!(
        !rects.iter().any(|r| r.w == 200 && r.h == 30),
        "关于页更新源下拉不该再用 200px 控件列宽"
    );
    assert!(
        rects
            .iter()
            .any(|r| (60..=120).contains(&r.w) && r.h >= 28 && r.h <= 42),
        "关于页更新源下拉应按短标签自然宽呈现"
    );
}

const NAV_DECODERS_JSON: &str = r#"[
  {"id":"common","name":"Common Raster Set","version":"0.2.8","abi":6,
   "desc":"常见位图合集：照片、截图、图标","formats":"jpg;png",
   "gitee":"https://gitee.com/qiuzongman/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip",
   "github":"https://github.com/zongmanqiu/RuPix-Decoders/releases/download/common_0.2.8/common_0.2.8.zip"}
]"#;

const NAV_PLUGINS_JSON: &str = r#"[
  {"id":"analyze","name":"图片分析","version":"0.1.1","protocol":2,"min_host":"0.4.0",
   "kind":"command","description":"色阶分析与通道调色","capabilities":["image.read"],
   "file":"analyze_0.1.1.zip","size":207916,
   "gitee":"https://gitee.com/qiuzongman/RuPix-Plugins/releases/download/analyze_0.1.1/analyze_0.1.1.zip",
   "github":"https://github.com/zongmanqiu/RuPix-Plugins/releases/download/analyze_0.1.1/analyze_0.1.1.zip"}
]"#;

/// 普通按钮的内部文字节点会带 `btn` 的左右内边距；NullTextEngine 下测得固定 +32。
fn btn_label_width(text: &str) -> i32 {
    null_text_width(text) + 32
}

fn bounds_in(tree: &Tree, root: windui::core::NodeId, out: &mut Vec<windui::geometry::Rect>) {
    if let Some(node) = tree.get(root) {
        out.push(node.bounds);
        for child in &node.children {
            bounds_in(tree, *child, out);
        }
    }
}

fn widths_in(tree: &Tree, root: windui::core::NodeId) -> Vec<i32> {
    let mut out = vec![tree.get(root).map(|n| n.bounds.w).unwrap_or(0)];
    for child in tree
        .get(root)
        .map(|n| n.children.clone())
        .unwrap_or_default()
    {
        out.extend(widths_in(tree, child));
    }
    out
}

#[test]
fn source_selection_signal_survives_signal_scope_dispose() {
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.source.set(0);
    let sig = {
        let mut scope = windui::signal::SignalScope::new();
        scope.collect(|| dl.source)
    };
    assert_eq!(sig.get(), 0);
    sig.set(1);
    assert_eq!(sig.get(), 1, "来源下拉根信号在 dispose 后仍须有效");
    sig.set(0);
}

#[derive(Default)]
struct TextCanvas(Vec<(String, Rect)>);

impl Canvas for TextCanvas {
    fn dpi_scale(&self) -> f32 {
        1.0
    }
    fn fill_rect(&mut self, _x: f32, _y: f32, _w: f32, _h: f32, _p: &Paint) {}
    fn fill_round_rect(&mut self, _x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _p: &Paint) {}
    fn stroke_round_rect(
        &mut self,
        _x: f32,
        _y: f32,
        _w: f32,
        _h: f32,
        _r: f32,
        _lw: f32,
        _p: &Paint,
    ) {
    }
    fn draw_line(&mut self, _x0: f32, _y0: f32, _x1: f32, _y1: f32, _w: f32, _p: &Paint) {}
    fn fill_circle(&mut self, _cx: f32, _cy: f32, _r: f32, _p: &Paint) {}
    fn draw_shadow(&mut self, _x: f32, _y: f32, _w: f32, _h: f32, _r: f32, _b: f32, _c: Color) {}
    fn draw_image(
        &mut self,
        _i: &windui::render::image::Image,
        _d: Rect,
        _f: windui::render::image::Fit,
        _r: f32,
        _o: f32,
    ) {
    }
    fn draw_text(&mut self, text: &str, rect: Rect, _c: Color, _a: Align, _ts: &TextStyle) {
        self.0.push((text.to_string(), rect));
    }
    fn measure_text(&mut self, text: &str, _ts: &TextStyle) -> Size {
        Size::new(null_text_width(text), 16)
    }
    fn push_layer(&mut self, _o: f32) {}
    fn pop_layer(&mut self) {}
    fn save(&mut self) {}
    fn restore(&mut self) {}
    fn clip_rect(&mut self, _r: Rect) {}
}

#[test]
fn download_page_add_import_buttons_are_not_pushed_off_panel() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.custom_sources.set(vec![SubscriptionSource {
        id: "custom-online".into(),
        label: "在线订阅".into(),
        official: false,
        mirror: None,
        enabled: true,
        url: "https://community.example/subscription.json".into(),
    }]);
    dl.source.set(0);
    let ui = download_page(&cfg, &h).fill();
    let mut tree = Tree::new();
    let root = ui.build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);

    let mut rects = Vec::new();
    bounds_in(&tree, root, &mut rects);
    let expected = btn_label_width("订阅");
    let rect = rects
        .iter()
        .find(|r| r.w == expected)
        .unwrap_or_else(|| panic!("下载页缺「订阅」按钮，宽度 {expected}"));
    assert!(
        rect.x + rect.w <= 640 - 16,
        "「订阅」按钮被输入框挤出面板：right={}",
        rect.x + rect.w
    );
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        canvas.0.iter().any(|(t, _)| t == "URL 或本地 JSON 路径"),
        "新增订阅输入行应绘制「URL 或本地 JSON 路径」占位符"
    );
    let y_of = |label: &str| -> i32 {
        canvas
            .0
            .iter()
            .find(|(t, _)| t == label)
            .map(|(_, r)| r.y)
            .unwrap_or_else(|| panic!("绘制文本缺「{label}」"))
    };
    let add_y = y_of("订阅");
    assert!(
        y_of("在线订阅") < add_y,
        "已添加的自定义订阅要显示在订阅按钮上方"
    );
    assert!(
        (y_of("URL 或本地 JSON 路径") - add_y).abs() <= 20,
        "唯一输入框与「订阅」按钮在同一行"
    );
    assert!(
        !canvas
            .0
            .iter()
            .any(|(t, r)| t.contains('\u{E71E}') && (r.y - add_y).abs() <= 20),
        "订阅输入行是普通 text_input，不带放大镜"
    );
    assert!(
        !canvas
            .0
            .iter()
            .any(|(t, _)| matches!(t.as_str(), "添加链接" | "导入本地")),
        "不再保留多余的「添加链接」「导入本地」按钮"
    );

    let catalog_title_y = y_of("下载列表");
    let in_subscription_card = |(label, rect): &(String, Rect)| {
        rect.y < catalog_title_y && matches!(label.as_str(), "禁用" | "启用" | "↑" | "↓" | "刷新")
    };
    assert!(
        !canvas.0.iter().any(in_subscription_card),
        "订阅行只需要删除按钮，不得有禁用/启用/上下移/刷新按钮"
    );
    let delete_y = canvas
        .0
        .iter()
        .find(|(t, r)| t == "删除" && r.y < catalog_title_y)
        .map(|(_, r)| r.y)
        .expect("自定义订阅行应只有删除按钮");
    assert!(
        (delete_y - y_of("在线订阅")).abs() <= 20,
        "删除按钮应位于自定义订阅行内"
    );
    assert!(
        canvas.0.iter().any(|(t, _)| t == "订阅源"),
        "第一张卡标题应为「订阅源」"
    );
    assert!(
        !canvas.0.iter().any(|(t, _)| t.contains("官方订阅（锁定）")),
        "不再显示「官方订阅（锁定）」注释"
    );
}

#[test]
fn subscription_card_renders_source_names_from_loaded_json() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let dl = download_signals();
    dl.sources.set(vec![SubscriptionSource {
        id: "official-decoders-gitee".into(),
        label: "解码器主镜像(JSON)".into(),
        official: true,
        mirror: Some("gitee".into()),
        enabled: true,
        url: String::new(),
    }]);
    dl.custom_sources.set(Vec::new());
    dl.source.set(0);
    let mut tree = Tree::new();
    let root = download_page(&cfg, &h).fill().build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        canvas.0.iter().any(|(t, _)| t == "解码器主镜像(JSON)"),
        "订阅源卡片应绘制解析自 JSON 的来源名称"
    );
}

#[test]
fn deleting_custom_subscription_updates_list_without_refcell_reborrow_panic() {
    let url = "https://community.example/deleted.json";
    let cfg = Rc::new(RefCell::new(Config {
        subscription_custom: vec![url.into()],
        ..Config::default()
    }));
    let h = test_handles();
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.source.set(0);
    dl.last_refreshed.set(dl.source_id());
    dl.custom_sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::custom_sources(&cfg.borrow()));
    assert_eq!(dl.custom_sources.get().len(), 1);

    let ui = download_page(&cfg, &h).fill();
    let mut tree = Tree::new();
    let root = ui.build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    click_button_text(&mut tree, "删除");

    assert!(
        cfg.borrow().subscription_custom.is_empty(),
        "点击删除后自定义订阅应从配置移除"
    );
    assert!(
        dl.custom_sources.get().is_empty(),
        "删除回调不得因 RefCell 二次借用 panic，并应刷新订阅行"
    );
}

#[test]
fn download_page_has_source_selector_and_source_scoped_list() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let subs = [
        normalize_legacy_decoders(NAV_DECODERS_JSON).expect("官方解码器镜像"),
        normalize_legacy_plugins(NAV_PLUGINS_JSON).expect("官方插件镜像"),
    ]
    .concat();
    let installed = InstalledSet::default();
    let expected = from_subscriptions(&subs, &installed);
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.source.set(0);
    dl.set_subscriptions(&subs, &installed);

    let ui = download_page(&cfg, &h).fill();
    let mut tree = Tree::new();
    let root = ui.build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);

    let inner = tree.get(root).expect("下载页滚动根").children[0];
    let cards = tree.get(inner).expect("下载页内容列").children.clone();
    assert_eq!(cards.len(), 2, "下载页应恰好两张卡：订阅源 + 下载列表");
    for (i, (&card, title)) in cards.iter().zip(["订阅源", "下载列表"].iter()).enumerate() {
        let node = tree.get(card).expect("卡");
        assert!(node.bounds.h > 0, "下载页第 {i} 张卡高度塌成 0");
        let header = node.children[0];
        let label = tree.get(header).expect("标题条").children[0];
        assert_eq!(
            tree.get(label).expect("标题文本").bounds.w,
            null_text_width(title),
            "下载页第 {i} 张卡标题应为「{title}」"
        );
    }

    let catalog_body = tree.get(cards[1]).expect("下载列表卡").children[1];
    let body_children = tree.get(catalog_body).expect("目录正文").children.clone();
    assert_eq!(
        body_children.len(),
        4,
        "下载列表正文应为合并工具行 + 红色计数行 + 间隔 + 列表"
    );
    let merged_host = tree.get(body_children[0]).expect("合并行宿主");
    let merged_row = tree
        .get(merged_host.children[0])
        .expect("来源+下拉+搜索+刷新合并行");
    assert_eq!(
        merged_row.children.len(),
        4,
        "合并行应为「来源」标签 + 下拉 + 搜索框 + 刷新按钮"
    );
    assert_eq!(merged_row.bounds.h, 40, "保留 40px ROW_H 节奏");
    let source_label = tree.get(merged_row.children[0]).expect("来源标签");
    assert_eq!(source_label.bounds.w, null_text_width("来源"));
    assert_eq!(source_label.bounds.x, 16, "保留 16px 内边距");
    let dropdown = tree.get(merged_row.children[1]).expect("来源下拉");
    assert!(dropdown.bounds.w > 0 && dropdown.bounds.h > 0, "下拉不能塌");
    let search_col = tree.get(merged_row.children[2]).expect("搜索列");
    assert!(
        search_col.bounds.w > 0 && search_col.bounds.h > 0,
        "搜索框不能塌"
    );
    let refresh = tree.get(merged_row.children[3]).expect("刷新按钮");
    assert_eq!(refresh.bounds.w, btn_label_width("刷新"));
    assert!(
        refresh.bounds.x + refresh.bounds.w <= 640 - 16,
        "刷新按钮被合并行挤出面板：right={}",
        refresh.bounds.x + refresh.bounds.w
    );
    let status_row = tree.get(body_children[1]).expect("红色计数行");
    let status_label = tree.get(status_row.children[0]).expect("计数文本");
    assert!(
        status_row.bounds.h > 0 && status_label.bounds.w > 0,
        "计数行不能塌"
    );
    assert!(
        status_row.bounds.y >= merged_row.bounds.y + merged_row.bounds.h,
        "计数行应位于来源工具行下方"
    );
    let gitee = filter_download_items(&expected, "official-decoders-gitee", "");
    assert_eq!(gitee.len(), 1, "RuPix 解码器(Gitee) 只显示解码器条目");
    assert_eq!(gitee[0].endpoints.len(), 1);
    assert_eq!(gitee[0].endpoints[0].mirror.as_deref(), Some("gitee"));
    assert_eq!(dl.view.get(), gitee, "当前来源视图应为解码器 Gitee");

    dl.set_source("official-decoders-github");
    let github = filter_download_items(&expected, "official-decoders-github", "");
    assert_eq!(github.len(), 1, "RuPix 解码器(GitHub) 只显示解码器条目");
    assert_eq!(github[0].endpoints[0].mirror.as_deref(), Some("github"));
    assert_eq!(dl.source_id(), "official-decoders-github");
    assert_eq!(dl.view.get(), github, "切换来源后应立即换成 GitHub 端点");

    let official = rupix_lib::extensions::remote::SubscriptionStore::official_sources();
    assert_eq!(official.len(), 4, "下载页只保留解码器×2、插件×2 官方订阅");
    assert!(
        !official
            .iter()
            .any(|s| s.id.starts_with("official-update-")),
        "下载页不再订阅 RuPix 更新(Gitee/GitHub)"
    );
    dl.set_source("official-plugins-gitee");
    let plugins = filter_download_items(&expected, "official-plugins-gitee", "");
    assert_eq!(plugins.len(), 1, "RuPix 插件(Gitee) 只显示插件条目");
    assert_eq!(dl.view.get(), plugins);
    let mut tree = Tree::new();
    let root = download_page(&cfg, &h).fill().build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let inner = tree.get(root).expect("下载页滚动根").children[0];
    let cards = tree.get(inner).expect("下载页内容列").children.clone();
    let catalog_body = tree.get(cards[1]).expect("下载列表卡").children[1];
    assert!(
        widths_in(&tree, catalog_body).contains(&btn_label_width("下载")),
        "插件来源应显示「下载」动作"
    );
}

const ONLINE_SUB_JSON: &str = r#"{
  "schema": 2, "id": "online-sub", "label": "在线订阅", "official": false,
  "updated": "2026-12-22",
  "items": [
    {"type":"decoder","effect":"install_decoder_dll","id":"online-dec","name":"在线解码器","version":"1.0.0","abi":5,"purpose":"在线校验","url":"https://community.example/online-dec.zip"}
  ]
}"#;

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

fn click_button_text(tree: &mut Tree, label: &str) {
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    let (_, rect) = canvas
        .0
        .iter()
        .find(|(t, _)| t == label)
        .unwrap_or_else(|| panic!("绘制文本缺「{label}」"))
        .clone();
    let center = Point::new(rect.x + rect.w / 2, rect.y + rect.h / 2);
    let mut hover = None;
    let mut capture = None;
    tree.dispatch_pointer(
        PointerEvent::single(PointerKind::Down, center, MouseButton::Left),
        &mut hover,
        &mut capture,
    );
    tree.dispatch_pointer(
        PointerEvent::single(PointerKind::Up, center, MouseButton::Left),
        &mut hover,
        &mut capture,
    );
}

fn wait_custom_refresh(dl: rupix_lib::ui::settings::DownloadSignals, cfg: &Rc<RefCell<Config>>) {
    for _ in 0..200 {
        let _ = dl.poll(cfg);
        if dl.notice.get() == "更新失败" || !cfg.borrow().subscription_custom.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!(
        "后台订阅刷新 5 秒内未回投终态：status={:?}，custom={:?}",
        dl.notice.get(),
        cfg.borrow().subscription_custom
    );
}

#[test]
fn online_subscription_commit_requires_parsed_result_and_matching_pending() {
    use rupix_lib::core::subscription::parse as parse_subscription;
    use rupix_lib::extensions::remote::SubscriptionStore;
    use rupix_lib::ui::settings::DownloadSignals;

    let url = "https://community.example/subscription.json";
    let sub = parse_subscription(ONLINE_SUB_JSON).expect("合法 v2 订阅");
    let mut cfg = Config::default();
    assert!(
        !DownloadSignals::commit_custom_refresh_result(
            &mut cfg,
            Some(url.into()),
            url,
            &Err("订阅不是合法 JSON".into())
        ),
        "解析失败不得提交"
    );
    assert!(
        cfg.subscription_custom.is_empty(),
        "失败不写 subscription_custom"
    );
    assert!(SubscriptionStore::custom_sources(&cfg).is_empty());

    assert!(
        !DownloadSignals::commit_custom_refresh_result(
            &mut cfg,
            Some("https://other.example/subscription.json".into()),
            url,
            &Ok(sub.clone())
        ),
        "pending 地址不匹配不得提交"
    );
    assert!(cfg.subscription_custom.is_empty());

    assert!(DownloadSignals::commit_custom_refresh_result(
        &mut cfg,
        Some(url.into()),
        url,
        &Ok(sub)
    ));
    assert_eq!(cfg.subscription_custom, vec![url]);
    assert_eq!(SubscriptionStore::custom_sources(&cfg).len(), 1);
}

#[test]
fn adding_broken_json_online_never_appears_in_subscription_list() {
    use rupix_lib::extensions::remote::SubscriptionStore;

    let url = serve_once("not json at all");
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.source.set(0);
    dl.last_refreshed.set(dl.source_id());
    dl.sub_url.set(url.clone());
    dl.notice.set(String::new());

    let ui = download_page(&cfg, &h).fill();
    let mut tree = Tree::new();
    let root = ui.build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    click_button_text(&mut tree, "订阅");
    wait_custom_refresh(dl, &cfg);

    assert!(
        cfg.borrow().subscription_custom.is_empty(),
        "坏 JSON 抓取失败后不得写入 subscription_custom"
    );
    assert!(
        SubscriptionStore::custom_sources(&cfg.borrow()).is_empty(),
        "坏 JSON 订阅源不得出现在订阅列表"
    );
    assert_eq!(dl.notice.get(), "更新失败");
    dl.notice.set(String::new());
}

#[test]
fn adding_valid_json_online_commits_after_parse_succeeds() {
    use rupix_lib::extensions::remote::SubscriptionStore;

    let url = serve_once(ONLINE_SUB_JSON);
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.source.set(0);
    dl.last_refreshed.set(dl.source_id());
    dl.sub_url.set(url.clone());
    dl.notice.set(String::new());

    let ui = download_page(&cfg, &h).fill();
    let mut tree = Tree::new();
    let root = ui.build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    click_button_text(&mut tree, "订阅");
    wait_custom_refresh(dl, &cfg);

    assert_eq!(
        cfg.borrow().subscription_custom,
        vec![url.clone()],
        "解析成功后才写入 subscription_custom"
    );
    assert_eq!(SubscriptionStore::custom_sources(&cfg.borrow()).len(), 1);
    let custom = dl.custom_sources.get();
    assert_eq!(custom.len(), 1);
    assert_eq!(
        custom[0].label, "在线订阅",
        "订阅成功后来源名称应取 JSON label，而不是显示链接全文"
    );
    assert!(
        dl.sources.get().iter().any(|s| s.label == "在线订阅"),
        "下载列表来源下拉也应显示 JSON label"
    );
    dl.notice.set(String::new());
}

#[test]
fn catalog_search_has_magnifier_and_count_is_red_row_below_source() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let h = test_handles();
    let dl = download_signals();
    dl.sources
        .set(rupix_lib::extensions::remote::SubscriptionStore::official_sources());
    dl.source.set(0);
    let subs = [
        normalize_legacy_decoders(NAV_DECODERS_JSON).expect("官方解码器镜像"),
        normalize_legacy_plugins(NAV_PLUGINS_JSON).expect("官方插件镜像"),
    ]
    .concat();
    let installed = InstalledSet::default();
    dl.set_subscriptions(&subs, &installed);
    dl.search.set(String::new());

    let mut tree = Tree::new();
    let root = download_page(&cfg, &h).fill().build(&mut tree);
    tree.root = Some(root);
    tree.layout_root(Size::new(640, 480), &mut NullTextEngine);
    let mut canvas = TextCanvas::default();
    tree.paint(&mut canvas);
    assert!(
        canvas.0.iter().any(|(t, _)| t == "搜索..."),
        "搜索框占位符应只保留「搜索...」"
    );
    assert!(
        canvas.0.iter().any(|(t, _)| t.contains('\u{E71E}')),
        "下载列表搜索框应带放大镜"
    );
    assert!(
        canvas.0.iter().any(|(t, _)| t == "1 个可下载"),
        "下载数应作为独立红色行显示"
    );
    assert!(
        !canvas.0.iter().any(|(t, _)| t.contains("搜索...（")),
        "下载数不应再塞进搜索框占位符"
    );
    let status_y = canvas
        .0
        .iter()
        .find(|(t, _)| t == "1 个可下载")
        .map(|(_, r)| r.y)
        .expect("计数行");
    let source_y = canvas
        .0
        .iter()
        .find(|(t, _)| t == "来源")
        .map(|(_, r)| r.y)
        .expect("来源标签");
    assert!(status_y > source_y, "计数行应在来源行下面");

    dl.set_subscriptions(&[], &installed);
    let mut updated = TextCanvas::default();
    tree.paint(&mut updated);
    assert!(
        updated.0.iter().any(|(t, _)| t == "0 个可下载"),
        "计数行应绑定当前来源可下载数：{:?}",
        updated
            .0
            .iter()
            .map(|(t, _)| t.as_str())
            .filter(|t| t.contains("可下载"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn filter_download_items_never_borrows_fields_from_another_source() {
    use rupix_lib::core::json::Value;
    use rupix_lib::core::subscription::{Effect, ItemType, Subscription, SubscriptionItem};

    let make_sub = |id: &str, fields: Vec<(String, Value)>| Subscription {
        id: id.into(),
        label: id.into(),
        official: false,
        mirror: None,
        updated: String::new(),
        items: vec![SubscriptionItem {
            typ: ItemType::Decoder,
            effect: Effect::InstallDecoderDll,
            id: "common".into(),
            name: "Common Raster Set".into(),
            version: "0.2.8".into(),
            purpose: String::new(),
            url: format!("https://example.invalid/{id}/common.zip"),
            abi: Some(6),
            protocol: None,
            fields,
        }],
    };
    let rich = make_sub(
        "rich-sub",
        vec![("自定义说明".into(), Value::Str("只属于 rich-sub".into()))],
    );
    let bare = make_sub("bare-sub", Vec::new());
    let items = from_subscriptions(&[rich, bare], &InstalledSet::default());
    let view = filter_download_items(&items, "bare-sub", "");
    assert_eq!(view.len(), 1);
    assert!(
        view[0].fields.is_empty(),
        "当前来源无展示字段时不得回退到其它来源的字段：{:?}",
        view[0].fields
    );
    assert!(
        filter_download_items(&items, "bare-sub", "只属于").is_empty(),
        "搜索也不得命中其它来源的字段"
    );
}

#[test]
fn row_download_command_and_info_key_keep_each_version_of_same_id() {
    use rupix_lib::core::download::DownloadKind;
    use rupix_lib::core::subscription::{Effect, ItemType, Subscription, SubscriptionItem};
    use rupix_lib::ui::settings::{download_info_key, row_download_command, DownloadCommand};

    let make = |version: &str, url: &str| Subscription {
        id: "official-decoders-gitee".into(),
        label: "RuPix 解码器(Gitee)".into(),
        official: true,
        mirror: Some("gitee".into()),
        updated: String::new(),
        items: vec![SubscriptionItem {
            typ: ItemType::Decoder,
            effect: Effect::InstallDecoderDll,
            id: "common".into(),
            name: "Common Raster Set".into(),
            version: version.into(),
            purpose: String::new(),
            url: url.into(),
            abi: Some(6),
            protocol: None,
            fields: Vec::new(),
        }],
    };
    let subs = [
        make("0.1.0", "https://example.invalid/common_0.1.0.zip"),
        make("0.2.0", "https://example.invalid/common_0.2.0.zip"),
    ];
    let items = from_subscriptions(&subs, &InstalledSet::default());
    let view = filter_download_items(&items, "official-decoders-gitee", "");
    assert_eq!(view.len(), 2, "同 id 多版本应各占一行");

    for (row, version) in view.iter().zip(["0.1.0", "0.2.0"]) {
        assert_eq!(
            row_download_command(row, "official-decoders-gitee"),
            Some(DownloadCommand::InstallDecoder(
                "common".into(),
                version.into(),
                format!("https://example.invalid/common_{version}.zip")
            )),
            "下载命令必须携带本行版本与该版本的端点，不得回读同 id 的其它版本"
        );
    }
    assert_ne!(
        download_info_key(&view[0]),
        download_info_key(&view[1]),
        "同 id 不同版本的信息窗不得共用单实例键"
    );
    assert_eq!(view[0].kind, DownloadKind::Decoder);
}

#[test]
fn row_download_command_covers_plugin_and_skips_host() {
    use rupix_lib::core::download::DownloadKind;
    use rupix_lib::core::subscription::{Effect, ItemType, Subscription, SubscriptionItem};
    use rupix_lib::ui::settings::{row_download_command, DownloadCommand};

    let sub = Subscription {
        id: "official-plugins-gitee".into(),
        label: "RuPix 插件(Gitee)".into(),
        official: true,
        mirror: Some("gitee".into()),
        updated: String::new(),
        items: vec![SubscriptionItem {
            typ: ItemType::Plugin,
            effect: Effect::InstallPluginZip,
            id: "analyze".into(),
            name: "图片分析".into(),
            version: "0.1.1".into(),
            purpose: String::new(),
            url: "https://example.invalid/analyze_0.1.1.zip".into(),
            abi: None,
            protocol: Some(2),
            fields: Vec::new(),
        }],
    };
    let items = from_subscriptions(&[sub], &InstalledSet::default());
    let view = filter_download_items(&items, "official-plugins-gitee", "");
    assert_eq!(view.len(), 1);
    assert_eq!(
        row_download_command(&view[0], "official-plugins-gitee"),
        Some(DownloadCommand::InstallPlugin(
            "analyze".into(),
            "0.1.1".into(),
            "https://example.invalid/analyze_0.1.1.zip".into()
        ))
    );
    let host = rupix_lib::core::download::DownloadItem {
        kind: DownloadKind::Host,
        id: "rupix".into(),
        name: "RuPix 本体更新".into(),
        version: "0.6.2".into(),
        purpose: String::new(),
        fields: Vec::new(),
        endpoints: vec![rupix_lib::core::download::DownloadEndpoint {
            label: "RuPix 更新(Gitee)".into(),
            mirror: Some("gitee".into()),
            subscription: "official-update-gitee".into(),
            url: "https://example.invalid/rupix.zip".into(),
            name: String::new(),
            purpose: String::new(),
            fields: Vec::new(),
        }],
        official: true,
        source: String::new(),
        installed: false,
    };
    assert_eq!(row_download_command(&host, "official-update-gitee"), None);
}

#[test]
fn entering_downloads_reads_cache_without_auto_refresh_but_source_switch_still_refreshes() {
    let cfg = Rc::new(RefCell::new(Config::default()));
    let dl = download_signals();
    dl.last_refreshed.set(String::new());
    dl.notice.set(String::new());

    dl.enter(&cfg.borrow());
    assert_eq!(
        dl.last_refreshed.get(),
        dl.source_id(),
        "进页应按本地缓存呈现并标记当前来源，不把首次选中当作一次联网刷新"
    );
    assert!(!dl.poll(&cfg), "进页后的首次轮询不应因来源变化而标脏/联网");
    assert!(
        dl.notice.get().is_empty(),
        "进页只读本地缓存，不得自动触发刷新：{}",
        dl.notice.get()
    );

    let before = dl.last_refreshed.get();
    dl.set_source("official-plugins-gitee");
    assert_eq!(dl.last_refreshed.get(), before);
    assert_ne!(
        dl.last_refreshed.get(),
        dl.source_id(),
        "用户显式切换来源后，下一轮轮询仍应触发该来源刷新"
    );
    dl.last_refreshed.set(dl.source_id());
}
