; Compiled first, for its uninstaller alone: nsis.ts signs the copy !uninstfinalize takes and setup.nsi packs it.
;
; A newer setup runs the uninstaller it finds as `uninstall.exe /S /update _?=<folder>`. That removes the program, its
; file types and its URL schemes, keeps the shortcuts, the entry in Settings and the data, and on a failure leaves the
; folder as it was and exits with a code other than 0. Setups of other versions depend on all of this.

!include "${__FILEDIR__}\common.nsh"

OutFile "uninstall-stub.exe"
SilentInstall silent
!uninstfinalize 'copy /y "%1" ${UNINSTALLER} > nul' = 0
VIAddVersionKey /LANG=0 "FileDescription" `${FILE_NAME}`

; 1 when a newer setup replaces this version.
Var Update

!ifdef WIZARD
  !insertmacro MUI_UNPAGE_CONFIRM
  !insertmacro MUI_UNPAGE_INSTFILES
!else
  AutoCloseWindow true
  !insertmacro COMPACT_PAGE "un." "$(MUI_UNTEXT_UNINSTALLING_SUBTITLE)"
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW un.CompactPage
  !insertmacro MUI_UNPAGE_INSTFILES
!endif
ShowUninstDetails nevershow
!include "${__FILEDIR__}\languages.nsh"

!insertmacro COMMON_FUNCTIONS "un."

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
  StrCpy $Update 0
  ClearErrors
  ${un.GetOptions} $Args "/update" $0
  ${IfNot} ${Errors}
    StrCpy $Update 1
  ${EndIf}

  !insertmacro UseScope 0
  ReadRegStr $0 HKLM "${ENTRY}" "InstallLocation"
  ${If} $0 == $INSTDIR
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
  ${EndIf}

!ifndef WIZARD
  ${If} ${Cmd} `MessageBox MB_YESNO|MB_ICONQUESTION "$(ConfirmUninstall)" /SD IDYES IDNO`
    SetErrorLevel 1
    Quit
  ${EndIf}
!endif
FunctionEnd

!macro AsideFolder REL
  CreateDirectory "$INSTDIR\.old\${REL}"
!macroend

; LogicLib cannot take a file name with a backquote.
!macro AsideFile REL SOURCE
  IfFileExists "$INSTDIR\${REL}" 0 +2
  Rename "$INSTDIR\${REL}" "$INSTDIR\.old\${REL}"
!macroend

!macro RestoreFile REL SOURCE
  Rename "$INSTDIR\.old\${REL}" "$INSTDIR\${REL}"
!macroend

!macro RemoveFolder REL
  RMDir "$INSTDIR\${REL}"
!macroend

!macro UnregisterType PROGID NAME ICON
  DeleteRegKey SHCTX "Software\Classes\${PROGID}"
!macroend

!macro UnregisterExtension EXTENSION PROGID CLAIM
  DeleteRegValue SHCTX "Software\Classes\${EXTENSION}\OpenWithProgids" "${PROGID}"
  DeleteRegKey /ifempty SHCTX "Software\Classes\${EXTENSION}\OpenWithProgids"
  ReadRegStr $0 SHCTX "Software\Classes\${EXTENSION}" ""
  ${If} $0 == "${PROGID}"
    DeleteRegValue SHCTX "Software\Classes\${EXTENSION}" ""
  ${EndIf}
  DeleteRegKey /ifempty SHCTX "Software\Classes\${EXTENSION}"
!macroend

; $9 is the app's id.
!macro UnregisterScheme SCHEME
  ReadRegStr $0 SHCTX "Software\Classes\${SCHEME}" "VnOwner"
  ${If} $0 == $9
    DeleteRegKey SHCTX "Software\Classes\${SCHEME}"
  ${EndIf}
!macroend

; The schemes the app registered while it ran, which the host marks the same way.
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
  ${If} $0 != ""
    Delete $0
  ${EndIf}
!macroend

Section "Uninstall"
  SetDetailsPrint none
  SetOutPath $TEMP
  StrCpy $AppDir $INSTDIR
  Call un.CloseApp

  ; Renaming works for files that are still open as programs, and can be undone.
  RMDir /r "$INSTDIR\.old"
  CreateDirectory "$INSTDIR\.old"
  !insertmacro PAYLOAD_FOLDERS AsideFolder
  ClearErrors
  !insertmacro PAYLOAD_FILES AsideFile
  ${If} ${Errors}
    !insertmacro PAYLOAD_FILES RestoreFile
    RMDir /r "$INSTDIR\.old"
    ${IfNot} ${Silent}
      MessageBox MB_OK|MB_ICONEXCLAMATION "$(FilesInUse)"
    ${EndIf}
    Call un.GiveUp
  ${EndIf}
  RMDir /r "$INSTDIR\.old"
  !insertmacro PAYLOAD_FOLDERS RemoveFolder

  !insertmacro FILE_EXTENSIONS UnregisterExtension
  !insertmacro FILE_TYPES UnregisterType
  StrCpy $9 `${APP_ID}`
  !insertmacro URL_SCHEMES UnregisterScheme

  ${If} $Update = 0
    !insertmacro UnregisterOwned HKCU
    DeleteRegKey HKCU `Software\Classes\AppUserModelId\${APP_USER_MODEL_ID}`
    !insertmacro RemoveShortcut "StartMenuShortcut"
    !insertmacro RemoveShortcut "DesktopShortcut"
    DeleteRegKey SHCTX "${ENTRY}"
    Delete "$INSTDIR\${UNINSTALLER}"
    RMDir $INSTDIR
!ifdef DELETE_DATA
    SetShellVarContext current
    RMDir /r "$LOCALAPPDATA\${APP_DATA_FOLDER}"
!endif
  ${EndIf}
  System::Call 'shell32::SHChangeNotify(i0x08000000, i0, p0, p0)'
SectionEnd
