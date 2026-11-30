#define __STDC_WANT_LIB_EXT1__ 1
#include <Security/Security.h>
#include <stdbool.h>
#include <stddef.h>
#include <string.h>

// Use the current user-domain file Keychain, with the default per-application
// access list. The legacy file Keychain API has no synchronizable insertion.
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static SecKeychainRef current_user_keychain(void) {
    SecKeychainRef keychain = NULL;
    SecKeychainStatus status;
    if (SecKeychainCopyDomainDefault(kSecPreferencesDomainUser, &keychain) != errSecSuccess) {
        return NULL;
    }
    if (SecKeychainGetStatus(keychain, &status) != errSecSuccess ||
        (status & kSecUnlockStateStatus) == 0) {
        CFRelease(keychain);
        return NULL;
    }
    return keychain;
}

ptrdiff_t kiki_desktop_pairing_read(const char *service, const unsigned char *account,
                                   unsigned char *out, size_t cap) {
    SecKeychainRef keychain = current_user_keychain();
    if (keychain == NULL) {
        return -1;
    }
    UInt32 size = 0;
    void *value = NULL;
    OSStatus status = SecKeychainFindGenericPassword(keychain, (UInt32)strlen(service),
        service, 22, account, &size, &value, NULL);
    CFRelease(keychain);
    ptrdiff_t result = status == errSecItemNotFound ? 0 : -1;
    if (status == errSecSuccess && value != NULL && size > 0 && size <= cap) {
        memcpy(out, value, size);
        result = size;
    }
    if (value != NULL) {
        (void)memset_s(value, size, 0, size);
        SecKeychainItemFreeContent(NULL, value);
    }
    return result;
}

bool kiki_desktop_pairing_write(const char *service, const unsigned char *account,
                                const unsigned char *data, size_t size, bool replace) {
    SecKeychainRef keychain = current_user_keychain();
    if (keychain == NULL || size == 0 || size > 4096) {
        if (keychain != NULL) {
            CFRelease(keychain);
        }
        return false;
    }
    UInt32 service_size = (UInt32)strlen(service);
    OSStatus status;
    if (replace) {
        SecKeychainItemRef item = NULL;
        status = SecKeychainFindGenericPassword(keychain, service_size, service,
            22, account, NULL, NULL, &item);
        if (status == errSecSuccess) {
            status = SecKeychainItemModifyContent(item, NULL, (UInt32)size, data);
            CFRelease(item);
        }
    } else {
        status = SecKeychainAddGenericPassword(keychain, service_size, service,
            22, account, (UInt32)size, data, NULL);
    }
    CFRelease(keychain);
    return status == errSecSuccess;
}
