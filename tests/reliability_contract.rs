//! 可靠性契约的集成级验证：只走公开 API、纯模型与 `.temp/rupix-test/` 真实临时文件。
//!
//! 这些用例不启动真实插件、不写 exe 同级账本、不接 UI；它们证明的是公开契约与
//! 已落盘字节的边界，不把纯模型结果冒充真实进程故障注入。

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use rupix_lib::core::ext_run::{RunKind, RunOutcome, RunStage};
use rupix_lib::core::generator::{
    check_runtime, validate_candidate, CandidateCarrier, CandidateFormat, CandidateImage,
    ExecutionState, GeneratorErrorKind, ResourceBudget, Rollback, SaveMode, SavePlan, SaveRequest,
    SaveStep,
};
use rupix_lib::core::oplog::{
    AuditEvent, HostAction, HostActionKind, PluginInstallFinished, PluginRunFinished,
    PluginRunStarted,
};
use rupix_lib::core::paths::test_scratch_root;
use rupix_lib::core::session::RunEvent;
use rupix_lib::extensions::generator::{commit_save_plan, generator_save_event};
use rupix_lib::extensions::run::{cancel, run_fault_plugin, run_progress_percent, FaultPluginRun};
use rupix_lib::platform::atomic_replace::rename_with_retry;
#[cfg(windows)]
use rupix_lib::platform::job::Job;
use rupix_lib::platform::oplog::{recent_records, scan_lines};
#[cfg(windows)]
use windows::core::PCWSTR;
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicProcessIdList,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

fn scratch(name: &str) -> PathBuf {
    let dir = test_scratch_root().join(format!("reliability-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("建可靠性契约临时目录");
    dir
}

fn budget() -> ResourceBudget {
    ResourceBudget {
        max_bytes: 4 * 1024 * 1024,
        max_pixels: 8_000_000,
        timeout_ms: 30_000,
    }
}

fn rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().expect("PNG 测试头");
        writer.write_image_data(rgba).expect("PNG 测试像素");
    }
    out
}

fn png_candidate(resource_id: &str, width: u32, height: u32, bytes: Vec<u8>) -> CandidateImage {
    CandidateImage {
        resource_id: resource_id.into(),
        generation: 1,
        format: CandidateFormat::Png,
        carrier: CandidateCarrier::Inline,
        width,
        height,
        declared_alpha: None,
        bytes,
    }
}

fn started_line(run_id: u64, ts_ms: u64) -> String {
    AuditEvent::PluginRunStarted(PluginRunStarted {
        run_id,
        run_key: "analyze:levels".into(),
        plugin_id: "analyze".into(),
        version: "1.0.0".into(),
        kind: RunKind::Command,
        capabilities: vec!["image.read".into()],
    })
    .encode_line(ts_ms)
}

fn finished_line(run_id: u64, ts_ms: u64) -> String {
    AuditEvent::PluginRunFinished(PluginRunFinished {
        run_id,
        run_key: "analyze:levels".into(),
        plugin_id: "analyze".into(),
        version: "1.0.0".into(),
        kind: RunKind::Command,
        outcome: RunOutcome::Succeeded,
        stage: None,
        elapsed_ms: 17,
    })
    .encode_line(ts_ms)
}

#[test]
fn reliability_bad_png_over_budget_and_late_timeout_have_closed_codes() {
    let dir = scratch("generator");
    let bad_path = dir.join("bad.png");
    fs::write(&bad_path, b"not a png").expect("写坏 PNG");
    let bad = fs::read(&bad_path).expect("读坏 PNG");
    let err = validate_candidate(
        &png_candidate("gen.bad", 2, 1, bad),
        budget(),
        ExecutionState::running(),
    )
    .expect_err("坏 PNG 必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::BadFormat);
    assert_eq!(err.code(), "bad_format");

    let good_path = dir.join("good.png");
    let png = rgba_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]);
    fs::write(&good_path, &png).expect("写好 PNG");
    let from_disk = fs::read(&good_path).expect("读好 PNG");
    let tight = ResourceBudget {
        max_bytes: 7,
        ..budget()
    };
    let err = validate_candidate(
        &png_candidate("gen.tight", 2, 1, from_disk.clone()),
        tight,
        ExecutionState::running(),
    )
    .expect_err("超字节预算必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::BudgetExceeded);
    assert_eq!(err.code(), "limit_exceeded");

    let err = validate_candidate(
        &png_candidate("gen.frame", 3, 1, from_disk),
        budget(),
        ExecutionState::running(),
    )
    .expect_err("声明尺寸与真实 PNG 不一致必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::BadFormat);

    let timed_out = check_runtime(
        ExecutionState {
            elapsed_ms: budget().timeout_ms,
            cancelled: false,
        },
        budget(),
    )
    .expect_err("超时必须是终态");
    assert_eq!(timed_out.kind, GeneratorErrorKind::Timeout);

    let cancelled = check_runtime(
        ExecutionState {
            elapsed_ms: budget().timeout_ms,
            cancelled: true,
        },
        budget(),
    )
    .expect_err("取消先于迟到超时");
    assert_eq!(cancelled.kind, GeneratorErrorKind::Cancelled);
    assert_eq!(cancelled.code(), "cancelled");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reliability_save_plan_refuses_existing_target_and_keeps_restore_path() {
    let dir = scratch("save-plan");
    let target = dir.join("out.png");
    fs::write(&target, b"old target").expect("占位旧目标");
    let image = validate_candidate(
        &png_candidate(
            "gen.save",
            2,
            1,
            rgba_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]),
        ),
        budget(),
        ExecutionState::running(),
    )
    .expect("合法候选");

    let occupied = SaveRequest {
        target: target.clone(),
        mode: SaveMode::NewFile,
        target_exists: target.exists(),
    };
    let err = image
        .save_plan(&occupied)
        .expect_err("默认不得覆盖已有文件");
    assert_eq!(err.kind, GeneratorErrorKind::AlreadyExists);
    assert_eq!(fs::read(&target).expect("目标未动"), b"old target");

    let overwrite = SaveRequest {
        target: target.clone(),
        mode: SaveMode::ExplicitOverwrite,
        target_exists: true,
    };
    let plan = image.save_plan(&overwrite).expect("显式覆盖计划");
    let backup = plan.backup.as_ref().expect("覆盖必须有备份位");
    assert_eq!(plan.failure, Rollback::RestoreBackup);
    assert_eq!(plan.temp.parent(), Some(dir.as_path()));
    assert_eq!(backup.parent(), Some(dir.as_path()));
    let verify_at = plan
        .steps
        .iter()
        .position(|s| *s == SaveStep::VerifyTemp)
        .expect("提交前验证临时文件");
    let backup_at = plan
        .steps
        .iter()
        .position(|s| *s == SaveStep::MoveTargetToBackup)
        .expect("必须先备份旧文件");
    let commit_at = plan
        .steps
        .iter()
        .position(|s| *s == SaveStep::RenameTempToTarget)
        .expect("再原子提交新文件");
    assert!(verify_at < backup_at && backup_at < commit_at);

    // 备份位被目录占住 ⇒ 备份步骤失败时旧目标仍逐字在原地。
    fs::create_dir(backup).expect("用目录占住备份位");
    let backup_failed = rename_with_retry(&target, backup);
    assert!(backup_failed.is_err(), "备份目标被占用必须报错");
    assert_eq!(fs::read(&target).expect("旧目标必须保留"), b"old target");

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn reliability_failed_atomic_replace_preserves_old_target_bytes() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = scratch("atomic-replace");
    let target = dir.join("settings.json");
    let temp = dir.join("settings.json.new.tmp");
    fs::write(&target, b"{\"lang\":\"old\"}\n").expect("写旧目标");
    fs::write(&temp, b"{\"lang\":\"new\"}\n").expect("写完整临时件");

    // 拒绝 DELETE 共享：临时件写得出，rename 覆盖失败，旧目标不能被截断或删除。
    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0x1 | 0x2)
        .open(&target)
        .expect("占用目标文件");
    let err = rename_with_retry(&temp, &target).expect_err("占用时替换必须失败");
    assert!(!err.to_string().is_empty());
    drop(held);
    assert_eq!(
        fs::read(&target).expect("读旧目标"),
        b"{\"lang\":\"old\"}\n",
        "替换失败必须保住旧字节"
    );
    assert!(temp.exists(), "失败时临时件由调用方清理，本层不偷删");

    let _ = fs::remove_file(&temp);
    let _ = fs::remove_file(&target);
    let _ = fs::remove_dir(&dir);
}

#[cfg(windows)]
#[test]
fn reliability_job_object_terminates_a_grandchild_process() {
    use std::os::windows::process::CommandExt;

    let dir = scratch("job-grandchild");
    let pid_file = dir.join("grandchild.pid");
    let pid_arg = pid_file.to_string_lossy().replace('\\', "/");
    let script = format!(
        "$p = Start-Process -FilePath cmd.exe -ArgumentList '/c','ping','-n','20','127.0.0.1' -PassThru -WindowStyle Hidden; [IO.File]::WriteAllText('{pid_arg}', [string]$p.Id); Start-Sleep -Seconds 8"
    );
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let mut parent =
        Command::new(system_root.join("System32\\WindowsPowerShell\\v1.0\\powershell.exe"))
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(0x0800_0000)
            .spawn()
            .expect("启动 Job 父进程");

    let job = Job::create().expect("创建 Job");
    job.assign(parent.id()).expect("把父进程加入 Job");

    let mut grandchild_pid = None;
    for _ in 0..50 {
        if let Ok(text) = fs::read_to_string(&pid_file) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                grandchild_pid = Some(pid);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let grandchild_pid = grandchild_pid.expect("孙进程应写出 PID");
    // 先拿等待句柄再终止：终止后进程可能已从进程表消失，届时再 OpenProcess 会拿不到句柄。
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            grandchild_pid,
        )
        .expect("终止前打开孙进程等待句柄")
    };

    job.terminate();
    // TerminateJobObject(0) 的退出码就是 0，不能拿 success() 判是否被杀；
    // 真正的判据是下面对孙进程等待句柄的 3 秒观察。
    let _ = parent.wait();

    unsafe {
        let waited = WaitForSingleObject(handle, 3000);
        let _ = CloseHandle(handle);
        assert_eq!(
            waited, WAIT_OBJECT_0,
            "Job 终止后孙进程也应退出（3 秒内未退出 = 整组回收失败）"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reliability_ledger_scan_separates_torn_tail_from_committed_records() {
    let dir = scratch("ledger-torn");
    let path = dir.join("operations-2026-12-21.jsonl");
    let complete = started_line(1, 100);
    let partial = "{\"v\":1,\"ts_ms\":101,\"event\":\"plugin_run_fi";
    fs::write(&path, format!("{complete}\n{partial}")).expect("写半截尾账本");
    let bytes = fs::read(&path).expect("读半截尾账本");
    let report = scan_lines(&bytes);

    assert_eq!(report.records.len(), 1);
    assert_eq!(report.committed_bytes, complete.len() + 1);
    assert_eq!(report.torn_tail_bytes, partial.len());
    assert_eq!(report.first_invalid_line, None);
    assert!(report.records[0].contains("\"event\":\"plugin_run_started\""));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reliability_ledger_scan_reports_committed_bad_line_without_skipping_it() {
    let dir = scratch("ledger-corrupt");
    let path = dir.join("operations-2026-12-21.jsonl");
    let original = format!(
        "{}\nnot-json\n{}\n",
        started_line(1, 100),
        finished_line(1, 117)
    );
    fs::write(&path, &original).expect("写坏行账本");
    let bytes = fs::read(&path).expect("读坏行账本");
    let report = scan_lines(&bytes);

    assert_eq!(report.first_invalid_line, Some(2));
    assert_eq!(report.records.len(), 1, "坏行不得被当成已提交记录");
    assert_eq!(report.committed_bytes, original.len());
    assert_eq!(report.torn_tail_bytes, 0);
    assert_eq!(
        fs::read(&path).expect("只读扫描不改原件"),
        original.as_bytes()
    );

    let _ = fs::remove_dir_all(&dir);
}

const REOPEN_ENV: &str = "RUPIX_RELIABILITY_REOPEN_LEDGER";

/// 子进程臂：只在父测试显式传路径时校验；单独跑全量用例时是空操作。
#[test]
fn reliability_ledger_reopen_child_checks_committed_prefix() {
    let Ok(raw) = std::env::var(REOPEN_ENV) else {
        return;
    };
    let path = PathBuf::from(raw);
    let bytes = fs::read(&path).expect("子进程读账本");
    let report = scan_lines(&bytes);
    assert_eq!(report.records.len(), 2, "重启后只能读回完整提交行");
    assert_eq!(report.torn_tail_bytes, 0);
    assert_eq!(report.first_invalid_line, None);
    assert!(report.records[1].contains("\"outcome\":\"succeeded\""));
}

#[test]
fn reliability_ledger_committed_prefix_survives_a_second_process_read() {
    if std::env::var_os(REOPEN_ENV).is_some() {
        return;
    }
    let dir = scratch("ledger-reopen");
    let path = dir.join("operations-2026-12-21.jsonl");
    fs::write(
        &path,
        format!("{}\n{}\n", started_line(7, 100), finished_line(7, 117)),
    )
    .expect("写完整账本");

    let out = Command::new(std::env::current_exe().expect("当前测试 exe"))
        .arg("--exact")
        .arg("ledger_reopen_child_checks_committed_prefix")
        .arg("--nocapture")
        .env(REOPEN_ENV, &path)
        .output()
        .expect("启动第二个测试进程");
    assert!(
        out.status.success(),
        "第二个进程读回账本失败：{}",
        String::from_utf8_lossy(&out.stdout)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reliability_generator_commit_host_action_is_one_scanable_line() {
    let event = AuditEvent::HostAction(HostAction {
        op_id: 5,
        run_id: None,
        plugin_id: "gen".into(),
        action: HostActionKind::EditApply,
        committed: true,
        detail: Some("generator_commit action=gen.draw path=out.png bytes=42".to_string()),
    });
    let line = event.encode_line(1234);
    let report = scan_lines(format!("{line}\n").as_bytes());
    assert_eq!(report.records.len(), 1);
    assert_eq!(report.first_invalid_line, None);
    assert!(report.records[0].contains("\"action\":\"edit_apply\""));
    assert!(report.records[0].contains("generator_commit"));
    assert!(report.records[0].contains("\"outcome\":\"committed\""));
}

#[test]
fn reliability_audit_events_encode_the_closed_terminal_shape() {
    let done = finished_line(9, 42);
    let parsed = rupix_lib::core::json::parse(&done).expect("账本行必须是合法 JSON");
    let get = |key: &str| match parsed.get(key) {
        Some(rupix_lib::core::json::Value::Str(s)) => s.clone(),
        _ => panic!("缺字符串字段 {key}"),
    };
    assert_eq!(get("event"), "plugin_run_finished");
    assert_eq!(get("outcome"), "succeeded");
    assert_eq!(get("plugin_id"), "analyze");
    assert!(!done.contains('\n'), "一条账本事实必须只占一行");
}

fn json_text_field(line: &str, key: &str) -> String {
    let parsed = rupix_lib::core::json::parse(line).expect("账本行必须是合法 JSON");
    match parsed.get(key) {
        Some(rupix_lib::core::json::Value::Str(s)) => s.clone(),
        _ => panic!("缺字符串字段 {key}"),
    }
}

fn commit_plan(target: &Path, mode: SaveMode) -> SavePlan {
    SavePlan {
        source_id: "gen.draw#1".into(),
        source_generation: 1,
        target: target.to_path_buf(),
        temp: target.with_extension("png.tmp"),
        backup: None,
        mode,
        steps: vec![
            SaveStep::WriteTemp,
            SaveStep::VerifyTemp,
            SaveStep::RenameTempToTarget,
        ],
        failure: Rollback::RemoveTemp,
    }
}

fn commit_plan_with_backup(target: &Path, backup: &Path, mode: SaveMode) -> SavePlan {
    SavePlan {
        backup: Some(backup.to_path_buf()),
        steps: vec![
            SaveStep::WriteTemp,
            SaveStep::VerifyTemp,
            SaveStep::MoveTargetToBackup,
            SaveStep::RenameTempToTarget,
        ],
        failure: Rollback::RestoreBackup,
        ..commit_plan(target, mode)
    }
}

#[test]
fn reliability_generator_commit_and_failure_have_closed_ledger_terminals() {
    let dir = scratch("generator-terminal");
    let target = dir.join("out.png");
    let bytes = rgba_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]);

    let saved =
        commit_save_plan(&commit_plan(&target, SaveMode::NewFile), &bytes).expect("首次提交应成功");
    let ok_line = generator_save_event("gen.draw", &Ok(saved)).encode_line(1001);
    let ok_report = scan_lines(format!("{ok_line}\n").as_bytes());
    assert_eq!(ok_report.records.len(), 1);
    assert_eq!(ok_report.first_invalid_line, None);
    assert_eq!(json_text_field(&ok_line, "action"), "generator_save");
    assert_eq!(json_text_field(&ok_line, "outcome"), "committed");
    assert!(ok_line.contains(&format!("bytes={}", bytes.len())));
    assert_eq!(fs::read(&target).expect("读提交结果"), bytes);

    let before = fs::read(&target).expect("保留失败前字节");
    let failed = commit_save_plan(&commit_plan(&target, SaveMode::NewFile), &bytes)
        .expect_err("已有目标不得覆盖");
    assert_eq!(failed.kind, GeneratorErrorKind::AlreadyExists);
    let failed_line = generator_save_event("gen.draw", &Err(failed)).encode_line(1002);
    let failed_report = scan_lines(format!("{failed_line}\n").as_bytes());
    assert_eq!(failed_report.records.len(), 1);
    assert_eq!(failed_report.first_invalid_line, None);
    assert_eq!(json_text_field(&failed_line, "action"), "generator_save");
    assert_eq!(json_text_field(&failed_line, "outcome"), "failed");
    assert!(failed_line.contains("code=already_exists"));
    assert!(failed_line.contains("目标已存在"));
    assert_eq!(fs::read(&target).expect("失败后旧文件必须逐字保留"), before);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn reliability_generator_half_written_temp_and_failed_overwrite_keep_old_bytes() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = scratch("generator-half-write");
    let target = dir.join("out.png");
    let temp = target.with_extension("png.tmp");
    let backup = dir.join("out.png.bak");
    let bytes = rgba_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]);
    fs::write(&target, b"old target").expect("旧目标");
    fs::write(&temp, b"half-written").expect("占位半写临时件");

    let saved = commit_save_plan(
        &commit_plan_with_backup(&target, &backup, SaveMode::ExplicitOverwrite),
        &bytes,
    )
    .expect("完整字节应替换半写临时件");
    assert_eq!(fs::read(&target).expect("读新目标"), bytes);
    assert!(!temp.exists(), "提交后临时件不应残留");
    assert!(!backup.exists(), "成功覆盖后备份位应清理");
    assert_eq!(saved.bytes, bytes.len() as u64);

    let held = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0x1 | 0x2)
        .open(&target)
        .expect("占住目标使覆盖失败");
    let failed = commit_save_plan(
        &commit_plan_with_backup(&target, &backup, SaveMode::ExplicitOverwrite),
        bytes.as_slice(),
    )
    .expect_err("拒绝 DELETE 共享时备份步必须失败");
    drop(held);

    let line = generator_save_event("gen.draw", &Err(failed)).encode_line(2001);
    let report = scan_lines(format!("{line}\n").as_bytes());
    assert_eq!(report.records.len(), 1);
    assert_eq!(json_text_field(&line, "outcome"), "failed");
    assert!(line.contains("code=payload_rejected"));
    assert!(line.contains("备份旧目标失败"));
    assert_eq!(fs::read(&target).expect("旧版本逐字保留"), bytes);
    assert!(!temp.exists(), "失败时临时件必须清掉");

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
struct RawJob(HANDLE);

#[cfg(windows)]
impl Drop for RawJob {
    fn drop(&mut self) {
        unsafe {
            let _ = TerminateJobObject(self.0, 0);
            let _ = CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn query_job_pids(handle: HANDLE, capacity: usize) -> Vec<u32> {
    let record = std::mem::size_of::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
    let word = std::mem::size_of::<usize>();
    let bytes = record + capacity.saturating_sub(1) * word;
    let mut storage = vec![0usize; bytes.div_ceil(word)];
    let mut returned = 0u32;
    unsafe {
        QueryInformationJobObject(
            Some(handle),
            JobObjectBasicProcessIdList,
            storage.as_mut_ptr().cast(),
            bytes as u32,
            Some(&mut returned),
        )
        .expect("QueryInformationJobObject 应成功");
        let info = &*(storage.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>());
        let count = info.NumberOfProcessIdsInList as usize;
        assert!(count <= capacity, "查询缓冲必须足够容纳在组进程");
        std::slice::from_raw_parts(info.ProcessIdList.as_ptr(), count)
            .iter()
            .map(|pid| *pid as u32)
            .collect()
    }
}

#[cfg(windows)]
#[test]
fn reliability_job_query_reports_empty_group_after_all_descendants_exit() {
    use std::os::windows::process::CommandExt;
    use std::time::Instant;

    let dir = scratch("job-query");
    let pid_file = dir.join("grandchild.pid");
    let go_file = dir.join("go");
    let pid_arg = pid_file.to_string_lossy().replace('\\', "/");
    let go_arg = go_file.to_string_lossy().replace('\\', "/");
    let script = format!(
        "$go = '{go_arg}'; while (-not (Test-Path $go)) {{ Start-Sleep -Milliseconds 50 }}; $p = Start-Process -FilePath cmd.exe -ArgumentList '/c','ping','-n','20','127.0.0.1' -PassThru -WindowStyle Hidden; [IO.File]::WriteAllText('{pid_arg}', [string]$p.Id); Start-Sleep -Seconds 8"
    );
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let mut parent =
        Command::new(system_root.join("System32\\WindowsPowerShell\\v1.0\\powershell.exe"))
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .creation_flags(0x0800_0000)
            .spawn()
            .expect("启动 Job 父进程");

    let handle = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.expect("创建原始 Job");
    let job = RawJob(handle);
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const std::ffi::c_void,
            std::mem::size_of_val(&limits) as u32,
        )
        .expect("设置 Job 限位");
    }
    let process = unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, parent.id()) }
        .expect("打开父进程");
    let assigned = unsafe { AssignProcessToJobObject(job.0, process) };
    unsafe {
        let _ = CloseHandle(process);
    }
    assigned.expect("把父进程加入 Job");
    fs::write(&go_file, b"go").expect("放行孙进程创建");

    let mut grandchild_pid = None;
    for _ in 0..50 {
        if let Ok(text) = fs::read_to_string(&pid_file) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                grandchild_pid = Some(pid);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let grandchild_pid = grandchild_pid.expect("孙进程应写出 PID");
    let grandchild = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            grandchild_pid,
        )
    }
    .expect("终止前打开孙进程等待句柄");

    let before = query_job_pids(job.0, 8);
    assert!(
        before.contains(&parent.id()),
        "父进程应在 Job 内：{before:?}"
    );
    assert!(
        before.contains(&grandchild_pid),
        "孙进程应在 Job 内：{before:?}"
    );

    unsafe {
        TerminateJobObject(job.0, 0).expect("终止整组");
    }
    let _ = parent.wait();
    let waited = unsafe { WaitForSingleObject(grandchild, 3000) };
    unsafe {
        let _ = CloseHandle(grandchild);
    }
    assert_eq!(waited, WAIT_OBJECT_0, "孙进程应在 3 秒内退出");
    assert_ne!(waited, WAIT_TIMEOUT, "不能把超时当成整组回收成功");

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut after = query_job_pids(job.0, 8);
    while !after.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
        after = query_job_pids(job.0, 8);
    }
    assert!(
        after.is_empty(),
        "QueryInformationJobObject 应在终止后报告空组：{after:?}"
    );

    let _ = fs::remove_dir_all(&dir);
}

static FAULT_SEQ: AtomicU64 = AtomicU64::new(0);

fn fault_plugin_exe() -> PathBuf {
    let current = std::env::current_exe().expect("取当前测试 exe");
    let release = current
        .parent()
        .and_then(Path::parent)
        .expect("测试 exe 应在 target/release/deps");
    let candidate = release
        .join("examples")
        .join(format!("fault_plugin{}", std::env::consts::EXE_SUFFIX));
    assert!(
        candidate.is_file(),
        "fault_plugin 示例必须先由 gate 构建：{}",
        candidate.display()
    );
    candidate
}

fn run_fault(scenario: &str, timeout_ms: u64, with_cancel: bool) -> FaultPluginRun {
    let seq = FAULT_SEQ.fetch_add(1, Ordering::Relaxed);
    let run_key = format!("rupix.fault.{scenario}.{}.{seq}", std::process::id());
    let cancel_key = run_key.clone();
    let canceller = if with_cancel {
        Some(thread::spawn(move || {
            for _ in 0..400 {
                if run_progress_percent(&cancel_key).is_some_and(|percent| percent >= 20) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let _ = cancel(&cancel_key);
        }))
    } else {
        None
    };
    let run = run_fault_plugin(&fault_plugin_exe(), scenario, timeout_ms, &run_key);
    if let Some(handle) = canceller {
        handle.join().expect("取消线程应正常回收");
    }
    run
}

fn ledger_finished_line(run_id: u64, plugin_id: &str) -> String {
    let records = recent_records(500).expect("账本最近记录应可读");
    records
        .into_iter()
        .find(|line| {
            let parsed = match rupix_lib::core::json::parse(line) {
                Ok(v) => v,
                Err(_) => return false,
            };
            let event = parsed
                .get("event")
                .and_then(rupix_lib::core::json::Value::as_str);
            let id = parsed
                .get("run_id")
                .and_then(rupix_lib::core::json::Value::as_u64);
            let plugin = parsed
                .get("plugin_id")
                .and_then(rupix_lib::core::json::Value::as_str);
            event == Some("plugin_run_finished") && id == Some(run_id) && plugin == Some(plugin_id)
        })
        .unwrap_or_else(|| panic!("账本缺 run_id={run_id} 的终态行"))
}

fn assert_fault_terminal(
    run: &FaultPluginRun,
    outcome: RunOutcome,
    stage: RunStage,
    min_elapsed_ms: u64,
    reason: &str,
) {
    let summary = run.summary.as_ref().expect("失败运行也必须有终态摘要");
    assert_eq!(summary.outcome, outcome);
    assert_eq!(summary.stage, Some(stage));
    assert!(
        summary.elapsed_ms >= min_elapsed_ms && summary.elapsed_ms < 10_000,
        "终态耗时应被记录且有上界：{} ms",
        summary.elapsed_ms
    );
    assert_eq!(
        run.events
            .iter()
            .filter(|event| matches!(event, RunEvent::Terminal { .. }))
            .count(),
        1,
        "一次运行只能有一个终态事件"
    );
    let failure = run.result.as_ref().expect_err("故障臂不得报成功");
    assert_eq!(failure.outcome, outcome);
    assert_eq!(failure.stage, stage);
    assert!(
        failure.text.contains(reason),
        "闭合原因不可丢：{}",
        failure.text
    );

    let line = ledger_finished_line(summary.run_id.0, &run.run_key);
    assert_eq!(json_text_field(&line, "event"), "plugin_run_finished");
    assert_eq!(json_text_field(&line, "outcome"), outcome.as_str());
    assert_eq!(json_text_field(&line, "stage"), stage.as_str());
    assert!(!line.contains("\"outcome\":\"succeeded\""));
    assert!(line.contains(&format!("\"elapsed_ms\":{}", summary.elapsed_ms)));
}

#[test]
fn reliability_fault_plugin_hang_closes_timeout_terminal_and_ledger() {
    let run = run_fault("hang", 600, false);
    assert_fault_terminal(
        &run,
        RunOutcome::Timeout,
        RunStage::AwaitResponse,
        500,
        "响应超时",
    );
}

#[test]
fn reliability_fault_plugin_bad_and_truncated_frames_close_protocol_terminals() {
    for scenario in ["bad_json", "truncated_json"] {
        let run = run_fault(scenario, 3_000, false);
        assert_fault_terminal(
            &run,
            RunOutcome::ProtocolError,
            RunStage::DecodeResponse,
            0,
            "插件响应无效",
        );
    }
}

#[test]
fn reliability_fault_plugin_lost_reply_closes_transport_terminal() {
    let run = run_fault("drop_reply", 3_000, false);
    assert_fault_terminal(
        &run,
        RunOutcome::TransportError,
        RunStage::ReceiveResponse,
        0,
        "插件响应无效",
    );
}

#[test]
fn reliability_fault_plugin_cancel_during_run_closes_cancelled_terminal() {
    let run = run_fault("wait_cancel", 3_000, true);
    assert_fault_terminal(
        &run,
        RunOutcome::Cancelled,
        RunStage::ReceiveResponse,
        0,
        "已取消",
    );
}

#[test]
fn reliability_fault_plugin_success_is_not_misreported_as_failure() {
    let run = run_fault("ok", 3_000, false);
    assert!(run.result.is_ok(), "正常故障插件基线不应失败");
    let summary = run.summary.as_ref().expect("成功也必须有终态摘要");
    assert_eq!(summary.outcome, RunOutcome::Succeeded);
    assert_eq!(summary.stage, None);
    let line = ledger_finished_line(summary.run_id.0, &run.run_key);
    assert_eq!(json_text_field(&line, "outcome"), "succeeded");
    assert!(line.contains("\"stage\":null"));
    assert!(line.contains(&format!("\"elapsed_ms\":{}", summary.elapsed_ms)));
}

const REOPEN_TORN_ENV: &str = "RUPIX_RELIABILITY_REOPEN_TORN";

/// 子进程臂：只校验父进程写下的半截尾 JSONL，单独跑全量用例时是空操作。
#[test]
fn reliability_ledger_reopen_torn_child_checks_committed_prefix() {
    let Ok(raw) = std::env::var(REOPEN_TORN_ENV) else {
        return;
    };
    let path = PathBuf::from(raw);
    let report = scan_lines(&fs::read(&path).expect("子进程读半截尾账本"));
    assert_eq!(report.records.len(), 1, "只认换行结尾的已提交记录");
    assert!(report.torn_tail_bytes > 0, "半截尾必须被单独识别");
    assert_eq!(report.first_invalid_line, None);
    assert!(report.records[0].contains("\"event\":\"plugin_run_started\""));
}

#[test]
fn reliability_ledger_torn_tail_recovery_survives_second_process_read() {
    if std::env::var_os(REOPEN_TORN_ENV).is_some() {
        return;
    }
    let dir = scratch("ledger-reopen-torn");
    let path = dir.join("operations-2026-12-22.jsonl");
    let complete = started_line(11, 100);
    let partial = "{\"v\":1,\"ts_ms\":101,\"event\":\"p";
    fs::write(&path, format!("{complete}\n{partial}")).expect("写半截尾账本");

    let out = Command::new(std::env::current_exe().expect("当前测试 exe"))
        .arg("--exact")
        .arg("ledger_reopen_torn_child_checks_committed_prefix")
        .arg("--nocapture")
        .env(REOPEN_TORN_ENV, &path)
        .output()
        .expect("启动第二个测试进程");
    assert!(
        out.status.success(),
        "第二个进程读回半截尾账本失败：{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let report = scan_lines(&fs::read(&path).expect("父进程重读"));
    assert_eq!(report.records.len(), 1);
    assert_eq!(report.torn_tail_bytes, partial.len());
    assert_eq!(report.first_invalid_line, None);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn reliability_upgrade_rollback_keeps_old_version_with_real_dirs() {
    let root = scratch("upgrade-rollback");
    let target = root.join("plugin");
    let backup = root.join("plugin.old");
    let staged = root.join("new");
    fs::create_dir(&target).expect("旧版本目录");
    fs::create_dir(&staged).expect("新版本 staging");
    fs::write(target.join("version.txt"), b"1.0.0").expect("旧版本标记");
    fs::write(staged.join("version.txt"), b"2.0.0").expect("新版本标记");

    rename_with_retry(&target, &backup).expect("先把旧版本挪到备份位");
    fs::create_dir(&target).expect("用非空目录占位");
    fs::write(target.join("occupied"), b"x").expect("占位内容让目录落位失败");
    let failed = rename_with_retry(&staged, &target).expect_err("落位被占必须失败");
    fs::remove_dir_all(&target).expect("清掉占位");
    rename_with_retry(&backup, &target).expect("失败后从备份位回滚");

    assert_eq!(
        fs::read_to_string(target.join("version.txt")).expect("回滚后的版本"),
        "1.0.0",
        "旧版本必须逐字保留"
    );
    assert!(!target.join("version-new.txt").exists());

    let event = AuditEvent::PluginInstallFinished(PluginInstallFinished {
        op_id: 9,
        plugin_id: "com.demo".into(),
        version: "2.0.0".into(),
        upgrade: true,
        succeeded: false,
        detail: Some(failed.to_string()),
    });
    let line = event.encode_line(3001);
    let report = scan_lines(format!("{line}\n").as_bytes());
    assert_eq!(report.records.len(), 1);
    assert_eq!(json_text_field(&line, "event"), "plugin_install_finished");
    assert_eq!(json_text_field(&line, "operation"), "upgrade");
    assert_eq!(json_text_field(&line, "outcome"), "failed");

    let _ = fs::remove_dir_all(&root);
}

fn download_item(
    kind: rupix_lib::core::download::DownloadKind,
    id: &str,
    version: &str,
) -> rupix_lib::core::download::DownloadItem {
    rupix_lib::core::download::DownloadItem {
        kind,
        id: id.into(),
        name: format!("测试-{id}"),
        version: version.into(),
        purpose: "测试条目".into(),
        fields: Vec::new(),
        endpoints: Vec::new(),
        official: false,
        source: "测试订阅".into(),
        installed: false,
    }
}

#[test]
fn reliability_download_start_from_download_rejects_bad_endpoints_and_ids() {
    use rupix_lib::core::download::DownloadKind;
    use rupix_lib::decoders::install as dec_install;
    use rupix_lib::extensions::install as ext_install;

    let dec = download_item(DownloadKind::Decoder, "test-dec", "1.0.0");
    let plugin = download_item(DownloadKind::Plugin, "test.plugin", "1.0.0");
    for bad in [
        "file:///C:/secret/x.dll",
        "ftp://example.com/x.dll",
        "not-a-url",
    ] {
        assert!(
            dec_install::start_from_download(&dec, bad).is_err(),
            "解码器端点非法：{bad}"
        );
        assert!(
            ext_install::start_from_download(&plugin, bad).is_err(),
            "插件端点非法：{bad}"
        );
    }
    assert!(dec_install::start_from_download(&plugin, "https://example.com/x.zip").is_err());
    assert!(ext_install::start_from_download(&dec, "https://example.com/x.zip").is_err());
    let traversal = download_item(DownloadKind::Decoder, "../evil", "1.0.0");
    assert!(dec_install::start_from_download(&traversal, "https://example.com/x.dll").is_err());
    assert!(ext_install::start_from_download(
        &download_item(DownloadKind::Plugin, "../evil", "1.0.0"),
        "https://example.com/x.zip"
    )
    .is_err());
    assert!(dec_install::poll().is_none());
    assert!(ext_install::poll().is_none());
}

/// 与生产一致的离线包落点：`<exe>/docs/<id>_<version>.zip`（远程连不上时回退读取）。
fn write_docs_package(name: &str, bytes: &[u8]) -> PathBuf {
    let docs = rupix_lib::core::paths::docs_dir().expect("docs 目录");
    fs::create_dir_all(&docs).expect("建测试 docs 目录");
    let path = docs.join(name);
    fs::write(&path, bytes).expect("写离线包");
    path
}

fn unreachable_endpoint(name: &str) -> String {
    format!("http://127.0.0.1:1/{name}")
}

fn plugin_zip(id: &str, version: &str, payload: &[u8]) -> Vec<u8> {
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;
    let manifest = format!(
        r#"{{"schema":1,"id":"{id}","name":"测试插件","version":"{version}","protocol":1,"min_host":"0.0.1","kind":"command","entry":"x.exe","capabilities":[],"platforms":["windows-x64"]}}"#
    );
    let mut buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("manifest.json", opts).expect("zip manifest");
        zw.write_all(manifest.as_bytes()).expect("write manifest");
        zw.start_file("x.exe", opts).expect("zip exe");
        zw.write_all(payload).expect("write payload");
        zw.finish().expect("finish zip");
    }
    buf.into_inner()
}

#[test]
fn reliability_extension_download_installs_upgrades_and_keeps_old_version_on_failure() {
    use rupix_lib::core::download::DownloadKind;
    use rupix_lib::extensions::install as ext_install;
    use rupix_lib::platform::oplog::recent_records;

    let id = format!("com.example.dl-{}", std::process::id());
    let root = rupix_lib::core::paths::plugin_dir().expect("插件根目录");
    let dest = root.join(&id);
    let _ = fs::remove_dir_all(&dest);

    let wait_outcome = || -> ext_install::Outcome {
        for _ in 0..400 {
            if let Some(out) = ext_install::poll() {
                return out;
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("插件下载安装 10 秒内未回投终态");
    };

    let name1 = format!("{id}_1.0.0.zip");
    let _p1 = write_docs_package(&name1, &plugin_zip(&id, "1.0.0", b"v1-payload"));
    let item1 = download_item(DownloadKind::Plugin, &id, "1.0.0");
    ext_install::start_from_download(&item1, &unreachable_endpoint(&name1)).expect("发起 v1 安装");
    let out1 = wait_outcome();
    assert!(out1.result.is_ok(), "v1 安装应成功：{:?}", out1.result);
    assert_eq!(
        fs::read(dest.join("x.exe")).expect("v1 入口"),
        b"v1-payload"
    );

    let name2 = format!("{id}_2.0.0.zip");
    let _p2 = write_docs_package(&name2, &plugin_zip(&id, "2.0.0", b"v2-payload"));
    let item2 = download_item(DownloadKind::Plugin, &id, "2.0.0");
    ext_install::start_from_download(&item2, &unreachable_endpoint(&name2)).expect("发起 v2 升级");
    let out2 = wait_outcome();
    assert!(out2.result.is_ok(), "v2 升级应成功：{:?}", out2.result);
    assert_eq!(
        fs::read(dest.join("x.exe")).expect("v2 入口"),
        b"v2-payload"
    );

    let name_bad = format!("{id}_3.0.0.zip");
    let _p_bad = write_docs_package(&name_bad, b"not a zip");
    let item_bad = download_item(DownloadKind::Plugin, &id, "3.0.0");
    ext_install::start_from_download(&item_bad, &unreachable_endpoint(&name_bad))
        .expect("发起坏包安装");
    let out_bad = wait_outcome();
    assert!(out_bad.result.is_err(), "坏包必须失败");
    assert_eq!(
        fs::read(dest.join("x.exe")).expect("旧版本逐字保留"),
        b"v2-payload",
        "失败保旧，不自动覆盖"
    );
    let _ = fs::remove_file(_p1);
    let _ = fs::remove_file(_p2);
    let _ = fs::remove_file(_p_bad);

    let records = recent_records(200).expect("读账本");
    assert!(
        records
            .iter()
            .any(|l| l.contains("\"event\":\"plugin_install_finished\"")
                && l.contains(&format!("\"plugin_id\":\"{id}\""))
                && l.contains("\"outcome\":\"succeeded\"")
                && l.contains("\"version\":\"2.0.0\"")),
        "升级提交必须留下 plugin_install_finished 成功事实"
    );
    assert!(
        records
            .iter()
            .any(|l| l.contains("\"event\":\"plugin_install_finished\"")
                && l.contains(&format!("\"plugin_id\":\"{id}\""))
                && l.contains("\"outcome\":\"failed\"")),
        "失败也必须留下 plugin_install_finished 事实"
    );
    let _ = fs::remove_dir_all(&dest);
}

#[test]
fn reliability_decoder_download_failure_preserves_old_dll() {
    use rupix_lib::core::download::DownloadKind;
    use rupix_lib::decoders::install as dec_install;
    use std::os::windows::fs::OpenOptionsExt;

    let id = format!("test-dl-reject-{}", std::process::id());
    let dir = rupix_lib::core::paths::docs_dir()
        .expect("docs 目录")
        .parent()
        .expect("exe 目录")
        .join("decoders");
    fs::create_dir_all(&dir).expect("解码器目录");
    let target = dir.join(format!("{id}_1.0.0.dll"));
    fs::write(&target, b"OLD-DLL").expect("占位旧 DLL");
    let hold = OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(&target)
        .expect("占用旧 DLL");

    let name = format!("{id}_1.0.0.dll");
    let pkg = write_docs_package(&name, b"not a decoder dll");
    let item = download_item(DownloadKind::Decoder, &id, "1.0.0");
    dec_install::start_from_download(&item, &unreachable_endpoint(&name)).expect("发起解码器安装");
    let mut out = None;
    for _ in 0..400 {
        if let Some(o) = dec_install::poll() {
            out = Some(o);
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    drop(hold);
    let out = out.expect("解码器安装 10 秒内未回投终态");
    assert!(out.result.is_err(), "坏 DLL 必须被自述校验拒绝");
    assert!(
        out.result
            .as_ref()
            .err()
            .is_some_and(|e| e.contains("自述")),
        "拒绝理由应指向包自述，而不是目录占用：{:?}",
        out.result
    );
    assert_eq!(fs::read(&target).expect("旧 DLL 逐字保留"), b"OLD-DLL");
    assert!(
        !target.with_extension("dll.old").exists(),
        "验不过不许留 .old"
    );
    let _ = fs::remove_file(&pkg);
    let _ = fs::remove_file(&target);
}

#[test]
fn reliability_host_update_needs_explicit_confirm_and_writes_host_update_ledger() {
    use rupix_lib::core::download::DownloadKind;
    use rupix_lib::core::update::{self, Request};
    use rupix_lib::runtime::update as host_runtime;
    use rupix_lib::ui::settings::{
        dispatch_download, download_signals, host_confirm, DownloadCommand,
    };

    let dl = download_signals();
    let host_ep = "https://gitee.com/qiuzongman/RuPix/releases/download/0.9.9/RuPix_0.9.9.zip";
    let mut item = download_item(DownloadKind::Host, "rupix", "0.9.9");
    item.endpoints = vec![rupix_lib::core::download::DownloadEndpoint {
        label: "RuPix 更新(Gitee)".into(),
        mirror: Some("gitee".into()),
        subscription: "official-gitee".into(),
        url: host_ep.into(),
        name: String::new(),
        purpose: String::new(),
        fields: Vec::new(),
    }];
    dl.set_subscriptions(&[], &rupix_lib::core::download::InstalledSet::default());

    // 第一下只进入确认态，不投递任何更新请求。
    host_confirm(&item, 0);
    assert!(dl.host_confirm.get().is_some(), "第一下应进入二步确认");
    assert!(update::take_request().is_none(), "未确认前不得发起本体更新");

    dispatch_download(DownloadCommand::ApplyHostUpdate(host_ep.into()), dl)
        .expect("确认后应投递更新请求");
    let Some(Request::Download(plan)) = update::take_request() else {
        panic!("确认后应投递 Request::Download(Plan)");
    };
    assert_eq!(plan.urls[0], host_ep, "Plan 必须带上选中的 endpoint");

    // 用非官方包地址跑一次真 runtime 提交路径，失败时不得覆盖 rupix.exe 且要写账本事实。
    let bad = rupix_lib::core::update::Plan {
        version: "0.9.9".into(),
        notes: "host ledger probe".into(),
        urls: ["https://evil.example/RuPix_0.9.9.zip".into(), String::new()],
    };
    host_runtime::start_download(&bad).expect("runtime 应受理下载任务");
    let mut found = None;
    for _ in 0..200 {
        let records = recent_records(200).expect("读账本");
        found = records.into_iter().rev().find(|line| {
            line.contains("\"event\":\"host_action\"")
                && line.contains("\"action\":\"host_update\"")
                && line.contains("host ledger probe")
        });
        if found.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    let line = found.expect("本体更新提交/失败必须写 host_update 账本事实");
    assert!(
        line.contains("\"outcome\":\"failed\""),
        "拒绝非官方包应记 failed：{line}"
    );
    assert!(
        json_text_field(&line, "action") == "host_update",
        "新增编码不得改动旧 HostActionKind 编码"
    );
}

#[test]
fn reliability_failed_online_subscription_never_pollutes_existing_list() {
    use rupix_lib::core::config::Config;
    use rupix_lib::core::subscription::parse as parse_subscription;
    use rupix_lib::extensions::remote::SubscriptionStore;
    use rupix_lib::ui::settings::{add_custom_subscription, DownloadSignals};

    let existing = "https://known.example/subscription.json";
    let broken = "https://broken.example/subscription.json";
    let mut cfg = Config::default();
    add_custom_subscription(&mut cfg, existing).expect("预置既有订阅");

    let invalid = "not a subscription";
    assert!(parse_subscription(invalid).is_err(), "坏 JSON 必然解析失败");
    assert!(
        !DownloadSignals::commit_custom_refresh_result(
            &mut cfg,
            Some(broken.into()),
            broken,
            &Err(invalid.into())
        ),
        "解析失败必须拒绝提交"
    );
    assert_eq!(cfg.subscription_custom, vec![existing], "既有列表不受影响");
    assert_eq!(SubscriptionStore::custom_sources(&cfg).len(), 1);

    let valid = r#"{
      "schema": 2, "id": "community", "label": "社区订阅", "official": false,
      "updated": "2026-12-22",
      "items": [
        {"type":"decoder","effect":"install_decoder_dll","id":"dec","name":"D","version":"1.0.0","abi":5,"purpose":"P","url":"https://community.example/d.zip"}
      ]
    }"#;
    let sub = parse_subscription(valid).expect("合法 v2 订阅");
    assert!(DownloadSignals::commit_custom_refresh_result(
        &mut cfg,
        Some(broken.into()),
        broken,
        &Ok(sub)
    ));
    assert_eq!(cfg.subscription_custom, vec![existing, broken]);
    assert_eq!(SubscriptionStore::custom_sources(&cfg).len(), 2);
}
