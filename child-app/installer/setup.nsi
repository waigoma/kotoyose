; アプリは x64 だけなので、installer も 64 bit にする (32 bit の Windows には入れない)。
Target amd64-unicode
RequestExecutionLevel user
SetCompressor /SOLID lzma
ShowInstDetails show
ShowUninstDetails show

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "Sections.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!define PRODUCT "Kotoyose Child"
!define PRODUCT_ROOT "$LOCALAPPDATA\Programs\${PRODUCT}"
!define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\KotoyoseChild"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define APP "$INSTDIR\${PRODUCT_VERSION}\bin\kotoyose-child-app.exe"
!define BACKGROUND "$INSTDIR\${PRODUCT_VERSION}\bin\kotoyose-child-background.exe"

Name "${PRODUCT} ${PRODUCT_VERSION}"
OutFile "${OUTPUT}"
InstallDir "${PRODUCT_ROOT}"
InstallDirRegKey HKCU "${ARP}" "InstallRoot"
VIProductVersion "${FILE_VERSION}"
VIAddVersionKey /LANG=1033 "ProductName" "${PRODUCT}"
VIAddVersionKey /LANG=1033 "FileDescription" "${PRODUCT} Setup"
VIAddVersionKey /LANG=1033 "FileVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${PRODUCT_VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Kotoyose contributors"

Var CheckedDirectory
Var PreviousVersion
Var RuntimeFailed
Var InstallerMutex
Var OtherRoot

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!define MUI_COMPONENTSPAGE_SMALLDESC
!insertmacro MUI_PAGE_COMPONENTS
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE CheckDirectory
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Launch now"
!define MUI_FINISHPAGE_TEXT "Setup has installed Kotoyose Child. Open Settings from the system tray, then select Components to add providers."
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchChild
!define MUI_PAGE_CUSTOMFUNCTION_SHOW ShowFinish
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_COMPONENTS
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Core runtime" SEC_BASE
    SectionIn RO
SectionEnd

Section "Start at sign-in" SEC_AUTOSTART
SectionEnd

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
    !insertmacro MUI_DESCRIPTION_TEXT ${SEC_BASE} "Installs the app and Python. Downloads runtime packages from PyPI."
    !insertmacro MUI_DESCRIPTION_TEXT ${SEC_AUTOSTART} "Opens Kotoyose Child in the system tray when you sign in to Windows."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

!macro CheckInstance
    ; The process owns this handle until the installer exits.
    System::Call 'kernel32::SetLastError(i 0)'
    System::Call 'kernel32::CreateMutexW(p 0, i 0, w "KotoyoseChildInstaller") p .r0 ?e'
    Pop $1
    ${If} $0 == 0
    ${OrIf} $1 == 183 ; ERROR_ALREADY_EXISTS
        ${If} $0 != 0
            System::Call 'kernel32::CloseHandle(p r0)'
        ${EndIf}
        MessageBox MB_ICONEXCLAMATION|MB_OK "Another setup or uninstall is already running." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    StrCpy $InstallerMutex $0

    ; The running child holds the first byte for its entire lifetime.
    ${If} ${FileExists} "$LOCALAPPDATA\kotoyose-child\instance.lock"
        System::Call 'kernel32::CreateFileW(w "$LOCALAPPDATA\kotoyose-child\instance.lock", i 0xC0000000, i 7, p 0, i 3, i 0x80, p 0) p .r0'
        StrCpy $1 0
        ${If} $0 != -1
            System::Call 'kernel32::LockFile(p r0, i 0, i 0, i 1, i 0) i .r1'
            System::Call 'kernel32::CloseHandle(p r0)'
        ${EndIf}
        ${If} $1 == 0
            MessageBox MB_ICONEXCLAMATION|MB_OK "Exit Kotoyose Child from the system tray, then try again." /SD IDOK
            SetErrorLevel 1
            Abort
        ${EndIf}
    ${EndIf}
!macroend

Function .onInit
    SetShellVarContext current
    ${IfNot} ${RunningX64}
        MessageBox MB_ICONSTOP|MB_OK "Kotoyose Child requires Windows 11 x64." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    SetRegView 64
    !insertmacro CheckInstance
FunctionEnd

Function LaunchChild
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin"
    Exec '"${BACKGROUND}"'
FunctionEnd

Function ReleaseInstallerMutex
    ${If} $InstallerMutex != 0
        System::Call 'kernel32::CloseHandle(p $InstallerMutex)'
        StrCpy $InstallerMutex 0
    ${EndIf}
FunctionEnd

Function AcquireInstallerMutex
    System::Call 'kernel32::SetLastError(i 0)'
    System::Call 'kernel32::CreateMutexW(p 0, i 0, w "KotoyoseChildInstaller") p .r0 ?e'
    Pop $1
    ${If} $0 == 0
    ${OrIf} $1 == 183 ; ERROR_ALREADY_EXISTS
        ${If} $0 != 0
            System::Call 'kernel32::CloseHandle(p r0)'
        ${EndIf}
        StrCpy $InstallerMutex 0
    ${Else}
        StrCpy $InstallerMutex $0
    ${EndIf}
FunctionEnd

Function ProviderRepairPending
    StrCpy $0 0
    ${If} ${FileExists} "$INSTDIR\${PRODUCT_VERSION}\python\claude.needs-reinstall"
    ${OrIf} ${FileExists} "$INSTDIR\${PRODUCT_VERSION}\python\codex.needs-reinstall"
        StrCpy $0 1
    ${EndIf}
FunctionEnd

Function CheckDirectory
directory_start:
    GetFullPathName $INSTDIR "$INSTDIR"
    ${GetRoot} "$INSTDIR" $0
    ${If} $0 == ""
    ${OrIf} $INSTDIR == "$0"
    ${OrIf} $INSTDIR == "$0\"
        MessageBox MB_ICONSTOP|MB_OK "Choose a folder inside the drive. Setup cannot install in the drive root." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}

    ReadRegStr $1 HKCU "${ARP}" "InstallRoot"
    ReadRegStr $PreviousVersion HKCU "${ARP}" "DisplayVersion"
    ${If} $1 != ""
        GetFullPathName $1 "$1"
        ${If} $INSTDIR != $1
            ${If} ${FileExists} "$1\Uninstall.exe"
            ${OrIf} ${FileExists} "$1\$PreviousVersion\bin\kotoyose-child-app.exe"
                StrCpy $OtherRoot $1
                MessageBox MB_ICONQUESTION|MB_YESNOCANCEL "Kotoyose Child is already installed in $OtherRoot.$\r$\n$\r$\nYes uses that folder.$\r$\nNo uninstalls it, then installs in the folder you chose.$\r$\nCancel closes Setup." /SD IDCANCEL IDYES reuse IDNO remove_other
                SetErrorLevel 1
                Abort
            ${EndIf}
            StrCpy $PreviousVersion ""
        ${EndIf}
    ${EndIf}
    Goto path_length

remove_other:
    ${IfNot} ${FileExists} "$OtherRoot\Uninstall.exe"
        MessageBox MB_ICONSTOP|MB_OK "The existing installation has no uninstaller. Remove it from $OtherRoot, then run Setup again." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    ; The uninstaller takes the same mutex. Release it, wait, then take it back.
    Call ReleaseInstallerMutex
    ExecWait '"$OtherRoot\Uninstall.exe" /S _?=$OtherRoot' $2
    Call AcquireInstallerMutex
    ${If} $InstallerMutex == 0
        MessageBox MB_ICONSTOP|MB_OK "Another setup started while the existing installation was being removed." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    ${If} $2 != 0
        MessageBox MB_ICONSTOP|MB_OK "Could not uninstall the existing installation. Remove it from Windows Settings, then run Setup again." /SD IDOK
        SetErrorLevel 1
        Abort
    ${EndIf}
    StrCpy $PreviousVersion ""

path_length:
    ${If} $CheckedDirectory != $INSTDIR
        StrLen $0 "$INSTDIR\${PRODUCT_VERSION}"
        ${If} $0 >= 120
            DetailPrint "The installation path may exceed Windows path limits after Python packages are added."
            MessageBox MB_ICONEXCLAMATION|MB_YESNO "Python packages may exceed Windows path limits in this folder. Long paths stay under Windows' own setting. Choose No to pick a shorter path, or Yes to continue." /SD IDYES IDYES checked
            SetErrorLevel 1
            Abort
        ${EndIf}
    ${EndIf}
checked:
    StrCpy $CheckedDirectory $INSTDIR
    SetErrorLevel 0
    Return
reuse:
    StrCpy $INSTDIR $OtherRoot
    Goto directory_start
FunctionEnd

Function ShowFinish
    Call ProviderRepairPending
    ${If} $0 == 1
        ${If} $RuntimeFailed == "1"
            ${NSD_SetText} $mui.FinishPage.Text "The base runtime could not be installed. Run Setup again when PyPI is reachable. Providers marked Needs reinstall can also be repaired in Components once the runtime is ready."
        ${Else}
            ${NSD_SetText} $mui.FinishPage.Text "One or more providers need reinstalling. Open Settings from the system tray, select Components, and choose Repair when PyPI is reachable."
        ${EndIf}
    ${EndIf}
FunctionEnd

Section -Install
    Call CheckDirectory
    ${If} ${FileExists} "$INSTDIR\${PRODUCT_VERSION}\*"
    ${AndIfNot} ${FileExists} "$INSTDIR\${PRODUCT_VERSION}\kotoyose-child.install"
        ; Earlier installers had no marker, and only used the default location.
        ${If} $INSTDIR != "${PRODUCT_ROOT}"
        ${OrIfNot} ${FileExists} "${APP}"
        ${OrIfNot} ${FileExists} "$INSTDIR\${PRODUCT_VERSION}\python\python.exe"
            MessageBox MB_ICONSTOP|MB_OK "This location already contains a folder named ${PRODUCT_VERSION}. Choose a different installation directory." /SD IDOK
            SetErrorLevel 1
            Abort
        ${EndIf}
    ${EndIf}
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin"
    File "${PAYLOAD}/bin/kotoyose-child-app.exe"
    File "${PAYLOAD}/bin/kotoyose-child-background.exe"
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin\parts"
    File "${PAYLOAD}/bin/parts/*.whl"
    File "${PAYLOAD}/bin/parts/requirements*.txt"
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\python"
    File /r "${PAYLOAD}/python/*"
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\licenses"
    File /r "${PAYLOAD}/licenses/*"

    DetailPrint "Installing the base runtime packages from PyPI."
    ${If} $PreviousVersion == ""
        nsExec::ExecToLog '"${APP}" repair'
    ${Else}
        nsExec::ExecToLog '"${APP}" repair --previous "$PreviousVersion"'
    ${EndIf}
    Pop $0
    ${If} $0 != 0
        StrCpy $RuntimeFailed "1"
        DetailPrint "Could not install the base runtime packages ($0)."
        MessageBox MB_ICONEXCLAMATION|MB_OK "The app was installed, but the runtime packages could not be installed. Check your connection and run Setup again, or run kotoyose-child-app.exe repair from the installed bin folder." /SD IDOK
        SetErrorLevel 2
    ${EndIf}
    Call ProviderRepairPending
    ${If} $0 == 1
        DetailPrint "One or more providers need reinstalling. Open Settings, then Components, and choose Repair once the runtime is ready."
    ${EndIf}

    FileOpen $0 "$INSTDIR\${PRODUCT_VERSION}\kotoyose-child.install" w
    FileClose $0
    SetOutPath "$INSTDIR\${PRODUCT_VERSION}\bin"
    CreateShortCut "$SMPROGRAMS\${PRODUCT}.lnk" "${BACKGROUND}"
    WriteUninstaller "$INSTDIR\Uninstall.exe"
    WriteRegStr HKCU "${ARP}" "DisplayName" "${PRODUCT}"
    WriteRegStr HKCU "${ARP}" "DisplayVersion" "${PRODUCT_VERSION}"
    WriteRegStr HKCU "${ARP}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${ARP}" "InstallRoot" "$INSTDIR"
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
        MessageBox MB_ICONEXCLAMATION|MB_OK "Could not change start at sign-in. Open Settings from the system tray to check." /SD IDOK
        SetErrorLevel 2
    ${EndIf}
SectionEnd

Function un.onInit
    SetShellVarContext current
    SetRegView 64
    IfFileExists "$INSTDIR\${PRODUCT_VERSION}\kotoyose-child.install" +3
        SetErrorLevel 1
        Abort
    !insertmacro CheckInstance
FunctionEnd

!macro RemoveInstalledFolder NAME
    ${If} ${FileExists} "$INSTDIR\$1\${NAME}"
        RMDir /r "$INSTDIR\$1\${NAME}"
    ${EndIf}
!macroend

Section "un.Program files" UN_SEC_BASE
    SectionIn RO
    SetOutPath "$LOCALAPPDATA"
    ; Remove marked versions and older versions identified by their app executables.
    FindFirst $0 $1 "$INSTDIR\*"
    ${DoWhile} $1 != ""
        ${If} $1 != "."
        ${AndIf} $1 != ".."
        ${AndIf} ${FileExists} "$INSTDIR\$1\*"
            Call un.RemoveVersion
        ${EndIf}
        FindNext $0 $1
    ${Loop}
    FindClose $0
    Delete "$INSTDIR\Uninstall.exe"
    RMDir "$INSTDIR"
    ReadRegStr $0 HKCU "${ARP}" "InstallRoot"
    ${If} $0 == $INSTDIR
        DeleteRegValue HKCU "${RUN}" "KotoyoseChild"
        Delete "$SMPROGRAMS\${PRODUCT}.lnk"
        DeleteRegKey HKCU "${ARP}"
    ${EndIf}
SectionEnd

Function un.RemoveVersion
    System::Call 'kernel32::GetFileAttributesW(w "$INSTDIR\$1") i .r2'
    IntOp $2 $2 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
    ${If} $2 != 0
        Return
    ${EndIf}
    ${If} ${FileExists} "$INSTDIR\$1\kotoyose-child.install"
    ${OrIf} ${FileExists} "$INSTDIR\$1\bin\kotoyose-child-app.exe"
    ${OrIf} ${FileExists} "$INSTDIR\$1\bin\kotoyose-child-background.exe"
            ClearErrors
            !insertmacro RemoveInstalledFolder "bin"
            !insertmacro RemoveInstalledFolder "python"
            !insertmacro RemoveInstalledFolder "licenses"
            ${If} ${Errors}
                FindClose $0
                MessageBox MB_ICONSTOP|MB_OK "Could not remove the program files. Exit Kotoyose Child and try again." /SD IDOK
                SetErrorLevel 1
                Abort
            ${EndIf}
            Delete "$INSTDIR\$1\kotoyose-child.install"
            RMDir "$INSTDIR\$1"
    ${EndIf}
FunctionEnd

Section /o "un.Settings and logs" UN_SEC_STATE
    RMDir /r "$LOCALAPPDATA\kotoyose-child"
SectionEnd

!insertmacro MUI_UNFUNCTION_DESCRIPTION_BEGIN
    !insertmacro MUI_DESCRIPTION_TEXT ${UN_SEC_BASE} "Removes the app and its installed runtimes."
    !insertmacro MUI_DESCRIPTION_TEXT ${UN_SEC_STATE} "Also removes enrollment, policy, settings, and logs."
!insertmacro MUI_UNFUNCTION_DESCRIPTION_END
