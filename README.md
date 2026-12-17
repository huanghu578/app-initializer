# App Initializer

一个专为桌面应用（尤其是 **Windows MSIX / Windows Store** 应用）设计的初始化与资源部署库。

## 💡 为什么需要这个库？

在 Windows MSIX 生态中，应用的安装目录（`C:\Program Files\WindowsApps`）是**严格只读的**，且受到 WebView 等组件的沙盒限制。直接在安装目录中读写配置会导致权限错误或白屏。

本库遵循微软规范，自动将安装包中的只读资源（如 `index.html`、前端 `dist` 目录）和默认配置文件（如 `config.toml`）**安全地复制到用户的 AppData 目录**。

## ✨ 核心特性

- **严格校验 (Strict Validation)**：启动初始化前，会校验 `assets` 和 `configs` 列表中的文件是否存在。打包漏了文件会立刻抛出 `ResourceNotFound` 错误，防止生成残缺的运行环境。校验在复制旧目录之前完成，失败不会浪费 I/O。
- **原子提交 (Atomic Commits)**：采用“影子目录”复制，完美成功后才瞬间替换目标目录。哪怕复制到 99% 断电，目标目录也不会出现半截文件。临时目录带进程 ID 与纳秒时间戳，并发实例互不干扰。
- **纯逻辑，零 UI 依赖**：只接收进度回调闭包，命令行、FLTK、Tauri 等框架均可轻松接入。
- **版本号兼容**：支持 3 段式 (`1.0.0`) 和 4 段式 (`1.0.0.1`) 版本号。内部会自动补齐至 4 段进行按位比较，确保 `1.0.0.10` 必定大于 `1.0.0.2`，防止整数溢出或进位错误。非法版本号会返回 `InvalidVersion` 错误，不会静默丢段。
- **自动增量更新**：对比语义化版本号，升级时只覆盖 `assets`，绝不覆盖 `configs`。
- **不支持降级**：当 `current_version` 不高于已存版本时，`is_init_needed` 返回 `false`，不会回退文件。如需降级，请手动删除 AppData 下的 `.version` 文件。
- **安全回滚**：升级覆盖时，若旧文件被系统占用，会自动放弃替换并恢复原状，保护用户数据；首次运行提交失败会返回独立的 `FirstRunCommitFailed`，文案不误导。
- **跨平台**：自动适配 Windows（`%APPDATA%`）、macOS 和 Linux。

## 📦 安装

```toml
[dependencies]
app-initializer = "0.1.2"
```

## 🚀 快速开始

### 方式一：从 Cargo 环境变量自动构造配置（推荐）

```rust
use app_initializer::{AppInitializer, app_init_config_from_cargo};

let config = app_init_config_from_cargo!(
    &["index.html", "assets/"],
    &["config.toml"],
);

let initializer = AppInitializer::from_config(&config).unwrap();

if initializer.is_init_needed(&config) {
    initializer.initialize(&config, |progress| {
        println!("进度: {:.2}% - {}", progress.percentage(), progress.current_file);
    }).expect("初始化失败");
}
```

`app_init_config_from_cargo!` 会在**调用方 crate** 中展开，读取调用方的 `CARGO_PKG_NAME`、`CARGO_PKG_VERSION` 和 `CARGO_PKG_AUTHORS`。其中 `org_name` 取 `CARGO_PKG_AUTHORS` 的第一个作者；若为空或缺失，回退为 `CARGO_PKG_NAME`。宏支持尾随逗号。

### 方式二：手动构造配置

```rust
use app_initializer::{AppInitializer, AppInitConfig};

let config = AppInitConfig {
    app_name: env!("CARGO_PKG_NAME"),
    org_name: "MyCompany",
    current_version: env!("CARGO_PKG_VERSION"),
    assets: &["index.html", "assets/"],
    configs: &["config.toml"],
};

let initializer = AppInitializer::from_config(&config).unwrap();
// 或保留旧写法：AppInitializer::new(config.app_name, config.org_name).unwrap();

if initializer.is_init_needed(&config) {
    initializer.initialize(&config, |progress| {
        println!("进度: {:.2}% - {}", progress.percentage(), progress.current_file);
    }).expect("初始化失败");
}
```

> `CARGO_PKG_VERSION` 只有 3 段。若需要 4 段版本号（如 `1.0.0.1`），请通过 `build.rs` 注入自定义环境变量，或直接覆盖 `current_version` 字段。

## 🖥 框架接入示例

- **命令行 (CLI)**：使用 `print!("\r...")` 覆盖打印，见 `examples/cli_demo.rs`。
- **FLTK / Webview**：通过 `app::channel` 或 `app::awake_callback` 将进度安全地更新到主线程 UI 控件。
- **Tauri / Egui**：通过 `std::sync::mpsc` 转发进度给前端/状态管理器。

## ⚠️ 注意事项

- 目标目录与临时目录位于同一父目录下，通常同文件系统；`fs::rename` 跨文件系统会失败，请勿把 AppData 挂载到不同卷。
- `copy_dir_all` 会跳过符号链接，不复制链接目标内容。安装目录中若含符号链接，请改用普通文件或自行处理。
- 极端断电场景下未对文件调用 `sync_all`，桌面应用一般可接受；若需更强落盘保证，可在复制后手动同步关键文件。
- 无任务可复制时，`initialize` 仍会回调一次 `Progress { current: 0, total: 0, current_file: "" }`，`percentage()` 返回 `100.0`，避免进度条卡住。

## 📄 License

MIT