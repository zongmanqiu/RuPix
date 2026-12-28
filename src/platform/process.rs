//! 扩展进程启动/等待/终止。
//!
//! 用 `std::process::Command` 而不是手写 `CreateProcessW`：命令行转义、句柄继承、
//! 错误码这些坑 Rust 标准库已经踩平；本层只负责把窗口隐藏、stdin 断开，
//! 并把等待超时包成扩展编排需要的形状。
//!
//! 扩展进程**不继承**宿主的标准输入：IPC 走命名管道。
//! 标准输出/错误有两种去法（见 `spawn` 与 `spawn_logged`）：
//! - `spawn`：丢弃（`Stdio::null()`）——父进程退出后子进程不该继续持有控制台句柄。
//! - `spawn_logged`：**抽进宿主日志**——插件崩了、卡了、写了诊断信息，
//!   只有一条线索时，丢掉输出等于把线索扔了（这是插件体系可运维性的地基）。
//!   抽取线程在子进程退出、管道关闭后自行结束，不留悬挂线程。

use std::collections::VecDeque;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child as StdChild, Command, Stdio};
use std::time::{Duration, Instant};

/// 单个插件输出流（stdout / stderr 各算一份）留给日志的原始字节上限。
///
/// 插件是另一个进程，但排空管道的是宿主线程：`BufReader::lines()` 会把一条没有换行的
/// 输出无限攒进 String，日志写满即停也挡不住这里先 OOM。固定尾窗保留最靠近失败的
/// 诊断信息，同时让每流的内存有硬上界。
const MAX_STREAM_TAIL_BYTES: usize = 16 * 1024;
const DRAIN_CHUNK_BYTES: usize = 8 * 1024;

use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// 一个已启动的扩展进程。
pub struct Child {
    inner: StdChild,
    pid: u32,
}

impl Child {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// 非阻塞查询；`Ok(Some(code))` = 已退出。
    pub fn try_wait(&mut self) -> Result<Option<u32>, String> {
        self.inner
            .try_wait()
            .map(|opt| opt.map(|s| s.code().unwrap_or(-1) as u32))
            .map_err(|e| format!("try_wait 失败：{e}"))
    }

    /// 等退出；超时返回 `Ok(None)`，进程仍在跑。
    pub fn wait_timeout(&mut self, timeout: Duration) -> Result<Option<u32>, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.try_wait()? {
                return Ok(Some(code));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// 强制终止并回收句柄。已退出时是幂等的。
    pub fn terminate(&mut self) -> Result<(), String> {
        match self.inner.try_wait() {
            Ok(Some(_)) => return Ok(()),
            Ok(None) => {}
            Err(e) => return Err(format!("try_wait 失败：{e}")),
        }
        self.inner.kill().map_err(|e| format!("kill 失败：{e}"))?;
        let _ = self.inner.wait();
        Ok(())
    }
}

/// 启动扩展。`cwd` 固定为扩展目录，`entry` 由 manifest 校验过必须是相对路径。
///
/// 标准输出与错误**丢弃**（`Stdio::null()`）。要留线索用 `spawn_logged`。
pub fn spawn(entry: &Path, args: &[String], cwd: &Path) -> Result<Child, String> {
    if !entry.is_file() {
        return Err(format!("入口不存在：{}", entry.display()));
    }
    let mut cmd = Command::new(entry);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0);
    let child = cmd
        .spawn()
        .map_err(|e| format!("启动 {} 失败：{e}", entry.display()))?;
    let pid = child.id();
    Ok(Child { inner: child, pid })
}

/// 启动扩展并把它的 stdout / stderr **抽进宿主日志**（每行一条，级别区分）。
///
/// `tag` 是插件 id 之类的短标识，会出现在日志行里，排查时能一眼知道是谁说的。
///
/// 为什么值得单独做一套：插件是**别人的进程**，它崩了、它卡了、它打了诊断信息，
/// 宿主这头若把输出丢进 `Stdio::null()`，现场就只剩"插件没回应"四个字——
/// 而插件那句 `eprintln!` 往往正是唯一的原因。
///
/// 两个抽取线程：管道随子进程退出而关闭，读到 EOF 即返回，线程自然结束
/// （不留悬挂线程）。同时因为一直在读，插件输出再多也不会把管道写满而卡住它；
/// 但交给日志的只有每流有界尾窗，不再整行无限缓存。
pub fn spawn_logged(entry: &Path, args: &[String], cwd: &Path, tag: &str) -> Result<Child, String> {
    if !entry.is_file() {
        return Err(format!("入口不存在：{}", entry.display()));
    }
    let mut cmd = Command::new(entry);
    cmd.args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW.0);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动 {} 失败：{e}", entry.display()))?;
    let pid = child.id();
    if let Some(out) = child.stdout.take() {
        spawn_drain(out, tag.to_string(), false);
    }
    if let Some(err) = child.stderr.take() {
        spawn_drain(err, tag.to_string(), true);
    }
    Ok(Child { inner: child, pid })
}

/// 有界尾窗的最终读数。`kept_bytes` 是实际交给日志的原始字节数，不含无效 UTF-8
/// 被替换成 U+FFFD 后的显示长度；`omitted_bytes = total_bytes - kept_bytes`。
#[derive(Debug, PartialEq, Eq)]
struct CapturedOutput {
    text: String,
    total_bytes: u64,
    kept_bytes: u64,
    omitted_bytes: u64,
}

struct OutputTail {
    tail: VecDeque<u8>,
    total: u64,
    cap: usize,
}

impl OutputTail {
    fn new(cap: usize) -> Self {
        Self {
            tail: VecDeque::new(),
            total: 0,
            cap,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        self.total = self.total.saturating_add(chunk.len() as u64);
        if self.cap == 0 || chunk.is_empty() {
            return;
        }
        if chunk.len() >= self.cap {
            self.tail.clear();
            let keep_from = chunk.len() - self.cap;
            self.tail.extend(chunk[keep_from..].iter().copied());
            return;
        }
        self.tail.extend(chunk.iter().copied());
        let excess = self.tail.len().saturating_sub(self.cap);
        if excess > 0 {
            self.tail.drain(..excess);
        }
    }

    fn finish(mut self) -> CapturedOutput {
        let raw = self.tail.make_contiguous();
        // 只有真的丢过前缀才会从码点中间开始；跳过被窗口切开的续字节，
        // 它们算进省略量，不能靠解码器凭空补成 U+FFFD 冒充原始输出。
        let shown = if self.total > raw.len() as u64 {
            let skip = raw.iter().take_while(|b| (**b & 0xc0) == 0x80).count();
            &raw[skip..]
        } else {
            &raw[..]
        };
        let kept_bytes = shown.len() as u64;
        CapturedOutput {
            text: String::from_utf8_lossy(shown).into_owned(),
            total_bytes: self.total,
            kept_bytes,
            omitted_bytes: self.total.saturating_sub(kept_bytes),
        }
    }
}

/// 持续读到 EOF，但内存只保留 `cap` 字节的尾部。返回读错误时也带回已经读到的尾窗。
fn read_bounded<R: Read>(mut reader: R, cap: usize) -> (CapturedOutput, Option<std::io::Error>) {
    let mut sink = OutputTail::new(cap);
    let mut buf = [0u8; DRAIN_CHUNK_BYTES];
    let error = loop {
        match reader.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => sink.push(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => break Some(e),
        }
    };
    (sink.finish(), error)
}

/// 排空管道，按行写有界尾窗到宿主日志。`is_err` = 走 stderr（warn 级）。
fn spawn_drain<R: std::io::Read + Send + 'static>(reader: R, tag: String, is_err: bool) {
    // 抽取线程本身不该 panic：读管道出错就收工，别把宿主带下水。
    let _ = std::thread::Builder::new()
        .name(format!("plug-out-{}", tag))
        .spawn(move || {
            let (captured, error) = read_bounded(reader, MAX_STREAM_TAIL_BYTES);
            let stream = if is_err { "stderr" } else { "stdout" };
            if let Some(e) = error {
                log::warn!(
                    "[plugin-output] id={tag} stream={stream} read_error={e} total_bytes={}",
                    captured.total_bytes
                );
            }
            if captured.omitted_bytes > 0 {
                log::warn!(
                    "[plugin-output] id={tag} stream={stream} total_bytes={} kept_bytes={} omitted_bytes={}",
                    captured.total_bytes,
                    captured.kept_bytes,
                    captured.omitted_bytes
                );
            }
            for raw_line in captured.text.lines() {
                // 插件是外部程序：日志里只留可打印单行，剥掉 ANSI/控制序列与方向欺骗字符。
                let line = crate::core::text_safe::single_line_display(raw_line, 4096);
                if line.is_empty() {
                    continue;
                }
                if is_err {
                    log::warn!("[插件 {tag}] {line}");
                } else {
                    log::info!("[插件 {tag}] {line}");
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd_exe() -> std::path::PathBuf {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        std::path::PathBuf::from(root).join("System32\\cmd.exe")
    }

    #[test]
    fn observes_exit_code() {
        let cwd = crate::core::paths::test_scratch_root();
        let mut child =
            spawn(&cmd_exe(), &["/c".into(), "exit".into(), "3".into()], &cwd).expect("spawn cmd");
        let code = child
            .wait_timeout(Duration::from_secs(5))
            .expect("wait")
            .expect("cmd 应退出");
        assert_eq!(code, 3);
        assert!(child.pid() > 0);
    }

    #[test]
    fn terminate_running_child() {
        let cwd = crate::core::paths::test_scratch_root();
        let mut child = spawn(
            &cmd_exe(),
            &[
                "/c".into(),
                "ping".into(),
                "-n".into(),
                "20".into(),
                "127.0.0.1".into(),
            ],
            &cwd,
        )
        .expect("spawn ping");
        assert!(child
            .wait_timeout(Duration::from_millis(50))
            .expect("wait")
            .is_none());
        child.terminate().expect("terminate");
        assert!(child.try_wait().expect("try").is_some());
    }

    struct Chunked<'a> {
        data: &'a [u8],
        per_read: usize,
    }

    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.data.len().min(buf.len()).min(self.per_read);
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    #[test]
    fn bounded_capture_keeps_small_output_exact() {
        let raw = "第一行\n第二行\n".as_bytes();
        let (out, err) = read_bounded(
            Chunked {
                data: raw,
                per_read: 2,
            },
            64,
        );
        assert!(err.is_none());
        assert_eq!(out.text, "第一行\n第二行\n");
        assert_eq!(out.total_bytes, raw.len() as u64);
        assert_eq!(out.kept_bytes, raw.len() as u64);
        assert_eq!(out.omitted_bytes, 0);
    }

    #[test]
    fn bounded_capture_keeps_exact_tail_and_omitted_count() {
        let raw = b"0123456789abcdef";
        let (out, err) = read_bounded(
            Chunked {
                data: raw,
                per_read: 3,
            },
            8,
        );
        assert!(err.is_none());
        assert_eq!(out.text, "89abcdef");
        assert_eq!(out.total_bytes, 16);
        assert_eq!(out.kept_bytes, 8);
        assert_eq!(out.omitted_bytes, 8);
    }

    #[test]
    fn bounded_capture_trims_partial_utf8_and_counts_it_as_omitted() {
        let mut raw = Vec::new();
        raw.push(b'1');
        raw.extend_from_slice("中".as_bytes());
        raw.extend_from_slice(b"23456");
        let (out, err) = read_bounded(
            Chunked {
                data: &raw,
                per_read: 2,
            },
            7,
        );
        assert!(err.is_none());
        // 尾窗从「中」的续字节开始：这两个字节既不能让解码器补成替换符，也不是保留下来的原文。
        assert_eq!(out.text, "23456");
        assert_eq!(out.total_bytes, 9);
        assert_eq!(out.kept_bytes, 5);
        assert_eq!(out.omitted_bytes, 4);
    }

    #[test]
    fn bounded_capture_consumes_huge_unterminated_line_without_retaining_it() {
        let raw = vec![b'x'; 1024 * 1024];
        let (out, err) = read_bounded(
            Chunked {
                data: &raw,
                per_read: 1021,
            },
            64,
        );
        assert!(err.is_none());
        assert_eq!(out.total_bytes, raw.len() as u64);
        assert_eq!(out.kept_bytes, 64);
        assert_eq!(out.omitted_bytes, raw.len() as u64 - 64);
        assert_eq!(out.text.len(), 64);
        assert!(out.text.bytes().all(|b| b == b'x'));
    }

    #[test]
    fn bounded_capture_returns_tail_when_reader_fails() {
        struct FailsAfter {
            first: bool,
        }
        impl std::io::Read for FailsAfter {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.first {
                    self.first = false;
                    buf[..5].copy_from_slice(b"error");
                    Ok(5)
                } else {
                    Err(std::io::Error::other("pipe broke"))
                }
            }
        }
        let (out, err) = read_bounded(FailsAfter { first: true }, 16);
        assert!(err.is_some());
        assert_eq!(out.text, "error");
        assert_eq!(out.total_bytes, 5);
        assert_eq!(out.omitted_bytes, 0);
    }
}
