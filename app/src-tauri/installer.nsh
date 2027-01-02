; What Tauri's installer and uninstaller do for Heron beyond their own.
;
; An installer runs the old uninstaller before it installs, when the person keeps "Uninstall before installing" selected. It runs it in place,
; with _?=, so that it can wait for it. An uninstall from Windows runs a copy in a temp folder. That tells the two apart. An update from inside
; Heron passes /UPDATE, and the template keeps the Run entry itself.

!define HERON_RUN "Software\Microsoft\Windows\CurrentVersion\Run"

Var HeronStarted

!macro NSIS_HOOK_PREUNINSTALL
  ; The template deletes this. See startup.rs.
  ReadRegStr $HeronStarted HKCU "${HERON_RUN}" "${PRODUCTNAME}"
!macroend

; Only the note in StartupApproved says that the person turned it off in Windows, and nothing here touches it.
!macro NSIS_HOOK_POSTINSTALL
  ReadRegStr $0 HKCU "${MANUPRODUCTKEY}" "StartWithWindows"
  ${If} $0 != ""
    ; Written again from $INSTDIR, because the person can choose another folder.
    WriteRegStr HKCU "${HERON_RUN}" "${PRODUCTNAME}" '"$INSTDIR\${MAINBINARYNAME}.exe" --hidden'
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "StartWithWindows"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    ${If} $EXEDIR == $INSTDIR
      ; An installer runs this. It puts the entry back after it installed.
      ; shortcut: "Uninstall Heron" in the installer comes by here too, and keeps the secrets. A later install then turns the entry on again.
      ; Tell the two apart when the installer's template can say which the person chose.
      ${If} $HeronStarted != ""
        WriteRegStr HKCU "${MANUPRODUCTKEY}" "StartWithWindows" "1"
      ${EndIf}
    ${Else}
      DeleteRegValue HKCU "${MANUPRODUCTKEY}" "StartWithWindows"
      ; Without the key, the stored mail cannot be read. So only for a box that is ticked, and never in a run that could be an upgrade.
      ${If} $DeleteAppDataCheckboxState = 1
      ${AndIf} $EXEFILE != "uninstall.exe"
        !insertmacro HeronForgetSecrets
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

; Deletes the generic credentials of this user whose names start with "Heron: ". See keys.rs.
!macro HeronForgetSecrets
  ; $1 is how many there are, and $2 is the list of pointers to them.
  System::Call 'advapi32::CredEnumerateW(w "Heron: *", i 0, *i .r1, *p .r2) i .r0'
  ${If} $0 = 1
    StrCpy $3 $2
    ${DoWhile} $1 > 0
      System::Call '*$3(p .r4)'
      ; The start of a CREDENTIALW: its flags, its type, and its name. Type 1 is generic.
      System::Call '*$4(i, i .r5, w .r6)'
      ${If} $5 = 1
        System::Call 'advapi32::CredDeleteW(w r6, i 1, i 0)'
      ${EndIf}
      IntOp $3 $3 + ${NSIS_PTR_SIZE}
      IntOp $1 $1 - 1
    ${Loop}
    System::Call 'advapi32::CredFree(p r2)'
  ${EndIf}
!macroend
