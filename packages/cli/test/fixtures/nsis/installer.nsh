!define HOOK_DIR "${__FILEDIR__}"

!macro RecordHook NAME SOURCE OLD
  StrCpy $1 ""
  ${If} ${FileExists} "${SOURCE}\version.txt"
    FileOpen $0 "${SOURCE}\version.txt" r
    FileRead $0 $1
    FileClose $0
  ${EndIf}
  FileOpen $0 "${HOOK_DIR}\${NAME}" w
  FileWriteUTF16LE $0 "$ForAll|$INSTDIR|${OLD}|$1"
  FileClose $0
  ${If} ${FileExists} "${HOOK_DIR}\stop"
    FileOpen $0 "${HOOK_DIR}\stop" r
    FileRead $0 $1
    FileClose $0
    ${If} $1 == "${NAME}"
      SetErrors
    ${EndIf}
  ${EndIf}
!macroend

!macro customPreInstall
  !insertmacro RecordHook pre $OldDir $OldDir
!macroend

!macro customInstall
  !insertmacro RecordHook post $INSTDIR $OldDir
!macroend

!macro customUnInstall
  !insertmacro RecordHook uninstall $INSTDIR $INSTDIR
!macroend
