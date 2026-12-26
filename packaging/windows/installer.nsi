; Administrator installer for Ekorre, built by the release workflow:
;   makensis -DVERSION=<x.y.z> -DARCH=<x64|arm64> -DSTAGE=<staged_dir> -DICON=<ekorre.ico> -DOUTPUT=<Setup.exe> installer.nsi
Unicode true
!include "MUI2.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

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

Function .onInit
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
  nsExec::Exec 'taskkill /f /im ekorre-ui.exe'
  Pop $0
  ; Unlike sc.exe, net.exe waits until the service has stopped and its files are free.
  nsExec::Exec 'net.exe stop Ekorre'
  Pop $0
  Sleep 500

  SetOutPath "$INSTDIR"
  File /r "${STAGE}\*.*"

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Ekorre.lnk" "$INSTDIR\ekorre-ui.exe" "" "$INSTDIR\ekorre-ui.exe" 0

  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayName" "Ekorre"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "Publisher" "Microck"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "URLInfoAbout" "https://ekorre.micr.dev"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\ekorre-ui.exe"
  WriteRegStr HKLM "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINSTALL_KEY}" "NoRepair" 1

  ; Install and start the privileged background service, authorizing the installing user.
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$INSTDIR\install-service.ps1"'
  Pop $0
  ; Without the service the window can do nothing, so this must not look like a success.
  ${If} $0 != "0"
    MessageBox MB_OK|MB_ICONSTOP "Ekorre could not install its background service. Click Show details to see why." /SD IDOK
    Abort "The background service was not installed."
  ${EndIf}
SectionEnd

Section "Uninstall"
  SetShellVarContext all
  SetRegView 64
  nsExec::Exec 'taskkill /f /im ekorre-ui.exe'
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
