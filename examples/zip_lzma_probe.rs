//! E23 / m203 方案 C 的互操作探针：验证宿主的 `zip` crate（开 `lzma` feature 后）
//! 能读得动 7-Zip 产的 ZIP 方法号 14（LZMA）发布包，并把条目逐字节解回原件。
//!
//! 判据（m203 §三 第 2 步原文）：解出的字节与原件逐字节一致；读不动即方案 C 判死、
//! 回落方案 A（`-mx=9` deflate，宿主零改动）。用法：
//! `cargo run --release --example zip_lzma_probe -- <样本.zip> <原文件>`

use std::io::Read;

fn main() {
    let mut args = std::env::args().skip(1);
    let zip_path = args
        .next()
        .expect("用法: zip_lzma_probe <样本.zip> <原文件>");
    let origin_path = args
        .next()
        .expect("用法: zip_lzma_probe <样本.zip> <原文件>");

    let f = std::fs::File::open(&zip_path).expect("打开样本 zip");
    let mut archive = zip::ZipArchive::new(f).expect("读 zip 中央目录");
    println!("entries={}", archive.len());

    let origin = std::fs::read(&origin_path).expect("读原件");
    let mut matched = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).expect("打开条目");
        let name = entry.name().to_string();
        let method = entry.compression();
        println!(
            "entry[{i}] name={name} method={method:?} size={}",
            entry.size()
        );
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut buf).expect("解压条目");
        if buf == origin {
            matched += 1;
            println!("entry[{i}] 逐字节一致 ✓ ({} B)", buf.len());
        } else {
            println!(
                "entry[{i}] 与原件不一致！解出 {} B vs 原件 {} B",
                buf.len(),
                origin.len()
            );
            std::process::exit(1);
        }
    }
    if matched == 0 {
        println!("没有任何条目比对成功");
        std::process::exit(1);
    }
    println!("ok: LZMA(ZIP-14) 互操作通过，解出与原件逐字节一致");
}
