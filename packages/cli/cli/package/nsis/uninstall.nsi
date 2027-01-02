; Compiled first, for its uninstaller alone: nsis.ts signs the copy !uninstfinalize takes and setup.nsi packs it.

!define UN "un."
!define COMPACT_TEXT "$(MUI_UNTEXT_UNINSTALLING_SUBTITLE)"
!include "${__FILEDIR__}\common.nsh"

OutFile "uninstall-stub.exe"
SilentInstall silent
!uninstfinalize 'copy /y "%1" ${UNINSTALLER} > nul' = 0
VIAddVersionKey /LANG=0 "FileDescription" `${FILE_NAME}`

; 1 when this is the folder the registry knows. A copy of it takes no more than its own files away.
Var Registered

!ifdef WIZARD
  !insertmacro MUI_UNPAGE_CONFIRM
  !insertmacro MUI_UNPAGE_INSTFILES
!else
  AutoCloseWindow true
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW un.CompactPage
  !insertmacro MUI_UNPAGE_INSTFILES
!endif
ShowUninstDetails nevershow
!include "${__FILEDIR__}\languages.nsh"

Section
  WriteUninstaller "$PLUGINSDIR\${UNINSTALLER}"
SectionEnd

Function un.GiveUp
  SetErrorLevel 2
  Quit
FunctionEnd

Function un.onInit
  SetRegView 64
  ${un.GetParameters} $Args

  !insertmacro UseScope 0
  StrCpy $Registered 1
  GetFullPathName /SHORT $1 $INSTDIR
  ReadRegStr $0 HKCU "${ENTRY}" "InstallLocation"
  GetFullPathName /SHORT $0 $0
  ${If} $0 != $1
    ReadRegStr $0 HKLM "${ENTRY}" "InstallLocation"
    GetFullPathName /SHORT $0 $0
    ${If} $0 == $1
      !insertmacro UseScope 1
      Call un.IsAdmin
      ${If} $0 = 0
        ${If} ${Silent}
          SetErrorLevel ${ERROR_ELEVATION_REQUIRED}
        ${Else}
          ExecShell "runas" "$INSTDIR\${UNINSTALLER}" "$Args"
        ${EndIf}
        Quit
      ${EndIf}
    ${Else}
      StrCpy $Registered 0
    ${EndIf}
  ${EndIf}

!ifndef WIZARD
  ${If} ${Cmd} `MessageBox MB_YESNO|MB_ICONQUESTION "$(ConfirmUninstall)" /SD IDYES IDNO`
    SetErrorLevel 1
    Quit
  ${EndIf}
!endif
FunctionEnd

; The schemes the app registered while it ran, which the host marks the same way. $9 is the app's id.
!macro UnregisterOwned ROOT
  StrCpy $1 0
  ${Do}
    EnumRegKey $2 ${ROOT} "Software\Classes" $1
    ${If} $2 == ""
      ${Break}
    ${EndIf}
    ReadRegStr $0 ${ROOT} "Software\Classes\$2" "VnOwner"
    SetErrors
    ${If} $0 == $9
      ClearErrors
      DeleteRegKey ${ROOT} "Software\Classes\$2"
    ${EndIf}
    ${If} ${Errors}
      IntOp $1 $1 + 1
    ${EndIf}
  ${Loop}
!macroend

!macro RemoveShortcut VALUE
  ReadRegStr $0 SHCTX "${ENTRY}" "${VALUE}"
  Call un.IsOwnShortcut
  ${If} $1 = 1
    !insertmacro Remove $0
  ${EndIf}
!macroend

Section "Uninstall"
  SetDetailsPrint none
  SetOutPath $TEMP
!ifmacrodef customUnInstall
  ${If} $Registered = 1
    ClearErrors
    !insertmacro customUnInstall
    ${If} ${Errors}
      Call un.GiveUp
    ${EndIf}
  ${EndIf}
!endif
  StrCpy $AppDir $INSTDIR
  Call un.CloseApp

  StrCpy $Failed 0
  Call un.NameOld
  !insertmacro EachFile Aside
  ${If} $Failed = 1
    StrCpy $Failed 0
    !insertmacro EachFile PutBack
    ${If} $Failed = 0
      !insertmacro Remove "$INSTDIR\$Old"
      RMDir "$INSTDIR\${WORK}"
    ${EndIf}
    MessageBox MB_OK|MB_ICONEXCLAMATION "$(FilesInUse)" /SD IDOK
    Call un.GiveUp
  ${EndIf}
  !insertmacro EachFile DropFolders

  ${If} $Registered = 1
    Call un.Unregister
    StrCpy $9 `${APP_ID}`
    !insertmacro UnregisterOwned HKCU
    DeleteRegKey HKCU `Software\Classes\AppUserModelId\${APP_USER_MODEL_ID}`
    !insertmacro RemoveShortcut "StartMenuShortcut"
    !insertmacro RemoveShortcut "DesktopShortcut"
    DeleteRegKey SHCTX "${ENTRY}"
!ifdef DELETE_DATA
    ${If} $ForAll = 0
      !insertmacro Remove "$LOCALAPPDATA\${APP_DATA_FOLDER}"
    ${EndIf}
!endif
    System::Call 'shell32::SHChangeNotify(i0x08000000, i0, p0, p0)'
  ${EndIf}

  !insertmacro Remove "$INSTDIR\${WORK}"
  !insertmacro Remove "$INSTDIR\${UNINSTALLER}"
  StrCpy $0 $INSTDIR
  Call un.RemoveFolder
SectionEnd
