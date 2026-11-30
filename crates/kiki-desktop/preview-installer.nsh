!define KIKI_PREVIEW_SOURCE "${__FILEDIR__}\..\..\target\desktop-preview\preview.exe"
!define KIKI_RIO_STAGE "${__FILEDIR__}\..\..\target\desktop-rio"

!macro NSIS_HOOK_POSTINSTALL
  SetOutPath "$INSTDIR"
  File "${KIKI_PREVIEW_SOURCE}"
  File "${KIKI_RIO_STAGE}\${ARCH}\kiki-rio.exe"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  Delete "$INSTDIR\preview.exe"
  Delete "$INSTDIR\kiki-rio.exe"
!macroend
