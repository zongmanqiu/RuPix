//! 统一 ViewModel 的宿主原生渲染器。
//!
//! 插件只交 `core::session::ViewModel` 数据，颜色 / 字号 / 间距 / 焦点 / 缩放全由宿主决定；
//! `form` 为只读展示，不让插件拿焦点或控制主窗。

use std::rc::Rc;

use windui::core::{EventCtx, Tree, Widget};
use windui::geometry::{Rect, Size};
use windui::prelude::*;
use windui::render::{Canvas, VisualState};
use windui::style::Style;
use windui::text::{NullTextEngine, TextEngine};
use windui::ui::ImageContent;

use super::chrome;
use super::tokens::{self, PanelColors};
use crate::core::session::{
    FormField, FormViewModel, ImageViewModel, RegionViewModel, TableViewModel, TextViewModel,
    ViewModel,
};

/// 信息面板里的一张声明式视图卡。
#[derive(Debug, Clone)]
pub struct ViewModelCard {
    pub key: String,
    pub title: String,
    pub view: ViewModel,
}

/// 信息面板的动态视图卡列；从 `info.panel_views` 信号重建。
pub fn cards_element(chrome: &Rc<chrome::Chrome>, colors: PanelColors) -> Element {
    let data = chrome.info.panel_views;
    let build_chrome = chrome.clone();
    Element::host_signal(data, move |card| {
        card_element(&card, build_chrome.clone(), colors)
    })
}

pub fn card_element(
    card: &ViewModelCard,
    chrome: Rc<chrome::Chrome>,
    colors: PanelColors,
) -> Element {
    let key = card.key.clone();
    let close = move |ctx: &mut EventCtx| {
        chrome.info.remove_panel_view(&key);
        ctx.mark_layout_dirty();
        ctx.mark_dirty();
    };
    let title_row = Element::row()
        .cross(Align::Center)
        .spacing(4)
        .child(
            Element::label("▾")
                .font_size(tokens::SIZE_BODY)
                .fg(colors.text),
        )
        .child(
            Element::label(card.title.clone())
                .font_size(tokens::SIZE_BODY)
                .font_weight(tokens::WEIGHT_EMPHASIS)
                .fg(colors.text)
                .max_lines(1)
                .truncate(Truncate::End),
        );
    let head = Element::row()
        .width_match()
        .height(24)
        .cross(Align::Center)
        .spacing(6)
        .child(title_row)
        .child(Element::flex_spacer())
        .child(
            Element::icon_button("✕")
                .size(22, 22)
                .font_size(tokens::SIZE_BODY)
                .fg(colors.muted)
                .tooltip("关闭面板视图")
                .on_click(close),
        );
    let body = Element::col()
        .width_match()
        .bg(colors.content)
        .corner(6.0)
        .padding(8)
        .spacing(6)
        .child(view_element(&card.view, colors));
    Element::col().width_match().child(head).child(body)
}

/// 五类视图模型的唯一原生渲染入口。
pub fn view_element(view: &ViewModel, colors: PanelColors) -> Element {
    match view {
        ViewModel::Text(text) => text_element(text, colors),
        ViewModel::Table(table) => table_element(table, colors),
        ViewModel::Form(form) => form_element(form, colors),
        ViewModel::Image(image) => image_element(image),
        ViewModel::Region(region) => region_element(region, colors),
    }
}

fn title_line(title: &Option<String>, colors: PanelColors) -> Element {
    match title {
        Some(text) => Element::label(text.clone())
            .font_size(tokens::SIZE_BODY)
            .font_weight(tokens::WEIGHT_EMPHASIS)
            .fg(colors.text)
            .max_lines(2),
        None => Element::col().width_match(),
    }
}

fn text_element(text: &TextViewModel, colors: PanelColors) -> Element {
    Element::col()
        .width_match()
        .spacing(4)
        .child(title_line(&text.title, colors))
        .child(
            Element::label(text.text.clone())
                .font_size(tokens::SIZE_BODY)
                .fg(colors.text),
        )
}

fn row_line(label: String, value: String, colors: PanelColors) -> Element {
    Element::row()
        .width_match()
        .cross(Align::Start)
        .spacing(6)
        .child(
            Element::label(label)
                .width(72)
                .font_size(tokens::SIZE_BODY)
                .fg(colors.text),
        )
        .child(
            Element::col()
                .weight(1.0)
                .font_size(tokens::SIZE_BODY)
                .child(
                    Element::label(value)
                        .font_size(tokens::SIZE_BODY)
                        .fg(colors.text),
                ),
        )
}

fn table_element(table: &TableViewModel, colors: PanelColors) -> Element {
    let mut col = Element::col().width_match().spacing(4);
    col = col.child(title_line(&table.title, colors));
    if !table.columns.is_empty() {
        let mut head = Element::row().width_match().spacing(6);
        for (i, name) in table.columns.iter().enumerate() {
            head = head.child(
                Element::label(name.clone())
                    .width(if i == 0 { 72 } else { 120 })
                    .font_size(tokens::SIZE_BODY)
                    .font_weight(tokens::WEIGHT_EMPHASIS)
                    .fg(colors.text),
            );
        }
        col = col.child(head);
    }
    for row in &table.rows {
        let mut line = Element::row().width_match().spacing(6);
        for (i, cell) in row.iter().enumerate() {
            line = line.child(
                Element::label(cell.clone())
                    .width(if i == 0 { 72 } else { 120 })
                    .font_size(tokens::SIZE_BODY)
                    .fg(colors.text),
            );
        }
        col = col.child(line);
    }
    col
}

fn form_field_value(field: &FormField) -> String {
    if field.kind == crate::core::session::FormFieldKind::Bool {
        return if field.value == "true" {
            "是".to_string()
        } else {
            "否".to_string()
        };
    }
    match field.range {
        Some((min, max)) => format!("{}（{min}..={max}）", field.value),
        None => field.value.clone(),
    }
}

fn form_element(form: &FormViewModel, colors: PanelColors) -> Element {
    let mut col = Element::col().width_match().spacing(4);
    col = col.child(title_line(&form.title, colors));
    for field in &form.fields {
        col = col.child(row_line(
            field.label.clone(),
            form_field_value(field),
            colors,
        ));
    }
    col
}

fn region_element(region: &RegionViewModel, colors: PanelColors) -> Element {
    let rect = format!(
        "{},{},{}x{}",
        region.rect.x, region.rect.y, region.rect.width, region.rect.height
    );
    Element::col()
        .width_match()
        .spacing(4)
        .child(title_line(&region.title, colors))
        .child(row_line(
            "图代次".to_string(),
            region.image_generation.to_string(),
            colors,
        ))
        .child(row_line("区域".to_string(), rect, colors))
        .child(row_line("标注".to_string(), region.label.clone(), colors))
}

fn image_element(image: &ImageViewModel) -> Element {
    Element::col()
        .width_match()
        .spacing(4)
        .child(Element::label(
            image
                .title
                .clone()
                .unwrap_or_else(|| "图片视图".to_string()),
        ))
        .child(
            Element::leaf()
                .width_match()
                .widget(ViewModelImageBlock::new(
                    image.width,
                    image.height,
                    &image.rgba,
                )),
        )
}

/// 等比缩放的视图图片块；与插件输出卡同一口径，不在 UI 线程解图。
struct ViewModelImageBlock {
    content: ImageContent,
    src_w: u32,
    src_h: u32,
}

impl ViewModelImageBlock {
    fn new(width: u32, height: u32, rgba: &[u8]) -> Self {
        let content = ImageContent::from_rgba(width, height, rgba);
        Self {
            content,
            src_w: width.max(1),
            src_h: height.max(1),
        }
    }
}

impl Widget for ViewModelImageBlock {
    fn measure(&self, avail: Size, _style: &Style, _text: &mut dyn TextEngine) -> Size {
        let w = avail.w.max(1);
        let h = ((w as f32 * self.src_h as f32 / self.src_w as f32).round() as i32).clamp(80, 480);
        Size::new(w, h)
    }

    fn paint(
        &self,
        bounds: Rect,
        _content: Rect,
        _focused: bool,
        _enabled: bool,
        canvas: &mut dyn Canvas,
        style: &Style,
    ) {
        self.content
            .paint_into(bounds, canvas, style, VisualState::Normal);
    }
}

/// 无头布局自测入口：返回 300×600 面板里该视图模型的实际可见高度。
pub fn visible_height(view: &ViewModel) -> i32 {
    let mut tree = Tree::new();
    let id = view_element(view, PanelColors::dark()).build(&mut tree);
    tree.root = Some(id);
    tree.layout_root(Size::new(300, 600), &mut NullTextEngine);
    tree.abs_bounds(id).h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ext_protocol::ReadyBlock;
    use crate::core::session::{FormFieldKind, PanelCloseReason, RegionRect, ViewModelKind};
    use crate::extensions::session::{builtin_panel_probe, view_model_from_ready_block};

    fn measure(element: Element) -> (Rect, usize) {
        let mut tree = Tree::new();
        let id = element.build(&mut tree);
        tree.root = Some(id);
        tree.layout_root(Size::new(300, 600), &mut NullTextEngine);
        (
            tree.abs_bounds(id),
            tree.get(id).map_or(0, |n| n.children.len()),
        )
    }

    #[test]
    fn all_five_view_models_render_nonzero_host_owned_layouts() {
        let colors = PanelColors::dark();
        let samples = vec![
            ViewModel::Text(TextViewModel {
                title: Some("报告".into()),
                text: "内置参考面板".into(),
            }),
            ViewModel::Table(TableViewModel {
                title: Some("订阅".into()),
                columns: vec!["项目".into(), "值".into()],
                rows: vec![vec!["当前图".into(), "a.png".into()]],
            }),
            ViewModel::Form(FormViewModel {
                title: Some("参数".into()),
                fields: vec![FormField {
                    key: "flag".into(),
                    label: "开关".into(),
                    kind: FormFieldKind::Bool,
                    value: "true".into(),
                    choices: Vec::new(),
                    range: None,
                }],
            }),
            ViewModel::Image(ImageViewModel {
                title: Some("预览".into()),
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
            }),
            ViewModel::Region(RegionViewModel {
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
            assert_eq!(
                sample.kind().as_str(),
                match sample {
                    ViewModel::Form(_) => "form",
                    ViewModel::Table(_) => "table",
                    ViewModel::Text(_) => "text",
                    ViewModel::Image(_) => "image",
                    ViewModel::Region(_) => "region",
                }
            );
            let (rect, nodes) = measure(view_element(&sample, colors));
            assert!(rect.h > 0 && rect.w > 0, "视图模型必须占可见面积");
            assert!(nodes > 1, "宿主必须真的建出原生控件节点");
        }
    }

    #[test]
    fn builtin_panel_lifecycle_renders_visible_text_and_table() {
        let mut panel = builtin_panel_probe();
        let events = panel.on_current_image("a.png", 1);
        assert_eq!(events.len(), 3, "当前图 + 文本 + 表格");
        let colors = PanelColors::dark();
        for view in panel.views() {
            let (rect, _) = measure(view_element(view, colors));
            assert!(rect.h > 0 && rect.w > 0, "内置面板内容必须可见");
        }
        let close = panel.on_close(PanelCloseReason::ImageClosed);
        assert_eq!(close.len(), 1);
        assert!(panel.views().is_empty());
    }

    #[test]
    fn output_mapping_produces_the_same_renderable_view_model_kinds() {
        let views = vec![
            view_model_from_ready_block(ReadyBlock::Text {
                title: None,
                text: "t".into(),
            }),
            view_model_from_ready_block(ReadyBlock::Table {
                title: None,
                rows: vec![("k".into(), "v".into())],
            }),
        ];
        assert_eq!(views[0].kind(), ViewModelKind::Text);
        assert_eq!(views[1].kind(), ViewModelKind::Table);
        let colors = PanelColors::dark();
        for view in views {
            let (rect, _) = measure(view_element(&view, colors));
            assert!(rect.h > 0);
        }
    }
}
