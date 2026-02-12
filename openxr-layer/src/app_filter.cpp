#include "app_filter.h"

#include <algorithm>
#include <array>
#include <cctype>
#include <string_view>

namespace {

bool containsDcsToken(std::string value) {
  std::transform(value.begin(), value.end(), value.begin(), [](unsigned char c) {
    return static_cast<char>(std::toupper(c));
  });
  return value.find("DCS") != std::string::npos;
}

std::string narrowAscii(const std::wstring& input) {
  std::string output;
  output.reserve(input.size());
  for (wchar_t ch : input) {
    if (ch >= 0 && ch <= 0x7f) {
      output.push_back(static_cast<char>(ch));
    } else {
      output.push_back('?');
    }
  }
  return output;
}

std::wstring getProcessPath() {
  std::array<wchar_t, MAX_PATH> buffer{};
  const DWORD written = GetModuleFileNameW(nullptr, buffer.data(), static_cast<DWORD>(buffer.size()));
  if (written == 0 || written >= buffer.size()) {
    return L"";
  }
  return std::wstring(buffer.data(), static_cast<size_t>(written));
}

std::wstring extractFileName(const std::wstring& path) {
  const size_t slashPos = path.find_last_of(L"\\/");
  if (slashPos == std::wstring::npos) {
    return path;
  }
  return path.substr(slashPos + 1);
}

}  // namespace

std::atomic_bool g_active{false};

bool evaluateAppActivation(
    const XrInstanceCreateInfo* createInfo,
    std::string* appNameOut,
    std::string* processNameOut) {
  std::string appName;
  if (createInfo != nullptr) {
    appName = createInfo->applicationInfo.applicationName;
  }

  const std::wstring processPath = getProcessPath();
  const std::wstring processNameWide = extractFileName(processPath);
  const std::string processName = narrowAscii(processNameWide);

  const bool appMatch = containsDcsToken(appName);
  const bool processMatch = containsDcsToken(processName);
  const bool active = appMatch || processMatch;
  g_active.store(active, std::memory_order_release);

  if (appNameOut != nullptr) {
    *appNameOut = appName;
  }
  if (processNameOut != nullptr) {
    *processNameOut = processName;
  }

  return active;
}
