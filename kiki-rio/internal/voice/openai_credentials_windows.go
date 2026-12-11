package voice

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"
	"unsafe"

	"golang.org/x/sys/windows"
)

func safeWindowsSourcePath(path string) bool {
	if len(path) < 4 || !((path[0] >= 'A' && path[0] <= 'Z') || (path[0] >= 'a' && path[0] <= 'z')) ||
		path[1] != ':' || path[2] != '\\' || filepath.Clean(path) != path {
		return false
	}
	for _, component := range strings.Split(path[3:], "\\") {
		if component == "" || strings.ContainsAny(component, `:<>"/|?*`) ||
			strings.HasSuffix(component, ".") || strings.HasSuffix(component, " ") {
			return false
		}
		for _, ch := range component {
			if ch < 32 {
				return false
			}
		}
		stem, _, _ := strings.Cut(strings.ToUpper(component), ".")
		stem = strings.TrimRight(stem, " ")
		switch stem {
		case "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$":
			return false
		}
		if tag := []rune(stem); len(tag) == 4 &&
			(string(tag[:3]) == "COM" || string(tag[:3]) == "LPT") &&
			strings.ContainsRune("0123456789¹²³", tag[3]) {
			return false
		}
	}
	return true
}

func windowsSourceError(err error) error {
	if errors.Is(err, windows.ERROR_FILE_NOT_FOUND) || errors.Is(err, windows.ERROR_PATH_NOT_FOUND) || errors.Is(err, windows.ERROR_ACCESS_DENIED) {
		return errOpenAIAuthRequired
	}
	return errPersonalSource
}

func trustedWindowsPrincipal(sid, user *windows.SID) bool {
	if sid.Equals(user) {
		return true
	}
	switch sid.String() {
	case "S-1-5-18", "S-1-5-32-544",
		"S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464": // TrustedInstaller
		return true
	}
	return false
}

func checkWindowsSourceACL(handle windows.Handle, user *windows.SID, leaf bool) error {
	sd, err := windows.GetSecurityInfo(handle, windows.SE_FILE_OBJECT, windows.OWNER_SECURITY_INFORMATION|windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		return windowsSourceError(err)
	}
	owner, _, err := sd.Owner()
	if err != nil || owner == nil || !trustedWindowsPrincipal(owner, user) || (leaf && !owner.Equals(user)) {
		return errOpenAIAuthRequired
	}
	acl, _, err := sd.DACL()
	if err != nil || acl == nil {
		return errOpenAIAuthRequired
	}
	// Directories can allow traversal and creation. Mutation of an existing
	// component is unsafe. The credential itself must also be private.
	danger := windows.ACCESS_MASK(0x500D0150)
	if leaf {
		danger |= 0x80000007
	}
	for index := uint16(0); index < acl.AceCount; index++ {
		var ace *windows.ACCESS_ALLOWED_ACE
		if err := windows.GetAce(acl, uint32(index), &ace); err != nil {
			return errPersonalSource
		}
		if ace.Header.AceFlags&windows.INHERIT_ONLY_ACE != 0 || ace.Header.AceType == windows.ACCESS_DENIED_ACE_TYPE {
			continue
		}
		if ace.Header.AceType != windows.ACCESS_ALLOWED_ACE_TYPE {
			return errOpenAIAuthRequired
		}
		// GetSecurityInfo supplies a valid descriptor. The SID is inline in
		// this standard ACCESS_ALLOWED_ACE and lives as long as the descriptor.
		sid := (*windows.SID)(unsafe.Pointer(&ace.SidStart))
		if ace.Mask&danger != 0 && !trustedWindowsPrincipal(sid, user) {
			return errOpenAIAuthRequired
		}
	}
	return nil
}

func openWindowsSourceComponent(path string, leaf bool, user *windows.SID) (*os.File, error) {
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return nil, errOpenAIAuthRequired
	}
	flags := uint32(windows.FILE_FLAG_OPEN_REPARSE_POINT)
	access := uint32(windows.READ_CONTROL)
	if leaf {
		access |= windows.GENERIC_READ
	} else {
		flags |= windows.FILE_FLAG_BACKUP_SEMANTICS
	}
	handle, err := windows.CreateFile(name, access, windows.FILE_SHARE_READ, nil, windows.OPEN_EXISTING, flags, 0)
	if err != nil {
		return nil, windowsSourceError(err)
	}
	file := os.NewFile(uintptr(handle), "private credential source")
	kind, err := windows.GetFileType(handle)
	if err != nil {
		file.Close()
		return nil, windowsSourceError(err)
	}
	if kind != windows.FILE_TYPE_DISK {
		file.Close()
		return nil, errOpenAIAuthRequired
	}
	var info windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(handle, &info); err != nil {
		file.Close()
		return nil, windowsSourceError(err)
	}
	attributes := info.FileAttributes
	if attributes&(windows.FILE_ATTRIBUTE_REPARSE_POINT|windows.FILE_ATTRIBUTE_DEVICE) != 0 ||
		(attributes&windows.FILE_ATTRIBUTE_DIRECTORY != 0) == leaf {
		file.Close()
		return nil, errOpenAIAuthRequired
	}
	if err := checkWindowsSourceACL(handle, user, leaf); err != nil {
		file.Close()
		return nil, fmt.Errorf("owner or access control: %w", err)
	}
	return file, nil
}

const personalSourceSupported = true

func readPlatformPersonalSource(ctx context.Context, path string) (string, error) {
	return readWindowsPersonalSource(ctx, path, nil)
}

// Windows credential files historically used PowerShell object semantics.
// Preserve rejection of ambiguous names and excessive nesting before extraction.
func validWindowsSourceValue(decoder *json.Decoder, depth int) bool {
	if depth > 100 {
		return false
	}
	value, err := decoder.Token()
	if err != nil {
		return false
	}
	delim, container := value.(json.Delim)
	if !container {
		return true
	}
	var names map[string]string
	if delim == '{' {
		names = make(map[string]string)
	}
	for decoder.More() {
		if names != nil {
			key, err := decoder.Token()
			name, ok := key.(string)
			if err != nil || !ok || name == "" {
				return false
			}
			folded := strings.ToUpper(name)
			if prior, exists := names[folded]; exists && prior != name {
				return false
			}
			names[folded] = name
		}
		if !validWindowsSourceValue(decoder, depth+1) {
			return false
		}
	}
	_, err = decoder.Token()
	return err == nil
}

func readWindowsPersonalSource(ctx context.Context, path string, afterOpen func()) (string, error) {
	if setupExpiredAt(ctx, time.Now()) {
		return "", errPersonalSource
	}
	if !safeWindowsSourcePath(path) {
		return "", errOpenAIAuthRequired
	}
	root := path[:3]
	rootName, err := windows.UTF16PtrFromString(root)
	if err != nil || windows.GetDriveType(rootName) != windows.DRIVE_FIXED {
		return "", errOpenAIAuthRequired
	}
	var fsName [32]uint16
	if err := windows.GetVolumeInformation(rootName, nil, 0, nil, nil, nil, &fsName[0], uint32(len(fsName))); err != nil {
		return "", windowsSourceError(err)
	}
	if !strings.EqualFold(windows.UTF16ToString(fsName[:]), "NTFS") {
		return "", errOpenAIAuthRequired
	}
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		return "", errPersonalSource
	}

	// Hold every ancestor without write/delete sharing before opening its child.
	components := strings.Split(path[3:], "\\")
	current := root
	for index, component := range components {
		if setupExpiredAt(ctx, time.Now()) {
			return "", errPersonalSource
		}
		dir, err := openWindowsSourceComponent(current, false, user.User.Sid)
		if err != nil {
			return "", fmt.Errorf("ancestor %d: %w", index, err)
		}
		defer dir.Close()
		current = filepath.Join(current, component)
	}
	file, err := openWindowsSourceComponent(current, true, user.User.Sid)
	if err != nil {
		return "", fmt.Errorf("credential file: %w", err)
	}
	defer file.Close()
	if afterOpen != nil {
		afterOpen()
	}
	if setupExpiredAt(ctx, time.Now()) {
		return "", errPersonalSource
	}
	raw, err := io.ReadAll(io.LimitReader(file, maxPersonalSourceBytes+1))
	defer clear(raw)
	if err != nil || setupExpiredAt(ctx, time.Now()) {
		return "", errPersonalSource
	}
	if len(raw) > maxPersonalSourceBytes {
		return "", errOpenAIAuthRequired
	}
	decoder := json.NewDecoder(bytes.NewReader(raw))
	decoder.UseNumber()
	if !validWindowsSourceValue(decoder, 0) {
		return "", errOpenAIAuthRequired
	}
	return decodePersonalSource(raw)
}
