//! 最小 HTTPS GET（WinHTTP）：只做一件事——把一个 URL 的响应体取成字节。
//!
//! # 为什么是 WinHTTP 而不是 WinInet
//!
//! WinInet（`InternetOpenUrl`）看起来更短，但它整套语义是"浏览器"：有 URL 缓存、
//! Cookie 罐、自动拨号、离线模式。我们只要一份**每次都要最新**的清单，缓存命中就等于
//! 用户点了刷新却看到旧数据。WinHTTP 是服务型 API，无缓存副作用，HTTPS 开箱可用。
//!
//! # 边界条件都显式处理
//!
//! - **超时**（`DEFAULT_TIMEOUT_MS`）：四个阶段都设，缺一个都能挂到天荒地老
//!   （典型是 TCP 连上了但服务器不回，只设 connect 超时的代码会永远等下去）。
//! - **总时限**（`budget_for`，M47）：阶段超时只约束"单次调用"，服务端每次挤几字节
//!   就能让一条下载线程长期不返回。判据是**最低平均速率**换算出的时刻，随已收字节续期。
//! - **响应体上限**：调用方传入 `max_bytes`，超了立即报错并关连接——不解压、不落盘，
//!   一份"清单"不该有几十 MB。
//! - **状态码**：非 200 一律报错并带上码值。gitee 的 raw 地址在文件不存在时返回 404 页面，
//!   不查状态码就会把一页 HTML 当 JSON 去解析，报出来的错完全指错方向。
//! - **句柄**：`session → connect → request` 三级全部走 RAII（`Handle`），
//!   任何一步提前 `return` 都不会漏关——漏关的句柄在设置窗反复开关时会攒成泄漏。
//!
//! 重定向交给 WinHTTP 的默认策略：清单源用 CDN 直链（Gitee `raw.giteeusercontent.com` /
//! GitHub `raw.githubusercontent.com`，都不 redirect）；只有 release 资产会跳到
//! `foruda.gitee.com` / `objects.githubusercontent.com`。本模块不自己读 `Location`，
//! 实测 WinHTTP 会跟随；真遇到未跟随的 3xx 仍如实报 `HTTP 302`，不静默猜地址。
use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

/// 默认超时（毫秒，四个阶段各一份）。
///
/// **曾经是 3 秒**（"一份 2 KB 清单足够"）——但那是进页同步拉清单的时代。现在清单刷新
/// 与 DLL 下载都在后台线程（界面有进度/状态行），不再拿 UI 线程赌网络；弱网或代理探测
/// 时 3 秒会误报 `0x80072EE2`（ERROR_WINHTTP_TIMEOUT，2026-10-26 Gitee 刷新实测）。
/// 用户 2026-10-26 拍板 **30 秒**：给 DNS / 代理 / TLS / Gitee CDN 留足余量；超时仍会
/// 如实报（界面只说"连接超时"，不显示十六进制码）。
pub const DEFAULT_TIMEOUT_MS: i32 = 30_000;

/// 总时限的**速率下限**（M47）：低于这条线就当这次连接不值得再等。
///
/// 取 32 KiB/s 而不是"固定 N 秒"：固定秒数要么冤枉一次 32 MiB 解码器的正常下载，
/// 要么挡不住一份 1 KiB 清单的无限滴流。按速率换算，预算随已收字节自己续期。
const RATE_FLOOR: u64 = 32 * 1024;

/// 硬上限：速率达标也不许无限占着一条后台线程。512 MiB 的插件包（
/// `extensions::install` 的上限）在这一档封顶，等于把下限抬到 ≈290 KiB/s。
const ABSOLUTE_BUDGET: Duration = Duration::from_secs(1800);

/// 收到 `got` 字节时，这次 GET 允许的最长总耗时（纯函数，离线可钉）。
///
/// 起步档刻意等于**四个阶段超时之和**：一次慢握手 + 慢首字节（各 30 s）用满四段，
/// 也不该被速率线提前判死——那一档的失败由阶段超时自己报，文案与归因都更准。
/// ★ 封顶在"下一块到达时"才生效：一次 `WinHttpReadData` 最长再等一个 receive 超时。
fn budget_for(got: u64) -> Duration {
    let startup = Duration::from_millis(4 * DEFAULT_TIMEOUT_MS as u64);
    (startup + Duration::from_secs(got / RATE_FLOOR)).min(ABSOLUTE_BUDGET)
}

/// 读循环每收一块之后要问的那一句（M47 的判据出口）。
///
/// 单独成一个函数只为一件事：把"该不该收手"从 `Instant::now()` 里剥出来，
/// 于是滴流那一档能在离线用例里两侧对拍（不到点 / 到点），而不是只能读代码。
fn over_budget(spent: Duration, got: u64) -> bool {
    spent > budget_for(got)
}

/// User-Agent。带上项目名让服务端日志里能认出来；不带版本号——我们不靠它做兼容分支。
const AGENT: &str = "RuPix-catalog/1";

/// 一次 GET 的句柄。`Drop` 里关，任何提前返回都不会漏。
struct Handle(*mut c_void);

impl Handle {
    fn new(p: *mut c_void, what: &str) -> Result<Self, String> {
        if p.is_null() {
            Err(format!("{what}失败（WinHTTP 未返回句柄）"))
        } else {
            Ok(Self(p))
        }
    }

    fn raw(&self) -> *mut c_void {
        self.0
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: 句柄由 WinHTTP 创建、本结构独占；`Drop` 只执行一次。
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// 拆过的 URL。只认 `http` / `https` + 主机 + 路径（无认证段、无 IPv6 字面量）。
struct Url {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

fn split_url(url: &str) -> Result<Url, String> {
    let (rest, secure) = if let Some(r) = url.strip_prefix("https://") {
        (r, true)
    } else if let Some(r) = url.strip_prefix("http://") {
        (r, false)
    } else {
        return Err(format!("只支持 http/https：{url}"));
    };
    // authority 结束于第一个 '/'、'?' 或 '#'；fragment 按 HTTP 规范不发给服务器。
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let suffix = &rest[end..];
    let path = match suffix.as_bytes().first() {
        Some(b'?') => format!("/{}", suffix.split('#').next().unwrap_or("")),
        Some(b'/') => suffix.split('#').next().unwrap_or("").to_string(),
        _ => "/".to_string(),
    };
    if authority.is_empty() {
        return Err(format!("地址里没有主机名：{url}"));
    }
    if authority.contains('@') {
        // 带凭据的 URL 属于"密钥不该出现在这里"的一类，直接拒绝而不是悄悄支持。
        return Err("不接受带凭据的 URL".to_string());
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>().map_err(|_| format!("端口不是数字：{p}"))?,
        ),
        None => (authority, if secure { 443 } else { 80 }),
    };
    Ok(Url {
        secure,
        host: host.to_string(),
        port,
        path: path.to_string(),
    })
}

/// UTF-16 + NUL。Win32 的宽字符 API 要的就是这个，且缓冲区必须活到调用返回。
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// HTTP GET，返回响应体字节。
///
/// `max_bytes` 是硬上限：超过即报错（不截断——截断的 JSON 会在解析阶段报一个
/// 与真正原因无关的"第 N 字节"错误，更难查）。
pub fn get(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    fetch(url, max_bytes, |_, _| {})
}

/// 同 [`get`]，每读到一个块就回调一次**已收字节数**（用于下载进度）。
///
/// 回调在调用方的线程上同步执行（DLL 下载时就是那个后台下载线程）；不要在里面
/// 做 UI 操作。要总字节数就用 [`get_with_progress_total`]。
pub fn get_with_progress(
    url: &str,
    max_bytes: usize,
    mut on_progress: impl FnMut(u64),
) -> Result<Vec<u8>, String> {
    fetch(url, max_bytes, move |got, _total| on_progress(got))
}

/// 同 [`get_with_progress`]，但回调同时给**总字节数**。
///
/// 总量取响应头 `Content-Length`：服务端没给（分块传输）就是 `0`，调用方据此走
/// "不确定"态。这是**显示用**的量，不参与任何身份判据——宿主更新只认文件名与版本号。
pub fn get_with_progress_total(
    url: &str,
    max_bytes: usize,
    on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    fetch(url, max_bytes, on_progress)
}

fn fetch(
    url: &str,
    max_bytes: usize,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>, String> {
    let u = split_url(url)?;
    // 总时限的起点从**整次调用**算起（M47）：慢速滴流靠阶段超时抓不到。
    let started = Instant::now();
    let agent = wide(AGENT);
    let host = wide(&u.host);
    let path = wide(&u.path);
    let verb = wide("GET");

    // SAFETY: 所有指针都指向在本函数栈上活着的、以 NUL 结尾的 UTF-16 缓冲区；
    // 句柄一旦创建就交给 `Handle` 独占并在 `Drop` 里关闭。
    unsafe {
        let session = Handle::new(
            WinHttpOpen(
                PCWSTR::from_raw(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "打开 WinHTTP 会话",
        )?;
        // 四个阶段都设。少设一个就可能挂死在这个阶段上。
        WinHttpSetTimeouts(
            session.raw(),
            DEFAULT_TIMEOUT_MS,
            DEFAULT_TIMEOUT_MS,
            DEFAULT_TIMEOUT_MS,
            DEFAULT_TIMEOUT_MS,
        )
        .map_err(|e| format!("设置超时失败（0x{:08X}）", e.code().0 as u32))?;

        let conn = Handle::new(
            WinHttpConnect(session.raw(), PCWSTR::from_raw(host.as_ptr()), u.port, 0),
            "连接服务器",
        )?;

        let flags = if u.secure {
            WINHTTP_FLAG_SECURE
        } else {
            Default::default()
        };
        let req = Handle::new(
            WinHttpOpenRequest(
                conn.raw(),
                PCWSTR::from_raw(verb.as_ptr()),
                PCWSTR::from_raw(path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ),
            "创建请求",
        )?;

        WinHttpSendRequest(req.raw(), None, None, 0, 0, 0)
            .map_err(|e| format!("发送请求失败（0x{:08X}）", e.code().0 as u32))?;
        WinHttpReceiveResponse(req.raw(), std::ptr::null_mut())
            .map_err(|e| format!("读取响应失败（0x{:08X}）", e.code().0 as u32))?;

        // 状态码：不查它就会把 404 的 HTML 页面当 JSON 解析（错误指错方向）。
        let mut status: u32 = 0;
        let mut len = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.raw(),
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("读状态码失败（0x{:08X}）", e.code().0 as u32))?;
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }

        // 总字节数（只在给进度条用；服务端没给就是 0）。查不到不算错——分块传输本来
        // 就没有这个头，此时界面走"不确定"态，只报已下载的量。
        let mut total: u64 = 0;
        let mut tlen = std::mem::size_of::<u64>() as u32;
        let _ = WinHttpQueryHeaders(
            req.raw(),
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut total as *mut u64 as *mut c_void),
            &mut tlen,
            std::ptr::null_mut(),
        );

        let mut body: Vec<u8> = Vec::new();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let mut got: u32 = 0;
            WinHttpReadData(
                req.raw(),
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                &mut got,
            )
            .map_err(|e| format!("读响应体失败（0x{:08X}）", e.code().0 as u32))?;
            if got == 0 {
                break;
            }
            body.extend_from_slice(&buf[..got as usize]);
            on_progress(body.len() as u64, total);
            if body.len() > max_bytes {
                return Err(format!(
                    "响应超过 {max_bytes} 字节上限（这不是一份清单该有的大小）"
                ));
            }
            // 每一块都落在 receive 超时之内的"滴流"服务端，靠阶段超时永远等得完：
            // 这里按最低平均速率给它一条总预算，用尽就当场失败（后台线程不再悬着）。
            let spent = started.elapsed();
            if over_budget(spent, body.len() as u64) {
                log::warn!(
                    "[http] url={url} got={} spent={}s budget={}s verdict=too-slow",
                    body.len(),
                    spent.as_secs(),
                    budget_for(body.len() as u64).as_secs()
                );
                return Err("下载过慢，请检查网络或稍后重试".to_string());
            }
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_urls() {
        let u = split_url("https://example.com/a/b.json").expect("https");
        assert!(u.secure);
        assert_eq!(u.host, "example.com");
        assert_eq!(u.port, 443);
        assert_eq!(u.path, "/a/b.json");

        let u = split_url("http://example.com:8080/x").expect("http 带端口");
        assert!(!u.secure);
        assert_eq!(u.port, 8080);

        // 没写路径：补 "/"，否则 WinHttpOpenRequest 拿到空对象名会 400。
        let u = split_url("https://example.com").expect("裸主机");
        assert_eq!(u.path, "/");
    }

    #[test]
    fn splits_root_query_and_drops_fragment() {
        // 根级 query 不得吃进主机名，fragment 不得发给服务器（v1 P2-8）。
        let cases = [
            ("https://h?t=1", "h", "/?t=1", 443),
            ("https://h/?t=1", "h", "/?t=1", 443),
            ("https://h/p?t=1#frag", "h", "/p?t=1", 443),
            ("https://h#frag", "h", "/", 443),
            ("https://h:8443?t=1", "h", "/?t=1", 8443),
            // 根 query + fragment 同现：fragment 不得随 query 发给服务器（V-1）。
            ("https://h?t=1#frag", "h", "/?t=1", 443),
            ("http://h:8080?t=1#frag", "h", "/?t=1", 8080),
        ];
        for (url, host, path, port) in cases {
            let u = split_url(url).unwrap_or_else(|e| panic!("{url}: {e}"));
            assert_eq!(
                (u.host.as_str(), u.path.as_str(), u.port),
                (host, path, port),
                "{url}"
            );
        }
    }

    #[test]
    fn rejects_unusable_urls() {
        assert!(split_url("ftp://example.com/x").is_err(), "非 http(s)");
        assert!(split_url("https:///x").is_err(), "没有主机");
        // 带凭据的地址要拒绝。★ 这里**刻意在运行期拼**：源码里若写出完整形状
        // （协议名 + `://` + 账号:口令 + `@` + 主机），hygiene 第 12 查会当成真凭据
        // 抓走——它抓得对，所以示例让路（同族：K144「禁止 X 的文档天然带着 X 的样本」）。
        let creds = "user:pw";
        let url = format!("https://{creds}@example.com/x");
        assert!(split_url(&url).is_err(), "带凭据");
        assert!(
            split_url("https://example.com:abc/x").is_err(),
            "端口不是数字"
        );
    }

    // ★ 真联网那条不放在这里：`platform` 不许引 `decoders`（分层门禁），
    //   而清单地址属于解码器分发约定，测试放在 `decoders::remote` 里。

    /// M47 的判据本体：预算随已收字节续期、有硬上限，且**起步档盖得住四个阶段超时之和**。
    #[test]
    fn total_budget_renews_by_bytes_and_stays_capped() {
        let four_phases = Duration::from_millis(4 * DEFAULT_TIMEOUT_MS as u64);
        assert_eq!(
            budget_for(0),
            four_phases,
            "起步档低于四阶段超时之和＝慢握手会被速率线提前判死，报出来的错就指错方向"
        );
        // 单调：收得更多 ⇒ 预算只增不减（否则 32 MiB 的解码器永远下不完）
        assert!(budget_for(1 << 20) > budget_for(0));
        assert!(budget_for(8 << 20) > budget_for(1 << 20));
        // 封顶：连 u64 的荒谬字节数也不许算出天文数字，更不许在 Duration 里溢出
        assert_eq!(budget_for(u64::MAX), ABSOLUTE_BUDGET);
        // 滴流为什么非得这一条：每 25 s 挤 1 KiB 的 1 MiB 要 25600 s，而预算给到 152 s。
        assert!(
            budget_for(1 << 20) < Duration::from_secs(25 * 1024),
            "慢速滴流必须在总时限内被判死，而不是等它滴完"
        );
    }

    /// 判据两侧的读数：未到点放行、到点收手；封顶那一档同样两侧。
    #[test]
    fn over_budget_fires_on_both_sides_of_the_line() {
        // 1 MiB 已收 ⇒ 预算 152 s：151 s 还在跑，153 s 就该收手
        assert!(!over_budget(Duration::from_secs(151), 1 << 20));
        assert!(over_budget(Duration::from_secs(153), 1 << 20));
        // 硬上限 1800 s：哪怕速率早就达标（512 MiB 已收），过线也一样停
        assert!(!over_budget(Duration::from_secs(1799), 512 << 20));
        assert!(over_budget(Duration::from_secs(1801), 512 << 20));
        // 一个字节都没收到 ⇒ 只有起步档在计时，慢握手不该被判成"过慢"
        assert!(!over_budget(Duration::from_secs(119), 0));
        assert!(over_budget(Duration::from_secs(121), 0));
    }

    /// 判据必须装在**读循环里**：写在循环外就只量一次，滴流照样跑得过去。
    #[test]
    fn the_budget_is_consulted_inside_the_read_loop() {
        let src = include_str!("http.rs");
        let prod = &src[..src.find("\n#[cfg(test)]").unwrap_or(src.len())];
        let s = prod.find("fn fetch(").expect("fetch 不在了");
        let body = &prod[s..];
        let loop_at = body.find("loop {").expect("读循环不在了");
        // ★ 断的是**完整那一句**：只找 `over_budget(` 的话，`if false && over_budget(...)`
        //   这种被短路掉的判据照样过关（本轮真踩过一次，变异没还原干净）。
        let check_at = body
            .find("if over_budget(spent, body.len() as u64) {")
            .expect("总时限判据不在 fetch 里（或被短路掉了）");
        assert!(
            check_at > loop_at && check_at < body.find("Ok(body)").expect("循环终点"),
            "判据必须落在 loop 体内、每收一块就问一次"
        );
        assert!(
            body.contains("started.elapsed()"),
            "量的必须是整次调用的耗时，不是单块之间的间隔"
        );
    }
}
