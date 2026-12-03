//go:build cgo && !rio_pairing_verification

package pairing

/*
#cgo LDFLAGS: -framework Security -framework CoreFoundation
#define __STDC_WANT_LIB_EXT1__ 1
#include <Security/Security.h>
#include <errno.h>
#include <stdlib.h>
#include <string.h>

static OSStatus rio_secret(SecKeychainRef keychain, const char *account,
    UInt32 accountLen, void *buffer, UInt32 size, int operation,
    void **found, UInt32 *foundLen) {
	const char service[] = "org.kiki.rio.pairing.v1";
	if (operation == 1)
		return SecKeychainAddGenericPassword(keychain, sizeof(service)-1, service,
			accountLen, account, size, buffer, NULL);
	if (operation == 0)
		return SecKeychainFindGenericPassword(keychain, sizeof(service)-1, service,
			accountLen, account, foundLen, found, NULL);
	SecKeychainItemRef item = NULL;
	OSStatus s = SecKeychainFindGenericPassword(keychain, sizeof(service)-1, service,
		accountLen, account, NULL, NULL, &item);
	if (s == errSecSuccess) {
		s = operation == 2 ? SecKeychainItemModifyContent(item, NULL, size, buffer)
		    : SecKeychainItemDelete(item);
		CFRelease(item);
	}
	return s;
}

static void rio_free_secret(void *data, UInt32 size) {
	if (data) {
		(void)memset_s(data, size, 0, size);
		SecKeychainItemFreeContent(NULL, data);
	}
}
*/
import "C"

import (
	"os"
	"os/user"
	"path/filepath"
	"strconv"
	"syscall"
	"unsafe"
)

func userHome() (string, error) {
	account, err := user.Current()
	if err != nil || account.Uid != strconv.Itoa(os.Geteuid()) || !filepath.IsAbs(account.HomeDir) {
		return "", ErrInvalidProfile
	}
	return account.HomeDir, nil
}

func privateRoot() (string, error) {
	home, err := userHome()
	if err != nil {
		return "", err
	}
	library := filepath.Join(home, "Library")
	for path := library; ; path = filepath.Dir(path) {
		if err := checkDirectory(path, false); err != nil {
			return "", err
		}
		if path == "/" {
			break
		}
	}
	root := filepath.Join(library, "KikiRioPairing")
	return root, privateDirectory(root)
}

func (p Profile) load(role string) ([]byte, error) {
	return p.keychain(role, nil, 0)
}

func (p Profile) save(role string, data []byte, replace bool) error {
	op := 1
	if replace {
		op = 2
	}
	_, err := p.keychain(role, data, op)
	return err
}

func (p Profile) remove(role string) error {
	_, err := p.keychain(role, nil, 3)
	return err
}

func (p Profile) keychain(role string, data []byte, op int) ([]byte, error) {
	home, err := userHome()
	if err != nil {
		return nil, err
	}
	// Select only the local login keychain, never the global search list or iCloud.
	path := filepath.Join(home, "Library", "Keychains", "login.keychain-db")
	if err := checkDirectory(filepath.Dir(path), false); err != nil {
		return nil, ErrInvalidProfile
	}
	if err := checkLoginKeychainFile(path); err != nil {
		return nil, ErrInvalidProfile
	}
	name := C.CString(path)
	defer C.free(unsafe.Pointer(name))
	account := role + "." + p.name
	cAccount := C.CString(account)
	defer C.free(unsafe.Pointer(cAccount))
	var keychain C.SecKeychainRef
	// This only disables dialogs for this process; no keychain preferences change.
	if C.SecKeychainSetUserInteractionAllowed(0) != C.errSecSuccess || C.SecKeychainOpen(name, &keychain) != C.errSecSuccess {
		return nil, ErrInvalidProfile
	}
	defer C.CFRelease(C.CFTypeRef(keychain))
	var input unsafe.Pointer
	if len(data) > 0 {
		input = unsafe.Pointer(&data[0])
	}
	var found unsafe.Pointer
	var foundLen C.UInt32
	status := C.rio_secret(keychain, cAccount, C.UInt32(len(account)), input, C.UInt32(len(data)), C.int(op), &found, &foundLen)
	if found != nil {
		defer C.rio_free_secret(found, foundLen)
	}
	if status == C.errSecItemNotFound {
		return nil, errSecretAbsent
	}
	if status != C.errSecSuccess {
		return nil, ErrInvalidProfile
	}
	if op != 0 {
		return nil, nil
	}
	if found == nil || foundLen == 0 || foundLen > 65536 {
		return nil, ErrInvalidProfile
	}
	return C.GoBytes(found, C.int(foundLen)), nil
}

func checkLoginKeychainFile(path string) error {
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() {
		return ErrInvalidProfile
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !ok || stat.Uid != uint32(os.Geteuid()) || info.Mode().Perm()&0033 != 0 {
		return ErrInvalidProfile
	}
	// Readable OS-encrypted data is acceptable; Security.framework governs credential access.
	return checkPathACL(path)
}
