; Called by Tauri's own script once Hunt has ended and its files are gone.
; $UpdateMode is 1 when a newer Hunt is replacing this one. $DeleteAppDataCheckboxState is 1 only when
; "Delete the application data" was ticked on the uninstaller's page, which a silent uninstall doesn't have
!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ; The name and picture on Hunt's notifications, written by src/windows/tray.rs
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.hunt.desktop"
    ${If} $DeleteAppDataCheckboxState = 1
      SetShellVarContext current
      ; where Hunt keeps its data by itself (src/other/migration.rs), and no other: not one from HUNT_DATA
      !insertmacro DELETE_DATA "$APPDATA" "Hunt"
      ; the browser's. Tauri's script has tried, but its last processes may still have been ending
      !insertmacro DELETE_DATA "$LOCALAPPDATA" "com.hunt.desktop"
    ${EndIf}
  ${EndIf}
!macroend

; One folder of Hunt's, straight in one of the user's own
!macro DELETE_DATA IN NAME
  StrLen $1 "$PROFILE\"
  StrCpy $2 "${IN}\" $1
  ${If} $PROFILE == ""
  ${OrIf} "${IN}" == ""
  ${OrIf} $2 != "$PROFILE\"
    MessageBox MB_OK|MB_ICONEXCLAMATION "Hunt's data wasn't deleted, because its folder isn't in your profile: ${IN}\${NAME}"
  ${ElseIf} ${FileExists} "${IN}\${NAME}"
    System::Call 'kernel32::GetFileAttributes(t "${IN}\${NAME}") i .r0'
    IntOp $1 $0 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
    ${If} $1 <> 0
      ; without /r this removes the link and nothing else
      RMDir "${IN}\${NAME}"
      MessageBox MB_OK|MB_ICONINFORMATION "Hunt's data folder was a link to another folder. The link is removed, and what it leads to is still there."
    ${Else}
      ; not RMDir /r: that goes through links and empties what they lead to. Again for up to 10 s, while a process that has it open ends
      ${For} $1 1 20
        nsExec::Exec '"$SYSDIR\cmd.exe" /d /c rmdir /s /q "${IN}\${NAME}"'
        Pop $0
        ${IfNot} ${FileExists} "${IN}\${NAME}"
          ${ExitFor}
        ${EndIf}
        Sleep 500
      ${Next}
    ${EndIf}
    ${If} ${FileExists} "${IN}\${NAME}"
      MessageBox MB_OK|MB_ICONEXCLAMATION "Some of Hunt's data couldn't be deleted. What is left is in ${IN}\${NAME}"
    ${EndIf}
  ${EndIf}
!macroend
