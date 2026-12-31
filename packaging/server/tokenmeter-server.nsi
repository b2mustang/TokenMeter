; Installs the server for the whole computer and registers it as a service that
; does not start by itself. build.py passes VERSION, FILES and OUTPUT.
Unicode true
ManifestDPIAware true
RequestExecutionLevel admin
SetCompressor /SOLID lzma

!include LogicLib.nsh
!include MUI2.nsh
!include x64.nsh

!define SERVICE "TokenMeterServer"
!define ACCOUNT "NT SERVICE\${SERVICE}"
!define REGISTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${SERVICE}"
!define GUIDE "https://github.com/b2mustang/TokenMeter/blob/main/docs/REPORT_SERVER.md"

Name "TokenMeter Server"
OutFile "${OUTPUT}"
BrandingText "TokenMeter Server ${VERSION}"
ShowInstDetails show
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "TokenMeter Server"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "TokenMeter Server Setup"
VIAddVersionKey "LegalCopyright" ""

!define MUI_WELCOMEPAGE_TEXT "This installs the server that collects TokenMeter reports in a company's own network.$\r$\n$\r$\nIt does not start by itself, and nothing is opened in the firewall. An administrator sets it up afterwards."
!define MUI_FINISHPAGE_TITLE "TokenMeter Server is installed"
!define MUI_FINISHPAGE_TEXT "It does not run yet. Open PowerShell as administrator and follow the guide to set it up."
!define MUI_FINISHPAGE_LINK "Open the guide"
!define MUI_FINISHPAGE_LINK_LOCATION "${GUIDE}"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Var Data
Var Running
Var New
Var Output

; The exit code in $0. The output goes to the details, so nothing is hidden. A
; command can contain both other kinds of quotes.
!macro Run command
    nsExec::ExecToStack /OEM `${command}`
    Pop $0
    Pop $Output
    DetailPrint $Output
!macroend
!define Run "!insertmacro Run"

!macro Prepare
    ; Always the same folders: other ones could be open to every user.
    StrCpy $INSTDIR "$PROGRAMFILES64\TokenMeter Server"
    SetShellVarContext all
    StrCpy $Data "$APPDATA\TokenMeter Server"
    SetRegView 64
!macroend

Function .onInit
    ${IfNot} ${RunningX64}
        MessageBox MB_ICONSTOP "TokenMeter Server needs 64-bit Windows." /SD IDOK
        SetErrorLevel 2
        Quit
    ${EndIf}
    !insertmacro Prepare
FunctionEnd

Function un.onInit
    !insertmacro Prepare
FunctionEnd

!macro RemoveFiles
    Delete "$INSTDIR\tokenmeter-server.exe"
    Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
    Delete "$INSTDIR\RUST-STD-NOTICES.html.gz"
    Delete "$INSTDIR\uninstall.exe"
    RMDir "$INSTDIR"
!macroend

Function Failed
    Exch $1
    StrCpy $2 $Output
    ; A failed first installation leaves no service and no program. An update
    ; keeps what works.
    ${If} $New == 1
        ${Run} '"$SYSDIR\sc.exe" delete ${SERVICE}'
        SetOutPath "$TEMP"
        !insertmacro RemoveFiles
    ${EndIf}
    ; A silent installation shows no window, so a script reads the reason here.
    ${If} ${Silent}
        System::Call 'kernel32::GetStdHandle(i -11) p .r3'
        FileWrite $3 "$1$\r$\n$2$\r$\n"
    ${EndIf}
    MessageBox MB_ICONSTOP "$1$\r$\n$\r$\n$2" /SD IDOK
    SetErrorLevel 2
    Abort "$1"
FunctionEnd

!macro Fail text
    Push "${text}"
    Call Failed
!macroend
!define Fail "!insertmacro Fail"

Section
    ${Run} '"$SYSDIR\sc.exe" query ${SERVICE}'
    StrCpy $New 0
    ${If} $0 != 0
        StrCpy $New 1
    ${EndIf}
    ; A running server keeps its file open. `net` waits until it has stopped.
    StrCpy $Running 0
    ${If} $New == 0
        ${Run} '"$SYSDIR\net.exe" stop ${SERVICE}'
        ${If} $0 == 0
            StrCpy $Running 1
        ${EndIf}
    ${EndIf}

    SetOutPath "$INSTDIR"
    SetOverwrite try
    ClearErrors
    File "${FILES}\tokenmeter-server.exe"
    File "${FILES}\THIRD-PARTY-NOTICES.txt"
    File "${FILES}\RUST-STD-NOTICES.html.gz"
    ${If} ${Errors}
        ${Fail} "The program could not be replaced. Stop every tokenmeter-server and try again."
    ${EndIf}

    ${If} $New == 1
        ${Run} '"$SYSDIR\sc.exe" create ${SERVICE} binPath= "\"$INSTDIR\tokenmeter-server.exe\" service \"$Data\"" start= demand obj= "${ACCOUNT}" DisplayName= "TokenMeter Server"'
        ${If} $0 != 0
            ${Fail} "The service could not be registered."
        ${EndIf}
        ${Run} '"$SYSDIR\sc.exe" description ${SERVICE} "Collects TokenMeter reports in this company network."'
        ${Run} '"$SYSDIR\sc.exe" failure ${SERVICE} reset= 86400 actions= restart/60000/restart/60000/restart/60000'

        ; Every user may create folders next to this one. A folder that somebody
        ; else made could hold keys that they know, or lead to another place, so it
        ; is not used. A new one is closed to others from its first moment. Only
        ; .NET, because a parent program can hide the modules of PowerShell.
        ${Run} `"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$$ErrorActionPreference = 'Stop'; $$access = [Security.AccessControl.DirectorySecurity]::new(); $$access.SetSecurityDescriptorSddlForm('O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)'); $$folder = [IO.Directory]::CreateDirectory('$Data', $$access); if (($$folder.Attributes -band 1024) -or $$folder.GetAccessControl('Owner').GetOwner([Security.Principal.SecurityIdentifier]).Value -notin 'S-1-5-32-544', 'S-1-5-18') { exit 3 }"`
        ${If} $0 == 3
            ${Fail} "The folder $Data belongs to another user. Move it away and try again."
        ${ElseIf} $0 != 0
            ${Fail} "The folder $Data could not be created."
        ${EndIf}
        ; Administrators, the system and the service. Nobody else.
        ${Run} '"$SYSDIR\icacls.exe" "$Data" /inheritance:r /grant:r "*S-1-5-32-544:(OI)(CI)F" "*S-1-5-18:(OI)(CI)F" "${ACCOUNT}:(OI)(CI)M"'
        ${If} $0 != 0
            ${Fail} "The folder $Data could not be protected."
        ${EndIf}
    ${EndIf}

    WriteUninstaller "$INSTDIR\uninstall.exe"
    WriteRegStr HKLM "${REGISTRY}" "DisplayName" "TokenMeter Server"
    WriteRegStr HKLM "${REGISTRY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKLM "${REGISTRY}" "Publisher" "TokenMeter"
    WriteRegStr HKLM "${REGISTRY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKLM "${REGISTRY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
    WriteRegStr HKLM "${REGISTRY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
    WriteRegDWORD HKLM "${REGISTRY}" "NoModify" 1
    WriteRegDWORD HKLM "${REGISTRY}" "NoRepair" 1

    ${If} $Running == 1
        ${Run} '"$SYSDIR\net.exe" start ${SERVICE}'
        ${If} $0 != 0
            ${Fail} "The new version is installed, but the server did not start again."
        ${EndIf}
    ${EndIf}
SectionEnd

Section "Uninstall"
    ${Run} '"$SYSDIR\net.exe" stop ${SERVICE}'
    ${Run} '"$SYSDIR\sc.exe" delete ${SERVICE}'
    !insertmacro RemoveFiles
    DeleteRegKey HKLM "${REGISTRY}"
    DetailPrint "Names, keys and reports are kept in $Data."
SectionEnd
