#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod case_library;
#[cfg(test)]
mod consistency;
mod diff_workbench;
mod inspect;
mod progress;
mod project;
mod reduce_progress;
mod report_export;
mod run_center;
mod sanitize_center;
use tauri::Manager;

#[cfg(all(feature = "smoke", debug_assertions))]
#[tauri::command]
fn smoke_ready(window: tauri::WebviewWindow, heading: String, status: String) {
    assert_eq!(window.label(), "main");
    assert_eq!(heading, "DataRepro");
    assert!(
        status == "尚未打开项目" || status == "No project opened",
        "unexpected initial status: {status}"
    );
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

fn test_background_mode() -> bool {
    cfg!(feature = "smoke")
        || std::env::var_os("DATAREPRO_TEST_BACKGROUND").is_some_and(|v| v == "1")
}

fn keep_window_at_bottom(window: &tauri::WebviewWindow, show: bool) {
    let _ = window.set_skip_taskbar(true);
    let _ = window.set_always_on_bottom(true);
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn SetWindowPos(
                hwnd: *mut core::ffi::c_void,
                insert_after: isize,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                flags: u32,
            ) -> i32;
        }
        const HWND_BOTTOM: isize = 1;
        const SWP_NOSIZE: u32 = 0x0001;
        const SWP_NOMOVE: u32 = 0x0002;
        const SWP_NOACTIVATE: u32 = 0x0010;
        const SWP_SHOWWINDOW: u32 = 0x0040;
        let flags =
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | if show { SWP_SHOWWINDOW } else { 0 };
        if let Ok(hwnd) = window.hwnd() {
            unsafe {
                SetWindowPos(hwnd.0, HWND_BOTTOM, 0, 0, 0, 0, flags);
            }
            return;
        }
    }
    if show {
        let _ = window.show();
        let _ = window.set_always_on_bottom(true);
    }
}

fn main() {
    let builder = tauri::Builder::default().setup(|app| {
        if let Some(window) = app.get_webview_window("main") {
            if test_background_mode() {
                keep_window_at_bottom(&window, true);
            } else {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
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
        .on_window_event(|window, event| {
            if test_background_mode() && matches!(event, tauri::WindowEvent::Focused(true)) {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    keep_window_at_bottom(&webview, false);
                }
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<std::sync::Arc<std::sync::Mutex<bridge::Bridge>>>();
                let allow = state
                    .lock()
                    .ok()
                    .and_then(|mut bridge| {
                        crate::run_center::handle(
                            &mut bridge,
                            "prepare_close",
                            &serde_json::json!({}),
                        )
                        .ok()
                    })
                    .and_then(|value| value.get("allow").and_then(|flag| flag.as_bool()))
                    .unwrap_or(true);
                if !allow {
                    api.prevent_close();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("无法启动 DataRepro 桌面应用");
}
