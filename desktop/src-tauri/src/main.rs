#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod inspect;
mod progress;
mod project;
use tauri::Manager;

#[cfg(all(feature = "smoke", debug_assertions))]
#[tauri::command]
fn smoke_ready(window: tauri::WebviewWindow, heading: String, status: String) {
    assert_eq!(window.label(), "main");
    assert_eq!(heading, "DataRepro");
    assert_eq!(status, "尚未打开项目");
    let size = window.inner_size().expect("读取窗口尺寸");
    assert!(size.width > 0 && size.height > 0);
    println!("DATAREPRO_SMOKE_OK {}x{}", size.width, size.height);
    window.close().expect("关闭冒烟窗口");
}

#[cfg(all(feature = "smoke", debug_assertions))]
#[tauri::command]
fn smoke_inspect(
    channel: tauri::ipc::Channel<serde_json::Value>,
    state: tauri::State<'_, std::sync::Arc<std::sync::Mutex<bridge::Bridge>>>,
) -> datarepro_app::CommandEnvelope {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
    let result = state
        .lock()
        .map_err(|_| "进度存储不可用".to_string())
        .and_then(|mut bridge| bridge.register(path))
        .and_then(|artifact_id| {
            let req = serde_json::from_value(serde_json::json!({
                "operation": "inspect",
                "protocol": 1,
                "request_id": "smoke-inspect",
                "params": { "artifact_id": artifact_id, "full_scan": true }
            }))
            .map_err(|e| e.to_string())?;
            bridge::Bridge::start_inspect(state.inner(), &req, channel)
        });
    result.unwrap_or_else(|message| {
        datarepro_app::CommandEnvelope::err(
            "inspect",
            datarepro_core::ExitCode::InvalidInput,
            datarepro_core::contract::ErrorCategory::InvalidInput,
            message,
            None,
            false,
        )
    })
}

fn main() {
    let builder = tauri::Builder::default().setup(|app| {
        #[cfg(all(feature = "smoke", debug_assertions))]
        let dir = std::env::temp_dir().join(format!("datarepro-smoke-{}", uuid::Uuid::new_v4()));
        #[cfg(not(all(feature = "smoke", debug_assertions)))]
        let dir = app.path().app_local_data_dir()?;
        std::fs::create_dir_all(&dir)?;
        let journal =
            progress::Journal::open(&dir.join("progress.sqlite")).map_err(std::io::Error::other)?;
        app.manage(std::sync::Arc::new(std::sync::Mutex::new(
            bridge::Bridge::with_trial_root(journal, dir.join("trial")),
        )));
        Ok(())
    });
    #[cfg(not(all(feature = "smoke", debug_assertions)))]
    let builder = builder.invoke_handler(tauri::generate_handler![bridge::dispatch]);
    #[cfg(all(feature = "smoke", debug_assertions))]
    let builder = builder
        .invoke_handler(tauri::generate_handler![
            bridge::dispatch,
            smoke_ready,
            smoke_inspect
        ])
        .on_page_load(|view, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                eprintln!("WebView2 loaded");
                view.eval(
                    r#"
                  const check = setInterval(() => {
                    const heading = document.querySelector("h1");
                    const status = document.querySelector('[role="status"]');
                    if (!heading || !status || document.documentElement.dataset.ipc !== "ok") return;
                    clearInterval(check);
                    window.__TAURI_INTERNALS__.invoke("smoke_ready", {
                      heading: heading.innerText, status: status.innerText
                    });
                  }, 100);
                "#,
                )
                .expect("检查桌面内容");
            }
        });
    builder
        .run(tauri::generate_context!())
        .expect("无法启动 DataRepro 桌面应用");
}
