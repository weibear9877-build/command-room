; Alan Slint V1.1 · Windows 安装包（NSIS）
; 每用户安装（无需管理员）：默认安装到 %LOCALAPPDATA%\Programs\Alan
; 绝不读写 %APPDATA%\com.commandroom.app 数据目录（安装/卸载都不动账号数据）。
Unicode true
!include "MUI2.nsh"

!define APP_NAME "Alan Slint V1.1"
!define APP_EXE "AlanNative.exe"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\AlanSlint"

Name "Alan Slint V1.1"
OutFile "..\..\out\Alan_Slint_V1.1_x64-setup.exe"
InstallDir "$LOCALAPPDATA\Programs\Alan"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
RequestExecutionLevel user
ShowInstDetails show
ShowUninstDetails show

!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

Section "安装 Alan Slint V1.1" SecInstall
  SetOutPath "$INSTDIR"
  SetOverwrite on

  ; 安装前先结束正在运行的旧进程，避免覆盖失败
  nsExec::ExecToLog 'taskkill /IM "${APP_EXE}" /F'
  Sleep 300

  File "..\..\out\AlanNative.exe"

  CreateShortCut "$DESKTOP\Alan Slint V1.1.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateDirectory "$SMPROGRAMS\Alan Slint V1.1"
  CreateShortCut "$SMPROGRAMS\Alan Slint V1.1\Alan Slint V1.1.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  CreateShortCut "$SMPROGRAMS\Alan Slint V1.1\卸载 Alan Slint V1.1.lnk" "$INSTDIR\uninstall.exe"

  WriteUninstaller "$INSTDIR\uninstall.exe"

  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "1.1"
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

  Delete "$DESKTOP\Alan Slint V1.1.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1\Alan Slint V1.1.lnk"
  Delete "$SMPROGRAMS\Alan Slint V1.1\卸载 Alan Slint V1.1.lnk"
  RMDir "$SMPROGRAMS\Alan Slint V1.1"

  Delete "$INSTDIR\${APP_EXE}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_KEY}"
  ; 注意：卸载绝不删除 %APPDATA%\com.commandroom.app 账号数据（与旧版 Alan 共用）
SectionEnd
