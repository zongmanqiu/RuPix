//! UI 自测通道的**纯逻辑**（m353 / E01 阶段①）：状态快照的数据结构、一行 JSON 序列化、
//! 以及注入事件的白名单解析。
//!
//! # 为什么不直接序列化 `Viewer` / `Band`
//!
//! 状态快照是**对外契约**：字段名与形状一旦发出去就不能随内部重构改名。直接把
//! `Viewer`/`Band` 塞进 JSON 会让「内部字段改名」变成「外部契约破坏」，而且 core 的
//! 这两个结构带 `Rc`/`RefCell` 与私有字段，无法在无头单测里构造。这里定义独立的
//! `UiState`，阶段②的采集器负责从 `Viewer`/`Band` 拷值进来——契约与实现分家。
//!
//! # 本模块不做什么
//!
//! 不碰管道、不碰窗口、不碰配置、不打印。`core` 禁引 `windui` / `windows`，所有单测
//! 必须能无头跑。真正的 IPC 接线在阶段②，事件合成在阶段③（见 `.plan/m353`）。

use crate::core::json::Value;

/// 看图模式。字符串是契约的一部分，不随 UI 文案变。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 单页模式：`band` 字段为 `null`。
    Single,
    /// 连续看图（带模式）：`band` 字段有值。
    Band,
}

impl Mode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Band => "band",
        }
    }
}

/// 带的滚动轴。与 `core::reading::continuous::Axis` 同名同义，但**不直接复用**——
/// 快照是外部契约，内部枚举改版不该顺手改掉 JSON 值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Vertical,
    Horizontal,
}

impl Axis {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Vertical => "vertical",
            Self::Horizontal => "horizontal",
        }
    }
}

/// 单页视图状态。对应 `Viewer` 的 fit / zoom / pan。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewState {
    /// 是否「适应窗口」。`true` = contain，`false` = 自由缩放。
    pub fit: bool,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
}

/// 连续看图的带状态。对应 `core::reading::continuous::Band` 的可观察量。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandState {
    pub axis: Axis,
    pub zoom: f32,
    pub scroll: f64,
    pub cross_off: f64,
    /// 当前项下标（视口内首入项）。
    pub cur: usize,
    /// 带内项总数。
    pub count: usize,
}

/// 一帧状态快照。阶段②由活动看图窗采集，阶段③注入事件后再采一帧做断言。
#[derive(Debug, Clone, PartialEq)]
pub struct UiState {
    pub mode: Mode,
    /// 当前图绝对路径；无图时为空串。
    pub path: String,
    /// 帧 / 页号（页帧合流共用同一号）。
    pub frame: u32,
    pub view: ViewState,
    /// `mode=single` 时为 `None`（JSON 里是 `null`）。
    pub band: Option<BandState>,
}

/// JSON 字符串转义。与 `headless::quote` 同款语义；这里自带一份是因为 core 不能
/// 反向依赖根模块，而 `ext_protocol::quote` 是私有的。非 ASCII 原样保留。
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 有限浮点：`NaN` / `Infinity` 不是合法 JSON，统一压成 0。
/// 快照只做观察，不拿这些数做算术；静默归零比发出非法 JSON 让对端解析失败好。
fn num(v: f32) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "0".to_string()
    }
}

fn num64(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "0".to_string()
    }
}

impl UiState {
    /// 序列化成一行的**字段片段**（逗号开头），交给调用方拼进
    /// `headless::format_response` 的统一包络：`ok/cmd/code` 仍由包络给。
    ///
    /// 单独产出片段而不是整行，是为了让状态形状与包络解耦：阶段②走 IPC 时用
    /// 同一套包络，单测可以只盯形状。
    pub fn fields_json(&self) -> String {
        let band = match self.band {
            None => "null".to_string(),
            Some(b) => format!(
                "{{\"axis\":{},\"zoom\":{},\"scroll\":{},\"cross_off\":{},\"cur\":{},\"count\":{}}}",
                quote(b.axis.as_str()),
                num(b.zoom),
                num64(b.scroll),
                num64(b.cross_off),
                b.cur,
                b.count,
            ),
        };
        format!(
            ",\"mode\":{},\"path\":{},\"frame\":{},\"view\":{{\"fit\":{},\"zoom\":{},\"pan_x\":{},\"pan_y\":{}}},\"band\":{band}",
            quote(self.mode.as_str()),
            quote(&self.path),
            self.frame,
            self.view.fit,
            num(self.view.zoom),
            num(self.view.pan_x),
            num(self.view.pan_y),
        )
    }

    /// 从 JSON 值读回快照（单测与对端自检共用）。严格契约：缺字段 / 类型不符即 `None`。
    pub fn from_value(v: &Value) -> Option<Self> {
        let mode = match v.get("mode")?.as_str()? {
            "single" => Mode::Single,
            "band" => Mode::Band,
            _ => return None,
        };
        let path = v.get("path")?.as_str()?.to_string();
        let frame = json_u64(v.get("frame")?)? as u32;
        let view = v.get("view")?;
        let view = ViewState {
            fit: match view.get("fit")? {
                Value::Bool(b) => *b,
                _ => return None,
            },
            zoom: json_f64(view.get("zoom")?)? as f32,
            pan_x: json_f64(view.get("pan_x")?)? as f32,
            pan_y: json_f64(view.get("pan_y")?)? as f32,
        };
        let band = match v.get("band")? {
            Value::Null => None,
            b => {
                let axis = match b.get("axis")?.as_str()? {
                    "vertical" => Axis::Vertical,
                    "horizontal" => Axis::Horizontal,
                    _ => return None,
                };
                Some(BandState {
                    axis,
                    zoom: json_f64(b.get("zoom")?)? as f32,
                    scroll: json_f64(b.get("scroll")?)?,
                    cross_off: json_f64(b.get("cross_off")?)?,
                    cur: json_u64(b.get("cur")?)? as usize,
                    count: json_u64(b.get("count")?)? as usize,
                })
            }
        };
        Some(Self {
            mode,
            path,
            frame,
            view,
            band,
        })
    }
}

fn json_u64(v: &Value) -> Option<u64> {
    match v {
        Value::Num(n) if *n >= 0.0 && n.fract() == 0.0 => Some(*n as u64),
        _ => None,
    }
}

fn json_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Num(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

/// 注入事件白名单（阶段③用；本模块只解析与校验，不合成）。
#[derive(Debug, Clone, PartialEq)]
pub enum UiEvent {
    Wheel { dx: i32, dy: i32 },
    PointerDown { x: f64, y: f64, button: Button },
    PointerUp { x: f64, y: f64, button: Button },
    PointerMove { x: f64, y: f64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
}

impl Button {
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "left" => Some(Self::Left),
            "middle" => Some(Self::Middle),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

/// 解析一个事件对象。`kind` 必须是白名单里的值，未知键名一律拒绝——
/// 任意键码 / 文本 / 路径注入不能靠「多塞一个字段」混过去。
pub fn parse_event(v: &Value) -> Option<UiEvent> {
    // 每个白名单事件有**精确键集合**：多塞一个字段就拒。否则「kind=wheel」可以
    // 夹带 `key`/`path` 之类的字段混过白名单——即便当前不消费它们，也不许进来。
    let keys: Vec<&str> = match v {
        Value::Obj(kv) => kv.iter().map(|(k, _)| k.as_str()).collect(),
        _ => return None,
    };
    let exact = |want: &[&str]| -> bool {
        want.iter().all(|k| keys.contains(k)) && keys.len() == want.len()
    };
    let kind = v.get("kind")?.as_str()?;
    match kind {
        "wheel" if exact(&["kind", "dx", "dy"]) => Some(UiEvent::Wheel {
            dx: json_i32(v.get("dx")?)?,
            dy: json_i32(v.get("dy")?)?,
        }),
        "pointer_down" | "pointer_up" if exact(&["kind", "x", "y", "button"]) => {
            let x = json_f64(v.get("x")?)?;
            let y = json_f64(v.get("y")?)?;
            let button = Button::from_str(v.get("button")?.as_str()?)?;
            if kind == "pointer_down" {
                Some(UiEvent::PointerDown { x, y, button })
            } else {
                Some(UiEvent::PointerUp { x, y, button })
            }
        }
        "pointer_move" if exact(&["kind", "x", "y"]) => Some(UiEvent::PointerMove {
            x: json_f64(v.get("x")?)?,
            y: json_f64(v.get("y")?)?,
        }),
        // 明确拒绝：key / text / path / window / settings 一律没有分支；
        // 带多余字段的合法 kind 也落到这一支（守卫不满足）。
        _ => None,
    }
}

/// 解析 UI 自测动作**序列**（m393 / C10）：动作序列必须是对象，`actions` 是
/// 对象数组，**每个元素都必须单独过 `parse_event` 的白名单精确键校验**——序列本身
/// 只是分发容器，不额外放宽元素字段；序列顺序原样保留，驱动侧按序投递。
///
/// 返回 `(动作序列, 任何一个元素非法时的原因)`；合法则第二个为 `None`。
pub fn parse_actions(v: &Value) -> Option<(Vec<UiEvent>, Option<String>)> {
    let actions = v.get("actions")?;
    let actions = match actions {
        Value::Arr(items) => items,
        _ => return None,
    };
    let mut out = Vec::with_capacity(actions.len());
    let mut bad: Option<String> = None;
    for item in actions {
        match parse_event(item) {
            Some(ev) => out.push(ev),
            None => {
                bad = Some(format!("actions[{}] 不在白名单或字段非法", out.len()));
                break;
            }
        }
    }
    if bad.is_some() {
        return None;
    }
    Some((out, None))
}

fn json_i32(v: &Value) -> Option<i32> {
    match v {
        Value::Num(n) if n.fract() == 0.0 && *n >= i32::MIN as f64 && *n <= i32::MAX as f64 => {
            Some(*n as i32)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_fields(fields: &str) -> Value {
        let mut src = String::from("{");
        src.push_str(fields.strip_prefix(',').unwrap_or(fields));
        src.push('}');
        crate::core::json::parse(&src).expect("快照必须能被自家 JSON 解析")
    }

    fn single() -> UiState {
        UiState {
            mode: Mode::Single,
            path: "D:\\a b\\图.png".to_string(),
            frame: 3,
            view: ViewState {
                fit: true,
                zoom: 1.0,
                pan_x: 0.0,
                pan_y: 0.0,
            },
            band: None,
        }
    }

    fn band() -> UiState {
        UiState {
            mode: Mode::Band,
            path: "D:\\c.png".to_string(),
            frame: 0,
            view: ViewState {
                fit: false,
                zoom: 2.5,
                pan_x: 10.0,
                pan_y: -4.0,
            },
            band: Some(BandState {
                axis: Axis::Horizontal,
                zoom: 1.25,
                scroll: 320.5,
                cross_off: -18.0,
                cur: 7,
                count: 42,
            }),
        }
    }

    #[test]
    fn single_snapshot_roundtrips() {
        let s = single();
        let v = parse_fields(&s.fields_json());
        assert_eq!(UiState::from_value(&v), Some(s));
    }

    #[test]
    fn band_snapshot_roundtrips() {
        let s = band();
        let v = parse_fields(&s.fields_json());
        assert_eq!(UiState::from_value(&v), Some(s));
    }

    #[test]
    fn single_mode_band_is_null() {
        let v = parse_fields(&single().fields_json());
        assert_eq!(v.get("band"), Some(&Value::Null));
    }

    #[test]
    fn path_with_quotes_and_newline_stays_one_line() {
        let mut s = single();
        s.path = "D:\\a\"b\n图.png".to_string();
        let fields = s.fields_json();
        assert!(
            !fields.contains('\n'),
            "换行必须转义，不许破坏一行 JSON 契约"
        );
        let v = parse_fields(&fields);
        assert_eq!(UiState::from_value(&v), Some(s));
    }

    #[test]
    fn non_finite_numbers_become_zero() {
        let mut s = band();
        s.view.zoom = f32::NAN;
        s.band.as_mut().unwrap().scroll = f64::INFINITY;
        let v = parse_fields(&s.fields_json());
        assert_eq!(
            json_f64(v.get("view").unwrap().get("zoom").unwrap()),
            Some(0.0)
        );
        assert_eq!(
            json_f64(v.get("band").unwrap().get("scroll").unwrap()),
            Some(0.0)
        );
    }

    #[test]
    fn malformed_snapshot_rejected() {
        let v = crate::core::json::parse(r#"{"mode":"band","path":"x"}"#).unwrap();
        assert_eq!(UiState::from_value(&v), None);
    }

    #[test]
    fn wheel_event_whitelist() {
        let v = crate::core::json::parse(r#"{"kind":"wheel","dx":0,"dy":120}"#).unwrap();
        assert_eq!(parse_event(&v), Some(UiEvent::Wheel { dx: 0, dy: 120 }));
    }

    #[test]
    fn pointer_events_whitelist() {
        let v = crate::core::json::parse(
            r#"{"kind":"pointer_down","x":10.5,"y":20.0,"button":"middle"}"#,
        )
        .unwrap();
        assert_eq!(
            parse_event(&v),
            Some(UiEvent::PointerDown {
                x: 10.5,
                y: 20.0,
                button: Button::Middle
            })
        );
        let v = crate::core::json::parse(r#"{"kind":"pointer_move","x":1,"y":2}"#).unwrap();
        assert_eq!(
            parse_event(&v),
            Some(UiEvent::PointerMove { x: 1.0, y: 2.0 })
        );
    }

    #[test]
    fn forbidden_events_rejected() {
        for src in [
            r#"{"kind":"key","code":65}"#,
            r#"{"kind":"text","value":"abc"}"#,
            r#"{"kind":"path","value":"D:\\secret"}"#,
            r#"{"kind":"window","op":"close"}"#,
            r#"{"kind":"wheel","dx":0,"dy":1,"extra":"ignored"}"#,
            r#"{"kind":"pointer_down","x":1,"y":2,"button":"ctrl"}"#,
        ] {
            let v = crate::core::json::parse(src).unwrap();
            assert_eq!(parse_event(&v), None, "禁例必须拒绝：{src}");
        }
    }

    #[test]
    fn malformed_event_rejected() {
        let v = crate::core::json::parse(r#"{"kind":"wheel","dx":1.5,"dy":2}"#).unwrap();
        assert_eq!(parse_event(&v), None, "非整数滚轮增量应拒绝");
        let v = crate::core::json::parse(r#"{"kind":"wheel","dx":"1","dy":2}"#).unwrap();
        assert_eq!(parse_event(&v), None);
    }

    /// m393 / C10：动作序列是分发容器，不放宽元素白名单——每个元素仍必须过
    /// `parse_event` 精确键校验，多余字段 / 非法键一律拒。
    #[test]
    fn parse_actions_rejects_bad_elements_and_extra_fields() {
        let ok = crate::core::json::parse(
            r#"{"actions":[{"kind":"wheel","dx":0,"dy":10},{"kind":"pointer_down","x":1,"y":2,"button":"left"}]}"#,
        )
        .unwrap();
        let parsed = parse_actions(&ok).expect("合法序列应解析成功");
        let (evs, bad) = parsed;
        assert_eq!(bad, None, "合法序列不该有错误");
        assert_eq!(evs.len(), 2);
        assert!(matches!(evs[0], UiEvent::Wheel { dx: 0, dy: 10 }));
        assert!(matches!(
            evs[1],
            UiEvent::PointerDown {
                x: 1.0,
                y: 2.0,
                button: Button::Left
            }
        ));

        // 元素多塞一个字段：序列容器不帮它放宽。
        let extra = crate::core::json::parse(
            r#"{"actions":[{"kind":"wheel","dx":0,"dy":10,"extra":"x"}]}"#,
        )
        .unwrap();
        assert_eq!(parse_actions(&extra), None, "元素多余字段必须拒");
        // 元素非法键：拒。
        let badkey =
            crate::core::json::parse(r#"{"actions":[{"kind":"text","value":"x"}]}"#).unwrap();
        assert_eq!(parse_actions(&badkey), None, "text 不在白名单必须拒");
        // 形状不对：非对象 / 缺 actions / actions 不是数组。
        let shape = crate::core::json::parse(r#"{"foo":1}"#).unwrap();
        assert_eq!(parse_actions(&shape), None);
        let noactions = crate::core::json::parse(r#"{"actions":[]}"#).unwrap();
        assert_eq!(
            parse_actions(&noactions),
            Some((Vec::new(), None)),
            "空序列应合法"
        );
        let notarray = crate::core::json::parse(r#"{"actions":{}}"#).unwrap();
        assert_eq!(parse_actions(&notarray), None);
    }
}
