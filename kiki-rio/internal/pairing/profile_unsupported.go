//go:build !windows && (!darwin || !cgo)

package pairing

func privateRoot() (string, error)                { return "", ErrInvalidProfile }
func privateDirectory(string) error               { return ErrInvalidProfile }
func (p Profile) load(string) ([]byte, error)     { return nil, ErrInvalidProfile }
func (p Profile) save(string, []byte, bool) error { return ErrInvalidProfile }
func (p Profile) remove(string) error             { return ErrInvalidProfile }
