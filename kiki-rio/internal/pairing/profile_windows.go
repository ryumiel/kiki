package pairing

import (
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"unsafe"

	"golang.org/x/sys/windows"
)

func lockClientFile(f *os.File) error {
	return windows.LockFileEx(windows.Handle(f.Fd()), windows.LOCKFILE_EXCLUSIVE_LOCK|windows.LOCKFILE_FAIL_IMMEDIATELY,
		0, 1, 0, &windows.Overlapped{})
}

func privateRoot() (string, error) {
	base, err := windows.KnownFolderPath(windows.FOLDERID_LocalAppData, 0)
	if err != nil || !filepath.IsAbs(base) {
		return "", ErrInvalidProfile
	}
	root := filepath.Join(base, "KikiRioPairing")
	return root, privateDirectory(root)
}

func privateDirectory(path string) error {
	user, err := windows.GetCurrentProcessToken().GetTokenUser()
	if err != nil {
		return err
	}
	sid := user.User.Sid
	sddl := "O:" + sid.String() + "D:P(A;OICI;FA;;;" + sid.String() + ")"
	desc, err := windows.SecurityDescriptorFromString(sddl)
	if err != nil {
		return err
	}
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return err
	}
	attrs := windows.SecurityAttributes{Length: uint32(unsafe.Sizeof(windows.SecurityAttributes{})), SecurityDescriptor: desc}
	if err := windows.CreateDirectory(name, &attrs); err != nil && !errors.Is(err, windows.ERROR_ALREADY_EXISTS) {
		return err
	}
	kind, err := windows.GetFileAttributes(name)
	if err != nil || kind&windows.FILE_ATTRIBUTE_DIRECTORY == 0 || kind&windows.FILE_ATTRIBUTE_REPARSE_POINT != 0 {
		return ErrInvalidProfile
	}
	got, err := windows.GetNamedSecurityInfo(path, windows.SE_FILE_OBJECT, windows.OWNER_SECURITY_INFORMATION|windows.DACL_SECURITY_INFORMATION)
	if err != nil {
		return err
	}
	owner, _, err := got.Owner()
	if err != nil || owner == nil || !owner.Equals(sid) {
		return ErrInvalidProfile
	}
	flags, _, err := got.Control()
	if err != nil || flags&windows.SE_DACL_PROTECTED == 0 {
		return ErrInvalidProfile
	}
	dacl, _, err := got.DACL()
	if err != nil || dacl == nil || dacl.AceCount != 1 {
		return ErrInvalidProfile
	}
	var ace *windows.ACCESS_ALLOWED_ACE
	if windows.GetAce(dacl, 0, &ace) != nil || ace == nil || ace.Header.AceType != windows.ACCESS_ALLOWED_ACE_TYPE ||
		ace.Header.AceFlags != windows.OBJECT_INHERIT_ACE|windows.CONTAINER_INHERIT_ACE ||
		ace.Mask != windows.STANDARD_RIGHTS_REQUIRED|windows.SYNCHRONIZE|0x1ff || !(*windows.SID)(unsafe.Pointer(&ace.SidStart)).Equals(sid) {
		return ErrInvalidProfile
	}
	return nil
}

func (p Profile) load(role string) ([]byte, error) {
	path := filepath.Join(p.directory, role+".dpapi")
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, errSecretAbsent
	}
	if err != nil || !info.Mode().IsRegular() || info.Size() == 0 || info.Size() > 65536 {
		return nil, ErrInvalidProfile
	}
	sealed, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	return dpapi(sealed, false)
}

func (p Profile) remove(role string) error {
	return os.Remove(filepath.Join(p.directory, role+".dpapi"))
}

func (p Profile) save(role string, data []byte, replace bool) error {
	sealed, err := dpapi(data, true)
	if err != nil {
		return err
	}
	file, err := os.CreateTemp(p.directory, "sealed-")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	_, err = file.Write(sealed)
	if err == nil {
		err = file.Sync()
	}
	if err := errors.Join(err, file.Close()); err != nil {
		return err
	}
	from, err := windows.UTF16PtrFromString(file.Name())
	if err != nil {
		return err
	}
	to, err := windows.UTF16PtrFromString(filepath.Join(p.directory, role+".dpapi"))
	if err != nil {
		return err
	}
	flags := uint32(windows.MOVEFILE_WRITE_THROUGH)
	if replace {
		flags |= windows.MOVEFILE_REPLACE_EXISTING
	}
	return windows.MoveFileEx(from, to, flags)
}

func dpapi(data []byte, seal bool) ([]byte, error) {
	if len(data) == 0 || len(data) > 65536 {
		return nil, ErrInvalidProfile
	}
	in := windows.DataBlob{Size: uint32(len(data)), Data: &data[0]}
	var out windows.DataBlob
	var err error
	if seal {
		err = windows.CryptProtectData(&in, nil, nil, 0, nil, windows.CRYPTPROTECT_UI_FORBIDDEN, &out)
	} else {
		err = windows.CryptUnprotectData(&in, nil, nil, 0, nil, windows.CRYPTPROTECT_UI_FORBIDDEN, &out)
	}
	runtime.KeepAlive(data)
	if err != nil || out.Data == nil {
		return nil, ErrInvalidProfile
	}
	defer windows.LocalFree(windows.Handle(uintptr(unsafe.Pointer(out.Data))))
	bytes := unsafe.Slice(out.Data, int(out.Size))
	result := append([]byte(nil), bytes...)
	clear(bytes)
	return result, nil
}
