!include LogicLib.nsh

!macro NSIS_HOOK_POSTINSTALL
  Push $0
  StrCpy $0 1
  ${If} ${Silent}
    ExecWait '"$INSTDIR\unizip.exe" --shell-integration silent-install' $0
  ${Else}
    MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "UniZip 是否可以在文件资源管理器中添加右键菜单（打开和解压归档，Windows 11 还可压缩所选文件和文件夹）？$\r$\n$\r$\n可以稍后在 UniZip → 设置 → 右键菜单开启或关闭。此操作保留现有默认应用。" IDYES unizip_enable
    ExecWait '"$INSTDIR\unizip.exe" --shell-integration disable' $0
    Goto unizip_choice_done
  unizip_enable:
    ExecWait '"$INSTDIR\unizip.exe" --shell-integration enable' $0
  unizip_choice_done:
    ${If} $0 != 0
      MessageBox MB_OK|MB_ICONEXCLAMATION "无法更新右键菜单。请在 UniZip → 设置 → 右键菜单查看详情。测试版如提示证书未受信任，可在该处打开随包证书，按 Windows 向导安装后重试。"
    ${EndIf}
  ${EndIf}
  Pop $0
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Push $0
  ExecWait '"$INSTDIR\unizip.exe" --shell-integration uninstall' $0
  Pop $0
!macroend
