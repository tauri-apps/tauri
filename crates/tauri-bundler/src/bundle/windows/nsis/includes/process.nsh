; Check for running instances of the installed executable by full path.

Var AppProcessStatus
Var AppRunningMessage
Var AppRunningPrompt
Var FailedToKillAppMessage

!macro CheckIfAppIsRunning executablePath productName
  nsis_tauri_utils::FindProcessByFilePath "${executablePath}"
  Pop $AppProcessStatus
  ${If} $AppProcessStatus = 0
    nsis_tauri_utils::StrReplace "$(appRunning)" "{{product_name}}" "${productName}"
    Pop $AppRunningMessage

    ${Unless} ${Silent}
    ${AndIf} $PassiveMode != 1
      nsis_tauri_utils::StrReplace "$(appRunningOkKill)" "{{product_name}}" "${productName}"
      Pop $AppRunningPrompt
      MessageBox MB_OKCANCEL $AppRunningPrompt IDOK +2
      Abort $AppRunningMessage
    ${EndUnless}

    nsis_tauri_utils::ShutdownApp "${executablePath}"
    Pop $AppProcessStatus
    ${If} $AppProcessStatus <> 0
      ${If} $AppProcessStatus = 2 ; Insufficient privileges
        nsis_tauri_utils::StrReplace "$(noPermissionToCloseApp)" "{{product_name}}" "${productName}"
        Pop $AppRunningMessage
        StrCpy $FailedToKillAppMessage $AppRunningMessage
      ${Else}
        nsis_tauri_utils::StrReplace "$(failedToKillApp)" "{{product_name}}" "${productName}"
        Pop $FailedToKillAppMessage
      ${EndIf}

      ${If} ${Silent}
        !insertmacro WriteErrorToConsole "$AppRunningMessage$\n"
        Abort
      ${EndIf}
      Abort $FailedToKillAppMessage
    ${EndIf}
  ${EndIf}
!macroend
