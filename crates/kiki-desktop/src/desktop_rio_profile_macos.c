#define __STDC_WANT_LIB_EXT1__ 1
#include <Security/Security.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pwd.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <sys/acl.h>
#include <sys/stat.h>
#include <unistd.h>

// The existing pairing contract uses the effective user's local login Keychain.
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
static bool has_no_granting_acl(filesec_t security) {
    int present = 0;
    if (filesec_query_property(security, FILESEC_ACL, &present) != 0) {
        return false;
    }
    if (!present) {
        return true;
    }
    acl_t acl = NULL;
    if (filesec_get_property(security, FILESEC_ACL, &acl) != 0 || acl == NULL) {
        return false;
    }
    bool safe = false;
    if (acl_valid(acl) == 0) {
        for (int index = 0; index <= ACL_MAX_ENTRIES; index++) {
            acl_entry_t entry;
            if (acl_get_entry(acl, index == 0 ? ACL_FIRST_ENTRY : ACL_NEXT_ENTRY, &entry) != 0) {
                safe = index > 0 && errno == EINVAL;
                break;
            }
            acl_tag_t tag;
            if (acl_get_tag_type(entry, &tag) != 0 || tag != ACL_EXTENDED_DENY) {
                break;
            }
        }
    }
    acl_free(acl);
    return safe;
}

static bool safe_metadata(const char *path, uid_t uid, bool leaf) {
    filesec_t security = filesec_init();
    if (security == NULL) {
        return false;
    }
    struct stat info;
    // lstatx_np obtains ownership/mode and the ACL without following the leaf.
    bool safe = false;
    if (lstatx_np(path, &info, security) == 0) {
        if (leaf) {
            // Read bits are acceptable for OS-encrypted login Keychain data.
            safe = S_ISREG(info.st_mode) && info.st_uid == uid && (info.st_mode & 0033) == 0;
        } else {
            safe = S_ISDIR(info.st_mode) && (info.st_uid == 0 || info.st_uid == uid)
                && (info.st_mode & 0022) == 0;
        }
        safe = safe && has_no_granting_acl(security);
    }
    filesec_free(security);
    return safe;
}

// The verification harness requires an existing owner-only directory.
bool kiki_desktop_pairing_fixture_directory(const char *path) {
    struct stat info;
    uid_t uid = geteuid();
    return safe_metadata(path, uid, false) && lstat(path, &info) == 0
        && info.st_uid == uid && (info.st_mode & 0777) == 0700;
}

static bool safe_device_parents(char *path, uid_t uid) {
    for (char *part = path + 1, *slash = strchr(part, '/'); slash; slash = strchr(part, '/')) {
        size_t count = (size_t)(slash - part);
        if (!count || (count == 1 && part[0] == '.')
            || (count == 2 && memcmp(part, "..", 2) == 0)) {
            return false;
        }
        *slash = '\0';
        bool safe = safe_metadata(path, uid, false);
        *slash = '/';
        if (!safe) {
            return false;
        }
        part = slash + 1;
    }
    return true;
}

int kiki_desktop_sync_device_directory(const char *path) {
    int directory = open(path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    if (directory < 0) {
        return -1;
    }
    int result;
    do {
        result = fsync(directory);
    } while (result < 0 && errno == EINTR);
    int saved = errno;
    (void)close(directory);
    errno = saved;
    return result;
}

static bool create_device_subdir(char *path, size_t cap, size_t *used,
                                const char *name, uid_t uid) {
    size_t end = *used;
    int appended = snprintf(path + end, cap - end, "/%s", name);
    if (appended < 0 || (size_t)appended >= cap - end
        || (mkdir(path, 0700) != 0 && errno != EEXIST)
        || !safe_metadata(path, uid, false)) {
        return false;
    }
    path[end] = '\0';
    bool synced = kiki_desktop_sync_device_directory(path) == 0;
    path[end] = '/';
    *used += (size_t)appended;
    return synced;
}

bool kiki_desktop_device_directory(char *path, size_t cap) {
    uid_t uid = geteuid();
    struct passwd account, *found = NULL;
    char buffer[16384];
    if (getpwuid_r(uid, &account, buffer, sizeof(buffer), &found) != 0
        || !found || account.pw_uid != uid || !account.pw_dir
        || account.pw_dir[0] != '/' || account.pw_dir[1] == '\0') {
        return false;
    }
    int size = snprintf(path, cap, "%s/Library", account.pw_dir);
    if (size < 0 || (size_t)size >= cap || !safe_device_parents(path, uid)
        || !safe_metadata(path, uid, false)) {
        return false;
    }
    size_t used = (size_t)size;
    if (!create_device_subdir(path, cap, &used, "Application Support", uid)
        || !create_device_subdir(path, cap, &used, "Kiki", uid)
        || !create_device_subdir(path, cap, &used, "DeviceIdentity", uid)) {
        return false;
    }
    struct stat info;
    return lstat(path, &info) == 0 && info.st_uid == uid && (info.st_mode & 0077) == 0;
}

int kiki_desktop_publish_device_id(const char *from, const char *to) {
    return renameatx_np(AT_FDCWD, from, AT_FDCWD, to, RENAME_EXCL);
}

int kiki_desktop_open_device_id(const char *path) {
    return open(path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
}

static bool login_keychain_path(char path[PATH_MAX]) {
    uid_t uid = geteuid();
    struct passwd account, *found = NULL;
    char buffer[16384];
    if (getpwuid_r(uid, &account, buffer, sizeof(buffer), &found) != 0
        || !found || account.pw_uid != uid || !account.pw_dir
        || account.pw_dir[0] != '/' || account.pw_dir[1] == '\0') {
        return false;
    }
    int size = snprintf(path, PATH_MAX, "%s/Library/Keychains/login.keychain-db", account.pw_dir);
    if (size < 0 || size >= PATH_MAX || !safe_metadata("/", uid, false)) {
        return false;
    }
    char *component = path + 1;
    for (char *slash = strchr(component, '/'); slash; slash = strchr(component, '/')) {
        size_t length = (size_t)(slash - component);
        if (!length || (length == 1 && component[0] == '.')
            || (length == 2 && memcmp(component, "..", 2) == 0)) {
            return false;
        }
        *slash = '\0';
        bool safe = safe_metadata(path, uid, false);
        *slash = '/';
        if (!safe) {
            return false;
        }
        component = slash + 1;
    }
    return safe_metadata(path, uid, true);
}

static SecKeychainRef current_user_keychain(void) {
    char path[PATH_MAX];
    SecKeychainRef keychain = NULL;
    SecKeychainStatus status;
    if (!login_keychain_path(path) || SecKeychainOpen(path, &keychain) != errSecSuccess) {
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
        service, 22, (const char *)account, &size, &value, NULL);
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
            22, (const char *)account, NULL, NULL, &item);
        if (status == errSecSuccess) {
            status = SecKeychainItemModifyContent(item, NULL, (UInt32)size, data);
            CFRelease(item);
        }
    } else {
        status = SecKeychainAddGenericPassword(keychain, service_size, service,
            22, (const char *)account, (UInt32)size, data, NULL);
    }
    CFRelease(keychain);
    return status == errSecSuccess;
}
