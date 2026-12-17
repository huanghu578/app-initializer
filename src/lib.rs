//! # App Initializer
//!
//! 专为桌面应用（尤其是 Windows MSIX / Store 应用）设计的初始化与资源部署库。
//!
//! ## 核心机制
//! 采用“影子目录 (Staging) + 原子重命名 (Atomic Rename)”机制。
//! 保证无论程序在何时崩溃或断电，目标目录（AppData）绝对不会出现半截文件。
//!
//! ## 严格校验
//! 在初始化开始前，会严格校验 `assets` 和 `configs` 中指定的文件是否存在于安装目录。
//! 如果文件缺失，会抛出 `ResourceNotFound` 错误并阻断初始化，防止生成残缺的运行环境。
//!
//! ## 版本兼容
//! 支持 3 段式 (如 `1.0.0`) 和 4 段式 (如 `1.0.0.1`) 版本号。
//! 库内部会自动补齐至 4 段进行按位比较，确保 `1.0.0.10` 必定大于 `1.0.0.2`，防止整数溢出或进位错误。
//! 不支持降级：当 `current_version` 不高于已存版本时，`is_init_needed` 返回 `false`。

use directories::ProjectDirs;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use thiserror::Error;
use walkdir::WalkDir;

/// 初始化过程中可能遇到的各种错误
#[derive(Error, Debug)]
pub enum InitError {
    #[error("无法确定系统数据目录，可能是当前操作系统不支持或环境变量缺失")]
    DirNotFound,

    #[error("文件或目录操作失败: {0}")]
    IoError(#[from] io::Error),

    #[error("未找到当前可执行文件所在的目录")]
    ExeDirNotFound,

    #[error("提交流程失败，已自动回滚至旧版本")]
    CommitFailed(#[source] io::Error),

    #[error("首次运行提交失败，无法将临时目录重命名为目标目录")]
    FirstRunCommitFailed(#[source] io::Error),

    #[error("初始化资源缺失: 找不到文件或目录 '{0}'。请检查打包配置！")]
    ResourceNotFound(String),

    #[error("版本号格式非法: '{0}'")]
    InvalidVersion(String),
}

/// 应用初始化配置
pub struct AppInitConfig<'a> {
    /// 应用名称 (用于生成 AppData 文件夹名称，如 `%APPDATA%/Org/AppName`)
    pub app_name: &'a str,

    /// 组织/作者名称 (用于区分同名应用)
    pub org_name: &'a str,

    /// 当前的软件版本号 (例如 "1.0.0" 或 "1.0.0.1")，用于对比是否需要增量更新
    pub current_version: &'a str,

    /// **程序资源列表** (如 `["index.html", "assets/"]`)。
    /// 每次版本升级都会用安装目录中的最新文件覆盖 AppData 中的旧文件。
    pub assets: &'a [&'a str],

    /// **用户配置列表** (如 `["config.toml"]`)。
    /// 仅在**首次运行**时复制，后续升级绝不覆盖，保护用户数据。
    pub configs: &'a [&'a str],
}

/// 在调用方 crate 中展开，读取调用方的 `CARGO_PKG_*` 环境变量构造 `AppInitConfig`。
///
/// 注意：必须在调用方 crate 中使用，宏展开处的 `env!` 才会指向调用方的包信息。
/// `org_name` 取 `CARGO_PKG_AUTHORS` 的第一个作者；若为空或缺失，回退为 `CARGO_PKG_NAME`。
///
/// ```ignore
/// let config = app_initializer::app_init_config_from_cargo!(
///     &["test_assets", "bigfile.zip"],
///     &["test_config.toml"],
/// );
/// ```
#[macro_export]
macro_rules! app_init_config_from_cargo {
    ($assets:expr, $configs:expr $(,)?) => {
        $crate::AppInitConfig {
            app_name: env!("CARGO_PKG_NAME"),
            org_name: option_env!("CARGO_PKG_AUTHORS")
                .and_then(|s| s.split(':').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(env!("CARGO_PKG_NAME")),
            current_version: env!("CARGO_PKG_VERSION"),
            assets: $assets,
            configs: $configs,
        }
    };
}

/// 进度报告结构体
#[derive(Debug, Clone)]
pub struct Progress {
    pub current: usize,
    pub total: usize,
    pub current_file: String,
}

impl Progress {
    /// 获取当前进度的百分比 (0.0 - 100.0)
    pub fn percentage(&self) -> f64 {
        if self.total == 0 {
            100.0
        } else {
            (self.current as f64 / self.total as f64) * 100.0
        }
    }
}

/// 应用初始化器实例
#[derive(Debug)]
pub struct AppInitializer {
    target_dir: PathBuf,
}

impl AppInitializer {
    /// 创建实例并确定跨平台的 AppData 路径
    pub fn new(app_name: &str, org_name: &str) -> Result<Self, InitError> {
        let proj_dirs = ProjectDirs::from("com", org_name, app_name).ok_or(InitError::DirNotFound)?;
        Ok(Self {
            target_dir: proj_dirs.data_dir().to_path_buf(),
        })
    }

    /// 推荐入口：直接从配置构建，避免调用方重复拆字段
    pub fn from_config(config: &AppInitConfig) -> Result<Self, InitError> {
        Self::new(config.app_name, config.org_name)
    }

    /// 获取目标目录（AppData 下的路径），供主程序加载文件使用
    pub fn data_dir(&self) -> &Path {
        &self.target_dir
    }

    /// 快速检查是否需要初始化或更新（不执行任何文件复制）
    pub fn is_init_needed(&self, config: &AppInitConfig) -> bool {
        if !self.target_dir.exists() {
            return true;
        }

        let target_version_file = self.target_dir.join(".version");
        match fs::read_to_string(&target_version_file) {
            Ok(stored_ver_str) => match is_newer_version(config.current_version, &stored_ver_str) {
                Ok(newer) => newer,
                // 版本号非法时保守处理：视为需要重新初始化
                Err(_) => true,
            },
            Err(_) => true,
        }
    }

    /// 执行初始化或增量更新（核心方法）
    pub fn initialize<F>(&self, config: &AppInitConfig, mut progress_cb: F) -> Result<(), InitError>
    where
        F: FnMut(Progress),
    {
        if !self.is_init_needed(config) {
            return Ok(());
        }

        let is_first_run = !self.target_dir.exists();
        let parent = self
            .target_dir
            .parent()
            .ok_or(InitError::DirNotFound)?
            .to_path_buf();
        let base_name = self
            .target_dir
            .file_name()
            .ok_or(InitError::DirNotFound)?
            .to_string_lossy()
            .to_string();
        let unique = format!("{}-{}", std::process::id(), timestamp_nanos());
        let tmp_dir = parent.join(format!(".{}.tmp.{}", base_name, unique));
        let bak_dir = parent.join(format!(".{}.bak.{}", base_name, unique));

        let _ = fs::remove_dir_all(&tmp_dir);
        let _ = fs::remove_dir_all(&bak_dir);

        // 确保目标目录的父目录存在（首次运行时父目录可能尚未创建）
        fs::create_dir_all(&parent)?;
        fs::create_dir_all(&tmp_dir)?;

        let exe_path = std::env::current_exe()?;
        let mut source_dir = exe_path.parent().ok_or(InitError::ExeDirNotFound)?.to_path_buf();

        // 兼容 cargo run 开发环境
        if !config.assets.is_empty() && !source_dir.join(config.assets[0]).exists() {
            if let Ok(cwd) = std::env::current_dir() {
                if cwd.join(config.assets[0]).exists() {
                    source_dir = cwd;
                }
            }
        }

        // === 先收集任务并严格校验，避免校验失败时白复制旧目录 ===
        let mut tasks = Vec::new();
        if is_first_run || !config.assets.is_empty() {
            self.collect_tasks_strict(&source_dir, config.assets, &tmp_dir, &mut tasks)?;
        }
        if is_first_run {
            self.collect_tasks_strict(&source_dir, config.configs, &tmp_dir, &mut tasks)?;
        }

        if !is_first_run {
            copy_dir_all(&self.target_dir, &tmp_dir)?;
        }

        let total = tasks.len();
        let mut current = 0;
        let mut last_report_percent = 0;

        for (src, dest) in tasks {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::copy(&src, &dest).map_err(|e| {
                InitError::IoError(io::Error::new(
                    e.kind(),
                    format!("复制 '{}' 失败: {}", src.display(), e),
                ))
            })?;
            current += 1;

            let current_percent = if total == 0 { 100 } else { (current * 100) / total };
            if current_percent > last_report_percent + 4 || current == total || total <= 20 {
                last_report_percent = current_percent;
                let file_name = src.file_name().unwrap_or_default().to_string_lossy().to_string();
                progress_cb(Progress {
                    current,
                    total,
                    current_file: file_name,
                });
            }
        }

        // 无任务时也报告一次 100%，避免调用方进度条卡住
        if total == 0 {
            progress_cb(Progress {
                current: 0,
                total: 0,
                current_file: String::new(),
            });
        }

        // 写入版本标记（直接保留原始字符串）
        fs::write(tmp_dir.join(".version"), config.current_version)?;

        // 原子提交前再次确保父目录存在
        if let Some(parent) = self.target_dir.parent() {
            fs::create_dir_all(parent)?;
        }

        // 原子提交
        if !is_first_run {
            if let Err(e) = fs::rename(&self.target_dir, &bak_dir) {
                let _ = fs::remove_dir_all(&tmp_dir);
                return Err(InitError::CommitFailed(e));
            }
        }

        match rename_with_retry(&tmp_dir, &self.target_dir) {
            Ok(()) => {}
            Err(e) => {
                if !is_first_run {
                    let _ = fs::rename(&bak_dir, &self.target_dir);
                    let _ = fs::remove_dir_all(&tmp_dir);
                    return Err(InitError::CommitFailed(e));
                } else {
                    eprintln!(
                        "首次提交失败: tmp={:?} target={:?} os_error={:?}",
                        tmp_dir,
                        self.target_dir,
                        e.raw_os_error()
                    );
                    let _ = fs::remove_dir_all(&tmp_dir);
                    return Err(InitError::FirstRunCommitFailed(e));
                }
            }
        }

        if !is_first_run {
            let _ = fs::remove_dir_all(&bak_dir);
        }

        Ok(())
    }

    /// 带严格校验的任务收集器
    fn collect_tasks_strict(
        &self,
        source_dir: &Path,
        items: &[&str],
        tmp_dir: &Path,
        tasks: &mut Vec<(PathBuf, PathBuf)>,
    ) -> Result<(), InitError> {
        for item in items {
            let src_base = source_dir.join(item);
            let dest_base = tmp_dir.join(item);

            if !src_base.exists() {
                return Err(InitError::ResourceNotFound(item.to_string()));
            }

            if src_base.is_file() {
                tasks.push((src_base, dest_base));
            } else if src_base.is_dir() {
                for entry in WalkDir::new(&src_base).into_iter().filter_map(|e| e.ok()) {
                    if entry.file_type().is_file() {
                        let relative = entry.path().strip_prefix(&src_base).unwrap();
                        tasks.push((entry.path().to_path_buf(), dest_base.join(relative)));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Windows 上 Defender / 索引器可能短暂持有临时目录中的文件句柄，
/// 导致 rename 返回 ERROR_ACCESS_DENIED (5) 或 ERROR_SHARING_VIOLATION (32)。
/// 短暂退避后重试，通常能通过。
fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }

    #[cfg(windows)]
    {
        const ERROR_ACCESS_DENIED: i32 = 5;
        const ERROR_SHARING_VIOLATION: i32 = 32;
        const BACKOFFS_MS: [u64; 7] = [10, 20, 40, 80, 160, 320, 640];

        let mut attempt = 0;
        loop {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(e)
                    if attempt < BACKOFFS_MS.len()
                        && matches!(
                            e.raw_os_error(),
                            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
                        ) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(
                        BACKOFFS_MS[attempt],
                    ));
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// 辅助函数：比较两个版本号字符串（支持 3 段或 4 段）
/// 返回 `Ok(true)` 表示 current 大于 stored；任一版本号非法时返回 `Err`
fn is_newer_version(current: &str, stored: &str) -> Result<bool, InitError> {
    let parse_ver = |v: &str| -> Result<Vec<u32>, InitError> {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            return Err(InitError::InvalidVersion(v.to_string()));
        }
        let mut parts = Vec::new();
        for seg in trimmed.split('.') {
            match seg.parse::<u32>() {
                Ok(n) => parts.push(n),
                Err(_) => return Err(InitError::InvalidVersion(v.to_string())),
            }
        }
        if parts.len() > 4 {
            return Err(InitError::InvalidVersion(v.to_string()));
        }
        Ok(parts)
    };

    let mut cur_parts = parse_ver(current)?;
    let mut sto_parts = parse_ver(stored)?;

    // 补齐至 4 段，不足补 0
    cur_parts.resize(4, 0);
    sto_parts.resize(4, 0);

    // 从第一位开始按位比较
    for i in 0..4 {
        if cur_parts[i] > sto_parts[i] {
            return Ok(true);
        } else if cur_parts[i] < sto_parts[i] {
            return Ok(false);
        }
    }
    Ok(false)
}

/// 辅助函数：递归复制整个目录
fn copy_dir_all(src: impl AsRef<Path>, dst: impl AsRef<Path>) -> io::Result<()> {
    fs::create_dir_all(&dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dest_path = dst.as_ref().join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(entry.path(), dest_path)?;
        } else if ty.is_symlink() {
            // 显式跳过符号链接，避免复制到链接目标内容或跨平台行为不一致
            continue;
        } else {
            fs::copy(entry.path(), dest_path)?;
        }
    }
    Ok(())
}

/// 生成单调递增的纳秒时间戳，用于临时目录唯一化
fn timestamp_nanos() -> u128 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}