; The server keeps running without a window, so it has to stop before its file can be replaced or removed. The installed
; program knows which server is its own and asks that one to stop.
!macro NSIS_HOOK_PREINSTALL
  IfFileExists "$INSTDIR\styr.exe" 0 +2
  nsExec::Exec '"$INSTDIR\styr.exe" --quit'
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec '"$INSTDIR\styr.exe" --quit'
!macroend
