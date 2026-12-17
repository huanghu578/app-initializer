//! CLI 示例：演示 App Initializer 的完整启动前初始化流程。
//!
//! 运行方式：
//! ```text
//! cargo run --example cli_demo
//! ```
//!
//! 首次运行会复制 `test_assets/` 和 `bigfile.zip` 到 AppData，并复制 `test_config.toml`。
//! 再次运行若版本号未变，会直接跳过初始化。

use app_initializer::{app_init_config_from_cargo, AppInitializer};
use std::fs::File;
use std::io::{self, Write};
use std::thread;
use std::time::Duration;

fn main() {
    println!("=== 启动程序 ===");

    // 从调用方 crate 的 Cargo 环境变量构造配置：
    // app_name = CARGO_PKG_NAME
    // org_name = CARGO_PKG_AUTHORS 的第一个作者；空或缺失则回退为 CARGO_PKG_NAME
    // current_version = CARGO_PKG_VERSION
    let config = app_init_config_from_cargo!(
        &["test_assets", "bigfile.zip"],
        &["test_config.toml"],
    );

    let initializer = match AppInitializer::from_config(&config) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("无法解析数据目录: {}", e);
            std::process::exit(1);
        }
    };

    if initializer.is_init_needed(&config) {
        println!("检测到首次运行或版本升级，准备初始化...");

        // 生成模拟的安装目录资源（真实项目中这些文件由打包流程提供）
        create_dummy_files();

        let bar_width: usize = 30;
        let result = initializer.initialize(&config, |progress| {
            let filled = (progress.percentage() / 100.0 * bar_width as f64) as usize;
            let bar = format!(
                "[{}{}] {:.0}%",
                "=".repeat(filled),
                " ".repeat(bar_width.saturating_sub(filled)),
                progress.percentage()
            );
            print!("\r{} 正在复制: {}", bar, progress.current_file);
            let _ = io::stdout().flush();
        });

        match result {
            Ok(_) => println!("\n初始化完成！"),
            Err(e) => {
                println!("\n❌ 初始化失败: {}", e);
                std::process::exit(1);
            }
        }
    } else {
        println!("资源已是最新，无需初始化。");
    }

    println!("目标目录: {:?}", initializer.data_dir());
    println!("=== 执行业务逻辑 ===");
    thread::sleep(Duration::from_millis(500));
}

/// 生成模拟的原始文件（包含大文件，用于观察进度条和耗时）。
/// 真实项目中这些文件应随安装包一起分发，而不是运行时生成。
fn create_dummy_files() {
    let _ = std::fs::write("test_config.toml", "[settings]\ntheme = 'dark'\n");

    let _ = std::fs::create_dir_all("test_assets");
    for i in 0..200 {
        let _ = std::fs::write(
            format!("test_assets/file_{}.txt", i),
            "dummy content",
        );
    }

    if !std::path::Path::new("bigfile.zip").exists() {
        println!("正在生成本地测试大文件 (100MB)，请稍候...");
        let mut file = File::create("bigfile.zip").unwrap();
        let chunk = vec![0u8; 1024 * 1024];
        for _ in 0..100 {
            file.write_all(&chunk).unwrap();
        }
    }
}