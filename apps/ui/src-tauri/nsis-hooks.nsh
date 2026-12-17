; Kill any running ClipaAe processes before writing files, so updating
; over a running install never fails with "error opening file for
; writing" on clipaae-recorder.exe.
!macro NSIS_HOOK_PREINSTALL
  nsExec::ExecToLog 'taskkill /F /IM clipaae-recorder.exe'
  nsExec::ExecToLog 'taskkill /F /IM ClipaAe.exe'
  Sleep 500
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'taskkill /F /IM clipaae-recorder.exe'
  nsExec::ExecToLog 'taskkill /F /IM ClipaAe.exe'
  Sleep 500
!macroend
