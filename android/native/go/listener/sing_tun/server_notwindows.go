//go:build android && cmfa

package sing_tun

import (
	tun "github.com/metacubex/sing-tun"
	"golang.org/x/sys/unix"
)

// The JNI caller owns the detached fd until start returns, including errors
// before tunNew. Hand sing-tun its own fd so each path has exactly one owner.
func tunNew(options tun.Options) (tun.Tun, error) {
	if options.FileDescriptor <= 0 {
		return nil, unix.EBADF
	}
	fd, err := unix.FcntlInt(uintptr(options.FileDescriptor), unix.F_DUPFD_CLOEXEC, 3)
	if err != nil {
		return nil, err
	}
	options.FileDescriptor = fd
	if err = unix.SetNonblock(fd, true); err != nil {
		_ = unix.Close(fd)
		return nil, err
	}
	device, err := tun.New(options)
	if err != nil {
		_ = unix.Close(fd)
	}
	return device, err
}
