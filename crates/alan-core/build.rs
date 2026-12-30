const APP_COMMANDS: &[&str] = &[];

fn inject_local_build_env() {
  const KEYS: &[&str] = &["COMMAND_ROOM_SERVER_URL", "COMMAND_ROOM_PRO_PUBLIC_KEY_B64", "MAAM_RELAY_URL"];
  for key in KEYS {
    println!("cargo:rerun-if-env-changed={key}");
  }
  println!("cargo:rerun-if-changed=src/extensions_local/pro.env");
  println!("cargo:rerun-if-changed=../../.env.local");

  let mut resolved = std::collections::HashMap::<String, String>::new();
  for env_path in ["src/extensions_local/pro.env", "../../.env.local"] {
    let Ok(raw) = std::fs::read_to_string(env_path) else {
      continue;
    };
    for line in raw.lines() {
      let trimmed = line.trim();
      if trimmed.is_empty() || trimmed.starts_with('#') {
        continue;
      }
      let trimmed = trimmed.strip_prefix("export ").map(str::trim).unwrap_or(trimmed);
      let Some((k, v)) = trimmed.split_once('=') else {
        continue;
      };
      let k = k.trim();
      if !KEYS.contains(&k) {
        continue;
      }
      let mut val = v.trim();
      if (val.starts_with('"') && val.ends_with('"')) || (val.starts_with('\'') && val.ends_with('\'')) {
        if val.len() >= 2 {
          val = &val[1..val.len() - 1];
        }
      }
      let val = val.trim();
      if !val.is_empty() {
        resolved.insert(k.to_string(), val.to_string());
      }
    }
  }

  for key in KEYS {
    let from_process = std::env::var(key).ok().map(|s| !s.trim().is_empty()).unwrap_or(false);
    if !from_process {
      if let Some(val) = resolved.get(*key) {
        println!("cargo:rustc-env={key}={val}");
      }
    }
  }
}

fn main() {
  let _ = APP_COMMANDS;
  inject_local_build_env();
  // 复刻 tauri-build 提供的目标 cfg（desktop / mobile）。
  let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
  let mobile = matches!(target_os.as_str(), "android" | "ios");
  println!("cargo:rustc-check-cfg=cfg(desktop)");
  println!("cargo:rustc-check-cfg=cfg(mobile)");
  println!("cargo:rustc-check-cfg=cfg(dev)");
  println!("cargo:rustc-check-cfg=cfg(has_local_extensions)");
  if mobile {
    println!("cargo:rustc-cfg=mobile");
  } else {
    println!("cargo:rustc-cfg=desktop");
  }
  if std::env::var("PROFILE").as_deref() == Ok("debug") {
    println!("cargo:rustc-cfg=dev");
  }
  println!("cargo:rerun-if-changed=src/extensions_local");
  println!("cargo:rerun-if-changed=src/extensions_local/mod.rs");
  println!("cargo:rerun-if-changed=src/extensions_local/commands.txt");
  if std::path::Path::new("src/extensions_local/mod.rs").exists() {
    println!("cargo:rustc-cfg=has_local_extensions");
  }
}
