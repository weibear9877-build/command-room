use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    // V1.1.22（第 6 项）：显式声明 build.rs 自身变更必重跑，确保每次版本号改动都会重新生成 .rc / .res 的 VERSIONINFO
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=ui");
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=assets/alan.ico");
    slint_build::compile("ui/main.slint").expect("compile ui/main.slint failed");
    embed_windows_icon();
}

/// V1.1.2：把 assets/alan.ico 作为 Win32 资源嵌入 AlanNative.exe（桌面快捷方式 / 任务栏 / 资源管理器图标）。
/// 只用 std + rc.exe（Visual Studio / Windows SDK 自带），找不到 rc.exe 时降级为告警，绝不拖死构建。
fn embed_windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()));
    let ico = manifest_dir.join("assets").join("alan.ico");
    if !ico.is_file() {
        println!("cargo:warning=alan.ico not found, skip icon embedding");
        return;
    }
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap_or_else(|_| "target".into()));
    let rc_file = out_dir.join("alan_icon.rc");
    let res_file = out_dir.join("alan_icon.res");
    let ico_escaped = ico.to_string_lossy().replace('\\', "\\\\");
    // V1.1.16（第 9 项）：同一份 .rc 里补写标准 Win32 VERSIONINFO，
    // 让任务管理器 / 文件属性显示正确的「Alan Slint V1.1.23」（不再是旧的 Alan Slint V1.1.1）。
    let rc_text = format!(
        "1 ICON \"{}\"\n\
1 VERSIONINFO\n\
FILEVERSION 1,1,22,0\n\
PRODUCTVERSION 1,1,22,0\n\
FILEFLAGSMASK 0x3fL\n\
FILEFLAGS 0x0L\n\
FILEOS 0x40004L\n\
FILETYPE 0x1L\n\
FILESUBTYPE 0x0L\n\
BEGIN\n\
  BLOCK \"StringFileInfo\"\n\
  BEGIN\n\
    BLOCK \"040904b0\"\n\
    BEGIN\n\
      VALUE \"CompanyName\", \"Alan\"\n\
      VALUE \"FileDescription\", \"Alan Slint V1.1.23\"\n\
      VALUE \"FileVersion\", \"1.1.22.0\"\n\
      VALUE \"InternalName\", \"AlanNative\"\n\
      VALUE \"OriginalFilename\", \"AlanNative.exe\"\n\
      VALUE \"ProductName\", \"Alan\"\n\
      VALUE \"ProductVersion\", \"1.1.22.0\"\n\
    END\n\
  END\n\
  BLOCK \"VarFileInfo\"\n\
  BEGIN\n\
    VALUE \"Translation\", 0x409, 1200\n\
  END\n\
END\n",
        ico_escaped
    );
    if std::fs::write(&rc_file, rc_text).is_err() {
        println!("cargo:warning=failed to write alan_icon.rc, skip icon embedding");
        return;
    }
    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=!!!!!!!! rc.exe NOT FOUND, skip icon+VERSIONINFO embedding (Task Manager will show old/missing version) !!!!!!!!");
        return;
    };
    // V1.1.22（第 6 项）：调用 rc.exe 前先删掉旧 alan_icon.res —— 绝不链接上次缓存里的旧版本号资源
    //（旧文件存在时 rc.exe 失败也会让 res_file.is_file() 为真，导致静默带着旧 VERSIONINFO 出包）。
    if res_file.exists() {
        let _ = std::fs::remove_file(&res_file);
    }
    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(&rc_file)
        .status();
    match status {
        Ok(s) if s.success() && res_file.is_file() => {
            println!("cargo:rustc-link-arg-bins={}", res_file.display());
            println!("cargo:warning=Alan Slint VERSIONINFO embedded (FileDescription=Alan Slint V1.1.23, FileVersion=1.1.23.0)");
        }
        other => {
            println!("cargo:warning=!!!!!!!! rc.exe FAILED ({:?}) — AlanNative.exe VERSIONINFO/ICON 未嵌入，任务管理器会显示旧版本号；CI 校验步骤会拦截 !!!!!!!!", other);
        }
    }
}

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("RC_EXE") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    // PATH
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("rc.exe");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    // Windows SDK 10（取最高版本）
    for base in ["C:\\Program Files (x86)\\Windows Kits\\10\\bin", "C:\\Program Files\\Windows Kits\\10\\bin"] {
        if let Ok(entries) = std::fs::read_dir(base) {
            let mut versions: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
            versions.sort();
            for v in versions.into_iter().rev() {
                for arch in ["x64", "x86"] {
                    let cand = v.join(arch).join("rc.exe");
                    if cand.is_file() {
                        return Some(cand);
                    }
                }
            }
        }
    }
    // Visual Studio / Build Tools（vswhere）
    let vswhere = Path::new("C:\\Program Files (x86)\\Microsoft Visual Studio\\Installer\\vswhere.exe");
    if vswhere.is_file() {
        let out = Command::new(vswhere)
            .args(["-latest", "-products", "*", "-property", "installationPath"])
            .output()
            .ok()?;
        let inst = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !inst.is_empty() {
            let msvc = Path::new(&inst).join("VC").join("Tools").join("MSVC");
            if let Ok(entries) = std::fs::read_dir(&msvc) {
                let mut versions: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
                versions.sort();
                for v in versions.into_iter().rev() {
                    for host in ["Hostx64\\x64", "Hostx86\\x64", "Hostx64\\x86"] {
                        let cand = v.join(host).join("rc.exe");
                        if cand.is_file() {
                            return Some(cand);
                        }
                    }
                }
            }
        }
    }
    None
}
