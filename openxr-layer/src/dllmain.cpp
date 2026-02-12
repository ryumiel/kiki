#include <windows.h>

BOOL APIENTRY DllMain(HMODULE module_handle, DWORD reason, LPVOID reserved) {
  (void)module_handle;
  (void)reason;
  (void)reserved;
  return TRUE;
}
