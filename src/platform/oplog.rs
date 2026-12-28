//! 操作账本的落盘：exe 同级 `audit\operations-<YYYY-MM-DD>.jsonl`，单写者只追加。
//!
//! 只负责帧、恢复与保留，不判断业务该不该记账。完整记录以换行结尾；启动/首次写入时
//! 发现半截尾行先原样备份为 `.torn-*`，再从最后一个完整换行处继续；已提交坏行拒绝追加。
//! 写入失败只报告给调用方并置降级态，不递归写诊断日志（日志自己坏了不应拖垮账本）。

use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::oplog::AuditEvent;

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static TORN_SEQ: AtomicU64 = AtomicU64::new(0);
static OP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 宿主为安装、宿主动作、解码器生命周期等非运行事件签发的新 id。
pub fn next_op_id() -> u64 {
    OP_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_add(1)
}
static DEGRADED: AtomicBool = AtomicBool::new(false);
static LAST_ERROR: Mutex<Option<String>> = Mutex::new(None);
/// 已确认完整前缀的文件，避免每次追加重读整本；进程重启后首次写必重验。
static VERIFIED: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();

/// 一次字节扫描的结果（只把换行结尾的记录算作已提交）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanReport {
    pub records: Vec<String>,
    /// 最后一个完整换行之后、可安全截断/续写的字节数。
    pub committed_bytes: usize,
    /// 结尾没有换行、尚未提交的残片字节数。
    pub torn_tail_bytes: usize,
    /// 第一条已提交但非 UTF-8 或非合法 JSON 的行号（1 起）；有它时拒绝继续追加。
    pub first_invalid_line: Option<usize>,
}

/// 扫一遍 JSONL 原始字节：只解码完整行，尾残片单列，不把它当记录也不当成功。
pub fn scan_lines(bytes: &[u8]) -> ScanReport {
    let mut records = Vec::new();
    let mut complete = 0usize;
    let mut start = 0usize;
    let mut line_no = 0usize;
    let mut first_invalid = None;
    for (i, b) in bytes.iter().enumerate() {
        if *b != b'\n' {
            continue;
        }
        line_no += 1;
        let raw = &bytes[start..i];
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        if first_invalid.is_none() {
            let valid = std::str::from_utf8(raw)
                .ok()
                .and_then(|s| crate::core::json::parse(s).ok())
                .is_some();
            if valid {
                if let Ok(text) = std::str::from_utf8(raw) {
                    records.push(text.to_string());
                }
            } else {
                first_invalid = Some(line_no);
            }
        }
        start = i + 1;
        complete = start;
    }
    ScanReport {
        records,
        committed_bytes: complete,
        torn_tail_bytes: bytes.len().saturating_sub(complete),
        first_invalid_line: first_invalid,
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

fn local_day() -> Option<String> {
    let (y, m, d) =
        crate::platform::panic_guard::civil_from_days(crate::platform::panic_guard::today_days());
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

fn mark_degraded(reason: &str) {
    DEGRADED.store(true, Ordering::Release);
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = Some(reason.to_string());
    }
}

fn clear_degraded() {
    DEGRADED.store(false, Ordering::Release);
    if let Ok(mut slot) = LAST_ERROR.lock() {
        *slot = None;
    }
}

/// 当前是否处于账本降级（写失败）状态；供只读诊断/自检展示，不参与授权。
pub fn degraded_reason() -> Option<String> {
    if !DEGRADED.load(Ordering::Acquire) {
        return None;
    }
    LAST_ERROR
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .or_else(|| Some("操作账本暂不可写".into()))
}

/// 只读最近 `limit` 条已提交账本记录（按时间正序返回原始 JSON 行）。
/// 只读最新若干天的 `operations-*.jsonl`；遇到已提交坏行返回错误，不静默跳过。
pub fn recent_records(limit: usize) -> Result<Vec<String>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(dir) = crate::core::paths::audit_dir() else {
        return Ok(Vec::new());
    };
    recent_in(&dir, limit)
}

fn recent_in(dir: &Path, limit: usize) -> Result<Vec<String>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("读账本目录失败：{e}")),
    };
    let mut files: Vec<((u32, u32, u32), String, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let ymd = crate::core::paths::audit_ymd(&name)?;
            Some((ymd, name, e.path()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut newest_first: Vec<String> = Vec::new();
    for (_ymd, name, path) in files {
        let data = fs::read(&path).map_err(|e| format!("读 {name} 失败：{e}"))?;
        let report = scan_lines(&data);
        if let Some(line) = report.first_invalid_line {
            return Err(format!("文件 {name} 第 {line} 行已提交记录损坏"));
        }
        for record in report.records.into_iter().rev() {
            newest_first.push(record);
            if newest_first.len() >= limit {
                break;
            }
        }
        if newest_first.len() >= limit {
            break;
        }
    }
    newest_first.reverse();
    Ok(newest_first)
}

/// 备份未提交残片并截回最后一个完整换行。备份失败则不动原文件。
fn quarantine_torn_tail(path: &Path, committed: usize) -> Result<PathBuf, String> {
    let data = fs::read(path).map_err(|e| format!("读账本待恢复尾失败：{e}"))?;
    let tail = data
        .get(committed..)
        .ok_or_else(|| "账本恢复偏移越界".to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("operations.jsonl");
    let seq = TORN_SEQ.fetch_add(1, Ordering::Relaxed);
    let backup = path.with_file_name(format!("{name}.torn-{}-{seq}", std::process::id()));
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&backup)
        .map_err(|e| format!("保留账本残片失败，拒绝继续追加：{e}"))?;
    out.write_all(tail)
        .and_then(|()| out.flush())
        .map_err(|e| format!("写账本残片备份失败：{e}"))?;
    let f = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(|e| format!("打开账本截尾失败：{e}"))?;
    f.set_len(committed as u64)
        .map_err(|e| format!("截回完整账本前缀失败：{e}"))?;
    Ok(backup)
}

/// 首次写某文件前完整验一遍：坏已提交行拒绝写；尾残片隔离后从 committed 偏移继续。
fn ensure_verified(path: &Path) -> Result<(), String> {
    let verified = VERIFIED.get_or_init(|| Mutex::new(HashSet::new()));
    {
        let g = verified
            .lock()
            .map_err(|_| "账本校验状态锁不可用".to_string())?;
        if g.contains(path) {
            return Ok(());
        }
    }
    let data = match fs::read(path) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("读已有账本失败：{e}")),
    };
    let report = scan_lines(&data);
    if let Some(line) = report.first_invalid_line {
        return Err(format!(
            "操作账本已提交部分第 {line} 行损坏；为避免续写污染，拒绝追加（原文件未动）"
        ));
    }
    if report.torn_tail_bytes > 0 {
        quarantine_torn_tail(path, report.committed_bytes)?;
    }
    let mut g = verified
        .lock()
        .map_err(|_| "账本校验状态锁不可用".to_string())?;
    g.insert(path.to_path_buf());
    Ok(())
}

fn write_at(path: &Path, event: &AuditEvent, ts_ms: u64) -> Result<(), String> {
    let _g = WRITE_LOCK
        .lock()
        .map_err(|_| "操作账本写锁不可用".to_string())?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("建账本目录失败：{e}"))?;
    }
    ensure_verified(path)?;
    let line = event.encode_line(ts_ms);
    let mut buf = String::with_capacity(line.len() + 1);
    buf.push_str(&line);
    buf.push('\n');
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("打开账本失败：{e}"))?;
    f.write_all(buf.as_bytes())
        .and_then(|()| f.flush())
        .map_err(|e| format!("追加账本失败：{e}"))
}

/// 追加一条宿主事实到当日账本。失败不改业务结果，但进入显式降级态并返回原因。
pub fn append(event: &AuditEvent) -> Result<(), String> {
    let result = (|| {
        let day = local_day().ok_or_else(|| "取不到本地日期，账本未写".to_string())?;
        let path = crate::core::paths::audit_log_path(&day)
            .ok_or_else(|| "取不到 exe 同级账本目录，账本未写".to_string())?;
        write_at(&path, event, unix_ms())
    })();
    match result {
        Ok(()) => {
            clear_degraded();
            Ok(())
        }
        Err(e) => {
            mark_degraded(&e);
            Err(e)
        }
    }
}

/// 按文件名日期清掉过保留期的账本；未识别的文件（含 `.torn-*`）一律不动。
pub fn purge_old_audit(dir: &Path, today_days: i64, keep_days: i64) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut doomed: Vec<PathBuf> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let (y, m, d) = crate::core::paths::audit_ymd(p.file_name()?.to_str()?)?;
            (today_days - crate::platform::panic_guard::days_from_civil(y, m, d) > keep_days)
                .then_some(p)
        })
        .collect();
    doomed.sort();
    for p in &doomed {
        let _ = fs::remove_file(p);
    }
    doomed
}

/// 启动准备：建账本目录并清理过期文件。只读介质只是账本降级，不阻断看图。
pub fn prepare() {
    let Some(dir) = crate::core::paths::audit_dir() else {
        return;
    };
    if let Err(e) = fs::create_dir_all(&dir) {
        mark_degraded(&format!("建账本目录失败：{e}"));
        return;
    }
    let gone = purge_old_audit(
        &dir,
        crate::platform::panic_guard::today_days(),
        crate::core::paths::AUDIT_KEEP_DAYS,
    );
    for p in gone {
        log::debug!("[oplog] 过期账本已清理：{}", p.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ext_run::{RunKind, RunOutcome};
    use crate::core::oplog::{AuditEvent, PluginRunFinished, PluginRunStarted};

    fn scratch(name: &str) -> PathBuf {
        let dir = crate::core::paths::test_scratch_root().join(format!(
            "rupix_oplog_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch");
        dir
    }

    fn started(id: u64) -> AuditEvent {
        AuditEvent::PluginRunStarted(PluginRunStarted {
            run_id: id,
            run_key: "analyze:levels".into(),
            plugin_id: "analyze".into(),
            version: "1.0.0".into(),
            kind: RunKind::Command,
            capabilities: vec!["image.read".into()],
        })
    }

    fn finished(id: u64) -> AuditEvent {
        AuditEvent::PluginRunFinished(PluginRunFinished {
            run_id: id,
            run_key: "analyze:levels".into(),
            plugin_id: "analyze".into(),
            version: "1.0.0".into(),
            kind: RunKind::Command,
            outcome: RunOutcome::Succeeded,
            stage: None,
            elapsed_ms: 17,
        })
    }

    #[test]
    fn append_writes_complete_jsonl_and_scan_reports_prefix() {
        let dir = scratch("append");
        let path = dir.join("operations-2026-12-21.jsonl");
        write_at(&path, &started(1), 100).expect("write started");
        write_at(&path, &finished(1), 117).expect("write finished");
        let data = fs::read(&path).expect("read ledger");
        assert_eq!(data.last(), Some(&b'\n'));
        let report = scan_lines(&data);
        assert_eq!(report.records.len(), 2);
        assert_eq!(report.committed_bytes, data.len());
        assert_eq!(report.torn_tail_bytes, 0);
        assert_eq!(report.first_invalid_line, None);
        assert!(report.records[0].contains("\"event\":\"plugin_run_started\""));
        assert!(report.records[1].contains("\"outcome\":\"succeeded\""));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn torn_tail_is_backed_up_and_trimmed_before_next_append() {
        let dir = scratch("torn");
        let path = dir.join("operations-2026-12-21.jsonl");
        let first = started(1).encode_line(100);
        let partial = "{\"v\":1,\"ts_ms\":101,\"event\":\"plugin_run_fi";
        fs::write(&path, format!("{first}\n{partial}")).expect("seed torn log");
        write_at(&path, &finished(1), 117).expect("recover then append");
        let data = fs::read(&path).expect("read repaired");
        let report = scan_lines(&data);
        assert_eq!(report.records.len(), 2, "完整前缀 + 新记录");
        assert_eq!(report.torn_tail_bytes, 0);
        assert_eq!(report.first_invalid_line, None);
        let backup = fs::read_dir(&dir)
            .expect("list dir")
            .flatten()
            .find(|e| e.file_name().to_string_lossy().contains(".torn-"))
            .expect("torn tail must be preserved");
        assert_eq!(
            fs::read(backup.path()).expect("read backup"),
            partial.as_bytes()
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_committed_line_blocks_append_without_touching_file() {
        let dir = scratch("corrupt");
        let path = dir.join("operations-2026-12-21.jsonl");
        let original = format!("{}\nnot-json\n", started(1).encode_line(100));
        fs::write(&path, &original).expect("seed corrupt log");
        let err =
            write_at(&path, &finished(1), 117).expect_err("corrupt committed line must block");
        assert!(err.contains("损坏"), "error should name corruption: {err}");
        assert_eq!(fs::read_to_string(&path).expect("unchanged"), original);
        let report = scan_lines(original.as_bytes());
        assert_eq!(report.records.len(), 1);
        assert_eq!(report.first_invalid_line, Some(2));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_keeps_incomplete_tail_out_of_committed_records() {
        let line = started(1).encode_line(100);
        let data = format!("{line}\n{{\"half\":");
        let report = scan_lines(data.as_bytes());
        assert_eq!(report.records.len(), 1);
        assert_eq!(report.committed_bytes, line.len() + 1);
        assert_eq!(report.torn_tail_bytes, 8);
        assert_eq!(report.first_invalid_line, None);
    }

    #[test]
    fn recent_in_reads_newest_across_days_in_chronological_order() {
        let dir = scratch("recent");
        let day1 = dir.join("operations-2026-12-20.jsonl");
        let day2 = dir.join("operations-2026-12-21.jsonl");
        write_at(&day1, &started(1), 100).expect("day1");
        write_at(&day2, &finished(1), 117).expect("day2 a");
        write_at(&day2, &started(2), 200).expect("day2 b");
        let got = recent_in(&dir, 2).expect("read recent");
        assert_eq!(got.len(), 2);
        assert!(got[0].contains("\"run_id\":1"));
        assert!(got[1].contains("\"event\":\"plugin_run_started\""));
        assert!(got[1].contains("\"run_id\":2"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_in_reports_committed_corruption_instead_of_skipping_it() {
        let dir = scratch("recent_bad");
        let path = dir.join("operations-2026-12-21.jsonl");
        fs::write(
            &path,
            format!("{}\nnot-json\n", started(1).encode_line(100)),
        )
        .expect("seed");
        let err = recent_in(&dir, 5).expect_err("must report corrupt committed record");
        assert!(err.contains("已提交记录损坏"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn purge_only_deletes_expired_recognized_ledger_files() {
        let dir = scratch("purge");
        let today = crate::platform::panic_guard::days_from_civil(2026, 12, 21);
        for name in [
            "operations-2026-11-01.jsonl",
            "operations-2026-12-10.jsonl",
            "notes-2026-11-01.jsonl",
            "operations-2026-11-01.jsonl.torn-1-0",
        ] {
            fs::write(dir.join(name), b"{}\n").expect("seed");
        }
        let gone = purge_old_audit(&dir, today, 30);
        assert_eq!(gone.len(), 1);
        assert!(gone[0].ends_with("operations-2026-11-01.jsonl"));
        assert!(dir.join("operations-2026-12-10.jsonl").exists());
        assert!(
            dir.join("notes-2026-11-01.jsonl").exists(),
            "foreign file untouched"
        );
        assert!(dir.join("operations-2026-11-01.jsonl.torn-1-0").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
