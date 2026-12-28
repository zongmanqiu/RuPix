//! 可靠性故障注入夹具：作为真子进程连宿主管道，按场景制造可复现的坏终态。
//!
//! 只用于测试；正常插件完全看不到这个文件。每个场景先完成握手（连管道、读请求），
//! 再决定是正常答复还是制造坏帧/挂起/丢失回包/取消 ACK。

use std::thread;
use std::time::{Duration, Instant};

use rupix_lib::platform::pipe::Connection;

fn option_value(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn response(protocol: u32, ok: bool, text: &str) -> String {
    format!(
        "{{\"protocol\":{protocol},\"ok\":{ok},\"text\":\"{text}\",\"outputs\":[{{\"type\":\"text\",\"text\":\"fault-plugin\"}}]}}"
    )
}

fn wait_cancel(conn: &mut Connection) {
    conn.write_frame(br#"{"event":"progress","completed":20,"total":100}"#)
        .expect("写进度事件");
    thread::sleep(Duration::from_millis(200));
    conn.write_frame(br#"{"event":"heartbeat","elapsed_ms":120}"#)
        .expect("写心跳事件，给宿主发送取消帧的机会");
    let frame = conn.read_frame().expect("读取消请求");
    let text = String::from_utf8_lossy(&frame);
    if !text.contains("cancel_request") {
        return;
    }
    conn.write_frame(br#"{"event":"cancel_ack","accepted":true}"#)
        .expect("写取消 ACK");
    thread::sleep(Duration::from_secs(5));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = args.first().cloned().unwrap_or_else(|| "ok".to_string());
    let pipe_name = option_value(&args, "--rupix-pipe").expect("宿主必须给 --rupix-pipe");
    let protocol = option_value(&args, "--rupix-protocol")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(2);

    let mut conn = Connection::connect(&pipe_name, 5_000).expect("连接宿主管道");
    let _request = conn.read_frame().expect("读取宿主请求");

    match scenario.as_str() {
        "ok" => conn
            .write_frame(response(protocol, true, "done").as_bytes())
            .expect("写正常响应"),
        "bad_json" => conn.write_frame(b"not json").expect("写坏 JSON 帧"),
        "truncated_json" => conn
            .write_frame(br#"{"protocol":2,"ok":true"#)
            .expect("写截断 JSON 帧"),
        "drop_reply" => {}
        "hang" => {
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(5) {
                std::hint::spin_loop();
            }
        }
        "wait_cancel" => wait_cancel(&mut conn),
        other => conn
            .write_frame(response(protocol, false, other).as_bytes())
            .expect("写未知场景拒绝帧"),
    }
}
