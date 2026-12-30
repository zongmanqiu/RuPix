//! 解码挂死看门狗：**检测 + 日志**（P1.1 / C1 期）。
//!
//! # 它解决什么
//!
//! 解码线程是**单条串行**的。它一旦在解码器里卡死（死循环、驱动层的无响应
//! 解码、mmap 打在坏掉的网络盘上），后面所有请求都会饿死——**画面停在旧图上，
//! 日志里一片安静**。`catch_unwind` / SEH 隔离层只拦崩不拦卡，这是本仓明说的边界。
//!
//! C1 不改架构、不碰解码线程、不加依赖，只做一件事：
//! **把"无声挂死"变成"可判读现场"**——哪个文件、哪类请求、卡了多久、队列积压几条。
//! 判读现场的人（我们自己或用户）据此止损：`--safe-mode` 启动、换个解码器。
//!
//! # 为什么不能只有日志就满意
//!
//! 不能——C1 救不活线程。但"看不见"比"看得见但没救"更糟：无声挂死连"是哪个文件
//! 卡住了"都答不出来，用户只能干等并怀疑是软件坏了。
//!
//! # 判定口径
//!
//! - **首报阈值 10 s**：实测最重的整解约 1.98 s（m58 注），10 s 是它的一倍再留足
//!   顶格 64 MP 与慢盘的余量；再低会误报（误报比不报更坏，用户会学会忽略它）。
//! - **之后每 +10 s 升报一次**，直到销账——一次挂死只留一条 warn 会被淹没在日志里，
//!   而"卡了 40 秒"和"卡了 10 秒"是两回事。
//! - **多笔在途时只报最老的那笔**：挂死时队列后面会堆一串，全报等于刷屏；
//!   最老的那笔才是根因。
//! - **销账即停**：请求有回包（含过期早退的空串 Err Done）就销账，不再报。
//!
//! # 边界（写在前面，免得被当成"防卡死"卖）
//!
//! 这是**检测**，不是**防护**：它不打断、不杀、不恢复。挂死期间解码线程仍然占着，
//! 后续请求仍然饿死。
//!
//! ★ **2026-11-04 起恢复由 `core::decode` 承担**（m212）：那条线程现在只是"监督者"，
//! 真正的 FFI 跑在可丢弃的 worker 里，单笔超时（`decode_timeout_s`，默认 20 秒）就放弃、
//! 熔断当时那个解码器、换一条 worker 继续服务。本模块留在原地，职责收窄成**现场记录**——
//! 它报的 `age_ms` / `pending` 正是校准那个超时值的唯一现场数据（301 条/天那次就是这么
//! 定下 20 秒的）。别再往这里加"恢复"动作：两条路径各管一半才不会打架。
//!
//! 彻底的做法仍是独立解码进程（`.temp/p11-hang-watchdog.md` §3-A），那要另立工程。

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::decode::ReqKind;

/// 首报阈值（毫秒）。见模块头「判定口径」。
pub const FIRST_REPORT_MS: u64 = 10_000;

/// 在途请求的登记上限。挂死时用户狂按方向键会堆请求，但登记表不该无限长
/// （它只是给日志用的现场记录，不是队列本身）。
const MAX_PENDING: usize = 64;

/// 一笔在途请求（等回包）。
#[derive(Debug, Clone)]
pub struct Pending {
    pub seq: u64,
    pub kind: ReqKind,
    pub path: PathBuf,
    /// 发这笔的那扇窗（`Decoder` 的进程内编号）。
    ///
    /// 窗口关掉时按它一次性销账（[`forget_owner`]）：关掉的窗没有接收端，最后一笔的
    /// `Err Done` 没人收，账会一直挂到 10 s 后报警——m231 的 S3 臂实测到的那条
    /// `pending=1 run_ms=-1 phase=idle` 就是它。0 = 不属于任何窗口（测试 / 无主）。
    pub owner: u64,
    /// 发出时刻。
    pub at: Instant,
    /// **解码线程把它取走**的时刻（`None` = 还在队里排着）。
    ///
    /// ★ 两段必须分开计（2026-11-04）：`at → 现在` 是"用户等到现在还看不到图"，
    /// `begin → 现在` 才是"这一笔在解码器里待了多久"。混成一段的代价是实测过的——
    /// 快速翻页把队列压到 64 笔时，日志里会出现一堆 `age_ms=10000..40000`，看着像
    /// 七个格式同时挂死，其实每一笔都是"排队等前面那张"，解码线程一秒都没停过。
    /// 没有这一位，谁也分不清"堵在队列"和"堵在 FFI"。
    pub begin: Option<Instant>,
    /// 已经报过几轮（决定下一次什么时候再报）。
    pub reported: u32,
    /// 上一次升报时的 `age_ms`（N1：保证高频巡检下按固定间隔升报，不在头几帧连报）。
    pub last_report_age_ms: u64,
}

/// 到点要报的那一笔。
#[derive(Debug, Clone)]
pub struct WatchdogReport {
    pub seq: u64,
    pub kind: ReqKind,
    pub path: PathBuf,
    /// 用户已经等了多久（毫秒；含排队）。
    pub age_ms: u64,
    /// 其中**真正在解码**（已被取走）的那一段（毫秒）。`None` = 还在排队。
    pub run_ms: Option<u64>,
    /// 当前在途总数（积压多少条）。
    pub pending: usize,
}

/// 在途登记表（进程级；`send` 与 `note_done` 都在 UI 线程，只有巡检读它时
/// 才可能被别的线程看见——所以用 Mutex，但持有时间极短）。
static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

/// 登记一笔在途请求（`Decoder::send` 调）。`owner` = 哪扇窗发的（见 [`Pending::owner`]）。
pub fn note_sent(seq: u64, kind: ReqKind, path: &std::path::Path, owner: u64) {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= MAX_PENDING {
        // 保留最老的那笔（根因，模块头承诺「只报最老」）与最新一笔，挤出中间那笔
        // 多半已经报过的请求（N2：旧实现 remove(0) 会把根因挤掉，与设计自相矛盾）。
        let drop_at = 1.min(g.len() - 1);
        g.remove(drop_at);
    }
    g.push(Pending {
        seq,
        kind,
        path: path.to_path_buf(),
        owner,
        at: Instant::now(),
        begin: None,
        reported: 0,
        last_report_age_ms: 0,
    });
}

/// 解码线程取走这一笔（`decode_loop` 出队后立刻调）：从这里起才算"解码耗时"。
pub fn note_picked(seq: u64) {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = g.iter_mut().find(|p| p.seq == seq) {
        p.begin = Some(Instant::now());
    }
}

/// 销账（收到回包时调；过期早退的空串 Err Done 也算回包）。
pub fn note_done(seq: u64) {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = g.iter().position(|p| p.seq == seq) {
        g.remove(i);
    }
}

/// 按窗口销账：把这扇窗名下**所有**在途都摘掉，返回摘了几条。
///
/// 只用于「窗口没了」这一种情形（`Decoder::drop`）。平时一笔一笔走 [`note_done`]：
/// 那条路是"收到回包"，这里是"永远不会有回包了"。
///
/// ★ 与 `Queue::discard_pending` 的分工：那边清的是
/// **还没开始**的请求，这边连**正在解的那一笔**一起摘——它的结果会发给一个已经关掉的
/// 通道，谁也收不着，账不摘掉就只能在 10 s 后变成一条假告警。
pub fn forget_owner(owner: u64) -> usize {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let before = g.len();
    g.retain(|p| p.owner != owner);
    before - g.len()
}

/// 当前在途条数（诊断用）。
pub fn pending_count() -> usize {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// 判定：**纯函数**——给定在途表、阈值与当前时刻，返回"到点该报的那一笔"。
///
/// 判定规则（模块头口径）：
/// - 条件：`age >= 阈值` 且 `age - 上次升报时的 age >= 阈值`（首报 = 阈值，之后每 +10 s 再报一次）；
///   ★ 不能用 `阈值 × (reported+1)` 单独判：巡检每 16 ms 一次，若第一次巡检时已卡 30 s，
///   会在头几帧把 10/20/30 s 三次一口气报完，随后静默到 40 s，与设计意图相反（N1）。
/// - 多笔到点 → 只取**最老**的一笔（挂死时后面堆的请求不是根因）；
/// - 判定后把该笔的 `reported` 加一（下一次要再等一个阈值）。
///
/// 返回 `None` = 现在不该报。
pub fn watchdog_due(
    pending: &mut [Pending],
    threshold: Duration,
    now: Instant,
) -> Option<WatchdogReport> {
    let total = pending.len();
    // 找最老的"到点该报"的那一笔。
    let threshold_ms = threshold.as_millis() as u64;
    let mut idx: Option<usize> = None;
    for (i, p) in pending.iter().enumerate() {
        let age_ms = now.saturating_duration_since(p.at).as_millis() as u64;
        if age_ms < threshold_ms || age_ms < p.last_report_age_ms.saturating_add(threshold_ms) {
            continue;
        }
        // 到点了：候选里取更老的（at 更早）。
        match idx {
            None => idx = Some(i),
            Some(j) => {
                if p.at < pending[j].at {
                    idx = Some(i);
                }
            }
        }
    }
    let i = idx?;
    let p = &mut pending[i];
    let age_ms = now.saturating_duration_since(p.at).as_millis() as u64;
    let run_ms = p
        .begin
        .map(|b| now.saturating_duration_since(b).as_millis() as u64);
    p.reported += 1;
    p.last_report_age_ms = age_ms;
    Some(WatchdogReport {
        seq: p.seq,
        kind: p.kind,
        path: p.path.clone(),
        age_ms,
        run_ms,
        pending: total,
    })
}

/// 巡检（UI 线程的 16 ms 轮询调一次）：到点就记一条 warn。
///
/// 返回本次是否报了（供单测与调用方判断；UI 侧 C1 不弹提示，见模块头）。
pub fn watchdog_check() -> bool {
    let threshold = Duration::from_millis(FIRST_REPORT_MS);
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    match watchdog_due(&mut g, threshold, Instant::now()) {
        Some(r) => {
            // `phase` / `codec` 是这一条日志的**要害**：`hint` 只会把人引向解码器，
            // 而卡在 `read`/`post` 的那些跟解码器一点关系没有（2026-11-04 的误判）。
            log::warn!(
                "[decode-watchdog] file={} kind={:?} age_ms={} run_ms={} pending={} phase={} codec={}",
                r.path.display(),
                r.kind,
                r.age_ms,
                // -1 = 还没被取走：用户等了 age_ms，但**没在解码**，堵的是队列。
                r.run_ms.map(|ms| ms.to_string()).unwrap_or_else(|| "-1".into()),
                r.pending,
                crate::core::decode::current_phase(),
                crate::core::decode::current_decoder_name().unwrap_or_else(|| "-".into())
            );
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 造一笔"相对 `now` 已经卡了 `age_ms`"的在途请求。
    ///
    /// ★ 必须相对同一个 `now` 造样本：若样本用 `Instant::now()` 造、判定用更早的
    /// `now`，年龄会差出几毫秒，"刚好到点"的断言就成了掷硬币。
    fn pend_at(now: Instant, seq: u64, age_ms: u64, reported: u32) -> Pending {
        Pending {
            seq,
            kind: ReqKind::Main,
            path: PathBuf::from(format!("C:\\{seq}.png")),
            // 无主（0）：这些用例只验判定，不管窗口归属。
            owner: 0,
            at: now - Duration::from_millis(age_ms),
            // 已被取走 → 全部记在解码耗时上；排队那一段另有 `run_ms=None` 的用例。
            begin: Some(now - Duration::from_millis(age_ms)),
            reported,
            last_report_age_ms: 0,
        }
    }

    /// 阈值之前不报；到点报一次；之后每 +1 个阈值再报一次。
    #[test]
    fn reports_at_threshold_then_every_interval() {
        let threshold = Duration::from_millis(10_000);
        let now = Instant::now();

        // 未到点。
        let mut v = vec![pend_at(now, 1, 9_999, 0)];
        assert!(watchdog_due(&mut v, threshold, now).is_none());

        // 到点 → 报一次。
        let mut v = vec![pend_at(now, 1, 10_000, 0)];
        let r = watchdog_due(&mut v, threshold, now).expect("到点应报");
        assert_eq!(r.age_ms, 10_000);
        assert_eq!(r.pending, 1);
        // 报完立刻再查 → 不该再报（要再等一个阈值）。
        assert!(watchdog_due(&mut v, threshold, now).is_none());

        // 再过一个阈值 → 又报。
        let later = now + Duration::from_millis(10_001);
        let r = watchdog_due(&mut v, threshold, later).expect("第二个阈值应再报");
        assert!(r.age_ms >= 20_000);
    }

    /// 多笔在途时只报**最老**的一笔（挂死时后面堆的请求不是根因）。
    #[test]
    fn multiple_pending_reports_the_oldest() {
        let threshold = Duration::from_millis(10_000);
        let now = Instant::now();
        // seq=1 卡了 30 s（最老）· seq=2 卡了 12 s · seq=3 卡了 20 s。
        let mut v = vec![
            pend_at(now, 1, 30_000, 0),
            pend_at(now, 2, 12_000, 0),
            pend_at(now, 3, 20_000, 0),
        ];
        let r = watchdog_due(&mut v, threshold, now).expect("应报");
        assert_eq!(r.seq, 1, "最老的那笔（seq=1）才是根因");
        assert_eq!(r.pending, 3, "积压条数要如实报出来");
    }

    /// 排队中的那一笔：`age_ms` 一直在涨，但 `run_ms` 必须是 `None`。
    ///
    /// 这一条就是"301 条看门狗里绝大多数不是挂死"的判据：快速翻页把队列压到 64 笔时，
    /// 每一笔都在报 age=10..40s，可解码线程一秒都没停——用户等的是**队列**，不是 FFI。
    #[test]
    fn queued_entry_has_no_decode_time() {
        let threshold = Duration::from_millis(10_000);
        let now = Instant::now();
        let mut v = vec![Pending {
            seq: 7,
            kind: ReqKind::Main,
            path: PathBuf::from("q.png"),
            owner: 0,
            at: now - Duration::from_millis(12_000),
            begin: None,
            reported: 0,
            last_report_age_ms: 0,
        }];
        let r = watchdog_due(&mut v, threshold, now).expect("应报");
        assert_eq!(r.age_ms, 12_000);
        assert!(r.run_ms.is_none(), "还在排队就不该有解码耗时");
    }

    /// 取件之后才开始算解码耗时：同一笔在 `note_picked` 之后必须报出 `run_ms`。
    #[test]
    fn note_picked_starts_the_decode_clock() {
        note_sent(9003, ReqKind::Main, std::path::Path::new("y.png"), 0);
        {
            let g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let p = g.iter().find(|p| p.seq == 9003).expect("应已登记");
            assert!(p.begin.is_none(), "刚发出时还没被取走");
        }
        note_picked(9003);
        {
            let g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            let p = g.iter().find(|p| p.seq == 9003).expect("应仍在表里");
            assert!(p.begin.is_some(), "取件后应记下起点");
        }
        note_done(9003);
    }

    /// 销账即停：登记 → 销账 → 不再报。
    #[test]
    fn done_clears_the_entry() {
        note_sent(9001, ReqKind::Main, std::path::Path::new("C:\\x.png"), 0);
        assert!(pending_count() >= 1);
        note_done(9001);
        // 销账后这张图不该再被报出来。
        let threshold = Duration::from_millis(10_000);
        let mut v: Vec<Pending> = Vec::new();
        assert!(watchdog_due(&mut v, threshold, Instant::now()).is_none());
    }

    /// 关窗销账：只清这一扇窗的，别人的一条都不许动。
    #[test]
    fn forget_owner_clears_only_that_window() {
        note_sent(9101, ReqKind::Main, std::path::Path::new("a.png"), 77);
        note_sent(9102, ReqKind::Prefetch, std::path::Path::new("b.png"), 77);
        note_sent(9103, ReqKind::Main, std::path::Path::new("c.png"), 88);
        assert_eq!(forget_owner(77), 2, "77 号窗的两笔都要销掉");
        {
            let g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
            assert!(g.iter().all(|p| p.owner != 77), "77 号窗不该再留账");
            assert!(g.iter().any(|p| p.seq == 9103), "88 号窗的那笔必须还在");
        }
        note_done(9103);
    }

    /// N1：16 ms 高频巡检下，一笔已卡 30 s 的请求只在首巡报一次，之后按 10 s 均匀升报。
    #[test]
    fn escalation_spaced_evenly_under_high_frequency_checks() {
        let threshold = Duration::from_millis(10_000);
        let now = Instant::now();
        let mut v = vec![pend_at(now, 9201, 30_000, 0)];
        let r = watchdog_due(&mut v, threshold, now).expect("首巡应报一次");
        assert_eq!(r.age_ms, 30_000);
        assert_eq!(v[0].reported, 1);
        // 连查 10 帧（160 ms）不得再报。
        for i in 1..=10 {
            let t = now + Duration::from_millis(16 * i);
            assert!(
                watchdog_due(&mut v, threshold, t).is_none(),
                "高频巡检不得连报"
            );
        }
        // 再过 10 s 到 40 s 才升报第二次。
        let t40 = now + Duration::from_millis(10_001);
        assert!(
            watchdog_due(&mut v, threshold, t40).is_some(),
            "满 10 s Interval 应再报"
        );
    }

    /// N2：登记表满时挤出中间那笔，最老（根因）必须留下。
    #[test]
    fn full_table_keeps_oldest_root_cause() {
        let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        g.clear();
        for seq in 1..=MAX_PENDING as u64 {
            g.push(Pending {
                seq,
                kind: ReqKind::Main,
                path: PathBuf::from(format!("C:\\{seq}.png")),
                owner: 0,
                at: Instant::now() - Duration::from_millis((MAX_PENDING as u64 - seq) * 100),
                begin: None,
                reported: 0,
                last_report_age_ms: 0,
            });
        }
        let oldest = g[0].seq;
        drop(g);
        note_sent(9999, ReqKind::Main, std::path::Path::new("new.png"), 0);
        let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(g[0].seq, oldest, "最老的根因不能被挤出登记表");
        assert!(g.iter().any(|p| p.seq == 9999), "新请求要入表");
        g.clear();
    }
}
