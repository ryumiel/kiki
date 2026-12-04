//go:build darwin && cgo

package lifecycle

func launchServiceFixture(n native, executable string) (<-chan error, error) {
	return n.spawn(executable, []string{"-test.run=^TestNativeServiceChild$"})
}
