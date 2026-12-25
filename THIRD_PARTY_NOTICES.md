# 第三方组件与许可声明（Third-Party Notices）

DataRepro 采用 MIT OR Apache-2.0 双许可发布。本安装包及独立命令行分发包包含或链接以下第三方开源与运行时组件：

| 组件 | 用途 | 许可证 | 来源 |
|---|---|---|---|
| Tauri 2 (`tauri`, `@tauri-apps/api`) | Windows 桌面宿主、IPC 与 NSIS 打包 | MIT OR Apache-2.0 | https://github.com/tauri-apps/tauri |
| React / ReactDOM | 桌面用户界面渲染 | MIT | https://github.com/facebook/react |
| SQLite（经由 `rusqlite` bundled） | 本地项目索引、快照与差异持久化 | Public Domain / MIT | https://www.sqlite.org/ |
| `clap` | 命令行参数解析 | MIT OR Apache-2.0 | https://github.com/clap-rs/clap |
| `serde` / `serde_json` | 协议与数据序列化 | MIT OR Apache-2.0 | https://github.com/serde-rs/serde |
| `csv` / `calamine` / `rust_xlsxwriter` | CSV 与 XLSX 解析与重建 | MIT / Unlicense / Apache-2.0 | crates.io |
| `rust_decimal` / `chrono` / `sha2` / `uuid` | 十进制精度、时间、摘要与标识 | MIT OR Apache-2.0 | crates.io |
| `rfd` | 原生文件与目录选择对话框 | MIT | https://github.com/PolyMeilex/rfd |
| Microsoft Edge WebView2 Runtime (Offline Installer) | Windows 桌面 WebView2 离线运行时引导 | Microsoft Software License Terms | https://developer.microsoft.com/microsoft-edge/webview2/ |

完整精确依赖树与版本见仓库根目录 `Cargo.lock` 与 `desktop/package-lock.json`。
