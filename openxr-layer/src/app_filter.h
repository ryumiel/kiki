#pragma once

#include "pch.h"

#include <atomic>
#include <string>

extern std::atomic_bool g_active;

bool evaluateAppActivation(
    const XrInstanceCreateInfo* createInfo,
    std::string* appNameOut,
    std::string* processNameOut);
