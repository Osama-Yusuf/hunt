; The name and picture on Hunt's notifications, written by src/windows/tray.rs
!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.hunt.desktop"
!macroend
