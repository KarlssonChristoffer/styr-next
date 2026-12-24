; The server keeps running without a window, so it has to stop before its file can be replaced or removed. The installed
; program knows which server is its own and asks that one to stop. Nothing is touched until it has.
!define STYR_NOT_STOPPED "The Styr server could not be stopped, so Styr's files were left as they are. Close Styr, wait a moment and try again. If that does not help, restart the computer and try again before you open Styr."

!macro STOP_STYR_SERVER
  Push $0
  Push $1
  StrCpy $1 0
  ${Do}
    ; Nothing to ask on a clean install. $0 becomes the exit code, or "error" or "timeout" when there was none.
    StrCpy $0 0
    ${If} ${FileExists} "$INSTDIR\styr.exe"
      nsExec::Exec /TIMEOUT=60000 '"$INSTDIR\styr.exe" --quit'
      Pop $0
    ${EndIf}
    ; Versions up to 0.3.0 can say 0 while a server runs, and it may belong to another data folder. Windows opens no
    ; running program for writing. This leaves the file as it is.
    ${If} $0 == 0
    ${AndIf} ${FileExists} "$INSTDIR\styrd.exe"
      ClearErrors
      FileOpen $0 "$INSTDIR\styrd.exe" a
      ${If} ${Errors}
        StrCpy $0 "in use"
        IntOp $1 $1 + 1
      ${Else}
        FileClose $0
        StrCpy $0 0
      ${EndIf}
    ${EndIf}
    ${If} $0 == 0
      ${ExitDo}
    ${EndIf}
    ; An older version may not have found a server that was starting. Ask it again for a while.
    ${If} $0 == "in use"
    ${AndIf} $1 < 10
      Sleep 1000
      ${Continue}
    ${EndIf}
    DetailPrint "Could not stop the Styr server ($0)."
    ${If} ${Silent}
      !insertmacro WriteErrorToConsole "${STYR_NOT_STOPPED}$\n"
      Abort
    ${ElseIf} $PassiveMode = 1
      Abort "${STYR_NOT_STOPPED}"
    ${ElseIfNot} ${Cmd} `MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "${STYR_NOT_STOPPED}" IDRETRY`
      Abort "${STYR_NOT_STOPPED}"
    ${EndIf}
    StrCpy $1 0
  ${Loop}
  ClearErrors
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro STOP_STYR_SERVER
!macroend
!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro STOP_STYR_SERVER
!macroend
