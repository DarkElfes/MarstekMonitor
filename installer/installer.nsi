; Per-user installer: no administrator rights. The settings in %APPDATA%\marstek-monitor are never touched.
; Built by build.ps1, which passes VERSION, EXE and OUT.
Unicode true
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define NAME "Marstek Monitor"
!define EXE_NAME "marstek-monitor.exe"
!define UNINSTALL_ROOT "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define UNINSTALL_KEY "${UNINSTALL_ROOT}\MarstekMonitor"
; Version 0.1 was an Electron app with an installer of its own (the key is derived from its appId)
!define ELECTRON_KEY "${UNINSTALL_ROOT}\8f054463-fbea-5e48-9be7-f1df05924842"
!define ELECTRON_UNINSTALLER "Uninstall Marstek Monitor.exe"

Name "${NAME}"
OutFile "${OUT}"
RequestExecutionLevel user
; not "Marstek Monitor": that is the folder of the Electron version, whose uninstaller empties it
InstallDir "$LOCALAPPDATA\Programs\MarstekMonitor"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "FileDescription" "${NAME} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" ""

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE_NAME}"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Windows does not let anybody write to the exe of a running program
!macro WaitUntilClosed
  ${Do}
    ${IfNot} ${FileExists} "$INSTDIR\${EXE_NAME}"
      ${ExitDo}
    ${EndIf}
    ClearErrors
    FileOpen $0 "$INSTDIR\${EXE_NAME}" a
    ${IfNot} ${Errors}
      FileClose $0
      ${ExitDo}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${NAME} is running. Close it, then press Retry." /SD IDCANCEL IDRETRY +2
    Abort
  ${Loop}
!macroend

Function RemoveElectronVersion
  ReadRegStr $0 HKCU "${ELECTRON_KEY}" "UninstallString"
  ${If} $0 == ""
    Return
  ${EndIf}
  ; "C:\...\Marstek Monitor\Uninstall Marstek Monitor.exe" /currentuser -> the folder
  StrCpy $1 $0 1
  ${If} $1 == '"'
    StrCpy $0 $0 "" 1
  ${EndIf}
  StrLen $2 "\${ELECTRON_UNINSTALLER}"
  StrCpy $3 0
  ${Do}
    StrCpy $1 $0 $2 $3
    ${If} $1 == "\${ELECTRON_UNINSTALLER}"
      ${ExitDo}
    ${EndIf}
    ${If} $1 == ""
      Return
    ${EndIf}
    IntOp $3 $3 + 1
  ${Loop}
  StrCpy $0 $0 $3
  ${IfNot} ${FileExists} "$0\${ELECTRON_UNINSTALLER}"
    Return
  ${EndIf}
  MessageBox MB_YESNO|MB_ICONQUESTION "The old Electron version of ${NAME} is installed. Remove it?$\r$\n$\r$\nYour settings are kept." /SD IDNO IDYES +2
  Return
  DetailPrint "Removing the Electron version"
  ; _?= makes it run in place, so that it can be waited for; it then cannot delete itself
  ExecWait '"$0\${ELECTRON_UNINSTALLER}" /currentuser /S _?=$0'
  Delete "$0\${ELECTRON_UNINSTALLER}"
  RMDir "$0"
FunctionEnd

Section
  !insertmacro WaitUntilClosed
  Call RemoveElectronVersion ; before the shortcut, which has the same name
  SetOutPath "$INSTDIR"
  File "/oname=${EXE_NAME}" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${EXE_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\${EXE_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  SectionGetSize 0 $0
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  !insertmacro WaitUntilClosed
  Delete "$INSTDIR\${EXE_NAME}"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
