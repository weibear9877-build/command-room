//! Alan Slint 原生版：`#[tauri::command]` 兼容属性。
//!
//! 真实 tauri 的 `#[tauri::command]` 只做「包装成 IPC 可调用函数」的机械变换（读取参数、检查 State、
//! 调原始函数、序列化结果）。在 Slint 壳里这一步统一由 `alan-core` 生成的 `dispatch` 完成，
//! 因此这里的属性宏保持函数体原样不变，保证 228 个命令体字节级零改动。

use proc_macro::TokenStream;

#[proc_macro_attribute]
pub fn command(_attr: TokenStream, item: TokenStream) -> TokenStream {
  item
}
