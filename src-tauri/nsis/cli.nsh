; Both interactive setup and the passive updater run these current-user hooks.
!macro BurmaldaPath action
  InitPluginsDir
  File /oname=$PLUGINSDIR\cli_path.exe "${TAURIDIR}\target\nsis-cli\cli_path.exe"
  StrCpy $0 1
  ExecWait '"$PLUGINSDIR\cli_path.exe" ${action} "$INSTDIR\bin"' $0
  ${If} $0 != 0
  ${AndIf} $0 != 2
    Abort "Could not update the user PATH for $INSTDIR\bin"
  ${EndIf}
  ${If} $0 == 0
    SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=3000
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  SetOutPath "$INSTDIR\bin"
  ; An existing terminal may still have the old image open. Do not stop its work.
  InitPluginsDir
  Rename "$INSTDIR\bin\burmalda.exe" "$PLUGINSDIR\previous-burmalda.exe"
  ClearErrors
  File "${TAURIDIR}\target\nsis-cli\burmalda.exe"
  SetOutPath "$INSTDIR"
  !insertmacro BurmaldaPath add
  ${If} $0 == 0
    WriteRegStr HKCU "${UNINSTKEY}" "CliPath" "$INSTDIR\bin"
  ${EndIf}
!macroend

Var BurmaldaCliPath
!macro NSIS_HOOK_PREUNINSTALL
  ReadRegStr $BurmaldaCliPath HKCU "${UNINSTKEY}" "CliPath"
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode != 1
    ${If} $BurmaldaCliPath == "$INSTDIR\bin"
      !insertmacro BurmaldaPath remove
    ${EndIf}
    InitPluginsDir
    Rename "$INSTDIR\bin\burmalda.exe" "$PLUGINSDIR\previous-burmalda.exe"
    Delete "$INSTDIR\bin\burmalda.exe"
    RMDir "$INSTDIR\bin"
    RMDir "$INSTDIR"
  ${EndIf}
!macroend
