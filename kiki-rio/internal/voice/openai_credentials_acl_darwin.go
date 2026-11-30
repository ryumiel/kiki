//go:build darwin && cgo

package voice

/*
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <membership.h>
#include <pwd.h>
#include <stdlib.h>
#include <string.h>
#include <sys/acl.h>
#include <sys/stat.h>

static int known_acl_principal(acl_entry_t entry) {
    void *qualifier = acl_get_qualifier(entry);
    if (qualifier == NULL) {
        return 0;
    }
    id_t id;
    int type;
    int result = mbr_uuid_to_id(qualifier, &id, &type);
    acl_free(qualifier);
    if (result != 0) {
        return 0;
    }

    char buffer[16384];
    const char *name = NULL;
    if (type == ID_TYPE_UID) {
        struct passwd user, *found;
        if (getpwuid_r(id, &user, buffer, sizeof(buffer), &found) == 0 && found != NULL) {
            name = user.pw_name;
        }
    } else if (type == ID_TYPE_GID) {
        struct group group, *found;
        if (getgrgid_r(id, &group, buffer, sizeof(buffer), &found) == 0 && found != NULL) {
            name = group.gr_name;
        }
    }
    return name != NULL && name[0] != '\0' && strpbrk(name, ": \t\n\r\v\f") == NULL;
}

static int explicit_acl_deny(acl_entry_t entry, int directory) {
    acl_tag_t tag;
    acl_flagset_t flags;
    acl_permset_mask_t rights;
    if (acl_get_tag_type(entry, &tag) != 0 || tag != ACL_EXTENDED_DENY ||
        acl_get_flagset_np(entry, &flags) != 0 ||
        acl_get_permset_mask_np(entry, &rights) != 0) {
        return 0;
    }
    // Keep the existing policy for inherited and inheritable entries.
    if (acl_get_flag_np(flags, ACL_ENTRY_INHERITED) != 0 ||
        acl_get_flag_np(flags, ACL_ENTRY_LIMIT_INHERIT) != 0 ||
        (directory && (acl_get_flag_np(flags, ACL_ENTRY_FILE_INHERIT) != 0 ||
                       acl_get_flag_np(flags, ACL_ENTRY_DIRECTORY_INHERIT) != 0 ||
                       acl_get_flag_np(flags, ACL_ENTRY_ONLY_INHERIT) != 0))) {
        return 0;
    }
    acl_permset_mask_t known = ACL_READ_DATA | ACL_WRITE_DATA | ACL_APPEND_DATA |
        ACL_EXECUTE | ACL_DELETE | ACL_READ_ATTRIBUTES | ACL_WRITE_ATTRIBUTES |
        ACL_READ_EXTATTRIBUTES | ACL_WRITE_EXTATTRIBUTES | ACL_READ_SECURITY |
        ACL_WRITE_SECURITY | ACL_CHANGE_OWNER;
    if (directory) {
        known |= ACL_DELETE_CHILD;
    }
    return (rights & known) != 0 && known_acl_principal(entry);
}

static int private_acl(filesec_t security, int directory) {
    int present;
    if (filesec_query_property(security, FILESEC_ACL, &present) != 0) {
        return 0;
    }
    if (!present) {
        return 1;
    }

    acl_t acl = NULL;
    if (filesec_get_property(security, FILESEC_ACL, &acl) != 0 || acl == NULL) {
        return 0;
    }
    int result = 0;
    if (acl_valid(acl) == 0) {
        acl_entry_t entry;
        int count = 0;
        for (; count <= ACL_MAX_ENTRIES; count++) {
            if (acl_get_entry(acl, count == 0 ? ACL_FIRST_ENTRY : ACL_NEXT_ENTRY, &entry) != 0) {
                // Darwin reports end-of-list as EINVAL on a validated ACL.
                result = count > 0 && errno == EINVAL;
                break;
            }
            if (!explicit_acl_deny(entry, directory)) {
                break;
            }
        }
    }
    acl_free(acl);
    return result;
}
*/
import "C"

import (
	"context"
	"syscall"
	"time"
	"unsafe"
)

var darwinACLSlot = make(chan struct{}, 1)

func darwinSourceACLPrivate(ctx context.Context, path string, expected *syscall.Stat_t) bool {
	return waitForDarwinACL(ctx, darwinACLSlot, func() bool { return inspectDarwinACL(path, expected) })
}

func waitForDarwinACL(ctx context.Context, slot chan struct{}, inspect func() bool) bool {
	ctx, cancel := context.WithTimeout(ctx, 500*time.Millisecond)
	defer cancel()
	if setupExpiredAt(ctx, time.Now()) {
		return false
	}
	// A Darwin metadata or account lookup can resist cancellation. Bound the
	// caller's wait and keep its slot occupied until the native call returns.
	select {
	case slot <- struct{}{}:
	default:
		return false
	}
	result := make(chan bool, 1)
	go func() {
		private := !setupExpiredAt(ctx, time.Now()) && inspect()
		<-slot
		result <- private
	}()
	select {
	case private := <-result:
		return private && !setupExpiredAt(ctx, time.Now())
	case <-ctx.Done():
		return false
	}
}

func inspectDarwinACL(path string, expected *syscall.Stat_t) bool {
	security := C.filesec_init()
	if security == nil {
		return false
	}
	defer C.filesec_free(security)
	name := C.CString(path)
	defer C.free(unsafe.Pointer(name))
	var actual C.struct_stat
	if C.lstatx_np(name, &actual, security) != 0 ||
		actual.st_dev != C.dev_t(expected.Dev) || actual.st_ino != C.ino_t(expected.Ino) ||
		actual.st_uid != C.uid_t(expected.Uid) || actual.st_mode != C.mode_t(expected.Mode) {
		return false
	}
	directory := expected.Mode&syscall.S_IFMT == syscall.S_IFDIR
	isDir := C.int(0)
	if directory {
		isDir = 1
	} else if int64(actual.st_ctimespec.tv_sec) != expected.Ctimespec.Sec ||
		int64(actual.st_ctimespec.tv_nsec) != expected.Ctimespec.Nsec {
		return false
	}
	return C.private_acl(security, isDir) == 1
}
