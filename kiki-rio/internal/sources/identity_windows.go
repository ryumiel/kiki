package sources

import (
	"fmt"
	"os"

	"golang.org/x/sys/windows"
)

func memoryFileID(file *os.File, info os.FileInfo) (string, error) {
	var id windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(windows.Handle(file.Fd()), &id); err != nil {
		return "", err
	}
	return fmt.Sprintf("%d:%d:%d", id.VolumeSerialNumber, id.FileIndexHigh, id.FileIndexLow), nil
}
