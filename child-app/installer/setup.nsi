; アプリは x64 だけなので、installer も 64 bit にする (32 bit の Windows には入れない)。
Target amd64-unicode
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "Sections.nsh"
!include "x64.nsh"

!define PRODUCT "Kotoyose Child"
!define PRODUCT_ROOT "$LOCALAPPDATA\Programs\${PRODUCT}"
!define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\KotoyoseChild"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define APP "$INSTDIR\${PRODUCT_VERSION}\bin\kotoyose-child-app.exe"
!define BACKGROUND "$INSTDIR\${PRODUCT_VERSION}\bin\kotoyose-child-background.exe"

Name "${PRODUCT} ${PRODUCT_VERSION}"
OutFile "${OUTPUT}"
InstallDir "${PRODUCT_ROOT}"
VIProductVersion "${FILE_VERSION}"
VIAddVersionKey /LANG=1041 "ProductName" "${PRODUCT}"
VIAddVersionKey /LANG=1041 "FileDescription" "${PRODUCT} セットアップ"
VIAddVersionKey /LANG=1041 "FileVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1041 "ProductVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1041 "LegalCopyright" "Kotoyose contributors"

Var Options

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Kotoyose Child を起動する"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchChild
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Japanese"

Section "Kotoyose の実行に必要な部品 (PyPI から取得)" SEC_BASE
    SectionIn RO
SectionEnd

Section "Claude (公式の Claude Agent SDK、claude.exe を含む) を公式の PyPI から取得する" SEC_CLAUDE
SectionEnd

Section "サインイン時に起動" SEC_AUTOSTART
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
    !insertmacro MUI_DESCRIPTION_TEXT ${SEC_BASE} "アプリと Python を配置し、実行部品を PyPI から取得します。インターネット接続が必要です。"
    !insertmacro MUI_DESCRIPTION_TEXT ${SEC_CLAUDE} "Claude を使用できるようにします。追加のダウンロードは約 167 MB です。"
    !insertmacro MUI_DESCRIPTION_TEXT ${SEC_AUTOSTART} "現在のユーザーが Windows にサインインしたときにトレイで起動します。"
!insertmacro MUI_FUNCTION_DESCRIPTION_END

!macro CheckInstance
    ; The process owns this handle until the installer exits.
    System::Call 'kernel32::SetLastError(i 0)'
    System::Call 'kernel32::CreateMutexW(p 0, i 0, w "KotoyoseChildInstaller") p .r0 ?e'
    Pop $1
    ${If} $0 == 0
    ${OrIf} $1 == 183 ; ERROR_ALREADY_EXISTS
        MessageBox MB_ICONEXCLAMATION|MB_OK "別のセットアップまたはアンインストールが実行中です。" /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}

    ; The running child holds the first byte for its entire lifetime.
    ${If} ${FileExists} "$LOCALAPPDATA\kotoyose-child\instance.lock"
        System::Call 'kernel32::CreateFileW(w "$LOCALAPPDATA\kotoyose-child\instance.lock", i 0xC0000000, i 7, p 0, i 3, i 0x80, p 0) p .r0'
        StrCpy $1 0
        ${If} $0 != -1
            System::Call 'kernel32::LockFile(p r0, i 0, i 0, i 1, i 0) i .r1'
            System::Call 'kernel32::CloseHandle(p r0)'
        ${EndIf}
        ${If} $1 == 0
            MessageBox MB_ICONEXCLAMATION|MB_OK "タスクトレイの Kotoyose Child を終了してから、もう一度実行してください。" /SD IDOK
            SetErrorLevel 1
            Abort
        ${EndIf}
    ${EndIf}
!macroend

Function .onInit
    SetShellVarContext current
    StrCpy $INSTDIR "${PRODUCT_ROOT}"
    ${IfNot} ${RunningX64}
        MessageBox MB_ICONSTOP|MB_OK "Kotoyose Child には Windows 11 x64 が必要です。" /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    SetRegView 64
    !insertmacro CheckInstance
    ${GetParameters} $Options
    ClearErrors
    ${GetOptions} $Options "/NOCLAUDE" $0
    ${IfNot} ${Errors}
        !insertmacro UnselectSection ${SEC_CLAUDE}
    ${EndIf}
    ClearErrors
FunctionEnd

Function LaunchChild
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin"
    Exec '"${BACKGROUND}"'
FunctionEnd

Section -Install
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin"
    File "${PAYLOAD}/bin/kotoyose-child-app.exe"
    File "${PAYLOAD}/bin/kotoyose-child-background.exe"
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin\parts"
    File "${PAYLOAD}/bin/parts/*.whl"
    ${If} ${SectionIsSelected} ${SEC_CLAUDE}
        File /oname=requirements.txt "${PAYLOAD}/requirements-claude.txt"
    ${Else}
        File /oname=requirements.txt "${PAYLOAD}/requirements-base.txt"
    ${EndIf}
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\python"
    File /r "${PAYLOAD}/python/*"
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\licenses"
    File /r "${PAYLOAD}/licenses/*"

    DetailPrint "公式の PyPI から実行部品を取得しています。"
    nsExec::ExecToLog '"${APP}" repair'
    Pop $0
    ${If} $0 != 0
        DetailPrint "実行部品の取得に失敗しました ($0)。"
        MessageBox MB_ICONEXCLAMATION|MB_OK "実行部品の取得に失敗しました。アプリのインストールを続けます。接続を確認し、セットアップを再実行するか、インストール先の bin フォルダーで kotoyose-child-app.exe repair を実行してください。" /SD IDOK
        SetErrorLevel 2
    ${EndIf}

    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin"
    CreateShortCut "$SMPROGRAMS\${PRODUCT}.lnk" "${BACKGROUND}"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    WriteRegStr HKCU "${ARP}" "DisplayName" "${PRODUCT}"
    WriteRegStr HKCU "${ARP}" "DisplayVersion" "${PRODUCT_VERSION}"
    WriteRegStr HKCU "${ARP}" "InstallLocation" "$INSTDIR\${PRODUCT_VERSION}"
    WriteRegStr HKCU "${ARP}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegDWORD HKCU "${ARP}" "NoModify" 1
    WriteRegDWORD HKCU "${ARP}" "NoRepair" 1
    ${If} ${SectionIsSelected} ${SEC_AUTOSTART}
        nsExec::ExecToLog '"${APP}" autostart on'
    ${Else}
        nsExec::ExecToLog '"${APP}" autostart off'
    ${EndIf}
    Pop $0
    ${If} $0 != 0
        MessageBox MB_ICONEXCLAMATION|MB_OK "サインイン時の起動設定を変更できませんでした。トレイの設定画面で確認してください。" /SD IDOK
        SetErrorLevel 2
    ${EndIf}
SectionEnd

Function un.onInit
    SetShellVarContext current
    SetRegView 64
    ${If} $INSTDIR != "${PRODUCT_ROOT}"
        SetErrorLevel 1
        Abort
    ${EndIf}
    !insertmacro CheckInstance
FunctionEnd

Section "un.Kotoyose Child のプログラムを削除"
    SectionIn RO
    SetOutPath "$LOCALAPPDATA"
    ClearErrors
    RMDir /r "$INSTDIR"
    ${If} ${Errors}
        MessageBox MB_ICONSTOP|MB_OK "プログラムを削除できませんでした。Kotoyose Child を終了してから再実行してください。" /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    DeleteRegValue HKCU "${RUN}" "KotoyoseChild"
    Delete "$SMPROGRAMS\${PRODUCT}.lnk"
    DeleteRegKey HKCU "${ARP}"
SectionEnd

Section /o "un.登録情報・方針・ログも削除"
    RMDir /r "$LOCALAPPDATA\kotoyose-child"
SectionEnd
