; Administrator installer for Ekorre, built by the release workflow:
;
; The service updates itself with `Setup.exe /S /UPDATE /D=<folder>`, as SYSTEM.
;   makensis -DVERSION=<x.y.z> -DARCH=<x64|arm64> -DSTAGE=<staged_dir> -DICON=<ekorre.ico> -DOUTPUT=<Setup.exe> installer.nsi
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "WinVer.nsh"
!include "FileFunc.nsh"

Name "Ekorre"
OutFile "${OUTPUT}"
InstallDir "$PROGRAMFILES64\Ekorre"
RequestExecutionLevel admin
SetCompressor /SOLID lzma

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\ekorre-ui.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start Ekorre"

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1033 "ProductName" "Ekorre"
VIAddVersionKey /LANG=1033 "FileDescription" "Ekorre installer"
VIAddVersionKey /LANG=1033 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "ProductVersion" "${VERSION}"
VIAddVersionKey /LANG=1033 "LegalCopyright" "Copyright (c) 2026 Microck"

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Ekorre"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var IsUpdate
Var Previous
Var FilesFailed

; Programs that run cannot be overwritten, but they can be moved. So the window and the browser's
; native host stay open during an update, and the window starts the new version by itself.
!macro ForEachProgram Do
  !insertmacro ${Do} "ekorred.exe"
  !insertmacro ${Do} "ekorre.exe"
  !insertmacro ${Do} "ekorre-nmh.exe"
  !insertmacro ${Do} "ekorre-ui.exe"
  !insertmacro ${Do} "wintun.dll"
  !insertmacro ${Do} "dbip-country-lite.mmdb"
  !insertmacro ${Do} "install-service.ps1"
!macroend
!macro PutAside File
  Rename "$INSTDIR\${File}" "$Previous\${File}"
!macroend
!macro PutBack File
  ${If} ${FileExists} "$Previous\${File}"
    Delete "$INSTDIR\${File}"
    Rename "$Previous\${File}" "$INSTDIR\${File}"
    ; What is still there did not get back.
    ${If} ${FileExists} "$Previous\${File}"
      StrCpy $FilesFailed 1
    ${EndIf}
  ${EndIf}
!macroend

; What an earlier update left, because a program still ran from there.
!macro DeletePrevious un
Function ${un}DeletePrevious
  FindFirst $0 $1 "$INSTDIR\previous-*"
  ${DoWhile} $1 != ""
    RMDir /r /REBOOTOK "$INSTDIR\$1"
    FindNext $0 $1
  ${Loop}
  FindClose $0
FunctionEnd
!macroend
!insertmacro DeletePrevious ""
!insertmacro DeletePrevious "un."

Function .onInit
  StrCpy $IsUpdate 0
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${IfNot} ${Errors}
    StrCpy $IsUpdate 1
  ${EndIf}
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "Ekorre requires 64-bit Windows."
    Abort
  ${EndIf}
  !if "${ARCH}" == "arm64"
    ${IfNot} ${IsNativeARM64}
      MessageBox MB_OK|MB_ICONSTOP "This installer is for Windows on Arm. Download the x64 installer instead."
      Abort
    ${EndIf}
  !endif
  ${IfNot} ${AtLeastWin10}
    MessageBox MB_OK|MB_ICONSTOP "Ekorre requires Windows 10 or newer."
    Abort
  ${EndIf}
FunctionEnd

Section "Ekorre"
  SetShellVarContext all
  SetRegView 64
  ${If} $IsUpdate == 0
    nsExec::Exec 'taskkill /f /im ekorre-ui.exe'
    Pop $0
    nsExec::Exec 'taskkill /f /im ekorre-nmh.exe'
    Pop $0
  ${EndIf}
  ; Unlike sc.exe, net.exe waits until the service has stopped and its files are free.
  nsExec::Exec 'net.exe stop Ekorre'
  Pop $0
  Sleep 500

  Call DeletePrevious
  ${If} $IsUpdate == 1
    ; A name that is free, also when an old folder still waits for the next start of Windows.
    System::Call 'kernel32::GetTickCount()i .r0'
    StrCpy $Previous "$INSTDIR\previous-$0"
    CreateDirectory "$Previous"
    !insertmacro ForEachProgram PutAside
  ${EndIf}

  SetOutPath "$INSTDIR"
  ClearErrors
  File /r "${STAGE}\*.*"
  StrCpy $FilesFailed 0
  ${If} ${Errors}
  ${AndIf} $IsUpdate == 1
    ; A silent installer skips a file that it cannot write, and says nothing. An update moved the
    ; programs that run, so here that is always a failure.
    StrCpy $FilesFailed 1
  ${EndIf}

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Ekorre.lnk" "$INSTDIR\ekorre-ui.exe" "" "$INSTDIR\ekorre-ui.exe" 0

  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "Ekorre"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "Microck"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "https://ekorre.micr.dev"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\ekorre-ui.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1

  ; Install and start the privileged background service, authorizing the installing user. An update
  ; runs as SYSTEM and keeps the users that are there.
  StrCpy $1 ""
  ${If} $IsUpdate == 1
    StrCpy $1 "-KeepUsers"
  ${EndIf}
  StrCpy $0 1
  ${If} $FilesFailed == 0
    nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\install-service.ps1" $1'
    Pop $0
  ${EndIf}
  ${If} $0 != "0"
  ${AndIf} $IsUpdate == 1
    ; The version from before works, and the user may have no network without a service.
    ; A virus scanner can hold the new files for a moment, so this gets three tries.
    StrCpy $2 0
    ${Do}
      IntOp $2 $2 + 1
      StrCpy $FilesFailed 0
      !insertmacro ForEachProgram PutBack
      nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\install-service.ps1" -KeepUsers'
      Pop $1
      ${If} $1 == "0"
      ${AndIf} $FilesFailed == 0
        ${Break}
      ${EndIf}
      ; It runs from the files that have to go.
      nsExec::Exec 'net.exe stop Ekorre'
      Pop $3
      Sleep 3000
    ${LoopUntil} $2 >= 3
    ; 3 means that the version from before works again, and 4 that someone has to install Ekorre anew.
    ${If} $1 == "0"
    ${AndIf} $FilesFailed == 0
      SetErrorLevel 3
    ${Else}
      SetErrorLevel 4
    ${EndIf}
    Quit
  ${EndIf}
  ; Without the service the window can do nothing, so this must not look like a success.
  ${If} $0 != "0"
    MessageBox MB_OK|MB_ICONSTOP "Ekorre could not install its background service. Click Show details to see why." /SD IDOK
    Abort "The background service was not installed."
  ${EndIf}
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  Call DeletePrevious
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64
  nsExec::Exec 'taskkill /f /im ekorre-ui.exe'
  Pop $0
  nsExec::Exec 'taskkill /f /im ekorre-nmh.exe'
  Pop $0
  ; Always stop the service and clear WFP/Hyper-V/WinINET rules before deleting binaries.
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\install-service.ps1" -Uninstall'
  Pop $0
  ; ekorred.exe is the only thing that can lift a block it left behind, so it stays until that worked.
  ${If} $0 != "0"
    MessageBox MB_OK|MB_ICONSTOP "Ekorre could not remove its background service, so nothing was deleted. Click Show details to see why." /SD IDOK
    Abort "The background service was not removed."
  ${EndIf}
  Sleep 500

  Call un.DeletePrevious
  Delete "$SMPROGRAMS\Ekorre.lnk"
  RMDir /r "$INSTDIR\licenses"
  Delete "$INSTDIR\ekorred.exe"
  Delete "$INSTDIR\ekorre.exe"
  Delete "$INSTDIR\ekorre-nmh.exe"
  Delete "$INSTDIR\ekorre-ui.exe"
  Delete "$INSTDIR\wintun.dll"
  Delete "$INSTDIR\dbip-country-lite.mmdb"
  Delete "$INSTDIR\install-service.ps1"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\NOTICE.txt"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKLM "${UNINSTALL_KEY}"
SectionEnd
