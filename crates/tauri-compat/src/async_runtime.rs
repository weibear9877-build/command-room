//! `tauri::async_runtime` 兼容：全部转发到进程内的 tokio 运行时。

use std::future::Future;
use std::sync::OnceLock;

static HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();
static FALLBACK_RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub fn set(handle: tokio::runtime::Handle) {
  let _ = HANDLE.set(handle);
}

pub fn handle() -> tokio::runtime::Handle {
  if let Some(h) = HANDLE.get() {
    return h.clone();
  }
  FALLBACK_RT
    .get_or_init(|| {
      tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("alan-async")
        .build()
        .expect("build tokio runtime")
    })
    .handle()
    .clone()
}

pub type JoinHandle<T> = tokio::task::JoinHandle<T>;

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
  F: Future + Send + 'static,
  F::Output: Send + 'static,
{
  handle().spawn(future)
}

pub fn spawn_blocking<F, R>(func: F) -> JoinHandle<R>
where
  F: FnOnce() -> R + Send + 'static,
  R: Send + 'static,
{
  handle().spawn_blocking(func)
}

pub fn block_on<F: Future>(future: F) -> F::Output {
  handle().block_on(future)
}
