; Tauri's own script runs these two: before anything is removed, and once Hunt has ended and its files are gone.
; $UpdateMode is 1 when a newer Hunt is replacing this one. $DeleteAppDataCheckboxState is 1 only when
; "Delete the application data" was ticked on the uninstaller's page, which a silent uninstall doesn't have
Var DeleteHuntData

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ; Run with an administrator's password, every folder and key below is that administrator's own
    ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
    ${If} $0 == '"$INSTDIR"'
      StrCpy $DeleteHuntData 1
    ${Else}
      ; going on would also take the administrator's own Hunt out of Installed apps
      MessageBox MB_OK|MB_ICONEXCLAMATION "Nothing was removed, because another Windows account installed this Hunt. To delete its data too, uninstall it from that account, without administrator rights. To remove only the program, leave the box unticked."
      Quit
    ${EndIf}
  ${EndIf}
  ; Tauri's script would use RmDir /r, which goes through links and empties what they lead to
  StrCpy $DeleteAppDataCheckboxState 0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ; The name and picture on Hunt's notifications, written by src/windows/tray.rs
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.hunt.desktop"
  ${EndIf}
  ${If} $DeleteHuntData = 1
    ; the installer's folder and language, which Tauri's script would have removed
    DeleteRegKey HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"
    SetShellVarContext current
    ; where Hunt keeps its data by itself (src/other/migration.rs), and no other: not one from HUNT_DATA
    !insertmacro DELETE_DATA "$APPDATA" "Hunt"
    ; the browser's, and the other one Tauri knows
    !insertmacro DELETE_DATA "$LOCALAPPDATA" "com.hunt.desktop"
    !insertmacro DELETE_DATA "$APPDATA" "com.hunt.desktop"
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
      MessageBox MB_OK|MB_ICONINFORMATION "${IN}\${NAME} was a link to another folder. The link is removed, and what it leads to is still there."
    ${Else}
      ; not RMDir /r, for its links. Again for up to 10 s, while a process that has it open ends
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
