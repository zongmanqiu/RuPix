//! UI 自测通道的**本地命名管道服务端**（m353 / E01 阶段②）。
//!
//! # 与插件管道的关系
//!
//! 复用 `super::pipe` 的帧协议与 `super::pipe_dacl` 的「当前用户 + SYSTEM」DACL，
//! 但**是完全独立的一条管道**：插件那条是 `rupix-ext-<pid>-<id>-<seq>`（一次一连接、
//! 带 PID 校验），这条是固定名 `rupix-ui-probe`（只在 `ui_probe=1` 时建）。
//!
//! # 线程模型
//!
//! `PipeServer::accept` 是同步阻塞调用，不能放在 UI 线程。这里开一个后台线程：
//! accept → 读一帧请求 → 经 `UiProbe::try_recv` 交给主线程 → 等主线程经
//! `ProbeRequest::reply` 回一帧 → 写回客户端 → 关闭 → 再 accept 下一个。
//! 主线程只在 16 ms 的 POLL tick 里 `try_recv`，不阻塞。
//!
//! 串行服务一次一个客户端：这是自测通道，不是并发服务；串行让「注入 → 读回状态」
//! 的因果链不会被另一个客户端插队。
//!
//! # 停止
//!
//! `UiProbe` 的 `Drop` 置停止旗，再用一次**自连**顶开可能挂着的 accept（E05 / M25 同一条
//! 判据：对线程句柄下 `CancelSynchronousIo` 只认"那次同步 I/O 已经在跑"，取消早一拍落地
//! 就是 no-op）。★ 这里**不 join**：§七 的红线——`Drop` 里等线程，等到的往往是"窗口没了、
//! 任务管理器里还有一枚点不动的进程"。线程只持自己 move 进去的通道与停止旗，放手是安全的。
//! 等主线程回帧那一拍也改成有界轮询停止旗，于是没有任何一条路能把这条线程钉死。
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use super::pipe::{wake_accept, Connection, PipeServer};

/// 固定管道名。单实例闸门保证宿主只有一个，所以固定名不会撞。
/// 用 `\\.\pipe\` 前缀（Rust 字面量里反斜杠要写两遍），并沿用 `pipe::NAME_PREFIX`
/// 的 `rupix-ext-` 约定——那条校验是共用的人口，自测通道也走它，不为一条管道
/// 拆第二套名字规则。
const PIPE_NAME: &str = r"\\.\pipe\rupix-ext-ui-probe";

/// 请求：一帧客户端字节 + 回写通道。主线程采集状态后把响应帧从这里送回。
pub struct ProbeRequest {
    pub body: Vec<u8>,
    reply: Sender<Vec<u8>>,
}

/// 服务端句柄。主线程持有它，在 POLL 里取请求、回响应；Drop 时停线程（**不等**线程）。
pub struct UiProbe {
    rx: Receiver<ProbeRequest>,
    stop: Arc<AtomicBool>,
}

/// 等主线程回帧时看停止旗的节奏：够短（退出时最多空等这一拍），又不至于让线程
/// 在交互期间反复醒来。
const REPLY_POLL: Duration = Duration::from_millis(200);

impl UiProbe {
    /// 起服务端线程。`ui_probe=0` 时调用方根本不会调这个函数——管道不建。
    pub fn start() -> Result<Self, String> {
        let (tx, rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_w = Arc::clone(&stop);
        // tx 全部交给后台线程——主线程只收请求、不发送，留一份反而是 dead_code。
        let worker = std::thread::Builder::new()
            .name("ui-probe".into())
            .spawn(move || serve_loop(tx, stop_w))
            .map_err(|e| format!("ui-probe 线程启动失败: {e}"))?;
        // ★ `JoinHandle` 刻意不留：留了就迟早有人 join 它（§七）。就地 drop = 分离，
        //   线程只持 move 进去的通道、停止旗与它自己建的管道句柄，随进程结束收尾。
        drop(worker);
        Ok(Self { rx, stop })
    }

    /// 主线程 POLL 里取一条请求（不阻塞）。
    pub fn try_recv(&self) -> Option<ProbeRequest> {
        self.rx.try_recv().ok()
    }

    /// 回写响应。客户端那条连接还在等这一帧；发送失败只说明对端已断开，
    /// 后台线程会在下一次 write 时拿到错误并收尾。
    ///
    /// **当前无调用方**（m421 G2 调用图）：现役回帧走 [`ProbeRequest::reply`]（消费
    /// `self`、一次请求只回一次）；本包装保留给不转移所有权的调用方。
    pub fn respond(req: ProbeRequest, body: Vec<u8>) {
        let _ = req.reply.send(body);
    }
}

impl Drop for UiProbe {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // 叫醒可能挂在 `ConnectNamedPipe` 上的 worker：自连不看它处在哪个阶段（E05 同一条
        // 判据）。它返回后在循环顶部看到停止旗就走，不需要谁等它——**这里没有 join**，
        // 等一次永远叫不醒的阻塞，就是把 UI 线程钉死在退出路径上（K74 的形状）。
        let _ = wake_accept(PIPE_NAME);
    }
}

impl ProbeRequest {
    /// 回一帧给客户端（消费掉 reply 通道，一次请求只回一次）。
    pub fn reply(self, body: Vec<u8>) {
        let _ = self.reply.send(body);
    }
}

fn serve_loop(tx: Sender<ProbeRequest>, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::SeqCst) {
        let server = match PipeServer::create(PIPE_NAME) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("[ui-probe] 建管道失败: {e}");
                return;
            }
        };
        let mut conn: Connection = match server.accept() {
            Ok(c) => c,
            Err(e) => {
                if stop.load(Ordering::SeqCst) {
                    return;
                }
                log::warn!("[ui-probe] accept 失败: {e}");
                continue;
            }
        };
        // 只服务这一帧请求-响应；回复后关闭连接，下一轮再 accept。
        match conn.read_frame() {
            Ok(body) => {
                let (rtx, rrx) = channel();
                if tx.send(ProbeRequest { body, reply: rtx }).is_err() {
                    return; // 主线程已退出
                }
                match recv_reply(&rrx, &stop) {
                    Some(resp) => {
                        if let Err(e) = conn.write_frame(&resp) {
                            log::warn!("[ui-probe] 写响应失败: {e}");
                        }
                    }
                    None => return, // 主线程丢弃了这次请求，或已停止
                }
            }
            Err(e) => log::warn!("[ui-probe] 读请求失败: {e}"),
        }
    }
}

/// 等主线程回帧，但每 [`REPLY_POLL`] 回来看一眼停止旗。
///
/// 为什么不能是 `rrx.recv()`：`Drop` 已经不等这条线程了，可一旦主线程在取出请求之后
/// 结束（应用退出、或 `handle_ui_probe` 之前提前返回），这个 worker 就永远睡在 `recv`
/// 里——一个永不退出的线程在退出路径上，与 §七 拦的是同一类东西。
/// 返回 `None` = 对端已断或已请求停止，调用方收尾退出。
fn recv_reply(rx: &Receiver<Vec<u8>>, stop: &AtomicBool) -> Option<Vec<u8>> {
    loop {
        match rx.recv_timeout(REPLY_POLL) {
            Ok(body) => return Some(body),
            Err(RecvTimeoutError::Disconnected) => return None,
            Err(RecvTimeoutError::Timeout) => {
                if stop.load(Ordering::SeqCst) {
                    return None;
                }
            }
        }
    }
}

/// 把一个白名单事件投给活动窗的 HWND（E01 阶段③）。
///
/// 走原生 `PostMessageW`，让 windui 自己的 WndProc 把消息解析成 PointerEvent——
/// 不另造一套事件语义，注入与真实用户输入走**同一条**分派链。
///
/// 坐标口径：`x/y` 是**客户区**逻辑像素（与 `ui-state` 的 view 坐标一致）。
/// 指针消息 lParam 直接填客户区坐标；滚轮消息 windui 内部会 `ScreenToClient`，
/// 所以这里先用 `ClientToScreen` 把客户区坐标翻成屏幕坐标再填。
///
/// 只接受 [`crate::core::ui_probe::UiEvent`] 白名单——没有键码 / 文本 / 窗口控制。
pub fn post_event(hwnd: isize, event: &crate::core::ui_probe::UiEvent) -> Result<(), String> {
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };
    if hwnd == 0 {
        return Err("活动窗句柄为 0".to_string());
    }
    let h = HWND(hwnd as *mut std::ffi::c_void);
    let (msg, wparam, lparam) = match event {
        crate::core::ui_probe::UiEvent::Wheel { dx, dy } => {
            // windui 只消费竖向滚轮的 dy（横向另有 WM_MOUSEHWHEEL，白名单暂不开放）。
            // 约定 dy>0 = 向下滚一格；WM_MOUSEWHEEL 正 delta = 向上，故取反。
            let delta = (-(*dy)).clamp(i16::MIN as i32, i16::MAX as i32) as u16;
            let wp = ((delta as usize) << 16) | ((*dx as isize) as usize & 0xffff);
            let pt = POINT { x: 0, y: 0 };
            let mut screen = pt;
            if !unsafe { ClientToScreen(h, &mut screen) }.as_bool() {
                return Err("ClientToScreen 失败".to_string());
            }
            (
                WM_MOUSEWHEEL,
                WPARAM(wp),
                LPARAM(((screen.y as isize) << 16) | (screen.x as isize & 0xffff)),
            )
        }
        crate::core::ui_probe::UiEvent::PointerDown { x, y, button }
        | crate::core::ui_probe::UiEvent::PointerUp { x, y, button } => {
            let down = matches!(event, crate::core::ui_probe::UiEvent::PointerDown { .. });
            let msg = match (button, down) {
                (crate::core::ui_probe::Button::Left, true) => WM_LBUTTONDOWN,
                (crate::core::ui_probe::Button::Left, false) => WM_LBUTTONUP,
                (crate::core::ui_probe::Button::Middle, true) => WM_MBUTTONDOWN,
                (crate::core::ui_probe::Button::Middle, false) => WM_MBUTTONUP,
                (crate::core::ui_probe::Button::Right, true) => WM_RBUTTONDOWN,
                (crate::core::ui_probe::Button::Right, false) => WM_RBUTTONUP,
            };
            let cx = coord16(*x);
            let cy = coord16(*y);
            (
                msg,
                WPARAM(0),
                LPARAM(((cy as isize) << 16) | (cx as isize & 0xffff)),
            )
        }
        crate::core::ui_probe::UiEvent::PointerMove { x, y } => {
            let cx = coord16(*x);
            let cy = coord16(*y);
            (
                WM_MOUSEMOVE,
                WPARAM(0),
                LPARAM(((cy as isize) << 16) | (cx as isize & 0xffff)),
            )
        }
    };
    // PostMessageW 对已销毁句柄只返回错误、不解引用（window_wake 已验证同款用法）。
    unsafe { PostMessageW(Some(h), msg, wparam, lparam) }
        .map_err(|e| format!("PostMessageW 失败: {e}"))
}

/// 客户区坐标压进 lParam 的 16 位低/高字：越界钳到 i16 范围，不用 wrap 免得跑到窗口外。
fn coord16(v: f64) -> i16 {
    if !v.is_finite() {
        return 0;
    }
    let n = v.round() as i64;
    n.clamp(i16::MIN as i64, i16::MAX as i64) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coord16_clamps_and_rejects_non_finite() {
        assert_eq!(coord16(10.6), 11);
        assert_eq!(coord16(-10.6), -11);
        assert_eq!(coord16(99999.0), i16::MAX);
        assert_eq!(coord16(-99999.0), i16::MIN);
        assert_eq!(coord16(f64::NAN), 0);
        assert_eq!(coord16(f64::INFINITY), 0);
    }

    #[test]
    fn pipe_name_is_stable_contract() {
        assert_eq!(PIPE_NAME, r"\\.\pipe\rupix-ext-ui-probe");
        assert!(PIPE_NAME.starts_with(super::super::pipe::NAME_PREFIX));
    }

    #[test]
    fn request_carries_body_and_one_shot_reply() {
        let (req_tx, req_rx) = channel::<ProbeRequest>();
        let (reply_tx, reply_rx) = channel::<Vec<u8>>();
        req_tx
            .send(ProbeRequest {
                body: b"ping".to_vec(),
                reply: reply_tx,
            })
            .expect("请求通道未关闭");
        let req = req_rx.recv().unwrap();
        assert_eq!(req.body, b"ping");
        req.reply(b"pong".to_vec());
        assert_eq!(reply_rx.recv().unwrap(), b"pong");
    }

    /// 等回帧那一拍的三种结局都必须返回：回帧到了、请求停止了、对端断了。
    /// 没有第四种——无限等（那正是 E30 要拆掉的形状）。
    #[test]
    fn recv_reply_returns_on_payload_stop_or_disconnect() {
        // ① 正常回帧
        let stop = AtomicBool::new(false);
        let (tx, rx) = channel::<Vec<u8>>();
        tx.send(b"pong".to_vec()).expect("send");
        assert_eq!(recv_reply(&rx, &stop).unwrap(), b"pong".to_vec());

        // ② 没人回帧，但停止旗立起来 ⇒ 最多空等一个 `REPLY_POLL` 就散
        let stop = AtomicBool::new(true);
        let (tx, rx) = channel::<Vec<u8>>();
        let began = std::time::Instant::now();
        assert!(recv_reply(&rx, &stop).is_none(), "已停止时不许继续等回帧");
        assert!(
            began.elapsed() < REPLY_POLL * 3,
            "等待应当只欠一个轮询节奏，实测 {:?}",
            began.elapsed()
        );
        drop(tx);

        // ③ 对端丢弃请求（Sender 已没了）⇒ 立刻散
        let stop = AtomicBool::new(false);
        let (tx, rx) = channel::<Vec<u8>>();
        drop(tx);
        assert!(recv_reply(&rx, &stop).is_none(), "断开的回帧通道不该等");
    }

    /// §七 的钉子：停止这条路上**没有任何一处等线程**。早先的形状是
    /// `cancel_synchronous_io` + `join`——取消早一拍落地就是 no-op，随后那句 join
    /// 就把主线程钉在退出路径上（窗口没了、进程还在）。
    #[test]
    fn stopping_never_waits_on_the_worker() {
        let src = include_str!("ui_probe.rs");
        let prod = &src[..src.find("\n#[cfg(test)]").unwrap_or(src.len())];
        let s = prod.find("impl Drop for UiProbe").expect("Drop 实现不在了");
        let e = prod.find("fn serve_loop(").expect("找不到 Drop 的终点锚");
        let body = &prod[s..e];
        assert!(
            !body.contains(".join(") && !body.contains("JoinHandle"),
            "Drop 里不许出现任何形式的等线程"
        );
        assert!(
            body.contains("wake_accept(PIPE_NAME)"),
            "Drop 必须自连顶开可能挂着的 accept（线程取消早一拍是 no-op）"
        );
        // 整条生产路径（含 worker 自己）都不该留无限等的 recv。★ 只量**代码行**：
        // `recv_reply` 的文档正拿 `rrx.recv()` 当反例讲，把注释算进来就是自我打脸。
        let code: String = prod
            .lines()
            .filter(|l| !l.trim().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            !code.contains(".recv()"),
            "worker 里残留无界 recv，退出路径上就还有能把线程钉死的地方"
        );
    }
}
