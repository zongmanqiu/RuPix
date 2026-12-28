//! B-05 契约：动作结果按声明生成候选 ResourceRef，并只做窄链复用。
//!
//! 这里只测纯 API：不建窗、不起进程、不改设置。管线由调用方喂入 ActionResult，
//! 宿主保留资源身份与清理权；任何类型不符、失败、取消或越界都当场拒绝。

use rupix_lib::core::action::{
    ActionMode, ActionSpec, InputSpec, InputType, OutputSpec, OutputType,
};
use rupix_lib::core::generator::{CandidateFormat, GeneratedImage};
use rupix_lib::core::pipeline::{
    ActionPipeline, ActionResult, ActionStatus, PipelineError, PipelineStep, ResourceKind,
    ResourcePayload, ResourceRef, MAX_PIPELINE_STEPS,
};

fn spec(id: &str, inputs: Vec<InputSpec>, outputs: Vec<OutputSpec>) -> ActionSpec {
    ActionSpec {
        id: id.into(),
        version: 1,
        title: id.into(),
        description: String::new(),
        mode: ActionMode::Once,
        params: Vec::new(),
        inputs,
        outputs,
    }
}

fn out(ty: OutputType) -> OutputSpec {
    OutputSpec {
        ty,
        required: true,
        multiple: false,
        max_pixels: None,
        max_bytes: None,
        media_type: String::new(),
    }
}

fn input(name: &str, ty: InputType) -> InputSpec {
    InputSpec {
        name: name.into(),
        ty,
        required: true,
        max_pixels: None,
        max_bytes: None,
    }
}

#[test]
fn output_declarations_generate_candidate_resource_refs() {
    let spec = spec(
        "analyze.report",
        Vec::new(),
        vec![out(OutputType::Text), out(OutputType::Table)],
    );
    let result = ActionResult::from_outputs(
        "analyze.report",
        7,
        &spec,
        vec![
            ResourcePayload::Text("色阶摘要".into()),
            ResourcePayload::Table(vec![("R".into(), "128".into())]),
        ],
    )
    .expect("声明过的输出应生成资源引用");

    assert_eq!(result.status, ActionStatus::Ok);
    assert_eq!(result.outputs.len(), 2);
    assert_eq!(result.outputs[0].kind, ResourceKind::TextUtf8);
    assert_eq!(result.outputs[1].kind, ResourceKind::TableRows);
    assert!(result.outputs.iter().all(|r| r.candidate));
    assert!(result.outputs[0].id.contains("analyze.report"));
}

#[test]
fn pipeline_binds_text_to_text_and_rejects_type_mismatch() {
    let producer = spec("a.text", Vec::new(), vec![out(OutputType::Text)]);
    let consumer = spec(
        "b.consume",
        vec![input("report", InputType::TextUtf8)],
        vec![out(OutputType::Text)],
    );
    let mut pipeline = ActionPipeline::new();
    pipeline
        .push_step(&producer, PipelineStep::new("a.text"))
        .expect("第一步");
    pipeline
        .push_step(
            &consumer,
            PipelineStep::new("b.consume").bind(0, 0, "report"),
        )
        .expect("text -> text.utf8 是窄链允许的类型");
    pipeline
        .accept(
            ActionResult::from_outputs(
                "a.text",
                11,
                &producer,
                vec![ResourcePayload::Text("报告".into())],
            )
            .expect("结果"),
        )
        .expect("记录成功结果");
    let inputs = pipeline.inputs_for(1).expect("下一步输入");
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].name, "report");
    assert_eq!(inputs[0].resource.kind, ResourceKind::TextUtf8);

    let image_consumer = spec(
        "c.image",
        vec![input("image", InputType::ImageRgba8)],
        Vec::new(),
    );
    let err = pipeline
        .push_step(
            &image_consumer,
            PipelineStep::new("c.image").bind(1, 0, "image"),
        )
        .expect_err("text 输出不能当 image 输入");
    assert_eq!(err.code(), "type_mismatch");
}

#[test]
fn multiple_outputs_keep_distinct_candidate_ids_and_survive_accept() {
    let mut repeated = out(OutputType::Text);
    repeated.multiple = true;
    let producer = spec("multi.emit", Vec::new(), vec![repeated]);
    let result = ActionResult::from_outputs(
        "multi.emit",
        7,
        &producer,
        vec![
            ResourcePayload::Text("一".into()),
            ResourcePayload::Text("二".into()),
            ResourcePayload::Text("三".into()),
        ],
    )
    .expect("multiple 槽位必须收下全部候选");

    let ids: Vec<String> = result.outputs.iter().map(|r| r.id.clone()).collect();
    let unique: std::collections::BTreeSet<&String> = ids.iter().collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        unique.len(),
        3,
        "同一 multiple 槽位的候选 id 必须带序号：{ids:?}"
    );

    let mut pipeline = ActionPipeline::new();
    pipeline
        .push_step(&producer, PipelineStep::new("multi.emit"))
        .expect("第一步");
    pipeline.accept(result).expect("记录成功结果");
    assert_eq!(
        pipeline.candidates().len(),
        3,
        "accept 不得按重复 id 丢掉多值"
    );
}

#[test]
fn multiple_outputs_advance_to_the_next_declared_slot() {
    let mut repeated = out(OutputType::Text);
    repeated.multiple = true;
    let producer = spec(
        "multi.slots",
        Vec::new(),
        vec![repeated, out(OutputType::Table)],
    );
    let result = ActionResult::from_outputs(
        "multi.slots",
        8,
        &producer,
        vec![
            ResourcePayload::Text("一".into()),
            ResourcePayload::Text("二".into()),
            ResourcePayload::Table(vec![("R".into(), "128".into())]),
        ],
    )
    .expect("multiple 后应推进到下一个声明槽位");

    assert_eq!(result.outputs.len(), 3);
    assert_eq!(result.outputs[0].kind, ResourceKind::TextUtf8);
    assert_eq!(result.outputs[1].kind, ResourceKind::TextUtf8);
    assert_eq!(result.outputs[2].kind, ResourceKind::TableRows);
    assert_ne!(result.outputs[0].id, result.outputs[1].id);
}

#[test]
fn missing_required_output_is_rejected() {
    let producer = spec("required.output", Vec::new(), vec![out(OutputType::Text)]);
    let err = ActionResult::from_outputs("required.output", 9, &producer, Vec::new())
        .expect_err("必填输出缺项不能返回 Ok");
    assert_eq!(err.code(), "invalid_request");
}

#[test]
fn inputs_for_rejects_unbound_required_input() {
    let consumer = spec(
        "required.input",
        vec![input("report", InputType::TextUtf8)],
        Vec::new(),
    );
    let mut pipeline = ActionPipeline::new();
    pipeline
        .push_step(&consumer, PipelineStep::new("required.input"))
        .expect("声明合法的步骤");
    let err = pipeline
        .inputs_for(0)
        .expect_err("required 输入没有绑定不能返回 Ok");
    assert_eq!(err.code(), "invalid_request");
}

#[test]
fn generated_image_input_adapter_is_reused() {
    let image = GeneratedImage {
        resource_id: "gen.image".into(),
        generation: 3,
        format: CandidateFormat::Rgba8,
        width: 2,
        height: 2,
        has_alpha: true,
        byte_len: 16,
        rgba: vec![7; 16],
    };
    let resource = ResourceRef::from_generated_image(&image, "source").expect("宿主验证过的图片");
    assert_eq!(resource.kind, ResourceKind::ImageRgba8);
    assert_eq!(resource.id, "gen.image");
    assert_eq!(resource.generation, 3);
    assert_eq!(resource.width, Some(2));
    assert_eq!(resource.height, Some(2));
    assert!(resource.candidate);
}

#[test]
fn failure_and_cancellation_clear_candidate_resources() {
    let producer = spec("a.text", Vec::new(), vec![out(OutputType::Text)]);
    let consumer = spec(
        "b.consume",
        vec![input("report", InputType::TextUtf8)],
        Vec::new(),
    );
    let mut pipeline = ActionPipeline::new();
    pipeline
        .push_step(&producer, PipelineStep::new("a.text"))
        .expect("第一步");
    pipeline
        .push_step(
            &consumer,
            PipelineStep::new("b.consume").bind(0, 0, "report"),
        )
        .expect("第二步");
    pipeline
        .accept(
            ActionResult::from_outputs(
                "a.text",
                21,
                &producer,
                vec![ResourcePayload::Text("草稿".into())],
            )
            .expect("结果"),
        )
        .expect("成功结果");
    assert_eq!(pipeline.candidates().len(), 1);

    pipeline
        .accept(ActionResult::failed(
            "b.consume",
            22,
            ActionStatus::Cancelled,
            "用户取消",
        ))
        .expect("取消是闭合终态，不是管线 API 错误");
    assert!(pipeline.candidates().is_empty(), "取消不得留下候选资源");
}

#[test]
fn pipeline_is_bounded_and_linear() {
    let mut pipeline = ActionPipeline::new();
    for i in 0..MAX_PIPELINE_STEPS {
        let id = format!("chain.step{i}");
        let s = spec(&id, Vec::new(), Vec::new());
        pipeline
            .push_step(&s, PipelineStep::new(&id))
            .expect("额度内步骤");
    }
    let extra_id = "chain.overflow";
    let extra = spec(extra_id, Vec::new(), Vec::new());
    let err = pipeline
        .push_step(&extra, PipelineStep::new(extra_id))
        .expect_err("线性链必须有上限，不做无限循环");
    assert_eq!(err.code(), "limit_exceeded");

    let mut dup = ActionPipeline::new();
    let s = spec("dup.step", Vec::new(), Vec::new());
    dup.push_step(&s, PipelineStep::new("dup.step"))
        .expect("first");
    let err = dup
        .push_step(&s, PipelineStep::new("dup.step"))
        .expect_err("同链重复 id 会变成隐式循环");
    assert_eq!(err.code(), "invalid_request");
}

#[test]
fn wrong_action_result_is_not_attached_to_unrelated_step() {
    let producer = spec("a.text", Vec::new(), vec![out(OutputType::Text)]);
    let mut pipeline = ActionPipeline::new();
    pipeline
        .push_step(&producer, PipelineStep::new("a.text"))
        .expect("第一步");
    let err: PipelineError = pipeline
        .accept(ActionResult::failed(
            "other.action",
            31,
            ActionStatus::HostError,
            "别处失败",
        ))
        .expect_err("结果必须落到当前步骤");
    assert_eq!(err.code(), "invalid_request");
}
