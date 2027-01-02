//! Alan iOS / 移动端 Tauri 薄壳（V1.1.22 单源核心 `crates/alan-core`）。
//!
//! 设计（Plan B · 真正单一源码）：
//! - 所有业务逻辑与 245 个命令的实现全部在 `crates/alan-core`（与 Windows Slint 壳 `alan-slint`
//!   共用同一份 `.rs` 源码，零复制、零副本）；
//! - 本 crate 只保留 Tauri 运行时入口：插件注册、窗口创建、事件循环与**唯一一个** IPC 命令
//!   `alan_dispatch`（把前端 `invoke(cmd, args)` 原样转交 `alan_core::dispatch_with_host`）；
//! - `#[cfg(mobile)]` 路径走真实 Tauri iOS 运行时（真实 `AppHandle` / `Webview`），
//!   Slint 桌面壳走 `tauri-compat` 外观层（`alan_core::dispatch`），两边编译的是同一份 alan-core 源码。

/// 统一 IPC 入口：前端 `ipc.ts` 的 `call(cmd, args)` 全部经此转发到 `alan-core` 命令表。
/// 与 Slint 壳调用的 `alan_core::dispatch("cmd", json)` 是同一张命令表、同一批命令实现。
#[tauri::command]
async fn alan_dispatch(
  app: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: String,
  args: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
  let args = args.unwrap_or(serde_json::Value::Null);
  alan_core::dispatch_with_host(app, webview, &cmd, &args).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  alan_core::install_crypto_provider();

  let _tokio_runtime = tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .thread_stack_size(8 * 1024 * 1024)
    .build()
    .ok()
    .inspect(|rt| {
      tauri::async_runtime::set(rt.handle().clone());
    });

  let builder = tauri::Builder::default().plugin(tauri_plugin_notification::init());

  // iOS / Android 原生平台桥（WKWebView 隔离容器、语音听写、扫码、下载等）。
  #[cfg(mobile)]
  let builder = builder.plugin(tauri_plugin_account_session::init());

  builder
    .setup(|app| {
      #[cfg(mobile)]
      {
        let _session_mgr = alan_core::bootstrap_mobile(app.handle())
          .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
        let app_for_mobile = app.handle().clone();
        let mobile_wv = tauri::WebviewWindowBuilder::new(
          app,
          "manager",
          tauri::WebviewUrl::App("index.html".into()),
        )
        .build()?;
        // v39.7：iOS 端不再调用原生 set_zoom（缩放改由前端 .app 根容器反算宽高 + scale 实现，避免视口溢出屏幕）。
        mobile_wv.on_window_event(move |event| {
          if let tauri::WindowEvent::Focused(true) = event {
            alan_core::on_mobile_window_focused(&app_for_mobile);
          }
        });
      }
      #[cfg(desktop)]
      {
        let _ = app.handle();
      }
      Ok(())
    })
    .invoke_handler(tauri::generate_handler![alan_dispatch])
    .build(tauri::generate_context!())
    .expect("error while building tauri application")
    .run(|app_handle, event| match event {
      tauri::RunEvent::Exit => {
        alan_core::shutdown(app_handle);
      }
      #[cfg(mobile)]
      tauri::RunEvent::Resumed => {
        alan_core::on_mobile_app_resumed(app_handle);
      }
      _ => {}
    });
}
