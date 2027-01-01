; Alan Slint V1.1.17 · Windows 安装包（NSIS）
; 每用户安装（无需管理员）：默认安装到 %LOCALAPPDATA%\Programs\Alan
; 绝不读写 %APPDATA%\com.commandroom.app 数据目录（安装/卸载都不动账号数据）。
Unicode true
!include "MUI2.nsh"

!define APP_NAME "Alan Slint V1.1.17"
!define APP_EXE "AlanNative.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\AlanSlint"

Name "Alan Slint V1.1.17"
OutFile "..\..\out\Alan_Slint_V1.1.17_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Alan"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
ShowInstDetails show
ShowUninstDetails show

!define MUI_ABORTWARNING

; V1.1.4：安装包 .exe / 卸载程序 uninstall.exe 自身也使用正式 Alan 图标
;（此前 OutFile 保持默认绿球 NSIS 图标）。路径相对本 .nsi 所在目录。
!define MUI_ICON "assets\alan.ico"
!define MUI_UNICON "assets\alan.ico"
Icon "assets\alan.ico"
UninstallIcon "assets\alan.ico"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "安装 Alan Slint V1.1.17" SecInstall
  SetOutPath "$INSTDIR"
  SetOverwrite on

  ; 安装前先结束正在运行的旧进程，避免覆盖失败
  nsExec::ExecToLog 'taskkill /IM "${APP_EXE}" /F'
  Sleep 300

  ; V1.1.17（第 5 项）：清理 Windows Shell MuiCache 里 AlanNative.exe 的旧显示名缓存，
  ; 否则资源管理器 / 任务管理器会一直显示旧版本号（如 Alan Slint V1.1.1）。
  ; 先删最常见的两个值，再用 PowerShell 按 key 名匹配 AlanNative.exe 全部清掉。
  DeleteRegValue HKCU "Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache" "$INSTDIR\${APP_EXE}.FriendlyAppName"
  DeleteRegValue HKCU "Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache" "$INSTDIR\${APP_EXE}.ApplicationCompany"
  DeleteRegValue HKCU "Software\Microsoft\Windows\ShellNoRoam\MuiCache" "$INSTDIR\${APP_EXE}.FriendlyAppName"
  DeleteRegValue HKCU "Software\Microsoft\Windows\ShellNoRoam\MuiCache" "$INSTDIR\${APP_EXE}.ApplicationCompany"
  nsExec::ExecToLog 'powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand JABwAGEAdABoAHMAIAA9ACAAQAAoACcASABLAEMAVQA6AFwAUwBvAGYAdAB3AGEAcgBlAFwAQwBsAGEAcwBzAGUAcwBcAEwAbwBjAGEAbAAgAFMAZQB0AHQAaQBuAGcAcwBcAFMAbwBmAHQAdwBhAHIAZQBcAE0AaQBjAHIAbwBzAG8AZgB0AFwAVwBpAG4AZABvAHcAcwBcAFMAaABlAGwAbABcAE0AdQBpAEMAYQBjAGgAZQAnACwAJwBIAEsAQwBVADoAXABTAG8AZgB0AHcAYQByAGUAXABNAGkAYwByAG8AcwBvAGYAdABcAFcAaQBuAGQAbwB3AHMAXABTAGgAZQBsAGwATgBvAFIAbwBhAG0AXABNAHUAaQBDAGEAYwBoAGUAJwApADsAIABmAG8AcgBlAGEAYwBoACAAKAAkAHAAIABpAG4AIAAkAHAAYQB0AGgAcwApACAAewAgAGkAZgAgACgAVABlAHMAdAAtAFAAYQB0AGgAIAAkAHAAKQAgAHsAIAAoAEcAZQB0AC0ASQB0AGUAbQAgACQAcAApAC4ARwBlAHQAVgBhAGwAdQBlAE4AYQBtAGUAcwAoACkAIAB8ACAAVwBoAGUAcgBlAC0ATwBiAGoAZQBjAHQAIAB7ACAAJABfACAALQBsAGkAawBlACAAJwAqAEEAbABhAG4ATgBhAHQAaQB2AGUALgBlAHgAZQAqACcAIAB9ACAAfAAgAEYAbwByAEUAYQBjAGgALQBPAGIAagBlAGMAdAAgAHsAIABSAGUAbQBvAHYAZQAtAEkAdABlAG0AUAByAG8AcABlAHIAdAB5ACAALQBQAGEAdABoACAAJABwACAALQBOAGEAbQBlACAAJABfACAALQBFAHIAcgBvAHIAQQBjAHQAaQBvAG4AIABTAGkAbABlAG4AdABsAHkAQwBvAG4AdABpAG4AdQBlACAAfQAgAH0AIAB9AA=='

  File "..\..\out\AlanNative.exe"
  ; V1.1.1+：内置 sing-box 核心随安装包一起装到 $INSTDIR\sing-box.exe（与 AlanNative.exe 同级，
  ; alan-core 的 resolve_singbox_binary() 优先从 exe 所在目录找 sing-box.exe）。
  ; 用 /nonfatal：若 CI 拉取 sing-box 失败（网络原因）也不会让 NSIS 打包失败，只是本次不内置。
  File /nonfatal "..\..\out\sing-box.exe"

  ; V1.1.4：AlanNative.exe 已嵌入正式 Alan 图标（build.rs 通过 rc.exe 写入 Win32 图标资源），
  ; 快捷方式图标索引 0 即读取 exe 内嵌图标；同时清掉旧版 V1.1.1 桌面快捷方式避免混淆。
  Delete "$DESKTOP\Alan Slint V1.1.1.lnk"
  CreateShortCut "$DESKTOP\Alan Slint V1.1.17.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateDirectory "$SMPROGRAMS\Alan Slint V1.1.17"
  CreateShortCut "$SMPROGRAMS\Alan Slint V1.1.17\Alan Slint V1.1.17.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\Alan Slint V1.1.17\卸载 Alan Slint V1.1.17.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "1.1.17"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Alan"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /IM "${APP_EXE}" /F'
  Sleep 300

  Delete "$DESKTOP\Alan Slint V1.1.17.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1.17\Alan Slint V1.1.17.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1.17\卸载 Alan Slint V1.1.17.lnk"
  RMDir "$SMPROGRAMS\Alan Slint V1.1.17"
  ; 旧版（V1.1.1 / V1.1）留下的快捷方式也一并清理
  Delete "$DESKTOP\Alan Slint V1.1.1.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1.1\Alan Slint V1.1.1.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1.1\卸载 Alan Slint V1.1.1.lnk"
  RMDir "$SMPROGRAMS\Alan Slint V1.1.1"
  Delete "$DESKTOP\Alan Slint V1.1.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1\Alan Slint V1.1.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1\卸载 Alan Slint V1.1.lnk"
  RMDir "$SMPROGRAMS\Alan Slint V1.1"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\sing-box.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_KEY}"
  ; 注意：卸载绝不删除 %APPDATA%\com.commandroom.app 账号数据（与旧版 Alan 共用）
SectionEnd
