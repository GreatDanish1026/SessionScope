; SessionScope additions to Tauri's NSIS installer.

!macro NSIS_HOOK_PREUNINSTALL
  ; Not when an update replaces the app: settings and the helper stay.
  ${If} $UpdateMode <> 1
    ; CPU temperature helper: hidden elevated task + its copy in Program Files.
    ; Removing it needs administrator rights, so Windows asks once.
    IfFileExists "$PROGRAMFILES64\SessionScope\Sensors\sessionscope-sensors.exe" 0 sensors_done
      ExecShellWait "runas" "$INSTDIR\${MAINBINARYNAME}.exe" "--sensors-uninstall"
    sensors_done:
    ; Notification sender name and icon (registered at start).
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\com.greatdanish.sessionscope"
    ; Start with Windows.
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "SessionScope"
  ${EndIf}
!macroend
