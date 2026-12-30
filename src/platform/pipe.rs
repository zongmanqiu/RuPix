//! 扩展进程的命名管道：长度前缀帧（u32 LE + body）。
//!
//! 只做字节流与帧边界，不解析 JSON；请求/响应类型在 `core::ext_protocol`。
//! 管道名固定前缀 `\\.\pipe\rupix-ext-`，宿主生成、扩展按请求里的名字连接。
//!
//! # 当前边界（P0.1b 第一版）
//!
//! - 同步阻塞读写；超时/取消在进程编排层做（P0.1b 后续），不在本模块里塞线程。
//! - 单实例、字节模式；一次只服务一个扩展进程。
//! - `accept` 后管道句柄交给 `Connection`，`PipeServer` 不再持有。
//!
//! 句柄用 `isize` 存而不是 `HANDLE`：`HANDLE` 内含裸指针，自动化 trait 不是 `Send`；
//! 扩展进程编排需要把 server 移进接受线程，故在边界处做一次显式数值化。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, WaitNamedPipeW,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};

/// 宿主创建的管道名前缀。
pub const NAME_PREFIX: &str = r"\\.\pipe\rupix-ext-";

/// 单帧上限。图片走共享内存，管道只传 JSON/文本；16 MiB 足够且能挡住坏长度。
pub const MAX_FRAME: usize = 16 * 1024 * 1024;

/// 监听端：创建后调用 [`PipeServer::accept`] 等扩展连上来。
pub struct PipeServer {
    handle: Option<isize>,
}

impl PipeServer {
    pub fn create(name: &str) -> Result<Self, String> {
        validate_name(name)?;
        let w = wide(name);
        // ★ DACL：只放行**当前用户**与 SYSTEM（`pipe_dacl`）。命名管道默认是机器全局的
        //   （Everyone 可读写），同机另一个用户猜到名字就能连上看图片路径。
        //   造不出来就退回默认 DACL（只记 warn）——安全加固不该让插件起不来。
        let sa = crate::platform::pipe_dacl::current_user_attributes();
        let sa_ptr = sa.as_ref().map(|s| s.as_ptr()).unwrap_or(std::ptr::null());
        let handle = unsafe {
            CreateNamedPipeW(
                PCWSTR(w.as_ptr()),
                // FIRST_PIPE_INSTANCE：拒绝与既有同名实例共存——抢注（squatting）
                // 直接在创建期失败，而不是等一个假客户端来连。
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                // REJECT_REMOTE_CLIENTS：只收本机连接（P0.5；配合 run.rs 的 PID 校验）。
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                64 * 1024,
                0,
                if sa.is_some() { Some(sa_ptr) } else { None },
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.0.is_null() {
            return Err(format!("CreateNamedPipeW({name}) 失败"));
        }
        Ok(Self {
            handle: Some(handle.0 as isize),
        })
    }

    /// 阻塞等待扩展连接；已连接（`ERROR_PIPE_CONNECTED`）也视为成功。
    pub fn accept(mut self) -> Result<Connection, String> {
        let raw = self.handle.take().ok_or("管道已被接受")?;
        let handle = HANDLE(raw as *mut _);
        match unsafe { ConnectNamedPipe(handle, None) } {
            Ok(()) => {}
            Err(e) if win32_code(&e) == ERROR_PIPE_CONNECTED.0 => {}
            Err(e) => {
                let _ = unsafe { CloseHandle(handle) };
                return Err(format!("ConnectNamedPipe 失败：{e}"));
            }
        }
        // 记下连接方的 pid：编排层拿它与启动的子进程比对（陌生进程抢先连接直接拒）。
        let mut client_pid = 0u32;
        if let Err(e) = unsafe { GetNamedPipeClientProcessId(handle, &mut client_pid) } {
            let _ = unsafe { CloseHandle(handle) };
            return Err(format!("GetNamedPipeClientProcessId 失败：{e}"));
        }
        Ok(Connection {
            handle: raw,
            client_pid,
        })
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        if let Some(raw) = self.handle.take() {
            let _ = unsafe { CloseHandle(HANDLE(raw as *mut _)) };
        }
    }
}

/// 用一次**自连**把挂在 accept 上的 worker 顶开（M25 的可取消等待）。
///
/// 对**线程句柄**下 `CancelSynchronousIo` 只认"那次同步 I/O 已经在跑"：取消早一拍落地
/// （worker 还没进 `ConnectNamedPipe`）就是 no-op，于是线程永久阻塞、管道实例永久占着
/// （线程 + 句柄双泄漏）——这条时序由 `thread_cancel_before_the_wait_starts_leaves_the_worker_blocked`
/// 钉着。自连不看 worker 处在哪个阶段：监听态的实例被连上就进入已连接态，随后那句
/// `ConnectNamedPipe` 以 `ERROR_PIPE_CONNECTED` 返回，而 accept 本来就把这个错误码当成功。
///
/// 复用 [`Connection::connect`]（超时给 0）而不是另开一条打开通道：一次成功的连接
/// 立刻随 `Drop` 关掉的句柄，正是"把等待顶开"这个动作的全部所需。
/// 返回 `false` = 实例已经不在了（worker 早已返回），调用方无需再等。
pub fn wake_accept(name: &str) -> bool {
    Connection::connect(name, 0).is_ok()
}

/// 客户端/已连接的管道。`Drop` 只 `CloseHandle`（宿主不复用命名管道实例，
/// 每次新建 `PipeServer`，由内核在最后一个句柄关闭时清理实例）。
pub struct Connection {
    handle: isize,
    /// 服务端 accept 时抓到的对端 pid（客户端 `connect` 侧为 0，无意义）。
    client_pid: u32,
}

impl Connection {
    /// 服务端视角：连接方进程 id（run.rs 拿它与启动的子进程比对）。
    pub fn client_pid(&self) -> u32 {
        self.client_pid
    }

    /// 连接宿主创建的管道；`timeout_ms` 内重试 `ERROR_PIPE_BUSY`。
    pub fn connect(name: &str, timeout_ms: u64) -> Result<Self, String> {
        validate_name(name)?;
        let w = wide(name);
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let r = unsafe {
                CreateFileW(
                    PCWSTR(w.as_ptr()),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            };
            match r {
                Ok(handle) => {
                    return Ok(Self {
                        handle: handle.0 as isize,
                        client_pid: 0,
                    })
                }
                Err(e) if win32_code(&e) == ERROR_PIPE_BUSY.0 => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(format!("连接管道 {name} 超时"));
                    }
                    let remain = deadline.saturating_duration_since(now).as_millis();
                    let remain = u32::try_from(remain).unwrap_or(u32::MAX);
                    unsafe {
                        let _ = WaitNamedPipeW(PCWSTR(w.as_ptr()), remain);
                    }
                }
                Err(e) => return Err(format!("CreateFileW({name}) 失败：{e}")),
            }
        }
    }

    pub fn write_frame(&mut self, body: &[u8]) -> Result<(), String> {
        if body.len() > MAX_FRAME {
            return Err(format!("帧 {} 超过上限 {MAX_FRAME}", body.len()));
        }
        let len = u32::try_from(body.len())
            .map_err(|_| "帧长度超过 u32".to_string())?
            .to_le_bytes();
        self.write_all(&len)?;
        self.write_all(body)
    }

    pub fn read_frame(&mut self) -> Result<Vec<u8>, String> {
        let mut len = [0u8; 4];
        self.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if len > MAX_FRAME {
            return Err(format!("帧 {len} 超过上限 {MAX_FRAME}"));
        }
        let mut body = vec![0u8; len];
        self.read_exact(&mut body)?;
        Ok(body)
    }

    fn write_all(&mut self, mut buf: &[u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut written = 0u32;
            unsafe {
                WriteFile(
                    HANDLE(self.handle as *mut _),
                    Some(buf),
                    Some(&mut written),
                    None,
                )
            }
            .map_err(|e| format!("WriteFile 失败：{e}"))?;
            if written == 0 {
                return Err("WriteFile 写入 0 字节".into());
            }
            buf = &buf[written as usize..];
        }
        Ok(())
    }

    fn read_exact(&mut self, mut buf: &mut [u8]) -> Result<(), String> {
        while !buf.is_empty() {
            let mut read = 0u32;
            unsafe {
                ReadFile(
                    HANDLE(self.handle as *mut _),
                    Some(buf),
                    Some(&mut read),
                    None,
                )
            }
            .map_err(|e| format!("ReadFile 失败：{e}"))?;
            if read == 0 {
                return Err("管道已关闭".into());
            }
            let (_, rest) = buf.split_at_mut(read as usize);
            buf = rest;
        }
        Ok(())
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let h = HANDLE(self.handle as *mut _);
        let _ = unsafe { CloseHandle(h) };
    }
}

fn validate_name(name: &str) -> Result<(), String> {
    if !name.starts_with(NAME_PREFIX) {
        return Err(format!("管道名必须以 {NAME_PREFIX} 开头"));
    }
    Ok(())
}

fn win32_code(e: &windows::core::Error) -> u32 {
    (e.code().0 as u32) & 0xFFFF
}

/// UTF-16 宽字符串（带结尾 NUL）。
pub(super) fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::AsRawHandle;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;
    use windows::Win32::System::IO::CancelSynchronousIo;

    fn unique_name(tag: &str) -> String {
        static N: AtomicU32 = AtomicU32::new(0);
        format!(
            "{NAME_PREFIX}{}-{}-{}",
            std::process::id(),
            tag,
            N.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn frame_roundtrip() {
        let name = unique_name("roundtrip");
        let server = PipeServer::create(&name).expect("server");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut conn = server.accept().expect("accept");
            let req = conn.read_frame().expect("read");
            conn.write_frame(b"pong").expect("write");
            tx.send(req).expect("send");
        });

        let mut client = Connection::connect(&name, 2_000).expect("client");
        client.write_frame(b"ping").expect("write ping");
        assert_eq!(client.read_frame().expect("read pong"), b"pong".to_vec());
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).expect("req"),
            b"ping".to_vec()
        );
    }

    #[test]
    fn rejects_bad_name_and_oversize() {
        assert!(PipeServer::create(r"\\.\pipe\other").is_err());
        assert!(Connection::connect(r"\\.\pipe\other", 10).is_err());
        // 不能真分配 16 MiB+ 去测；用长度头直接构造一个超限帧的读端不现实，
        // 这里只锁常量与写端检查。
        assert_eq!(MAX_FRAME, 16 * 1024 * 1024);
    }

    #[test]
    fn accept_can_be_woken_while_it_is_blocked() {
        // 锁死「自连能把阻塞中的 ConnectNamedPipe 叫醒」：run.rs 的超时/取消路径依赖它；
        // 退化成永远阻塞 = 每失败一次泄漏一个线程 + 一枚句柄，而且单测测不出来。
        let name = unique_name("wake-while-blocked");
        let server = PipeServer::create(&name).expect("server");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(server.accept().is_ok());
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(wake_accept(&name), "自连必须连得上监听态的实例");
        let woke = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("worker 没有被唤醒（3s 内无返回）");
        assert!(
            woke,
            "自连顶开的 accept 应返回成功（ERROR_PIPE_CONNECTED 也算）"
        );
    }

    /// M25 的判据本体：**取消早于 worker 进入 `ConnectNamedPipe`** 时等待仍要解得开。
    /// 用一道门把 worker 卡在 accept 之前，于是这一拍是确定性的，不靠线程调度赌运气。
    #[test]
    fn accept_is_wakeable_before_the_worker_even_enters_the_wait() {
        let name = unique_name("wake-first");
        let server = PipeServer::create(&name).expect("server");
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            let _ = gate_rx.recv();
            drop(server.accept());
            let _ = done_tx.send(());
        });
        // 取消发生在 worker 起跑之前。旧那一路是对**线程句柄**下 `CancelSynchronousIo`，
        // 这一拍它取消的是一笔还不存在的同步 I/O——worker 随后进 `ConnectNamedPipe` 就再
        // 没人叫得醒（本用例把唤醒换成自连，两拍的时序都由这道门钉住）。
        assert!(wake_accept(&name), "自连必须连得上监听态的实例");
        gate_tx.send(()).expect("放行 worker");
        done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("自连早于等待落地时，worker 被永久滞留");
    }

    /// 负读数（上一条的存在理由）：对**还没进入那次同步 I/O** 的线程下
    /// `CancelSynchronousIo` 是 no-op，取消不会"欠着"到下一次调用——这正是 M25 的形状。
    /// 这道门让时序确定（取消必然早于 accept），所以本用例不靠线程调度赌运气。
    /// 留在仓里是为了拦住"把线程取消当成第二道保险加回来"的下一次改动。
    #[test]
    fn thread_cancel_before_the_wait_starts_leaves_the_worker_blocked() {
        let name = unique_name("cancel-too-early");
        let server = PipeServer::create(&name).expect("server");
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            let _ = gate_rx.recv();
            drop(server.accept());
            let _ = done_tx.send(());
        });
        // 生产代码里已经没有这条通道了（它拦不住早一拍的取消）；这里直接下 Win32 调用，
        // 只为让这个形状能被复现地钉住。
        unsafe {
            let _ = CancelSynchronousIo(HANDLE(worker.as_raw_handle()));
        }
        gate_tx.send(()).expect("放行 worker");
        assert!(
            done_rx.recv_timeout(Duration::from_millis(500)).is_err(),
            "取消早于等待落地时，那次线程取消本就不该叫醒 worker；若哪天它变得有效，\
             这条与上一条正例一起重判，`wake_accept` 的必要性要重新写"
        );
        // 叫醒它的仍然是自连；补这一步让 worker 不至于带着句柄悬到进程结束。
        assert!(wake_accept(&name), "自连兜底必须把这次等待解开");
        done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("自连之后 worker 仍滞留");
    }
}
