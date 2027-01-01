!include "${__FILEDIR__}\common.nsh"

OutFile "installer.exe"
VIAddVersionKey /LANG=0 "FileDescription" `${FILE_NAME} Setup`

!define FOLDERID_UserProgramFiles {5CD7AEE2-2219-4A67-B85D-6C9CE15660CB}
!define ERROR_ALREADY_EXISTS 183

; The folder of /D=, which wins over every default.
Var Given
Var Mutex
; The folder of the installed version, empty when there is none.
Var OldDir

!ifdef WIZARD
  ; 1 when the command line or an installed version decides who the install is for.
  Var ScopeGiven
  Var ModeUser
  Var ModeAll

  !ifdef LICENSE_FILE
    !define MUI_PAGE_CUSTOMFUNCTION_PRE LicensePage
    !insertmacro MUI_PAGE_LICENSE "${LICENSE_FILE}"
  !endif
  !ifndef FOR_ALL
    ; Its texts come with the language files, which define them only for this page.
    !define MULTIUSER_INSTALLMODEPAGE ""
    Page custom ModePage ModePageLeave
  !endif
  !ifdef CHOOSE_FOLDER
    !define MUI_PAGE_CUSTOMFUNCTION_LEAVE FolderPageLeave
    !insertmacro MUI_PAGE_DIRECTORY
  !endif
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW InstallPage
  !insertmacro MUI_PAGE_INSTFILES
  !ifdef FINISH_BITMAP
    !define MUI_WELCOMEFINISHPAGE_BITMAP "${FINISH_BITMAP}"
  !endif
  !ifdef RUN_APP
    !define MUI_FINISHPAGE_RUN
    !define MUI_FINISHPAGE_RUN_FUNCTION Launch
  !endif
  !insertmacro MUI_PAGE_FINISH
!else
  AutoCloseWindow true
  !insertmacro COMPACT_PAGE "" "$(MUI_TEXT_INSTALLING_SUBTITLE)"
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW InstallPage
  !insertmacro MUI_PAGE_INSTFILES
!endif
ShowInstDetails nevershow
!include "${__FILEDIR__}\languages.nsh"

!insertmacro COMMON_FUNCTIONS ""

; NSIS moves the bar with every command, and a single one unpacks most of the app, so the bar only shows that the
; setup works.
Function InstallPage
!ifndef WIZARD
  Call CompactPage
!endif
  FindWindow $0 "#32770" "" $HWNDPARENT
  GetDlgItem $0 $0 1004
  ${NSD_AddStyle} $0 0x08 ; PBS_MARQUEE
  SendMessage $0 ${PBM_SETMARQUEE} 1 0
FunctionEnd

Function GiveUp
  RMDir /r "$INSTDIR\.new"
  RMDir $INSTDIR
  SetErrorLevel 2
  Quit
FunctionEnd

Function .onInstFailed
  RMDir /r "$INSTDIR\.new"
  RMDir $INSTDIR
!ifndef WIZARD
  SetErrorLevel 2
  Quit
!endif
FunctionEnd

Function DefaultFolder
  ${If} $Given != ""
    StrCpy $INSTDIR $Given
    Return
  ${EndIf}
  ReadRegStr $INSTDIR SHCTX "${ENTRY}" "InstallLocation"
  ${If} $INSTDIR != ""
    Return
  ${EndIf}
  ${If} $ForAll = 1
    StrCpy $0 $PROGRAMFILES64
  ${Else}
    GetKnownFolderPath $0 ${FOLDERID_UserProgramFiles}
    ${If} $0 == ""
      StrCpy $0 "$LOCALAPPDATA\Programs"
    ${EndIf}
  ${EndIf}
  StrCpy $INSTDIR "$0\${APP_FILE_NAME}"
  ; That may be the folder of another app with this name, such as the version of this one that was made with Electron,
  ; whose uninstaller removes everything in it.
  ${DirState} $INSTDIR $1
  ${If} $1 = 1
    StrCpy $INSTDIR "$0\${APP_KEY}"
  ${EndIf}
FunctionEnd

!ifdef WIZARD
; Starts this setup again as an administrator and quits. Returns when the user declines.
Function Elevate
  System::Call 'kernel32::CloseHandle(p$Mutex)'
  ClearErrors
  ExecShell "runas" "$EXEPATH" "/allusers /accepted $Args"
  ${IfNot} ${Errors}
    Quit
  ${EndIf}
FunctionEnd

!ifdef LICENSE_FILE
Function LicensePage
  ClearErrors
  ${GetOptions} $Args "/accepted" $0
  ${IfNot} ${Errors}
    Abort
  ${EndIf}
FunctionEnd
!endif

!ifndef FOR_ALL
Function PickScope
  StrCpy $ScopeGiven 1
  StrCpy $1 0
  ClearErrors
  ${GetOptions} $Args "/allusers" $0
  ${IfNot} ${Errors}
    StrCpy $1 1
  ${Else}
    ClearErrors
    ${GetOptions} $Args "/currentuser" $0
    ${If} ${Errors}
      ReadRegStr $0 HKCU "${ENTRY}" "InstallLocation"
      ${If} $0 == ""
        ReadRegStr $0 HKLM "${ENTRY}" "InstallLocation"
        ${If} $0 == ""
          StrCpy $ScopeGiven 0
        ${Else}
          StrCpy $1 1
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ${If} $1 = 0
    Return
  ${EndIf}
  Call IsAdmin
  ${If} $0 = 0
    ${If} ${Silent}
      SetErrorLevel ${ERROR_ELEVATION_REQUIRED}
    ${Else}
      Call Elevate
      SetErrorLevel 1
    ${EndIf}
    Quit
  ${EndIf}
  !insertmacro UseScope 1
FunctionEnd

Function ModePage
  ${If} $ScopeGiven = 1
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(MULTIUSER_TEXT_INSTALLMODE_TITLE)" "$(MULTIUSER_TEXT_INSTALLMODE_SUBTITLE)"
  nsDialogs::Create 1018
  Pop $0
  ${NSD_CreateLabel} 0 0 100% 36u "$(MULTIUSER_INNERTEXT_INSTALLMODE_TOP)"
  Pop $0
  ${NSD_CreateRadioButton} 12u 46u -12u 12u "$(MULTIUSER_INNERTEXT_INSTALLMODE_CURRENTUSER)"
  Pop $ModeUser
  ${NSD_CreateRadioButton} 12u 64u -12u 12u "$(MULTIUSER_INNERTEXT_INSTALLMODE_ALLUSERS)"
  Pop $ModeAll
  ${NSD_OnClick} $ModeUser ModeChanged
  ${NSD_OnClick} $ModeAll ModeChanged
  ${If} $ForAll = 1
    ${NSD_Check} $ModeAll
  ${Else}
    ${NSD_Check} $ModeUser
  ${EndIf}
  nsDialogs::Show
FunctionEnd

; The shield on the button says that Windows will ask for an administrator.
Function ModeChanged
  Pop $0
  ${NSD_GetState} $ModeAll $1
  Call IsAdmin
  ${If} $1 = ${BST_CHECKED}
  ${AndIf} $0 = 0
    StrCpy $1 1
  ${Else}
    StrCpy $1 0
  ${EndIf}
  GetDlgItem $0 $HWNDPARENT 1
  SendMessage $0 ${BCM_SETSHIELD} 0 $1
FunctionEnd

Function ModePageLeave
  ${NSD_GetState} $ModeAll $0
  ${If} $0 = ${BST_CHECKED}
    Call IsAdmin
    ${If} $0 = 0
      Call Elevate
      Abort
    ${EndIf}
    !insertmacro UseScope 1
  ${Else}
    !insertmacro UseScope 0
  ${EndIf}
  Call DefaultFolder
FunctionEnd
!endif

!ifdef CHOOSE_FOLDER
; A folder that already holds something else gets a folder of the app's own inside it.
Function FolderPageLeave
  ReadRegStr $0 SHCTX "${ENTRY}" "InstallLocation"
  ${If} $0 != $INSTDIR
    ${DirState} $INSTDIR $0
    ${If} $0 = 1
      StrCpy $INSTDIR "$INSTDIR\${APP_FILE_NAME}"
    ${EndIf}
  ${EndIf}
FunctionEnd
!endif
!endif

Function .onInit
  SetRegView 64
  StrCpy $Given $INSTDIR
  ${GetParameters} $Args

  ${IfNot} ${AtLeastBuild} 17763
    MessageBox MB_OK|MB_ICONSTOP "$(OldWindows)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  StrCpy $0 0
!if "${APP_ARCH}" == "x64"
  ${If} ${IsNativeAMD64}
    StrCpy $0 1
  ${ElseIf} ${IsNativeARM64}
  ${AndIf} ${AtLeastBuild} 22000
    StrCpy $0 1
  ${EndIf}
!else
  ${If} ${IsNativeARM64}
    StrCpy $0 1
  ${EndIf}
!endif
  ${If} $0 = 0
    MessageBox MB_OK|MB_ICONSTOP "$(WrongCpu)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}

  System::Call 'kernel32::CreateMutex(p0, i0, w "Local\setup-${APP_KEY}")p.r1 ?e'
  Pop $0
  StrCpy $Mutex $1
  ${If} $0 = ${ERROR_ALREADY_EXISTS}
    ${If} ${Silent}
      SetErrorLevel ${ERROR_INSTALL_ALREADY_RUNNING}
    ${Else}
      FindWindow $0 "#32770" "$(^SetupCaption)"
      System::Call 'user32::SetForegroundWindow(pr0)'
    ${EndIf}
    Quit
  ${EndIf}

!ifdef FOR_ALL
  !insertmacro UseScope 1
!else
  !insertmacro UseScope 0
  !ifdef WIZARD
    Call PickScope
  !endif
!endif
  Call DefaultFolder
FunctionEnd

; Started by an administrator, the app would run with the administrator's rights; through the shell it does not.
Function Launch
  Call IsAdmin
  ${If} $0 = 1
    Exec `"$WINDIR\explorer.exe" "$INSTDIR\${APP_EXE}"`
  ${Else}
    Exec `"$INSTDIR\${APP_EXE}"`
  ${EndIf}
FunctionEnd

Function .onInstSuccess
  ${If} ${Silent}
    ClearErrors
    ${GetOptions} $Args "/run" $0
    ${IfNot} ${Errors}
      Call Launch
    ${EndIf}
  ${Else}
!ifndef WIZARD
!ifdef RUN_APP
    Call Launch
!endif
!endif
  ${EndIf}
FunctionEnd

; Runs the uninstaller of the installed version with the switches uninstall.nsi describes.
Function RemoveOld
  ReadRegStr $OldDir SHCTX "${ENTRY}" "InstallLocation"
  ${If} $OldDir == ""
    Return
  ${EndIf}
  StrCpy $AppDir $OldDir
  Call CloseApp
  ${If} ${FileExists} "$OldDir\${UNINSTALLER}"
    ${Do}
      ClearErrors
      ExecWait `"$OldDir\${UNINSTALLER}" /S /update _?=$OldDir` $0
      ${If} ${Errors}
        StrCpy $0 1
      ${EndIf}
      ${If} $0 = 0
        ${Break}
      ${EndIf}
      ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(FilesInUse)" /SD IDCANCEL IDCANCEL`
        Call GiveUp
      ${EndIf}
    ${Loop}
  ${EndIf}
  ${If} $OldDir != $INSTDIR
    Delete "$OldDir\${UNINSTALLER}"
    RMDir $OldDir
  ${EndIf}
FunctionEnd

; Makes the shortcut $9 to the app. It carries the app's id, so Windows shows the app's name and icon on its
; notifications.
Function MakeShortcut
  Push $0
  Push $1
  CreateShortcut $9 "$INSTDIR\${APP_EXE}" "" "$INSTDIR\${APP_EXE}" 0 SW_SHOWNORMAL "" `${APP_DESCRIPTION}`
  !insertmacro ComHlpr_CreateInProcInstance ${CLSID_ShellLink} ${IID_IPersistFile} r0 ""
  ${If} $0 P<> 0
    ${IPersistFile::Load} $0 '("$9", ${STGM_READWRITE})'
    ${IUnknown::QueryInterface} $0 '("${IID_IPropertyStore}", .r1)'
    ${If} $1 P<> 0
      System::Call '*${SYSSTRUCT_PROPERTYKEY}(${PKEY_AppUserModel_ID})p.r2'
      System::Call 'shlwapi::SHStrDup(ws, *p.r4)' `${APP_USER_MODEL_ID}`
      System::Call '*${SYSSTRUCT_PROPVARIANT}(${VT_LPWSTR},,p r4)p.r3'
      ${IPropertyStore::SetValue} $1 '($2, $3)'
      ${IPropertyStore::Commit} $1 ""
      System::Call 'ole32::CoTaskMemFree(pr4)'
      System::Free $2
      System::Free $3
      ${IUnknown::Release} $1 ""
      ${IPersistFile::Save} $0 '("$9", 1)'
    ${EndIf}
    ${IUnknown::Release} $0 ""
  ${EndIf}
  Pop $1
  Pop $0
FunctionEnd

!macro StageFolder REL
  CreateDirectory "$INSTDIR\.new\${REL}"
!macroend

!macro StageFile REL SOURCE
  File "/oname=$INSTDIR\.new\${REL}" "${SOURCE}"
!macroend

!macro PlaceFolder REL
  CreateDirectory "$INSTDIR\${REL}"
!macroend

; LogicLib cannot take a file name with a backquote.
!macro PlaceFile REL SOURCE
  IfFileExists "$INSTDIR\.new\${REL}" 0 +3
  Delete "$INSTDIR\${REL}"
  Rename "$INSTDIR\.new\${REL}" "$INSTDIR\${REL}"
!macroend

; The first install makes the shortcut. Later ones move it, and leave it out when the user has deleted it.
!macro Shortcut VALUE FOLDER WANTED
  StrCpy $9 `${FOLDER}\${APP_FILE_NAME}.lnk`
  ReadRegStr $0 SHCTX "${ENTRY}" "${VALUE}"
  StrCpy $1 0
  ${If} $0 == ""
    StrCpy $1 ${WANTED}
  ${ElseIf} ${FileExists} $0
    StrCpy $1 1
    ${If} $0 != $9
      Delete $0
    ${EndIf}
  ${EndIf}
  ${If} $1 = 1
    Call MakeShortcut
  ${EndIf}
  ${If} $0 != ""
  ${OrIf} $1 = 1
    WriteRegStr SHCTX "${ENTRY}" "${VALUE}" $9
  ${EndIf}
!macroend

!macro RegisterType PROGID NAME ICON
  WriteRegStr SHCTX "Software\Classes\${PROGID}" "" `${NAME}`
  WriteRegStr SHCTX "Software\Classes\${PROGID}\DefaultIcon" "" `"$INSTDIR\${ICON}",0`
  WriteRegStr SHCTX "Software\Classes\${PROGID}\shell\open\command" "" `"$INSTDIR\${APP_EXE}" "%1"`
!macroend

; CLAIM is 1 for a type the app opens by default when nothing else does.
!macro RegisterExtension EXTENSION PROGID CLAIM
  WriteRegStr SHCTX "Software\Classes\${EXTENSION}\OpenWithProgids" "${PROGID}" ""
  !if ${CLAIM} = 1
    ReadRegStr $0 HKCR "${EXTENSION}" ""
    ${If} $0 == ""
      WriteRegStr SHCTX "Software\Classes\${EXTENSION}" "" "${PROGID}"
    ${EndIf}
  !endif
!macroend

; As sk-desktop's protocol_win.rs writes it, the owner included: without that the app takes its own scheme for
; another app's. A scheme that is another app's stays so. $9 is the app's id.
!macro RegisterScheme SCHEME
  StrCpy $1 1
  ClearErrors
  ReadRegStr $0 HKCR "${SCHEME}" "URL Protocol"
  ${IfNot} ${Errors}
    ReadRegStr $0 HKCR "${SCHEME}" "VnOwner"
    ${If} $0 != $9
      StrCpy $1 0
    ${EndIf}
  ${EndIf}
  ${If} $1 = 1
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "VnOwner" $9
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "" "URL:${SCHEME}"
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "URL Protocol" ""
    WriteRegStr SHCTX "Software\Classes\${SCHEME}\DefaultIcon" "" `"$INSTDIR\${APP_EXE}",0`
    WriteRegStr SHCTX "Software\Classes\${SCHEME}\shell\open\command" "" `"$INSTDIR\${APP_EXE}" --sk-protocol-launch -- "%1"`
  ${EndIf}
!macroend

Section
  SetDetailsPrint none

  ; Asked before the long part; a silent setup closes the app only when the new version is ready.
  ${IfNot} ${Silent}
    ReadRegStr $AppDir SHCTX "${ENTRY}" "InstallLocation"
    ${If} $AppDir != ""
      Call CloseApp
    ${EndIf}
  ${EndIf}

  ; Unpacked beside the installed version, which stays as it is until everything is on the disk.
  RMDir /r "$INSTDIR\.new"
  CreateDirectory "$INSTDIR\.new"
  !insertmacro PAYLOAD_FOLDERS StageFolder
  !insertmacro PAYLOAD_FILES StageFile
  !insertmacro StageFile "${UNINSTALLER}" "${UNINSTALLER}"

  Call RemoveOld
  StrCpy $AppDir $INSTDIR
  Call CloseApp
  ${Do}
    ClearErrors
    !insertmacro PAYLOAD_FOLDERS PlaceFolder
    !insertmacro PAYLOAD_FILES PlaceFile
    !insertmacro PlaceFile "${UNINSTALLER}" "${UNINSTALLER}"
    ${IfNot} ${Errors}
      ${Break}
    ${EndIf}
    ${If} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(FilesInUse)" /SD IDCANCEL IDCANCEL`
      Call GiveUp
    ${EndIf}
  ${Loop}
  RMDir /r "$INSTDIR\.new"

  ; A shortcut starts the app in $OUTDIR.
  SetOutPath $INSTDIR
  !insertmacro Shortcut "StartMenuShortcut" $SMPROGRAMS ${START_MENU_SHORTCUT}
  !insertmacro Shortcut "DesktopShortcut" $DESKTOP ${DESKTOP_SHORTCUT}

  WriteRegStr SHCTX "${ENTRY}" "DisplayName" `${APP_NAME}`
  WriteRegStr SHCTX "${ENTRY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr SHCTX "${ENTRY}" "Publisher" `${APP_PUBLISHER}`
  WriteRegStr SHCTX "${ENTRY}" "DisplayIcon" "$INSTDIR\${APP_EXE},0"
  WriteRegStr SHCTX "${ENTRY}" "InstallLocation" $INSTDIR
  WriteRegStr SHCTX "${ENTRY}" "UninstallString" `"$INSTDIR\${UNINSTALLER}"`
  WriteRegStr SHCTX "${ENTRY}" "QuietUninstallString" `"$INSTDIR\${UNINSTALLER}" /S`
  WriteRegDWORD SHCTX "${ENTRY}" "EstimatedSize" ${APP_SIZE_KB}
  WriteRegDWORD SHCTX "${ENTRY}" "NoModify" 1
  WriteRegDWORD SHCTX "${ENTRY}" "NoRepair" 1

  !insertmacro FILE_TYPES RegisterType
  !insertmacro FILE_EXTENSIONS RegisterExtension
  StrCpy $9 `${APP_ID}`
  !insertmacro URL_SCHEMES RegisterScheme
  System::Call 'shell32::SHChangeNotify(i0x08000000, i0, p0, p0)'
SectionEnd
