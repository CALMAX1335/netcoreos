; NetCore OS Manager NSIS uninstall hook.
;
; Tauri's uninstaller removes the Add/Remove entry, install directory and
; shortcuts, but it leaves the install-path manifest key and the WebView2
; profile behind unless "Delete app data" is selected. Remove those two on a
; real uninstall. Skip the cleanup when the uninstaller runs with /UPDATE so
; an in-place upgrade keeps its state.
;
; The router list lives in %APPDATA%\os.netcore.manager and is left to the
; installer's explicit "Delete app data" option; this hook only clears the
; install-path key and the local WebView2 cache/profile.

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegKey HKCU "Software\${MANUFACTURER}\${PRODUCTNAME}"
    DeleteRegKey /ifempty HKCU "Software\${MANUFACTURER}"

    SetShellVarContext current
    RmDir /r "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}
!macroend
