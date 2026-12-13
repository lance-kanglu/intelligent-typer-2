; 智能跟打器的 NSIS 安装脚本。
;
; 由 nsis\build.ps1 调用 makensis 编译，版本号通过 /D 传入：
;   APP_VERSION   2.5.2         (显示用)
;   APP_VERSION4  2.5.2.0       (VIProductVersion 要求的四段)
;
; 安装是当前用户级 (装进 %LOCALAPPDATA%\Programs\IntelligentTyper2)，不请求管理员权限；
; 卸载信息写在 HKCU 的 Uninstall 键下，控制面板的「程序和功能」同样能看到。
; 安装包内只放 dist\ 里的发布文件，不含以前生成的安装包自身。

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
SetCompressorDictSize 64
RequestExecutionLevel user
CRCCheck on

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

!ifndef APP_VERSION
  !error "缺少 APP_VERSION 定义，请用 nsis\build.ps1 编译。"
!endif
!ifndef APP_VERSION4
  !error "缺少 APP_VERSION4 定义，请用 nsis\build.ps1 编译。"
!endif

; ---------------------------------------------------------------- 项目常量

!define APP_NAME "智能跟打器"
!define APP_FILE_NAME "IntelligentTyper2"
!define APP_EXE "${APP_FILE_NAME}.exe"
!define APP_REG_KEY "IntelligentTyper2"
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_REG_KEY}"

; 程序的数据目录，见 src\config.rs 的 Paths::resolve
!define CONFIG_DIR "$APPDATA\intelligent-typer-2"

; 本脚本所在目录与它旁边的产物目录，相对路径都以脚本文件为基准解析
!define SCRIPT_DIR "${__FILEDIR__}"
!define DIST_DIR "${SCRIPT_DIR}\..\dist"
!define ICON_DIR "${SCRIPT_DIR}\icons"
!define LICENSE_FILE "${SCRIPT_DIR}\.build\license.rtf"
!define OUTPUT_NAME "${APP_FILE_NAME}-${APP_VERSION}-Setup.exe"

; ---------------------------------------------------------------- 安装包信息

Name "${APP_NAME}"
OutFile "${DIST_DIR}\${OUTPUT_NAME}"
InstallDir "$LOCALAPPDATA\Programs\${APP_FILE_NAME}"
InstallDirRegKey HKCU "${UNINST_KEY}" "InstallLocation"
BrandingText "${APP_NAME} ${APP_VERSION} 安装程序"

VIProductVersion "${APP_VERSION4}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "FileDescription" "${APP_NAME} 安装程序"
VIAddVersionKey "FileVersion" "${APP_VERSION}"
VIAddVersionKey "ProductVersion" "${APP_VERSION}"
VIAddVersionKey "CompanyName" "Lance Kànglù"
VIAddVersionKey "LegalCopyright" "Copyright (c) 2026 Lance Kànglù"
VIAddVersionKey "OriginalFilename" "${OUTPUT_NAME}"
VIAddVersionKey "InternalName" "${APP_FILE_NAME}"

; ---------------------------------------------------------------- 界面

!define MUI_ICON "${ICON_DIR}\installer.ico"
!define MUI_UNICON "${ICON_DIR}\uninstaller.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "欢迎安装${APP_NAME}"
!define MUI_WELCOMEPAGE_TEXT "这个向导将安装${APP_NAME} ${APP_VERSION}。$\r$\n$\r$\n程序会装进当前用户目录，不需要管理员权限。开始菜单快捷方式一定会创建，桌面快捷方式可以在下一步选择。"
!define MUI_LICENSEPAGE_TEXT_TOP "请阅读下面的许可协议。继续安装表示你接受这些条款。"
!define MUI_COMPONENTSPAGE_SMALLDESC
!define MUI_FINISHPAGE_RUN "$INSTDIR\${APP_EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "运行${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

; ---------------------------------------------------------------- 辅助函数

; 通知资源管理器刷新图标缓存，让新快捷方式立刻用上程序图标
Function RefreshShell
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
FunctionEnd

; 覆盖安装前先卸掉旧版本：旧卸载程序用静默模式跑，因此配置数据按默认选择保留。
; 若旧程序正在运行，它的 exe 删不掉，这里直接中止，避免装到一半留下半套文件。
Function CheckPreviousVersion
  ReadRegStr $0 HKCU "${UNINST_KEY}" "DisplayVersion"
  StrCmp $0 "" done
  ; 用注册表里记录的旧安装目录，用户在这次安装里换了目录也能清掉旧版本
  ReadRegStr $1 HKCU "${UNINST_KEY}" "InstallLocation"
  StrCmp $1 "" 0 +2
  StrCpy $1 "$INSTDIR"
  IfFileExists "$1\Uninstall.exe" 0 done

  IfSilent do_uninstall
  MessageBox MB_YESNO|MB_ICONQUESTION "检测到已安装的${APP_NAME} $0。$\r$\n$\r$\n是否先卸载旧版本？个人配置与文章会保留。" /SD IDYES IDNO done

do_uninstall:
  DetailPrint "正在卸载旧版本 $0 . . ."
  ; _?= 后面的路径不要加引号：它取的是命令行剩余部分，带空格的路径也能整体识别，
  ; 加了引号反而会把引号并进路径。
  ExecWait '"$1\Uninstall.exe" /S _?=$1'

  ; 旧程序在运行就中止, 并保留旧卸载程序, 让用户退出程序后可以再试一次
  IfFileExists "$1\${APP_EXE}" 0 old_removed
  MessageBox MB_ICONSTOP "无法替换正在运行的${APP_NAME}。$\r$\n$\r$\n请先退出程序，再重新安装。" /SD IDOK
  Abort

old_removed:
  Delete "$1\Uninstall.exe"
  RMDir "$1"

done:
FunctionEnd

; ---------------------------------------------------------------- 安装

Section "程序文件 (必需)" SEC_MAIN
  SectionIn RO
  SetShellVarContext current
  Call CheckPreviousVersion

  SetOutPath "$INSTDIR"
  ; 排除以前生成的安装包，否则会把上一版安装包一起打进来
  File /r /x "*-Setup.exe" "${DIST_DIR}\*.*"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; 开始菜单快捷方式是无条件创建的
  CreateShortCut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "Lance Kànglù"
  ; 控制面板里的图标直接取程序 exe 的资源，与程序本身完全一致
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" $0

  Call RefreshShell
SectionEnd

; 桌面快捷方式默认不勾选
Section /o "桌面快捷方式" SEC_DESKTOP
  SetShellVarContext current
  CreateShortCut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0
  Call RefreshShell
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_MAIN} "程序本体、许可文件、开始菜单快捷方式与卸载信息 (必需)。"
  !insertmacro MUI_DESCRIPTION_TEXT ${SEC_DESKTOP} "在桌面创建「${APP_NAME}」快捷方式 (可选)。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ---------------------------------------------------------------- 卸载

Function un.onInit
  SetShellVarContext current
FunctionEnd

Section "Uninstall"
  SetShellVarContext current

  ; 先删 exe：删不掉说明程序还在运行，此时中止，其它文件与注册表原样保留
  IfFileExists "$INSTDIR\${APP_EXE}" 0 exe_removed
  ClearErrors
  Delete "$INSTDIR\${APP_EXE}"
  IfErrors 0 exe_removed
  MessageBox MB_ICONSTOP "无法删除 ${APP_EXE}，程序可能正在运行。$\r$\n$\r$\n请先退出${APP_NAME}，再重新卸载。" /SD IDOK
  Abort

exe_removed:
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "是否同时删除配置数据与文章？$\r$\n$\r$\n位置：${CONFIG_DIR}$\r$\n$\r$\n选择「否」会保留设置与文章，以后重新安装可以继续使用。" /SD IDNO IDNO keep_data
  DetailPrint "正在删除配置数据 . . ."
  RMDir /r "${CONFIG_DIR}"

keep_data:
  DetailPrint "正在删除快捷方式 . . ."
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"

  DetailPrint "正在删除安装文件 . . ."
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD_PARTY_NOTICES.md"
  Delete "$INSTDIR\THIRD_PARTY_LICENSES.md"
  Delete "$INSTDIR\SHA256SUMS.txt"
  Delete "$INSTDIR\Uninstall.exe"
  ; 只删空目录：用户自己放进安装目录的文件不会被连带清掉
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINST_KEY}"
  Call un.RefreshShell
SectionEnd

Function un.RefreshShell
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
FunctionEnd
