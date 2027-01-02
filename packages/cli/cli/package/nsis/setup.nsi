!define UN ""
!define COMPACT_TEXT "$(MUI_TEXT_INSTALLING_SUBTITLE)"
!include "${__FILEDIR__}\common.nsh"

OutFile "installer.exe"
VIAddVersionKey /LANG=0 "FileDescription" `${FILE_NAME} Setup`

!define FOLDERID_UserProgramFiles {5CD7AEE2-2219-4A67-B85D-6C9CE15660CB}
!define ERROR_ACCESS_DENIED 5
!define ERROR_ALREADY_EXISTS 183

; The folder of /D=, which wins over every default.
Var Given
Var Mutex
; The folder of the installed version, and $INSTDIR when there is none.
Var OldDir
; How many files of this version are in their places.
Var Placed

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
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW InstallPage
  !insertmacro MUI_PAGE_INSTFILES
!endif
ShowInstDetails nevershow
!include "${__FILEDIR__}\languages.nsh"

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

Function CleanUp
  !insertmacro Remove "$INSTDIR\${WORK}\new"
  RMDir "$INSTDIR\${WORK}"
  StrCpy $0 $INSTDIR
  Call RemoveFolder
FunctionEnd

Function GiveUp
  ; What Replace could not put back may be free by now.
  ${If} $Old != ""
    Call Undo
  ${EndIf}
  Call CleanUp
  SetErrorLevel 2
  Quit
FunctionEnd

; Calls FUNCTION until it leaves $Failed at 0 or the user gives up.
!macro Insist FUNCTION
  ${Do}
    Call ${FUNCTION}
    ${If} $Failed = 0
      ${Break}
    ${EndIf}
    Call AskRetry
  ${Loop}
!macroend

Function .onInstFailed
  Call CleanUp
!ifndef WIZARD
  SetErrorLevel 2
  Quit
!endif
FunctionEnd

; Lets one setup of the app run at a time. A second one brings the first to the front and quits.
Function Lock
  System::Call 'kernel32::CloseHandle(p$Mutex)'
  StrCpy $0 "Local"
  ${If} $ForAll = 1
    StrCpy $0 "Global"
  ${EndIf}
  System::Call 'kernel32::CreateMutex(p0, i0, w "$0\setup-${APP_KEY}")p.r1 ?e'
  Pop $0
  StrCpy $Mutex $1
  ${If} $0 = ${ERROR_ALREADY_EXISTS}
  ${OrIf} $0 = ${ERROR_ACCESS_DENIED}
    ${If} ${Silent}
      SetErrorLevel ${ERROR_INSTALL_ALREADY_RUNNING}
    ${Else}
      FindWindow $0 "#32770" "$(^SetupCaption)"
      System::Call 'user32::SetForegroundWindow(pr0)'
    ${EndIf}
    Quit
  ${EndIf}
FunctionEnd

; Takes ".." and double backslashes out of $INSTDIR, which /D= and the folder page let through: other paths are compared
; with it.
Function CleanPath
  StrCpy $0 $INSTDIR
  System::Call 'kernel32::GetFullPathName(wr0, i${NSIS_MAX_STRLEN}, w.r1, p0)'
  StrCpy $INSTDIR $1
FunctionEnd

; $0 is 1 when the app is for every user and $INSTDIR is not in Program Files, where only administrators can write.
Function IsExposed
  StrLen $1 "$PROGRAMFILES64\"
  StrCpy $1 $INSTDIR $1
  StrCpy $0 0
  ${If} $ForAll = 1
  ${AndIf} $1 != "$PROGRAMFILES64\"
    StrCpy $0 1
  ${EndIf}
FunctionEnd

; $0 is 1 when $INSTDIR holds files of something else. Beside ${WORK} they are from a setup of this app that was stopped,
; but where other users can write, any of them may have made that.
Function IsTaken
  Call IsExposed
  StrCpy $4 $0
  StrCpy $0 0
  ReadRegStr $1 SHCTX "${ENTRY}" "InstallLocation"
  ${If} $1 == $INSTDIR
    Return
  ${EndIf}
  FindFirst $1 $2 "$INSTDIR\*"
  ${DoUntil} $2 == ""
    ${If} $2 != "."
    ${AndIf} $2 != ".."
    ${AndIf} $2 != "${WORK}"
      StrCpy $0 1
    ${EndIf}
    FindNext $1 $2
  ${Loop}
  FindClose $1
  ${If} $4 = 0
  ${AndIf} ${FileExists} "$INSTDIR\${WORK}\*.*"
    StrCpy $0 0
  ${EndIf}
FunctionEnd

; Picks the app's folder in $3. The one with its name may be another app's, such as the version of this one that was made
; with Electron, whose uninstaller removes everything in it.
Function OwnFolder
  StrCpy $INSTDIR "$3\${APP_FILE_NAME}"
  Call IsTaken
  ${If} $0 = 1
    StrCpy $INSTDIR "$3\${APP_KEY}"
  ${EndIf}
FunctionEnd

; Gives the app a folder of its own inside $INSTDIR when that holds something else.
Function StepInside
  Call IsTaken
  ${If} $0 = 1
    StrCpy $3 $INSTDIR
    Call OwnFolder
  ${EndIf}
FunctionEnd

Function DefaultFolder
  ${If} $Given != ""
    StrCpy $INSTDIR $Given
    Call CleanPath
    Call IsExposed
    ${If} $0 = 1
      Call StepInside
    ${EndIf}
    Return
  ${EndIf}
  ReadRegStr $INSTDIR SHCTX "${ENTRY}" "InstallLocation"
  ${If} $INSTDIR != ""
  ${AndIf} ${FileExists} "$INSTDIR\*.*"
    Return
  ${EndIf}
  ${If} $ForAll = 1
    StrCpy $3 $PROGRAMFILES64
  ${Else}
    GetKnownFolderPath $3 ${FOLDERID_UserProgramFiles}
    ${If} $3 == ""
      StrCpy $3 "$LOCALAPPDATA\Programs"
    ${EndIf}
  ${EndIf}
  Call OwnFolder
FunctionEnd

!ifdef WIZARD
; Starts this setup again as an administrator, with the switch $1, and quits. Returns when the user declines.
Function Elevate
  StrCpy $0 "/allusers $1 $Args"
  ${If} $Given != ""
    StrCpy $0 "$0 /D=$Given"
  ${EndIf}
  ClearErrors
  ExecShell "runas" "$EXEPATH" $0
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
      StrCpy $1 ""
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
      ; The license page comes before this one.
      StrCpy $1 "/accepted"
      Call Elevate
      Abort
    ${EndIf}
    !insertmacro UseScope 1
  ${Else}
    !insertmacro UseScope 0
  ${EndIf}
  Call Lock
  Call DefaultFolder
FunctionEnd
!endif

!ifdef CHOOSE_FOLDER
Function FolderPageLeave
  Call CleanPath
  Call StepInside
  ; When it closes, the page sets $INSTDIR to its text again.
  ${NSD_SetText} $mui.DirectoryPage.Directory $INSTDIR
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

!ifdef FOR_ALL
  !insertmacro UseScope 1
!else
  !insertmacro UseScope 0
  !ifdef WIZARD
    Call PickScope
  !endif
!endif
  Call Lock
  Call DefaultFolder
FunctionEnd

; Started from here, the app would have the administrator's rights; the shell starts it without them. When Windows asked
; for the password of another account, the shell is not that account's, and starting the app is left to the user.
Function Launch
  Call IsAdmin
  ${If} $0 = 0
    Exec `"$INSTDIR\${APP_EXE}"`
    Return
  ${EndIf}
  UserInfo::GetName
  Pop $0
  StrCpy $1 ""
  System::Call 'wtsapi32::WTSQuerySessionInformation(p0, i-1, i5, *p.r2, *i)i.r3' ; WTSUserName
  ${If} $3 <> 0
    System::Call 'kernel32::lstrcpynW(w.r1, pr2, i${NSIS_MAX_STRLEN})'
    System::Call 'wtsapi32::WTSFreeMemory(pr2)'
  ${EndIf}
  ${If} $0 == $1
    Exec `"$WINDIR\explorer.exe" "$INSTDIR\${APP_EXE}"`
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

; Makes the folder $0, and the missing ones above it, with the SECURITY_ATTRIBUTES $3. $4 is 0 when that did not work.
Function MakeFolders
  ${GetParent} $0 $5
  ${If} $5 != ""
  ${AndIfNot} ${FileExists} "$5\*.*"
    Push $0
    StrCpy $0 $5
    Call MakeFolders
    Pop $0
  ${EndIf}
  System::Call 'kernel32::CreateDirectory(wr0, pr3)i.r4'
FunctionEnd

; Other users must not be able to change what everyone runs, so outside Program Files the app's folder is made with the
; permissions of that one, and so are missing ones above it, which could otherwise be renamed. An empty folder is replaced,
; because whoever made it could still change it. $Failed is 1 when it cannot be.
Function ProtectFolder
  Call IsExposed
  ${If} $0 = 0
    Return
  ${EndIf}
  ; The installed version's was made here, and ${WORK} in it can hold the only copy of that version.
  ReadRegStr $0 SHCTX "${ENTRY}" "InstallLocation"
  ${If} $0 == $INSTDIR
  ${AndIf} ${FileExists} "$INSTDIR\*.*"
    Return
  ${EndIf}
  !insertmacro Remove "$INSTDIR\${WORK}"
  StrCpy $0 $INSTDIR
  Call RemoveFolder
  StrCpy $0 $PROGRAMFILES64
  StrCpy $4 0
  System::Call 'advapi32::GetNamedSecurityInfo(wr0, i1, i4, p0, p0, p0, p0, *p.r1)i.r2' ; SE_FILE_OBJECT, DACL_SECURITY_INFORMATION
  ${If} $2 = 0
    StrCpy $0 $INSTDIR
    System::Call '*(i12, pr1, i0)p.r3' ; SECURITY_ATTRIBUTES
    Call MakeFolders
    System::Free $3
    System::Call 'kernel32::LocalFree(pr1)'
  ${EndIf}
  ${If} $4 = 0
    StrCpy $Failed 1
  ${EndIf}
FunctionEnd

; Makes room for the unpacked files. $Failed is 1 when older ones cannot be deleted.
Function Prepare
  StrCpy $Failed 0
  !insertmacro Remove "$INSTDIR\${WORK}\new"
  Call ProtectFolder
  ${If} ${FileExists} "$INSTDIR\${WORK}\new\*.*"
    StrCpy $Failed 1
  ${EndIf}
FunctionEnd

!macro StageFile REL SOURCE
  StrCpy $2 "$INSTDIR\${WORK}\new\${REL}"
  Call MakeFolder
  File "/oname=$INSTDIR\${WORK}\new\${REL}" "${SOURCE}"
!macroend

; Brings the unpacked file $R9 to its place.
Function Place
  Call Aside
  ${If} $Failed = 0
    StrCpy $1 "$INSTDIR\${WORK}\new\$R9"
    StrCpy $2 "$INSTDIR\$R9"
    Call Move
  ${EndIf}
  ${If} $Failed = 0
    IntOp $Placed $Placed + 1
  ${EndIf}
FunctionEnd

; Undoes that for the files it was done for, which are the first $Placed ones, unless an earlier try has.
Function Unplace
  IntOp $R7 $R7 + 1
  ${If} $R7 <= $Placed
  ${AndIfNot} ${FileExists} "$INSTDIR\${WORK}\new\$R9"
    StrCpy $1 "$INSTDIR\$R9"
    StrCpy $2 "$INSTDIR\${WORK}\new\$R9"
    Call Move
  ${EndIf}
FunctionEnd

; Puts everything back as it was before Replace. $Failed is 1 when a program holds one of the files, and the next call
; goes on from there.
Function Undo
  StrCpy $Failed 0
  StrCpy $AppDir $INSTDIR
  !insertmacro EachFile Unplace
  !insertmacro EachFile DropFolders
  !insertmacro EachFile PutBack
  StrCpy $AppDir $OldDir
  !insertmacro EachInstalled Files PutBack
  ${If} $Failed = 0
    !insertmacro Remove "$OldDir\$Old"
    RMDir "$OldDir\${WORK}"
    !insertmacro Remove "$INSTDIR\$Old"
    StrCpy $Old ""
  ${EndIf}
FunctionEnd

; Puts the unpacked version in the place of the installed one. $Failed is 1 when that does not work.
Function Replace
  ${If} $Old != ""
    Call Undo
    ${If} $Failed = 1
      Return
    ${EndIf}
  ${EndIf}
  StrCpy $Failed 0
  StrCpy $Placed 0
  Call NameOld
  StrCpy $AppDir $OldDir
  !insertmacro EachInstalled Files Aside
  !insertmacro EachInstalled Files DropFolders
  StrCpy $AppDir $INSTDIR
  !insertmacro EachFile Place
  ${If} $Failed = 1
    Call Undo
    StrCpy $Failed 1
  ${EndIf}
FunctionEnd

Function ListFile
  WriteRegStr SHCTX "${INSTALLED}\Files" $R9 ""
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

; The first install makes the shortcut. Later ones move it, and leave it out when the user has deleted it. Another app's
; shortcut with this name stays as it is.
!macro Shortcut VALUE FOLDER WANTED
  ReadRegStr $0 SHCTX "${ENTRY}" "${VALUE}"
  StrCpy $1 ${WANTED}
  ${If} $0 != ""
    Call IsOwnShortcut
  ${EndIf}
  ${If} $1 = 1
    StrCpy $9 `${FOLDER}\${APP_FILE_NAME}.lnk`
    ${DoUntil} $9 == $0
      ${IfNot} ${FileExists} $9
        ${Break}
      ${EndIf}
      IntOp $1 $1 + 1
      StrCpy $9 `${FOLDER}\${APP_FILE_NAME} ($1).lnk`
    ${Loop}
    ${If} $0 != ""
    ${AndIf} $0 != $9
      !insertmacro Remove $0
    ${EndIf}
    Call MakeShortcut
    WriteRegStr SHCTX "${ENTRY}" "${VALUE}" $9
  ${EndIf}
!macroend

!macro RegisterType PROGID NAME ICON
  WriteRegStr SHCTX "${INSTALLED}\Types" "${PROGID}" ""
  WriteRegStr SHCTX "Software\Classes\${PROGID}" "" `${NAME}`
  WriteRegStr SHCTX "Software\Classes\${PROGID}\DefaultIcon" "" `"$INSTDIR\${ICON}",0`
  WriteRegStr SHCTX "Software\Classes\${PROGID}\shell\open\command" "" `"$INSTDIR\${APP_EXE}" "%1"`
!macroend

; CLAIM is 1 for a type the app opens by default when nothing else does.
!macro RegisterExtension EXTENSION PROGID CLAIM
  WriteRegStr SHCTX "${INSTALLED}\Extensions" "${EXTENSION}" "${PROGID}"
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
    WriteRegStr SHCTX "${INSTALLED}\Schemes" "${SCHEME}" $9
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "VnOwner" $9
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "" "URL:${SCHEME}"
    WriteRegStr SHCTX "Software\Classes\${SCHEME}" "URL Protocol" ""
    WriteRegStr SHCTX "Software\Classes\${SCHEME}\DefaultIcon" "" `"$INSTDIR\${APP_EXE}",0`
    WriteRegStr SHCTX "Software\Classes\${SCHEME}\shell\open\command" "" `"$INSTDIR\${APP_EXE}" --sk-protocol-launch -- "%1"`
  ${EndIf}
!macroend

Section
  SetDetailsPrint none
  ReadRegStr $OldDir SHCTX "${ENTRY}" "InstallLocation"
  ${If} $OldDir == ""
    StrCpy $OldDir $INSTDIR
  ${EndIf}

!ifmacrodef customPreInstall
  ClearErrors
  !insertmacro customPreInstall
  ${If} ${Errors}
    SetErrorLevel 2
    Quit
  ${EndIf}
!endif

  ; Asked before the long part; a silent setup closes the app only when the new version is ready.
  StrCpy $AppDir $OldDir
  ${IfNot} ${Silent}
    Call CloseApp
  ${EndIf}

  ; Unpacked beside the installed version, which stays as it is until everything is on the disk.
  !insertmacro Insist Prepare
  !insertmacro StageFile "${UNINSTALLER}" "${UNINSTALLER}"
  !insertmacro PAYLOAD_FILES StageFile

  Call CloseApp
  !insertmacro Insist Replace
!ifmacrodef customInstall
  ClearErrors
  !insertmacro customInstall
  ${If} ${Errors}
    Call GiveUp
  ${EndIf}
!endif
  Call Unregister
  !insertmacro EachFile ListFile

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

  !insertmacro Remove "$OldDir\${WORK}"
  !insertmacro Remove "$INSTDIR\${WORK}"
  ${If} $OldDir != $INSTDIR
    StrCpy $0 $OldDir
    Call RemoveFolder
  ${EndIf}
SectionEnd
