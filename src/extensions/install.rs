//! 插件 ZIP 的后台下载与安装。
//!
//! 与解码器 `decoders::install` 同形：WinHTTP 在后台线程跑，UI 250 ms 轮询进度；
//! 落盘前**不校验清单指纹**（2026-11-02 用户口径），解压、读 manifest 核 `id`、再整体换目录。
//! 这里只碰文件系统，不写配置、不碰信号。
use std::sync::Mutex;

use crate::core::config::SourceId;
use crate::core::download::{DownloadItem, DownloadKind};

use super::AvailablePlugin;

const MAX_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug)]
pub struct Outcome {
    pub id: String,
    pub name: String,
    pub result: Result<(), String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub id: String,
    pub got: u64,
    pub total: u64,
}

impl Progress {
    pub fn percent(&self) -> u8 {
        if self.total == 0 {
            return 0;
        }
        ((self.got.min(self.total) * 100) / self.total) as u8
    }
}

struct Running {
    id: String,
    got: u64,
    total: u64,
}

#[derive(Default)]
struct Slot {
    running: Option<Running>,
    done: Option<Outcome>,
}

static SLOT: Mutex<Slot> = Mutex::new(Slot {
    running: None,
    done: None,
});

fn report(id: &str, got: u64) {
    let mut g = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = &mut g.running {
        if r.id == id {
            r.got = got.min(r.total);
        }
    }
}

pub fn progress() -> Option<Progress> {
    let g = SLOT.lock().unwrap_or_else(|e| e.into_inner());
    g.running.as_ref().map(|r| Progress {
        id: r.id.clone(),
        got: r.got,
        total: r.total,
    })
}

fn install_is_upgrade(root: &std::path::Path, id: &str) -> bool {
    root.join(id).exists()
}

pub fn start(e: &AvailablePlugin, src: SourceId) -> Result<(), String> {
    // 协议 / 宿主版本不满足：装了也跑不起来（清单允许列出，但入口必须拒）。
    if !e.compatible() {
        return Err("这一枚与当前宿主不兼容".to_string());
    }
    let url = e.download_url(src).map(str::to_string);
    let local = super::local_package_path(e).filter(|p| p.is_file());
    if url.is_none() && local.is_none() {
        return Err("这一枚在当前来源还没有发布地址".to_string());
    }
    let replace =
        crate::core::paths::plugin_dir().is_some_and(|root| install_is_upgrade(&root, &e.id));
    start_job(e.clone(), url, local, replace)
}

/// 从统一订阅目录的一枚插件条目发起安装：`<id>_<version>.zip`，
/// 校验 http/https 后复用现有 ZIP / manifest / 失败回滚与账本链路。
pub fn start_from_download(item: &DownloadItem, endpoint: &str) -> Result<(), String> {
    if item.kind != DownloadKind::Plugin {
        return Err("条目不是插件".into());
    }
    crate::core::ext::validate_id(&item.id)?;
    if item.version.is_empty()
        || item.version.len() > 64
        || item.version.contains("..")
        || !item
            .version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!("插件版本不合法：{}", item.version));
    }
    crate::core::subscription::safe_url(endpoint)?;
    let replace =
        crate::core::paths::plugin_dir().is_some_and(|root| install_is_upgrade(&root, &item.id));
    let local = crate::core::paths::docs_dir()
        .map(|docs| docs.join(format!("{}_{}.zip", item.id, item.version)))
        .filter(|p| p.is_file());
    let entry = AvailablePlugin {
        id: item.id.clone(),
        name: item.name.clone(),
        version: item.version.clone(),
        protocol: crate::core::ext::PROTOCOL_VERSION,
        min_host: String::new(),
        kind: crate::core::ext::Kind::Command,
        description: item.purpose.clone(),
        file: format!("{}_{}.zip", item.id, item.version),
        size: 0,
        capabilities: Vec::new(),
        released: String::new(),
        author: String::new(),
        license: String::new(),
        urls: std::collections::HashMap::new(),
        custom_url: String::new(),
        source_label: item.source.clone(),
        installed: item.installed,
    };
    start_job(entry, Some(endpoint.to_string()), local, replace)
}

fn start_job(
    entry: AvailablePlugin,
    url: Option<String>,
    local: Option<std::path::PathBuf>,
    replace: bool,
) -> Result<(), String> {
    {
        let mut g = SLOT.lock().unwrap_or_else(|x| x.into_inner());
        if let Some(r) = &g.running {
            return Err(format!("正在下载「{}」，等它完成", r.id));
        }
        g.running = Some(Running {
            id: entry.id.clone(),
            got: 0,
            total: entry.size,
        });
    }
    let job = entry;
    std::thread::Builder::new()
        .name("plugin-install".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (|| {
                    let bytes = match &url {
                        Some(url) => {
                            match crate::platform::http::get_with_progress(url, MAX_BYTES, |got| {
                                report(&job.id, got)
                            }) {
                                Ok(bytes) => bytes,
                                // 本地已有同版本包时允许离线安装；远程 404 不再把用户卡死。
                                Err(_) => match &local {
                                    Some(path) => std::fs::read(path)
                                        .map_err(|e| format!("读本地插件包失败：{e}"))?,
                                    None => return Err("联网下载失败".to_string()),
                                },
                            }
                        }
                        None => match &local {
                            Some(path) => {
                                std::fs::read(path).map_err(|e| format!("读本地插件包失败：{e}"))?
                            }
                            None => return Err("没有可用的下载地址".to_string()),
                        },
                    };
                    super::install_bytes(&bytes, &job, replace)
                })()
            }))
            .unwrap_or_else(|_| Err("安装线程异常退出（已隔离，目录未改动）".to_string()));
            let mut g = SLOT.lock().unwrap_or_else(|x| x.into_inner());
            g.running = None;
            g.done = Some(Outcome {
                id: job.id,
                name: job.name,
                result,
            });
        })
        .map_err(|e| {
            SLOT.lock().unwrap_or_else(|x| x.into_inner()).running = None;
            format!("起不来下载线程：{e}")
        })?;
    Ok(())
}

pub fn poll() -> Option<Outcome> {
    let mut g = SLOT.lock().unwrap_or_else(|x| x.into_inner());
    g.done.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_operation_follows_destination_existence() {
        let root = crate::core::paths::test_scratch_root().join("install-operation");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("临时插件根");
        assert!(
            !install_is_upgrade(&root, "fresh.plugin"),
            "目标不存在时必须是首次安装"
        );
        std::fs::create_dir_all(root.join("present.plugin")).expect("已装插件目录");
        assert!(
            install_is_upgrade(&root, "present.plugin"),
            "目标存在时必须是升级"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn percent_clamps_and_handles_zero_total() {
        let p = Progress {
            id: "a".into(),
            got: 150,
            total: 100,
        };
        assert_eq!(p.percent(), 100);
        let z = Progress {
            id: "a".into(),
            got: 0,
            total: 0,
        };
        assert_eq!(z.percent(), 0);
    }
}
