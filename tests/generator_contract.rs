//! 生成能力最小纵切的公开契约测试。
//!
//! 这些用例只走宿主纯逻辑与模块适配，不起进程、不建窗、不写用户目录。

use std::path::PathBuf;

use rupix_lib::cli;
use rupix_lib::core::action::{
    ActionMode, ActionSpec, InputSpec, InputType, OutputSpec, OutputType, ParamSpec, ParamType,
};
use rupix_lib::core::ext::Manifest;
use rupix_lib::core::ext_protocol::ReadyBlock;
use rupix_lib::core::generator::{
    analyze_input, check_runtime, validate_candidate, CandidateCarrier, CandidateFormat,
    CandidateImage, ExecutionState, GeneratorAction, GeneratorErrorKind, ImageAnalysis,
    ResourceBudget, Rollback, SaveMode, SavePlan, SaveRequest, SaveStep,
};
use rupix_lib::extensions::generator::{
    commit_save_plan, headless_complete, run_local_generator, LocalGeneratorRequest,
};
use rupix_lib::extensions::run::{ActionBinding, ActionInvocation, JobOutput};
use rupix_lib::extensions::Extension;
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
};

fn generator_spec() -> ActionSpec {
    ActionSpec {
        id: "gen.demo.draw".into(),
        version: 1,
        title: "绘制示例".into(),
        description: "用脚本与提示词绘制候选图".into(),
        mode: ActionMode::Once,
        params: vec![
            ParamSpec {
                key: "script".into(),
                label: "绘制脚本".into(),
                ty: ParamType::Text,
                required: true,
                default: None,
                min: None,
                max: None,
                choices: Vec::new(),
            },
            ParamSpec {
                key: "prompt".into(),
                label: "提示词".into(),
                ty: ParamType::Text,
                required: false,
                default: None,
                min: None,
                max: None,
                choices: Vec::new(),
            },
            ParamSpec {
                key: "seed".into(),
                label: "随机种子".into(),
                ty: ParamType::Int,
                required: false,
                default: None,
                min: Some(0),
                max: Some(99),
                choices: Vec::new(),
            },
        ],
        inputs: vec![InputSpec {
            name: "source".into(),
            ty: InputType::ImageRgba8,
            required: false,
            max_pixels: Some(8_000_000),
            max_bytes: None,
        }],
        outputs: vec![OutputSpec {
            ty: OutputType::Image,
            required: true,
            multiple: false,
            max_pixels: Some(8_000_000),
            max_bytes: Some(4 * 1024 * 1024),
            media_type: "image/png".into(),
        }],
    }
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

fn png_candidate(bytes: Vec<u8>) -> CandidateImage {
    CandidateImage {
        resource_id: "gen.demo.draw:png-1".into(),
        generation: 3,
        format: CandidateFormat::Png,
        carrier: CandidateCarrier::Inline,
        width: 2,
        height: 1,
        declared_alpha: Some(true),
        bytes,
    }
}

fn image_fixture() -> rupix_lib::core::generator::GeneratedImage {
    let rgba = vec![255, 0, 0, 255, 0, 0, 255, 128];
    validate_candidate(
        &png_candidate(rgba_png(2, 1, &rgba)),
        budget(),
        ExecutionState::running(),
    )
    .expect("合法 PNG 候选")
}

#[test]
fn generator_descriptor_drives_script_prompt_source_and_tool_schema() {
    let action = GeneratorAction::from_spec(generator_spec()).expect("合法生成动作");
    assert_eq!(action.script_param(), "script");
    assert_eq!(action.prompt_param(), Some("prompt"));
    assert_eq!(action.source_input(), Some("source"));
    assert_eq!(action.image_output(), "image");
    assert_eq!(action.arg_keys(), vec!["script", "prompt", "seed"]);

    let schema = rupix_lib::core::json::parse(&action.tool_schema_json()).expect("工具 schema");
    let props = match schema.get("properties") {
        Some(rupix_lib::core::json::Value::Obj(entries)) => entries,
        _ => panic!("properties 必须是对象"),
    };
    let keys: Vec<&str> = props.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(keys, vec!["script", "prompt", "seed"]);
}

#[test]
fn generator_descriptor_without_text_or_image_output_is_rejected() {
    let mut spec = generator_spec();
    spec.params.clear();
    let err = GeneratorAction::from_spec(spec).expect_err("没有脚本或提示词必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::InvalidRequest);

    let mut spec = generator_spec();
    spec.outputs.clear();
    let err = GeneratorAction::from_spec(spec).expect_err("没有图片候选输出必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::Unsupported);
}

#[test]
fn png_candidate_reports_dimensions_alpha_generation_and_byte_count() {
    let png = rgba_png(2, 1, &[255, 0, 0, 255, 0, 0, 255, 128]);
    let validated = validate_candidate(
        &png_candidate(png.clone()),
        budget(),
        ExecutionState::running(),
    )
    .expect("合法 PNG 候选");
    assert_eq!(validated.resource_id, "gen.demo.draw:png-1");
    assert_eq!(validated.generation, 3);
    assert_eq!(validated.width, 2);
    assert_eq!(validated.height, 1);
    assert!(validated.has_alpha);
    assert_eq!(validated.byte_len, 8);
    assert_eq!(validated.rgba.len(), 8);
}

#[test]
fn rgba_candidate_length_must_match_its_dimensions() {
    let candidate = CandidateImage {
        resource_id: "gen.demo.draw:raw-1".into(),
        generation: 1,
        format: CandidateFormat::Rgba8,
        carrier: CandidateCarrier::Inline,
        width: 2,
        height: 1,
        declared_alpha: None,
        bytes: vec![0; 7],
    };
    let err = validate_candidate(&candidate, budget(), ExecutionState::running())
        .expect_err("RGBA8 字节数必须等于宽×高×4");
    assert_eq!(err.kind, GeneratorErrorKind::BadFormat);
}

#[test]
fn broken_png_budget_timeout_and_cancel_are_distinct_failures() {
    let mut broken = png_candidate(vec![0x89, b'P', b'N', b'G']);
    broken.bytes = b"not a png".to_vec();
    let err = validate_candidate(&broken, budget(), ExecutionState::running())
        .expect_err("坏格式必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::BadFormat);

    let small = ResourceBudget {
        max_bytes: 4,
        ..budget()
    };
    let err = validate_candidate(
        &png_candidate(rgba_png(2, 1, &[0; 8])),
        small,
        ExecutionState::running(),
    )
    .expect_err("超字节预算必须拒绝");
    assert_eq!(err.kind, GeneratorErrorKind::BudgetExceeded);

    let err = check_runtime(
        ExecutionState {
            elapsed_ms: 30_000,
            cancelled: false,
        },
        budget(),
    )
    .expect_err("超时必须是终态");
    assert_eq!(err.kind, GeneratorErrorKind::Timeout);
    assert_eq!(err.code(), "timeout");

    let err = check_runtime(
        ExecutionState {
            elapsed_ms: 30_000,
            cancelled: true,
        },
        budget(),
    )
    .expect_err("取消优先于迟到超时");
    assert_eq!(err.kind, GeneratorErrorKind::Cancelled);
    assert_eq!(err.code(), "cancelled");
}

#[test]
fn new_file_save_is_default_and_never_overwrites_without_consent() {
    let image = image_fixture();
    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-contract-save");
    let target = dir.join("out.png");

    let occupied = SaveRequest {
        target: target.clone(),
        mode: SaveMode::NewFile,
        target_exists: true,
    };
    let err = image
        .save_plan(&occupied)
        .expect_err("默认不得覆盖已有文件");
    assert_eq!(err.kind, GeneratorErrorKind::AlreadyExists);

    let fresh = SaveRequest {
        target: target.clone(),
        mode: SaveMode::NewFile,
        target_exists: false,
    };
    let plan = image.save_plan(&fresh).expect("新文件计划");
    assert_eq!(plan.mode, SaveMode::NewFile);
    assert_eq!(plan.target, target);
    assert_eq!(plan.temp.parent(), Some(dir.as_path()));
    assert_eq!(plan.backup, None);
    assert_eq!(plan.failure, Rollback::RemoveTemp);
    assert!(!plan.steps.contains(&SaveStep::MoveTargetToBackup));
    assert!(!target.exists(), "纯计划不得真的写用户目录");
}

#[test]
fn explicit_overwrite_plan_keeps_old_file_on_failure() {
    let image = image_fixture();
    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-contract-save");
    let target = dir.join("overwrite.png");
    let request = SaveRequest {
        target: target.clone(),
        mode: SaveMode::ExplicitOverwrite,
        target_exists: true,
    };

    let plan = image.save_plan(&request).expect("显式覆盖计划");
    let backup = plan.backup.as_ref().expect("覆盖必须有旧文件备份位");
    assert_eq!(plan.temp.parent(), Some(dir.as_path()));
    assert_eq!(backup.parent(), Some(dir.as_path()));
    assert_eq!(plan.failure, Rollback::RestoreBackup);
    let move_at = plan
        .steps
        .iter()
        .position(|s| *s == SaveStep::MoveTargetToBackup)
        .expect("必须先备份旧文件");
    let commit_at = plan
        .steps
        .iter()
        .position(|s| *s == SaveStep::RenameTempToTarget)
        .expect("再原子提交新文件");
    let verify_at = plan
        .steps
        .iter()
        .position(|s| *s == SaveStep::VerifyTemp)
        .expect("提交前必须验证临时文件");
    assert!(verify_at < move_at && move_at < commit_at);
    assert!(!target.exists(), "纯计划不得真的写用户目录");
}

#[test]
fn validated_image_can_be_reused_as_rgba8_action_input() {
    let image = image_fixture();
    let input = image.as_input("source").expect("校验通过才能成为输入");
    assert_eq!(input.kind, InputType::ImageRgba8);
    assert_eq!(input.name, "source");
    assert_eq!(input.resource_id, image.resource_id);
    assert_eq!(input.generation, image.generation);
    assert_eq!(input.rgba, image.rgba);
}

fn invocation_with_ready_image() -> ActionInvocation {
    let manifest = Manifest::parse(
        r#"{"schema":1,"id":"gen.host","name":"生成器夹具","version":"1.0.0",
            "protocol":1,"min_host":"0.0.1","kind":"command","entry":"x.exe",
            "capabilities":[],"platforms":["windows-x64"]}"#,
    )
    .expect("夹具清单");
    let extension = Extension {
        manifest,
        dir: PathBuf::new(),
        enabled: true,
        blocked: false,
        isolated: false,
        command_id: None,
        display_name: "生成器夹具".into(),
        package_name: "生成器夹具".into(),
        run_key: "gen.host".into(),
    };
    ActionInvocation {
        binding: ActionBinding {
            spec: generator_spec(),
            extension,
            legacy: false,
            supported: true,
            unsupported_reason: None,
        },
        values: Vec::new(),
        output: JobOutput::Text {
            text: String::new(),
            outputs: vec![ReadyBlock::Image {
                title: None,
                width: 2,
                height: 1,
                rgba: vec![255, 0, 0, 255, 0, 0, 255, 128],
            }],
            output_error: None,
            copied: false,
            open_url: None,
            open_image: None,
        },
    }
}

#[test]
fn headless_adapter_turns_ready_image_blocks_into_validated_resources() {
    let invocation = invocation_with_ready_image();
    let completion = headless_complete(&invocation, budget(), ExecutionState::running())
        .expect("无窗口适配应产出候选资源");
    assert_eq!(completion.action_id, "gen.demo.draw");
    assert_eq!(completion.images.len(), 1);
    assert_eq!(completion.images[0].width, 2);
    assert_eq!(completion.images[0].generation, 1);
    assert!(completion.images[0].has_alpha);
}

fn generate_argv(extra: &[&str]) -> Vec<String> {
    let mut v = vec![
        "rupix.exe".to_string(),
        "--generate".to_string(),
        "gen.exe".to_string(),
        "--output".to_string(),
        "out.png".to_string(),
    ];
    v.extend(extra.iter().map(|s| s.to_string()));
    v
}

#[test]
fn generate_cli_parses_template_options_and_bypasses_gui_gate() {
    let a = cli::parse(&generate_argv(&[
        "--width",
        "32",
        "--height",
        "16",
        "--scheme",
        "ocean",
        "--overwrite",
        "--analyze",
    ]));
    let g = a.generate.as_ref().expect("generate 请求");
    assert_eq!(g.entry, PathBuf::from("gen.exe"));
    assert_eq!(g.output, PathBuf::from("out.png"));
    assert_eq!(g.width, 32);
    assert_eq!(g.height, 16);
    assert_eq!(g.scheme, "ocean");
    assert!(g.overwrite && g.analyze);
    assert!(a.unknown.is_empty());
    assert!(cli::is_headless(&a));
    assert!(!cli::needs_instance_gate(&a));
}

#[test]
fn generate_cli_without_output_is_flagged_but_not_built() {
    let a = cli::parse(&[
        "rupix.exe".to_string(),
        "--generate".to_string(),
        "gen.exe".to_string(),
    ]);
    assert!(a.generate_flag);
    assert!(a.generate.is_none());
}

#[test]
fn validated_image_feeds_a_host_analysis_action() {
    let image = image_fixture();
    let input = image.as_input("source").expect("校验后的输入");
    let analysis: ImageAnalysis = analyze_input(&input);
    assert_eq!(analysis.width, 2);
    assert_eq!(analysis.height, 1);
    assert_eq!(analysis.pixels, 2);
    assert_eq!(analysis.alpha_pixels, 1);
    assert_eq!(
        analysis.checksum,
        image.rgba.iter().map(|b| *b as u64).sum::<u64>()
    );
}

#[test]
fn commit_save_plan_writes_new_file_and_explicit_overwrite() {
    use std::fs;

    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-contract-commit");
    fs::create_dir_all(&dir).expect("临时目录");

    let fresh = dir.join("fresh.png");
    let _ = fs::remove_file(&fresh);
    let payload = b"new-png-bytes";
    let plan = image_fixture()
        .save_plan(&SaveRequest {
            target: fresh.clone(),
            mode: SaveMode::NewFile,
            target_exists: false,
        })
        .expect("新文件计划");
    let saved = commit_save_plan(&plan, payload).expect("真实提交");
    assert_eq!(saved.path, fresh);
    assert_eq!(saved.bytes, payload.len() as u64);
    assert!(!saved.replaced);
    assert_eq!(fs::read(&fresh).expect("新文件内容"), payload);

    let occupied = dir.join("occupied.png");
    fs::write(&occupied, b"old").expect("旧文件");
    let plan = image_fixture()
        .save_plan(&SaveRequest {
            target: occupied.clone(),
            mode: SaveMode::ExplicitOverwrite,
            target_exists: true,
        })
        .expect("覆盖计划");
    let backup = plan.backup.clone().expect("备份位");
    let saved = commit_save_plan(&plan, payload).expect("覆盖提交");
    assert!(saved.replaced);
    assert_eq!(fs::read(&occupied).expect("新内容"), payload);
    assert!(!backup.exists(), "成功后备份应被清理");
}

#[test]
fn run_local_generator_rejects_missing_entry() {
    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-contract-process");
    let req = LocalGeneratorRequest {
        entry: dir.join("missing.exe"),
        cwd: dir,
        action_id: "sdk-template-generate.checkerboard".into(),
        protocol: 2,
        args: Vec::new(),
    };
    let err = run_local_generator(&req, budget()).expect_err("不存在的 exe 必须明确失败");
    assert_eq!(err.kind, GeneratorErrorKind::InvalidRequest);
}

#[test]
fn explicit_overwrite_failure_keeps_preexisting_backup_and_target() {
    use std::fs;

    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-backup-preserve");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("临时目录");
    let target = dir.join("target");
    fs::create_dir_all(&target).expect("旧目标目录");
    let backup = target.join("old.bak");
    let sentinel = b"preexisting-backup";
    fs::write(&backup, sentinel).expect("既有旧备份");
    let temp = dir.join("temp.png");
    let plan = SavePlan {
        source_id: "gen.demo.draw".into(),
        source_generation: 1,
        target: target.clone(),
        temp: temp.clone(),
        backup: Some(backup.clone()),
        mode: SaveMode::ExplicitOverwrite,
        steps: vec![
            SaveStep::WriteTemp,
            SaveStep::VerifyTemp,
            SaveStep::MoveTargetToBackup,
            SaveStep::RenameTempToTarget,
            SaveStep::RemoveBackup,
        ],
        failure: Rollback::RestoreBackup,
    };

    let err = commit_save_plan(&plan, b"new bytes").expect_err("目标目录不能被文件替换");
    assert!(!err.detail.is_empty());
    assert!(backup.exists(), "失败不得先删掉调用方已有的旧备份");
    assert_eq!(
        fs::read(&backup).expect("旧备份内容"),
        sentinel,
        "旧备份必须逐字节保住"
    );
    assert!(target.exists(), "旧目标仍在");
    assert!(!temp.exists(), "失败路径必须清掉临时件");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn local_generator_connect_timeout_leaves_no_hanging_accept_pipe() {
    use std::fs;

    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-accept-wake");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("临时目录");
    let entry = dir.join("never-connect.cmd");
    fs::write(&entry, "@echo off\r\nrem never connects to the pipe\r\n").expect("入口脚本");

    let action_id = format!("aud.p106.accept.{}", std::process::id());
    let req = LocalGeneratorRequest {
        entry,
        cwd: dir.clone(),
        action_id: action_id.clone(),
        protocol: 2,
        args: Vec::new(),
    };
    let err = run_local_generator(
        &req,
        ResourceBudget {
            timeout_ms: 900,
            ..budget()
        },
    )
    .expect_err("不连接的子进程必须超时");
    assert_eq!(err.kind, GeneratorErrorKind::Timeout);

    let safe: String = action_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    for seq in 0..128u32 {
        let name = format!(
            "{}{}-gen-{}-{}",
            rupix_lib::platform::pipe::NAME_PREFIX,
            std::process::id(),
            safe,
            seq
        );
        assert!(
            !rupix_lib::platform::pipe::wake_accept(&name),
            "连接超时后 accept 线程还挂在监听管道上（seq={seq}），句柄与线程泄漏"
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn local_generator_timeout_kills_descendants_through_job_object() {
    use std::fs;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-job-tree");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("临时目录");
    let entry = dir.join("hang-with-grandchild.cmd");
    let pid_file = dir.join("grandchild.pid");
    let pid_arg = pid_file.to_string_lossy().replace('\\', "/");
    let script = format!(
        "$p = Start-Process -FilePath cmd.exe -ArgumentList '/c','ping','-n','20','127.0.0.1' -PassThru -WindowStyle Hidden; [IO.File]::WriteAllText('{pid_arg}', [string]$p.Id); Start-Sleep -Seconds 8"
    );
    fs::write(
        &entry,
        format!("@echo off\r\npowershell -NoProfile -NonInteractive -Command \"{script}\"\r\n"),
    )
    .expect("入口脚本");

    let (tx, rx) = mpsc::channel();
    let pid_wait_file = pid_file.clone();
    let watcher = std::thread::spawn(move || {
        for _ in 0..120 {
            if let Ok(text) = fs::read_to_string(&pid_wait_file) {
                if let Ok(pid) = text.trim().parse::<u32>() {
                    let _ = tx.send(pid);
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });

    let req = LocalGeneratorRequest {
        entry,
        cwd: dir.clone(),
        action_id: format!("aud.p106.job.{}", std::process::id()),
        protocol: 2,
        args: Vec::new(),
    };
    let err = run_local_generator(
        &req,
        ResourceBudget {
            timeout_ms: 2_000,
            ..budget()
        },
    )
    .expect_err("不连接的子进程必须超时");
    assert_eq!(err.kind, GeneratorErrorKind::Timeout);

    let grandchild_pid = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("孙进程应写出 PID");
    let handle = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
            false,
            grandchild_pid,
        )
        .expect("终止前打开孙进程等待句柄")
    };
    let start = Instant::now();
    let waited = unsafe { WaitForSingleObject(handle, 3_000) };
    let elapsed = start.elapsed();
    let _ = unsafe { TerminateProcess(handle, 0) };
    let _ = unsafe { CloseHandle(handle) };
    let _ = watcher.join();
    let _ = fs::remove_dir_all(&dir);

    assert_eq!(
        waited, WAIT_OBJECT_0,
        "超时后只杀直接子进程会让孙进程残留（{elapsed:?} 内未退出）"
    );
}

#[test]
fn headless_generate_reports_invalid_entry_as_one_line_json() {
    let dir = rupix_lib::core::paths::test_scratch_root().join("generator-contract-headless");
    let req = cli::Generate {
        entry: dir.join("missing.exe"),
        output: dir.join("out.png"),
        action_id: "sdk-template-generate.checkerboard".into(),
        width: 32,
        height: 32,
        scheme: "mono".into(),
        overwrite: false,
        analyze: false,
    };
    let (code, line) = rupix_lib::headless::generate(&req);
    assert_eq!(code, 2);
    assert_eq!(line.lines().count(), 1);
    let v = rupix_lib::core::json::parse(&line).expect("稳定 JSON");
    assert_eq!(v.get("cmd").and_then(|x| x.as_str()), Some("generate"));
    assert_eq!(v.get("code").and_then(|x| x.as_i64()), Some(2));
}
