; Checks whether the app is running or not and prompts to kill it.
;
; Register only instances of the installed executable. Registering the file
; also targets unrelated processes such as antivirus scanners.

!include "FileFunc.nsh"
!include "Win\RestartManager.nsh"

!define /ifndef ERROR_MORE_DATA 234

; Messages shown to the user, with the `{{product_name}}`
; placeholder of the language strings already replaced
Var AppRunningMessage
Var AppRunningPrompt
Var FailedToKillAppMessage

; Handle of the restart manager session, empty if it could not be started
Var RestartManagerSession

; Check a same-named process ($3) against the full target path ($9).
; Propagate access errors if we can't verify the path of a potential match.
; Uses $4-$7 as scratch registers and returns a Win32 error code in $0.
!macro RegisterAppInstance
  System::Call 'kernel32::OpenProcess(i 0x1000, i 0, i r3) p .r5 ?e' ; PROCESS_QUERY_LIMITED_INFORMATION
  Pop $0
  ${If} $5 P<> 0
    System::Call 'kernel32::QueryFullProcessImageNameW(p r5, i 0, w .r4, *i ${NSIS_MAX_STRLEN}) i .r7 ?e'
    Pop $0
    ${If} $7 <> 0
      StrCpy $0 0
      ${If} $4 == $9
        ; Include the creation time so a reused PID cannot target a different process.
        System::Call 'kernel32::GetProcessTimes(p r5, *l .r6, *l, *l, *l) i .r7 ?e'
        Pop $0
        ${If} $7 <> 0
          System::Call '*(i r3, l r6) p .r6'
          System::Call 'rstrtmgr::RmRegisterResources(i $RestartManagerSession, i 0, p 0, i 1, p r6, i 0, p 0) i .r0'
          System::Free $6
        ${EndIf}
      ${EndIf}
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r5)'
  ${ElseIf} $0 = 87 ; ERROR_INVALID_PARAMETER: exited since the snapshot
    StrCpy $0 0
  ${EndIf}
!macroend

; Returns a Win32 error code in $0. Use the installer's pointer size for
; PROCESSENTRY32W, even when the application has a different architecture.
!macro RegisterAppInstances executablePath
  System::Store S
  GetFullPathName $9 "${executablePath}"
  ${GetFileName} "$9" $8
  System::Call 'kernel32::CreateToolhelp32Snapshot(i 2, i 0) p .r1 ?e' ; TH32CS_SNAPPROCESS
  Pop $0
  ${If} $1 P<> -1
    !if ${NSIS_PTR_SIZE} = 8
      !define ProcessEntrySize 568
    !else
      !define ProcessEntrySize 556
    !endif
    System::Alloc ${ProcessEntrySize}
    Pop $2
    System::Call '*$2(i ${ProcessEntrySize})'
    !undef ProcessEntrySize
    System::Call 'kernel32::Process32FirstW(p r1, p r2) i .r7 ?e'
    Pop $0
    ${While} $7 <> 0
      ; Read th32ProcessID and szExeFile. On Win64 there is padding
      ; before the pointer-sized th32DefaultHeapID.
      !if ${NSIS_PTR_SIZE} = 8
        System::Call '*$2(i,i,i .r3,i,p,i,i,i,i,i,&w260 .r4)'
      !else
        System::Call '*$2(i,i,i .r3,p,i,i,i,i,i,&w260 .r4)'
      !endif
      ${If} $4 == $8
        !insertmacro RegisterAppInstance
        ${If} $0 <> 0
          ${Break}
        ${EndIf}
      ${EndIf}
      System::Call 'kernel32::Process32NextW(p r1, p r2) i .r7 ?e'
      Pop $0
    ${EndWhile}
    ${If} $7 = 0
    ${AndIf} $0 = 18 ; ERROR_NO_MORE_FILES
      StrCpy $0 0
    ${EndIf}
    System::Free $2
    System::Call 'kernel32::CloseHandle(p r1)'
  ${EndIf}
  Push $0
  System::Store L
  Pop $0
!macroend

!macro CheckIfAppIsRunning executablePath productName
  !define UniqueID ${__LINE__}

  ; Replace {{product_name}} placeholder in the messages with the passed product name
  nsis_tauri_utils::StrReplace "$(appRunning)" "{{product_name}}" "${productName}"
  Pop $AppRunningMessage
  nsis_tauri_utils::StrReplace "$(appRunningOkKill)" "{{product_name}}" "${productName}"
  Pop $AppRunningPrompt
  nsis_tauri_utils::StrReplace "$(failedToKillApp)" "{{product_name}}" "${productName}"
  Pop $FailedToKillAppMessage

  !insertmacro RestartManager_StartSession $RestartManagerSession
  ${If} $RestartManagerSession != ""
    !insertmacro RegisterAppInstances "${executablePath}"
    ${If} $0 = 5 ; ERROR_ACCESS_DENIED
      Goto permission_denied_${UniqueID}
    ${ElseIf} $0 <> 0
      Goto kill_failed_${UniqueID}
    ${EndIf}
    System::Call 'RSTRTMGR::RmGetList(i $RestartManagerSession, *i .r1, *i .r2, p 0, *i .r3) i .r0'
    ${If} $0 = 0
      Goto app_check_done_${UniqueID}
    ${ElseIf} $0 <> ${ERROR_MORE_DATA}
      Goto kill_failed_${UniqueID}
    ${EndIf}

    ; RmGetList writes the reboot reasons to $3.
    IntOp $0 $3 & ${RmRebootReasonPermissionDenied}
    ${If} $0 <> 0
      Goto permission_denied_${UniqueID}
    ${EndIf}
    IfSilent kill_${UniqueID} 0
    ${IfThen} $PassiveMode != 1 ${|} MessageBox MB_OKCANCEL $AppRunningPrompt IDOK kill_${UniqueID} IDCANCEL cancel_${UniqueID} ${|}

    kill_${UniqueID}:
      System::Call 'RSTRTMGR::RmShutdown(i $RestartManagerSession, i ${RmForceShutdown}, p 0) i .r0'
      ${If} $0 = 0
        Goto app_check_done_${UniqueID}
      ${EndIf}
      Goto kill_failed_${UniqueID}

    permission_denied_${UniqueID}:
      nsis_tauri_utils::StrReplace "$(noPermissionToCloseApp)" "{{product_name}}" "${productName}"
      Pop $AppRunningMessage
      StrCpy $FailedToKillAppMessage $AppRunningMessage
    kill_failed_${UniqueID}:
      !insertmacro RestartManager_EndSession $RestartManagerSession
      ${If} ${Silent}
        !insertmacro WriteErrorToConsole "$AppRunningMessage$\n"
        Abort
      ${EndIf}
      Abort $FailedToKillAppMessage
    cancel_${UniqueID}:
      !insertmacro RestartManager_EndSession $RestartManagerSession
      Abort $AppRunningMessage
    app_check_done_${UniqueID}:
      !insertmacro RestartManager_EndSession $RestartManagerSession
  ${EndIf}

  !undef UniqueID
!macroend
