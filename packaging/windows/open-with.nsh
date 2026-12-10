!include LogicLib.nsh

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  ${If} ${Silent}
    ExecWait '"$INSTDIR\unizip.exe" --shell-integration silent-install' $0
  ${Else}
    ExecWait '"$INSTDIR\unizip.exe" --shell-integration interactive-install' $0
  ${EndIf}
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  ExecWait '"$INSTDIR\unizip.exe" --shell-integration uninstall' $0
  Pop $0
!macroend
