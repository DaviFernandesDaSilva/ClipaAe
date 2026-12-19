; ClipaAe NSIS hooks.
;
; Anonymous usage statistics consent (fresh installs only):
; - A custom page shows a pre-checked box. The page only appears when
;   %APPDATA%\ClipaAe\config.json does not exist yet, so updates and
;   manual reinstalls over an existing config never show a choice that
;   would not apply, and never overwrite the stored choice.
; - NSIS_HOOK_POSTINSTALL writes a minimal config.json with only
;   telemetry_enabled when the file is still missing. The app fills
;   every other field from its defaults on first load (the Config
;   struct uses serde defaults), so the installer never hardcodes
;   paths or stale default values.
; - Encore migration guard: if %APPDATA%\Encore\config.json exists, the
;   ClipaAe data dir does not, and the migration marker is missing, the
;   app would copy the Encore data on first run. Creating the ClipaAe
;   dir here would block that copy, so the installer writes nothing
;   and the page stays hidden in that case.
; - Silent and passive installs skip the page. A fresh silent install
;   writes telemetry_enabled=true, matching the pre-checked box; an
;   existing config is never touched.

!include LogicLib.nsh
!include nsDialogs.nsh

Var ClipaAeTelemetryEnabled
Var ClipaAeTelemetryCheckbox
Var ClipaAeTelemetryWrite
Var ClipaAeTelemetryHandle

; Sets $ClipaAeTelemetryWrite to 1 when the installer may create
; config.json (fresh install), 0 when an existing config or a pending
; Encore migration must be left alone.
Function ClipaAeTelemetryShouldWrite
  StrCpy $ClipaAeTelemetryWrite 1
  ${If} ${FileExists} "$APPDATA\ClipaAe\config.json"
    StrCpy $ClipaAeTelemetryWrite 0
    Return
  ${EndIf}
  ${IfNot} ${FileExists} "$APPDATA\ClipaAe\*.*"
    ${If} ${FileExists} "$APPDATA\Encore\config.json"
    ${AndIfNot} ${FileExists} "$APPDATA\Encore\.clipaae-migrated"
      StrCpy $ClipaAeTelemetryWrite 0
    ${EndIf}
  ${EndIf}
FunctionEnd

Page custom ClipaAeTelemetryPageCreate ClipaAeTelemetryPageLeave

Function ClipaAeTelemetryPageCreate
  Call ClipaAeTelemetryShouldWrite
  ${If} $ClipaAeTelemetryWrite = 0
    Abort
  ${EndIf}
  ; Passive installs (/P) skip every page in this template. The
  ; template stores that in $PassiveMode, but its Var declaration
  ; comes after this hooks file is included, so read the command
  ; line directly instead of referencing the variable.
  ${GetOptions} $CMDLINE "/P" $R0
  ${IfNot} ${Errors}
    Abort
  ${EndIf}
  ; 1046 is the pt-BR language id; anything else falls back to English,
  ; matching the two languages this installer ships.
  ${If} $LANGUAGE = 1046
    StrCpy $R5 "Estatísticas de uso"
    StrCpy $R6 "Ajude a melhorar o ClipaAe"
    StrCpy $R7 "O ClipaAe pode enviar estatísticas anônimas pra ajudar a melhorar o app. A escolha vale só pra esta instalação nova e pode ser mudada depois nas configurações do app."
    StrCpy $R8 "Enviar estatísticas anônimas de uso pra ajudar a melhorar o ClipaAe"
    StrCpy $R9 "O que é enviado: contagem de uso, quantidade de clips salvos e versão do app. Sem dados pessoais."
  ${Else}
    StrCpy $R5 "Usage statistics"
    StrCpy $R6 "Help improve ClipaAe"
    StrCpy $R7 "ClipaAe can send anonymous usage statistics to help improve the app. This choice applies to this new installation only and can be changed later in the app settings."
    StrCpy $R8 "Send anonymous usage statistics to help improve ClipaAe"
    StrCpy $R9 "What is sent: usage counts, number of saved clips and the app version. No personal data."
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$R5" "$R6"
  nsDialogs::Create 1018
  Pop $R4
  ${IfThen} $(^RTL) = 1 ${|} nsDialogs::SetRTL $(^RTL) ${|}
  ${NSD_CreateLabel} 0 0 100% 30u $R7
  Pop $R7
  ${NSD_CreateCheckbox} 0 36u 100% 16u $R8
  Pop $ClipaAeTelemetryCheckbox
  ; Pre-checked on first entry; going back and forth keeps the choice.
  ${If} $ClipaAeTelemetryEnabled == "0"
    ${NSD_SetState} $ClipaAeTelemetryCheckbox ${BST_UNCHECKED}
  ${Else}
    ${NSD_SetState} $ClipaAeTelemetryCheckbox ${BST_CHECKED}
  ${EndIf}
  ${NSD_CreateLabel} 0 58u 100% 30u $R9
  Pop $R9
  ${NSD_SetFocus} $ClipaAeTelemetryCheckbox
  nsDialogs::Show
FunctionEnd

Function ClipaAeTelemetryPageLeave
  ${NSD_GetState} $ClipaAeTelemetryCheckbox $ClipaAeTelemetryEnabled
FunctionEnd

; Kill any running ClipaAe processes before writing files, so updating
; over a running install never fails with "error opening file for
; writing" on clipaae-recorder.exe.
!macro NSIS_HOOK_PREINSTALL
  nsExec::ExecToLog 'taskkill /F /IM clipaae-recorder.exe'
  nsExec::ExecToLog 'taskkill /F /IM ClipaAe.exe'
  Sleep 500
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Call ClipaAeTelemetryShouldWrite
  ${If} $ClipaAeTelemetryWrite = 1
    CreateDirectory "$APPDATA\ClipaAe"
    ClearErrors
    FileOpen $ClipaAeTelemetryHandle "$APPDATA\ClipaAe\config.json" w
    ${IfNot} ${Errors}
      ${If} $ClipaAeTelemetryEnabled == "0"
        FileWrite $ClipaAeTelemetryHandle '{$\r$\n  "telemetry_enabled": false$\r$\n}$\r$\n'
      ${Else}
        FileWrite $ClipaAeTelemetryHandle '{$\r$\n  "telemetry_enabled": true$\r$\n}$\r$\n'
      ${EndIf}
      FileClose $ClipaAeTelemetryHandle
      DetailPrint "Configuração inicial criada com a escolha de estatísticas."
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::ExecToLog 'taskkill /F /IM clipaae-recorder.exe'
  nsExec::ExecToLog 'taskkill /F /IM ClipaAe.exe'
  Sleep 500
!macroend
