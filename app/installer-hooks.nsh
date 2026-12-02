; Finals Replay installer hooks (Tauri NSIS).

!macro NSIS_HOOK_POSTUNINSTALL
  ; The app's "Start with Windows" entry (see src/autostart.rs). Left in place
  ; during an update, which reinstalls over the top.
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Finals Replay"
  ${EndIf}
!macroend
