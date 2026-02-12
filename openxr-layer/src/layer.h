#pragma once

#include "pch.h"

extern "C" XrResult XRAPI_CALL xrCreateApiLayerInstance(
    const XrInstanceCreateInfo* instanceCreateInfo,
    const XrApiLayerCreateInfo* apiLayerInfo,
    XrInstance* instance);

extern "C" XrResult XRAPI_CALL xrGetInstanceProcAddr(
    XrInstance instance,
    const char* name,
    PFN_xrVoidFunction* function);

XrResult XRAPI_CALL xrCreateInstance(
    const XrInstanceCreateInfo* createInfo,
    XrInstance* instance);

XrResult XRAPI_CALL xrDestroyInstance(XrInstance instance);

XrResult XRAPI_CALL xrCreateSession(
    XrInstance instance,
    const XrSessionCreateInfo* createInfo,
    XrSession* session);

XrResult XRAPI_CALL xrDestroySession(XrSession session);

XrResult XRAPI_CALL xrEndFrame(
    XrSession session,
    const XrFrameEndInfo* frameEndInfo);
