; Called by Tauri's own script once Hunt has ended and its files are gone.
; $UpdateMode is 1 when a newer Hunt is replacing this one. $DeleteAppDataCheckboxState is 1 only when
; "Delete the application data" was ticked on the uninstaller's page, which a silent uninstall doesn't have
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ; The name and picture on Hunt's notifications, written by src/windows/tray.rs
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.hunt.desktop"
    ${If} $DeleteAppDataCheckboxState = 1
      !insertmacro DELETE_HUNT_DATA
    ${EndIf}
  ${EndIf}
!macroend

; The folder Hunt keeps its data in by itself (src/other/migration.rs), and no other: not one from HUNT_DATA
!macro DELETE_HUNT_DATA
  SetShellVarContext current
  StrLen $1 "$PROFILE\"
  StrCpy $2 "$APPDATA\" $1
  ${If} $PROFILE == ""
  ${OrIf} $APPDATA == ""
  ${OrIf} $2 != "$PROFILE\"
    MessageBox MB_OK|MB_ICONEXCLAMATION "Hunt's data wasn't deleted, because its folder isn't in your profile: $APPDATA\Hunt"
  ${ElseIf} ${FileExists} "$APPDATA\Hunt"
    System::Call 'kernel32::GetFileAttributes(t "$APPDATA\Hunt") i .r0'
    IntOp $1 $0 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
    ${If} $1 <> 0
      ; without /r this removes the link and nothing else
      RMDir "$APPDATA\Hunt"
      MessageBox MB_OK|MB_ICONINFORMATION "Hunt's data folder was a link to another folder. The link is removed, and what it leads to is still there."
    ${Else}
      ; not RMDir /r: that goes through links and empties what they lead to
      nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rmdir /s /q "$APPDATA\Hunt"'
      Pop $0
    ${EndIf}
    ${If} ${FileExists} "$APPDATA\Hunt"
      MessageBox MB_OK|MB_ICONEXCLAMATION "Some of Hunt's data couldn't be deleted. What is left is in $APPDATA\Hunt"
    ${EndIf}
  ${EndIf}
!macroend
