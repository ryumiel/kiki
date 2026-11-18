!define KIKI_PREVIEW_SOURCE "${__FILEDIR__}\..\..\target\desktop-preview\preview.exe"

!macro NSIS_HOOK_POSTINSTALL
  SetOutPath "$INSTDIR"
  File "${KIKI_PREVIEW_SOURCE}"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Delete "$INSTDIR\preview.exe"
!macroend
