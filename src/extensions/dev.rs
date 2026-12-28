//! 本地未打包插件目录的显式发现与诊断。
//!
//! 这里只解析配置里的路径、读 manifest、给出事实；不启动进程、不写盘、不建窗。
//! 开发目录与正式插件目录共用同一套发现/启停/隔离/版本裁决，因此没有“开发态信任”。

use std::path::{Path, PathBuf};

use crate::core::config::Config;
use crate::core::ext::Manifest;

use super::Extension;

/// 相对路径按 exe 同级解析；绝对路径照用。空串不产生路径。
pub fn resolve_dir(raw: &Path) -> Option<PathBuf> {
    if raw.as_os_str().is_empty() {
        return None;
    }
    if raw.is_absolute() {
        Some(raw.to_path_buf())
    } else {
        crate::core::paths::exe_dir().map(|exe| exe.join(raw))
    }
}

/// 当前显式启用的开发目录（已解析、存在与否由调用方/诊断器判断）。
pub fn roots(config: &Config) -> Vec<PathBuf> {
    config
        .plugin_dev_dirs
        .iter()
        .filter_map(|p| resolve_dir(p))
        .collect()
}

/// 这枚插件是否来自显式配置的开发目录。
pub fn is_dev(config: &Config, ext: &Extension) -> bool {
    roots(config).iter().any(|root| ext.dir.starts_with(root))
}

/// 给 UI 标注来源的原始配置串；没配或没命中就是 `None`。
pub fn source_label(config: &Config, ext: &Extension) -> Option<String> {
    config
        .plugin_dev_dirs
        .iter()
        .filter_map(|raw| resolve_dir(raw).map(|resolved| (raw, resolved)))
        .find(|(_, resolved)| ext.dir.starts_with(resolved))
        .map(|(raw, _)| raw.to_string_lossy().into_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub path: PathBuf,
    pub ok: bool,
    pub message: String,
}

/// 只读诊断：每个开发根目录下的一枚插件子目录是否具备可加载条件。
/// 不联网、不改配置、不创建目录；坏项只记事实，不阻断其它插件。
pub fn diagnostics(config: &Config) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for root in roots(config) {
        if !root.is_dir() {
            out.push(Diagnostic {
                path: root,
                ok: false,
                message: "目录不存在或不是目录".to_string(),
            });
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&root) else {
            out.push(Diagnostic {
                path: root,
                ok: false,
                message: "目录读不出".to_string(),
            });
            continue;
        };
        let mut found = 0usize;
        for entry in rd.flatten() {
            let dir = entry.path();
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            if dir
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with('.'))
            {
                continue;
            }
            found += 1;
            out.push(diagnose_plugin_dir(dir));
        }
        if found == 0 {
            out.push(Diagnostic {
                path: root,
                ok: false,
                message: "目录下没有可发现的插件子目录".to_string(),
            });
        }
    }
    out
}

fn diagnose_plugin_dir(path: PathBuf) -> Diagnostic {
    let manifest = match Manifest::from_dir(&path) {
        Ok(m) => m,
        Err(e) => {
            return Diagnostic {
                path,
                ok: false,
                message: format!("manifest 读不出：{e}"),
            }
        }
    };
    let dir_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let entries: Vec<&str> = if manifest.commands.is_empty() {
        vec![manifest.entry.as_str()]
    } else {
        manifest.commands.iter().map(|c| c.entry.as_str()).collect()
    };
    let missing: Vec<&str> = entries
        .iter()
        .copied()
        .filter(|entry| !entry.is_empty() && !path.join(entry).is_file())
        .collect();
    if dir_name != manifest.id {
        return Diagnostic {
            path,
            ok: false,
            message: format!(
                "目录名 {dir_name} 与 manifest id {} 不同（设置/卸载按 id 找目录）",
                manifest.id
            ),
        };
    }
    if !missing.is_empty() {
        return Diagnostic {
            path,
            ok: false,
            message: format!("入口文件不存在：{}", missing.join(", ")),
        };
    }
    Diagnostic {
        path,
        ok: true,
        message: format!("{} {} 可加载", manifest.id, manifest.version),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_dirs_resolve_from_exe_and_absolute_stay_as_is() {
        let relative = PathBuf::from("dev-plugins");
        let resolved = resolve_dir(&relative).expect("exe dir");
        assert!(resolved.ends_with("dev-plugins"));
        assert!(resolve_dir(Path::new("")).is_none());
    }
}
