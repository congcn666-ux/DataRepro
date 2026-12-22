#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod inspect;
mod progress;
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
            bridge::Bridge::new(journal),
        )));
        Ok(())
    });
    #[cfg(not(all(feature = "smoke", debug_assertions)))]
    let builder = builder.invoke_handler(tauri::generate_handler![bridge::dispatch]);
    #[cfg(all(feature = "smoke", debug_assertions))]
    let builder = builder
        .invoke_handler(tauri::generate_handler![bridge::dispatch, smoke_ready])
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
