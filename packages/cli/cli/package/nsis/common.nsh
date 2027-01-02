; Shared by setup.nsi and uninstall.nsi, which define UN: the names of an uninstaller's functions start with "un.".
; nsis.ts passes the APP_* values and the options with /D and writes payload.nsh, whose macros run the macro they are
; given for each file, file type and URL scheme.
;
; Texts are written in backquotes: they may hold both other quotes, and nsis.ts escapes the backquotes in them. A macro
; would read them a second time, so they reach LogicLib and the macros here in a variable.

!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include WinVer.nsh
!include x64.nsh
!include Win\COM.nsh
!include Win\Propkey.nsh
!include Win\RestartManager.nsh
!include payload.nsh

Unicode true
ManifestDPIAware true
ManifestSupportedOS Win10
SetCompressor lzma
SetCompressorDictSize 64
AllowSkipFiles off
!ifdef FOR_ALL
  RequestExecutionLevel admin
!else
  RequestExecutionLevel user
!endif

Name `${APP_NAME}` `${APP_NAME_ACCEL}`
BrandingText " "
VIProductVersion "${APP_VERSION4}"
VIFileVersion "${APP_VERSION4}"
; The FILE_* values are for these alone, which take `$` as it is.
VIAddVersionKey /LANG=0 "ProductName" `${FILE_NAME}`
VIAddVersionKey /LANG=0 "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=0 "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=0 "CompanyName" `${FILE_PUBLISHER}`
VIAddVersionKey /LANG=0 "LegalCopyright" `${FILE_COPYRIGHT}`

!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_KEY}"
; What the installed version consists of, by which the setup of any other version replaces it: a value in Files for each
; path in its folder, in Types for each ProgID, in Extensions for each extension, with the ProgID, and in Schemes for
; each URL scheme, with the owner.
!define INSTALLED "${ENTRY}\Installed"
!define UNINSTALLER "uninstall.exe"
; The setup's own folder in the app's, for the unpacked files and the ones they replace. Only a setup that succeeds empties
; it: after one that was stopped it can hold the only copy of the installed version's files.
!define WORK ".setup-${APP_KEY}"

; Exit codes beside NSIS's own 1 (cancelled by the user) and 2 (aborted).
!define ERROR_ELEVATION_REQUIRED 740
!define ERROR_INSTALL_ALREADY_RUNNING 1618

!ifdef APP_ICON
  !define MUI_ICON "${APP_ICON}"
  !define MUI_UNICON "${APP_ICON}"
!endif

; 1 when the install is for every user of the computer.
Var ForAll
Var Args
; The app's folder, in which the functions here work.
Var AppDir
; The folder in it for the files that are moved out of the way.
Var Old
; How many of the installed version's programs run.
Var Running
Var Session
; 1 when a file could not be moved.
Var Failed

!ifdef PROJECT_INCLUDE
  !include "${PROJECT_INCLUDE}"
!endif

!macro UseScope ALL
  StrCpy $ForAll ${ALL}
  !if ${ALL} = 1
    SetShellVarContext all
  !else
    SetShellVarContext current
  !endif
!macroend

; Calls FUNCTION for each value in a list of the installed version, with its name in $R9. $R7 is empty at first, and
; FUNCTION can keep something there.
!macro EachInstalled LIST FUNCTION
  StrCpy $R7 ""
  StrCpy $R8 0
  ${Do}
    EnumRegValue $R9 SHCTX "${INSTALLED}\${LIST}" $R8
    ${If} $R9 == ""
      ${Break}
    ${EndIf}
    Call ${UN}${FUNCTION}
    IntOp $R8 $R8 + 1
  ${Loop}
!macroend

; The same for each file of this version, with its path in $R9. The uninstaller deletes itself, last of all.
!macro EachFile FUNCTION
  StrCpy $R7 ""
  !define EACH_FILE ${FUNCTION}
  !if "${UN}" == ""
    !insertmacro CallForFile "${UNINSTALLER}" ""
  !endif
  !insertmacro PAYLOAD_FILES CallForFile
  !undef EACH_FILE
!macroend

!macro CallForFile REL SOURCE
  StrCpy $R9 "${REL}"
  Call ${UN}${EACH_FILE}
!macroend

!macro Remove PATH
  StrCpy $0 "${PATH}"
  Call ${UN}Remove
!macroend

Function ${UN}IsAdmin
  UserInfo::GetAccountType
  Pop $0
  ${If} $0 == "Admin"
    StrCpy $0 1
  ${Else}
    StrCpy $0 0
  ${EndIf}
FunctionEnd

; Lets the user close what holds the app's files, or gives up.
Function ${UN}AskRetry
  ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(FilesInUse)" /SD IDCANCEL IDCANCEL`
    Call ${UN}GiveUp
  ${EndIf}
FunctionEnd

; Counts the processes that run the program $R9 and puts them into the Restart Manager's session, when there is one. Given
; the file instead, the Restart Manager would also close whatever else has it open, Explorer included.
Function ${UN}FindProgram
  StrCpy $0 $R9 "" -4
  ${If} $0 != ".exe"
  ${OrIf} $R9 == "${UNINSTALLER}"
  ${OrIfNot} ${FileExists} "$AppDir\$R9"
    Return
  ${EndIf}
  ; A program that runs cannot be opened for writing, which is faster to find out than who runs it.
  ClearErrors
  FileOpen $0 "$AppDir\$R9" a
  ${IfNot} ${Errors}
    FileClose $0
    Return
  ${EndIf}

  ${GetFileName} $R9 $R6
  StrCpy $0 "$AppDir\$R9"
  System::Call 'kernel32::CreateFile(wr0, i0x80, i7, p0, i3, i0, p0)p.r1' ; FILE_READ_ATTRIBUTES, OPEN_EXISTING
  System::Call '*(p, p)p.r2' ; IO_STATUS_BLOCK
  System::Call '*(&i4096)p.r3'
  System::Call 'ntdll::NtQueryInformationFile(pr1, pr2, pr3, i4096, i47)' ; FileProcessIdsUsingFileInformation
  System::Call 'kernel32::CloseHandle(pr1)'
  System::Call '*$3(i.r4)'
  ${For} $5 1 $4
    IntOp $6 $5 * ${NSIS_PTR_SIZE}
    IntPtrOp $6 $3 + $6
    System::Call '*$6(i.r6)'
    System::Call 'kernel32::OpenProcess(i0x1000, i0, ir6)p.r1' ; PROCESS_QUERY_LIMITED_INFORMATION
    ${If} $1 P<> 0
      StrCpy $7 ""
      System::Call 'kernel32::QueryFullProcessImageName(pr1, i0, w.r7, *i${NSIS_MAX_STRLEN})'
      ${GetFileName} $7 $7
      ${If} $7 == $R6
        System::Call 'kernel32::GetProcessTimes(pr1, *l.r7, *l, *l, *l)'
        System::Call '*${SYSSTRUCT_RM_UNIQUE_PROCESS}(r6, r7)p.r8'
        System::Call 'RSTRTMGR::RmRegisterResources(i$Session, i0, p0, i1, pr8, i0, p0)'
        System::Free $8
        IntOp $Running $Running + 1
      ${EndIf}
      System::Call 'kernel32::CloseHandle(pr1)'
    ${EndIf}
  ${Next}
  System::Free $2
  System::Free $3
FunctionEnd

Function ${UN}FindPrograms
  ; SeDebugPrivilege shows an administrator's setup what other users run.
  System::Call 'ntdll::RtlAdjustPrivilege(i20, i1, i0, *i)'
  StrCpy $Running 0
  !insertmacro EachInstalled Files FindProgram
FunctionEnd

; Closes the installed version's programs, asking first, and gives up when the user declines or one of them stays. They
; are asked as Windows asks at the end of a session, and the ones that do not answer are stopped.
Function ${UN}CloseApp
!if "${UN}" == ""
  ; An app that starts its own update is still on its way out.
  ${For} $R0 1 10
    Call FindPrograms
    ${If} $Running = 0
      Return
    ${EndIf}
    Sleep 200
  ${Next}
!endif
  Call ${UN}FindPrograms
  ${If} $Running = 0
    Return
  ${EndIf}
  ${If} ${Cmd} `MessageBox MB_OKCANCEL|MB_ICONINFORMATION "$(AppRunning)" /SD IDOK IDCANCEL`
    Call ${UN}GiveUp
  ${EndIf}
  ${Do}
    !insertmacro RestartManager_StartSession $Session
    Call ${UN}FindPrograms
    !insertmacro RestartManager_Shutdown $Session
    !insertmacro RestartManager_EndSession $Session
    Call ${UN}FindPrograms
    ${If} $Running = 0
      Return
    ${EndIf}
    Call ${UN}AskRetry
  ${Loop}
FunctionEnd

; Deletes the file or folder $0. It tries for a second, because a virus scanner or Explorer may be reading there.
Function ${UN}Remove
  ${For} $1 1 10
    Call ${UN}RemoveTree
    ${IfNot} ${FileExists} $0
      ${Break}
    ${EndIf}
    Sleep 100
  ${Next}
FunctionEnd

; RMDir /r would go through a junction and delete what is behind it.
Function ${UN}RemoveTree
  Push $1
  Push $2
  System::Call 'kernel32::GetFileAttributes(wr0)i.r1'
  ${If} $1 <> -1
    IntOp $2 $1 & 0x10 ; FILE_ATTRIBUTE_DIRECTORY
    ${If} $2 = 0
      Delete $0
    ${Else}
      IntOp $2 $1 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
      ${If} $2 = 0
        FindFirst $1 $2 "$0\*"
        ${DoUntil} $2 == ""
          ${If} $2 != "."
          ${AndIf} $2 != ".."
            Push $0
            StrCpy $0 "$0\$2"
            Call ${UN}RemoveTree
            Pop $0
          ${EndIf}
          FindNext $1 $2
        ${Loop}
        FindClose $1
      ${EndIf}
      RMDir $0
    ${EndIf}
  ${EndIf}
  Pop $2
  Pop $1
FunctionEnd

; Removes the folder $0 when it is empty. RMDir would also take a junction away, whatever is behind it.
Function ${UN}RemoveFolder
  System::Call 'kernel32::GetFileAttributes(wr0)i.r1'
  IntOp $1 $1 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
  ${If} $1 = 0
    RMDir $0
  ${EndIf}
FunctionEnd

; Removes the folders in $AppDir that the file $R9 was in, as far as they are empty. $R7 is the folder of the last file.
Function ${UN}DropFolders
  ${GetParent} "$AppDir\$R9" $0
  ${If} $0 == $R7
    Return
  ${EndIf}
  StrCpy $R7 $0
  StrLen $2 $AppDir
  ${Do}
    StrLen $1 $0
    ${If} $1 <= $2
      Return
    ${EndIf}
    Call ${UN}RemoveFolder
    ${If} ${FileExists} "$0\*.*"
      Return
    ${EndIf}
    ${GetParent} $0 $0
  ${Loop}
FunctionEnd

; Makes the folder of the file $2. CreateDirectory takes much longer than a look at whether it is there.
Function ${UN}MakeFolder
  ${GetParent} $2 $0
  ${IfNot} ${FileExists} "$0\*.*"
    CreateDirectory $0
  ${EndIf}
FunctionEnd

; Moves the file $1 to $2. It tries for a second, because a virus scanner may hold a new file.
Function ${UN}Move
  Call ${UN}MakeFolder
  ${For} $0 1 10
    ClearErrors
    Rename $1 $2
    ${IfNot} ${Errors}
      Return
    ${EndIf}
    Sleep 100
  ${Next}
  StrCpy $Failed 1
FunctionEnd

; Each run has a folder of its own for the old files: one from before can hold some that a program still uses.
Function ${UN}NameOld
  System::Call 'kernel32::GetTickCount()i.r0'
  StrCpy $Old "${WORK}\$0"
FunctionEnd

; Moves the file $R9 out of the way, which works for a program that runs and can be undone. A folder of that name stays.
Function ${UN}Aside
  ${If} $Failed = 0
  ${AndIf} ${FileExists} "$AppDir\$R9"
  ${AndIfNot} ${FileExists} "$AppDir\$R9\*.*"
    StrCpy $1 "$AppDir\$R9"
    StrCpy $2 "$AppDir\$Old\$R9"
    Call ${UN}Move
  ${EndIf}
FunctionEnd

Function ${UN}PutBack
  ${If} ${FileExists} "$AppDir\$Old\$R9"
  ${AndIfNot} ${FileExists} "$AppDir\$R9"
    StrCpy $1 "$AppDir\$Old\$R9"
    StrCpy $2 "$AppDir\$R9"
    Call ${UN}Move
  ${EndIf}
FunctionEnd

; $1 is 1 when the shortcut $0 leads into the installed version's folder. Another app may have replaced it with its own.
Function ${UN}IsOwnShortcut
  StrCpy $4 ""
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IPersistFile} r2 ""
  ${If} $2 P<> 0
    ${IPersistFile::Load} $2 '("$0", ${STGM_READ})'
    ${IUnknown::QueryInterface} $2 '("${IID_IShellLink}", .r3)'
    ${If} $3 P<> 0
      ${IShellLink::GetPath} $3 '(.r4, ${NSIS_MAX_STRLEN}, p0, 0)'
      ${IUnknown::Release} $3 ""
    ${EndIf}
    ${IUnknown::Release} $2 ""
  ${EndIf}
  ReadRegStr $2 SHCTX "${ENTRY}" "InstallLocation"
  StrLen $3 "$2\"
  StrCpy $4 $4 $3
  StrCpy $1 0
  ${If} $4 == "$2\"
    StrCpy $1 1
  ${EndIf}
FunctionEnd

Function ${UN}UnregisterExtension
  ReadRegStr $1 SHCTX "${INSTALLED}\Extensions" $R9
  DeleteRegValue SHCTX "Software\Classes\$R9\OpenWithProgids" $1
  DeleteRegKey /ifempty SHCTX "Software\Classes\$R9\OpenWithProgids"
  ReadRegStr $0 SHCTX "Software\Classes\$R9" ""
  ${If} $0 == $1
    DeleteRegValue SHCTX "Software\Classes\$R9" ""
  ${EndIf}
  DeleteRegKey /ifempty SHCTX "Software\Classes\$R9"
FunctionEnd

Function ${UN}UnregisterType
  DeleteRegKey SHCTX "Software\Classes\$R9"
FunctionEnd

Function ${UN}UnregisterScheme
  ReadRegStr $1 SHCTX "${INSTALLED}\Schemes" $R9
  ReadRegStr $0 SHCTX "Software\Classes\$R9" "VnOwner"
  ${If} $0 == $1
    DeleteRegKey SHCTX "Software\Classes\$R9"
  ${EndIf}
FunctionEnd

; Takes the installed version's file types and URL schemes out of the registry, and its lists with them.
Function ${UN}Unregister
  !insertmacro EachInstalled Extensions UnregisterExtension
  !insertmacro EachInstalled Types UnregisterType
  !insertmacro EachInstalled Schemes UnregisterScheme
  DeleteRegKey SHCTX "${INSTALLED}"
FunctionEnd

!ifndef WIZARD
Var Dpi

; VALUE pixels at 96 dpi.
!macro Px OUT VALUE
  IntOp ${OUT} ${VALUE} * $Dpi
  IntOp ${OUT} ${OUT} / 96
!macroend

!macro SetBounds HWND X Y W H
  !insertmacro Px $R1 ${X}
  !insertmacro Px $R2 ${Y}
  !insertmacro Px $R3 ${W}
  !insertmacro Px $R4 ${H}
  System::Call 'user32::SetWindowPos(p${HWND}, p0, iR1, iR2, iR3, iR4, i0x14)'
!macroend

!macro Hide PARENT ID
  GetDlgItem $R0 ${PARENT} ${ID}
  ShowWindow $R0 ${SW_HIDE}
!macroend

; The one-click window: the icon, the name, COMPACT_TEXT and the bar, without the wizard around them.
Function ${UN}CompactPage
  System::Call 'user32::GetDpiForSystem()i.s'
  Pop $Dpi
  ${If} $Dpi == "error"
    StrCpy $Dpi 96
  ${EndIf}

  !insertmacro Hide $HWNDPARENT 1
  !insertmacro Hide $HWNDPARENT 2
  !insertmacro Hide $HWNDPARENT 3
  !insertmacro Hide $HWNDPARENT 1028
  !insertmacro Hide $HWNDPARENT 1034
  !insertmacro Hide $HWNDPARENT 1035
  !insertmacro Hide $HWNDPARENT 1036
  !insertmacro Hide $HWNDPARENT 1037
  !insertmacro Hide $HWNDPARENT 1038
  !insertmacro Hide $HWNDPARENT 1039
  !insertmacro Hide $HWNDPARENT 1045
  !insertmacro Hide $HWNDPARENT 1256

  ; The frame around a client area of 400 by 116, centred in the work area.
  !insertmacro Px $R3 400
  !insertmacro Px $R4 116
  System::Call 'user32::GetWindowLong(p$HWNDPARENT, i-16)i.R5'
  System::Call 'user32::GetWindowLong(p$HWNDPARENT, i-20)i.R6'
  System::Call '*(i0, i0, iR3, iR4)p.R7'
  System::Call 'user32::AdjustWindowRectEx(pR7, iR5, i0, iR6)'
  System::Call '*$R7(i.R1, i.R2, i.R3, i.R4)'
  IntOp $R3 $R3 - $R1
  IntOp $R4 $R4 - $R2
  System::Call 'user32::SystemParametersInfo(i0x30, i0, pR7, i0)'
  System::Call '*$R7(i.R1, i.R2, i.R5, i.R6)'
  System::Free $R7
  IntOp $R1 $R1 + $R5
  IntOp $R1 $R1 - $R3
  IntOp $R1 $R1 / 2
  IntOp $R2 $R2 + $R6
  IntOp $R2 $R2 - $R4
  IntOp $R2 $R2 / 2
  System::Call 'user32::SetWindowPos(p$HWNDPARENT, p0, iR1, iR2, iR3, iR4, i0x14)'

  FindWindow $R9 "#32770" "" $HWNDPARENT
  !insertmacro SetBounds $R9 0 0 400 116
  SetCtlColors $R9 "" 0xFFFFFF
  !insertmacro Hide $R9 1016
  !insertmacro Hide $R9 1027

  GetDlgItem $R8 $R9 1006
  !insertmacro SetBounds $R8 88 46 288 18
  SetCtlColors $R8 0x5C5C5C 0xFFFFFF
  CreateFont $R7 "Segoe UI" 9
  SendMessage $R8 ${WM_SETFONT} $R7 1
  SendMessage $R8 ${WM_SETTEXT} 0 "STR:${COMPACT_TEXT}"

  GetDlgItem $R8 $R9 1004
  !insertmacro SetBounds $R8 88 76 288 6

  !insertmacro Px $R1 88
  !insertmacro Px $R2 20
  !insertmacro Px $R3 288
  !insertmacro Px $R4 24
  System::Call 'user32::CreateWindowEx(i0, w "STATIC", ws, i0x50004080, iR1, iR2, iR3, iR4, pR9, p0, p0, p0)p.R8' `${APP_NAME}`
  SetCtlColors $R8 0x000000 0xFFFFFF
  CreateFont $R7 "Segoe UI Semibold" 12
  SendMessage $R8 ${WM_SETFONT} $R7 1

  !insertmacro Px $R1 24
  !insertmacro Px $R2 28
  !insertmacro Px $R3 48
  System::Call 'kernel32::GetModuleHandle(p0)p.R4'
  System::Call 'comctl32::LoadIconWithScaleDown(pR4, p103, iR3, iR3, *p.R7)'
  System::Call 'user32::CreateWindowEx(i0, w "STATIC", w "", i0x50000003, iR1, iR2, iR3, iR3, pR9, p0, p0, p0)p.R8'
  SetCtlColors $R8 "" 0xFFFFFF
  SendMessage $R8 ${STM_SETICON} $R7 0
FunctionEnd
!endif
