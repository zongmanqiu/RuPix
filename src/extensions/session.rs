//! 扩展侧到会话/视图模型契约的只读投影。
//!
//! 这里不启动插件、不订阅 UI、不写盘：只把已经解析过的 manifest 声明与已解码输出
//! 映射成 [`crate::core::session`] 中的闭合类型。真实 runtime 要接管道、进程和画布时，
//! 必须复用这些投影，不要再抄一份能力或输出类型表。

use std::collections::BTreeSet;

use crate::core::action::{ActionSpec, OutputType};
use crate::core::ext::{Capability, PresetSpec, SettingKind, SettingSpec};
use crate::core::ext_protocol::ReadyBlock;
use crate::core::session::{
    FormField, FormFieldKind, FormViewModel, ImageSnapshot, ImageViewModel, LeaseState,
    PanelCloseReason, PanelDeclaration, PanelEvent, PanelRouter, PanelSubscriptions,
    RegionViewModel, SessionPermission, SessionRegistry, SessionToken, TableViewModel,
    TextViewModel, ViewModel, ViewModelKind,
};
use crate::extensions::Extension;

/// 输出声明 → 可渲染视图模型种类。`json` / `blob` 不是宿主视图模型，明确返回 `None`。
pub fn view_model_kind_for_output(output: OutputType) -> Option<ViewModelKind> {
    match output {
        OutputType::Text => Some(ViewModelKind::Text),
        OutputType::Table => Some(ViewModelKind::Table),
        OutputType::Image => Some(ViewModelKind::Image),
        OutputType::Region => Some(ViewModelKind::Region),
        OutputType::Json | OutputType::Blob => None,
    }
}

/// 设置项类型 → 表单控件类型。宿主渲染表单时只认这份映射。
pub fn form_field_kind_for_setting(kind: SettingKind) -> FormFieldKind {
    match kind {
        SettingKind::Bool => FormFieldKind::Bool,
        SettingKind::Int => FormFieldKind::Int,
        SettingKind::Choice => FormFieldKind::Choice,
        SettingKind::Text => FormFieldKind::Text,
        SettingKind::Hotkey => FormFieldKind::Hotkey,
    }
}

/// 已声明动作的输出类型并集；未支持的 `json` / `blob` 不混进面板内容类型。
pub fn declared_view_models(specs: &[ActionSpec]) -> BTreeSet<ViewModelKind> {
    let mut out = BTreeSet::new();
    for spec in specs {
        for output in &spec.outputs {
            if let Some(kind) = view_model_kind_for_output(output.ty) {
                out.insert(kind);
            }
        }
    }
    out
}

/// manifest 设置项 + 当前设置值 → 统一表单。缺值回落到声明默认值。
pub fn form_from_settings(
    title: &str,
    specs: &[SettingSpec],
    values: &[(String, String)],
) -> ViewModel {
    let fields = specs
        .iter()
        .map(|spec| {
            let value = values
                .iter()
                .find(|(key, _)| key == &spec.key)
                .map(|(_, value)| value.clone())
                .unwrap_or_else(|| spec.default.clone());
            FormField {
                key: spec.key.clone(),
                label: spec.label.clone(),
                kind: form_field_kind_for_setting(spec.kind),
                value,
                choices: spec.display_choices(),
                range: spec.range,
            }
        })
        .collect();
    ViewModel::Form(FormViewModel {
        title: Some(title.to_string()),
        fields,
    })
}

/// `presets` 表 → 一条 `choice` 表单字段；末尾固定留「自定义」哨兵。
pub fn preset_choice_field(label: &str, presets: &[PresetSpec]) -> FormField {
    let mut choices: Vec<(String, String)> = presets
        .iter()
        .map(|preset| (preset.value.clone(), preset.value.clone()))
        .collect();
    choices.push(("custom".to_string(), "自定义".to_string()));
    let value = presets
        .first()
        .map_or_else(|| "custom".to_string(), |preset| preset.value.clone());
    FormField {
        key: "preset".to_string(),
        label: label.to_string(),
        kind: FormFieldKind::Choice,
        value,
        choices,
        range: None,
    }
}

/// 已解码输出块 → 统一视图模型。表格目前只有 `(键, 值)` 两列，不凭空造更多列。
pub fn view_model_from_ready_block(block: ReadyBlock) -> ViewModel {
    match block {
        ReadyBlock::Text { title, text } => ViewModel::Text(TextViewModel { title, text }),
        ReadyBlock::Table { title, rows } => ViewModel::Table(TableViewModel {
            title,
            columns: vec!["名称".to_string(), "值".to_string()],
            rows: rows
                .into_iter()
                .map(|(key, value)| vec![key, value])
                .collect(),
        }),
        ReadyBlock::Image {
            title,
            width,
            height,
            rgba,
        } => ViewModel::Image(ImageViewModel {
            title,
            width,
            height,
            rgba,
        }),
    }
}

/// 区域标注视图模型；宿主当前没有框选来源，因此只给契约，不冒充已能采集区域。
pub fn region_view_model(
    title: Option<String>,
    image_generation: u64,
    rect: crate::core::session::RegionRect,
    label: String,
) -> ViewModel {
    ViewModel::Region(RegionViewModel {
        title,
        image_generation,
        rect,
        label,
    })
}

/// 面板会话权限只来自 manifest 声明；`ui.panel` 才有内容与取消/进度权利。
pub fn panel_permissions(ext: &Extension) -> BTreeSet<SessionPermission> {
    let mut out = BTreeSet::new();
    if ext.manifest.has_capability(Capability::ImageRead) {
        out.insert(SessionPermission::ReadCurrentImage);
    }
    if ext.manifest.has_capability(Capability::SelectionRead) {
        out.insert(SessionPermission::ReadSelection);
    }
    if ext.manifest.has_capability(Capability::UiPanel) {
        out.insert(SessionPermission::PublishPanelContent);
        out.insert(SessionPermission::ReceiveProgress);
        out.insert(SessionPermission::RequestCancel);
    }
    out
}

/// 面板声明：订阅由能力推导，内容类型由动作输出推导；没有通用广播订阅。
pub fn panel_declaration_for(
    ext: &Extension,
    content_types: &BTreeSet<ViewModelKind>,
) -> PanelDeclaration {
    let permissions = panel_permissions(ext);
    let subscriptions = PanelSubscriptions {
        current_image: permissions.contains(&SessionPermission::ReadCurrentImage),
        selection: permissions.contains(&SessionPermission::ReadSelection),
        close: permissions.contains(&SessionPermission::PublishPanelContent),
    };
    PanelDeclaration {
        id: ext.run_key.clone(),
        version: 1,
        subscriptions,
        content_types: content_types.iter().copied().collect(),
    }
}

/// 已解码输出块 → 统一视图模型序列；无头与信息面板共用这一份映射。
///
/// **当前无调用方**（m421 G2 调用图）：上一句的"共用"是预留口径——两处都还没接线；
/// 接线时从这里走，别再各抄一份映射。
pub fn view_models_from_ready_blocks(blocks: Vec<ReadyBlock>) -> Vec<ViewModel> {
    blocks
        .into_iter()
        .map(view_model_from_ready_block)
        .collect()
}

/// settings + presets + run_ui → 一张统一表单视图模型。
///
/// **当前无调用方**（m421 G2 调用图）：预留的表单视图入口，现役渲染未经过它。
pub fn run_ui_view_model(
    title: &str,
    specs: &[SettingSpec],
    values: &[(String, String)],
    presets: &[PresetSpec],
) -> ViewModel {
    let mut form = match form_from_settings(title, specs, values) {
        ViewModel::Form(form) => form,
        _ => FormViewModel {
            title: Some(title.to_string()),
            fields: Vec::new(),
        },
    };
    if !presets.is_empty() {
        form.fields.insert(0, preset_choice_field("预设", presets));
    }
    ViewModel::Form(form)
}

/// 宿主内置参考面板：不依赖插件仓，专门给无头入口与信息面板跑真实生命周期与文本模型。
#[derive(Debug, Clone)]
pub struct BuiltinPanelProbe {
    declaration: PanelDeclaration,
    router: PanelRouter,
    registry: SessionRegistry,
    token: Option<SessionToken>,
    views: Vec<ViewModel>,
}

impl BuiltinPanelProbe {
    pub fn new() -> Self {
        let declaration = PanelDeclaration {
            id: "rupix.builtin.panel".to_string(),
            version: 1,
            subscriptions: PanelSubscriptions {
                current_image: true,
                selection: false,
                close: true,
            },
            content_types: BTreeSet::from([ViewModelKind::Text, ViewModelKind::Table]),
        };
        let mut registry = SessionRegistry::new(30_000, 4);
        let token = registry
            .issue(
                "rupix.builtin.panel",
                BTreeSet::from([
                    SessionPermission::ReadCurrentImage,
                    SessionPermission::PublishPanelContent,
                    SessionPermission::ReceiveProgress,
                    SessionPermission::RequestCancel,
                ]),
                0,
            )
            .ok();
        Self {
            router: PanelRouter::new(declaration.clone(), 16),
            declaration,
            registry,
            token,
            views: Vec::new(),
        }
    }

    /// 按宿主真实顺序投递当前图 → 文本输出 → 关闭，并随生命周期续期/撤销租约。
    pub fn run(&mut self) -> Vec<PanelEvent> {
        let _ = self.router.current_image(ImageSnapshot {
            generation: 1,
            path: "current-image".to_string(),
            width: 1,
            height: 1,
        });
        if let Some(token) = self.token {
            self.token = self.registry.renew(token, 10, 30_000).ok();
        }
        let _ = self.router.publish(ViewModel::Text(TextViewModel {
            title: Some("内置参考面板".to_string()),
            text: "内置参考面板：收到当前图与关闭通知".to_string(),
        }));
        let _ = self.router.close(PanelCloseReason::ImageClosed);
        if let Some(token) = self.token {
            let _ = self.registry.revoke(token, 40);
        }
        let events = self.router.take_events();
        self.views = views_from_events(&events);
        events
    }

    /// 宿主真实换图时只投递订阅的当前图事件，并产出一文本 + 一表格视图模型。
    pub fn on_current_image(&mut self, path: &str, generation: u64) -> Vec<PanelEvent> {
        let _ = self.router.current_image(ImageSnapshot {
            generation,
            path: path.to_string(),
            width: 1,
            height: 1,
        });
        if let Some(token) = self.token {
            self.token = self
                .registry
                .renew(token, generation.saturating_mul(10), 30_000)
                .ok();
        }
        let _ = self.router.publish(ViewModel::Text(TextViewModel {
            title: Some("内置参考面板".to_string()),
            text: format!("当前图：{path}（代次 {generation}）"),
        }));
        let _ = self.router.publish(ViewModel::Table(TableViewModel {
            title: Some("订阅状态".to_string()),
            columns: vec!["项目".to_string(), "值".to_string()],
            rows: vec![
                vec!["当前图".to_string(), path.to_string()],
                vec!["代次".to_string(), generation.to_string()],
                vec!["选区".to_string(), "宿主暂无选区来源".to_string()],
                vec!["关闭".to_string(), "已订阅".to_string()],
            ],
        }));
        let events = self.router.take_events();
        self.views = views_from_events(&events);
        events
    }

    /// 宿主关闭当前图 / 窗口时投递关闭事件并撤销租约。
    pub fn on_close(&mut self, reason: PanelCloseReason) -> Vec<PanelEvent> {
        let mut events = Vec::new();
        if self.router.close(reason) {
            events.push(PanelEvent::Lifecycle(
                crate::core::session::PanelLifecycle::Close(reason),
            ));
        }
        if let Some(token) = self.token {
            let _ = self.registry.revoke(token, 1_000);
        }
        self.views.clear();
        events
    }

    pub fn views(&self) -> &[ViewModel] {
        &self.views
    }

    pub fn router(&self) -> &PanelRouter {
        &self.router
    }

    pub fn declaration(&self) -> &PanelDeclaration {
        &self.declaration
    }

    pub fn lease_issued(&self) -> bool {
        self.token
            .is_some_and(|token| self.registry.lease(token.id).is_some())
    }

    pub fn lease_revoked(&self) -> bool {
        self.token.is_some_and(|token| {
            self.registry
                .lease(token.id)
                .is_some_and(|lease| lease.state_now(100) == LeaseState::Revoked)
        })
    }

    pub fn lease_authorizes_after_close(&self) -> bool {
        self.token.is_some_and(|token| {
            self.registry
                .authorizes(token, SessionPermission::PublishPanelContent, 50)
        })
    }
}

impl Default for BuiltinPanelProbe {
    fn default() -> Self {
        Self::new()
    }
}

pub fn builtin_panel_probe() -> BuiltinPanelProbe {
    BuiltinPanelProbe::new()
}

fn views_from_events(events: &[PanelEvent]) -> Vec<ViewModel> {
    events
        .iter()
        .filter_map(|event| match event {
            PanelEvent::Content(view) => Some(view.clone()),
            _ => None,
        })
        .collect()
}
