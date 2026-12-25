!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ; The name and picture on Hunt's notifications, written by src/windows/tray.rs
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.hunt.desktop"
    ; "Delete the application data" is ticked. The template only knows the folder named by the identifier; src/other/migration.rs has this one
    ${If} $DeleteAppDataCheckboxState = 1
      ; not RMDir /r, which goes through a link and empties what it leads to. The first removes a link and nothing else
      RMDir "$APPDATA\Hunt"
      nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rmdir /s /q "$APPDATA\Hunt"'
      Pop $0
    ${EndIf}
  ${EndIf}
!macroend
