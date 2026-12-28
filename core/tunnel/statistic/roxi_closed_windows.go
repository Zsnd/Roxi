package statistic

import "golang.org/x/sys/windows"

func init() {
	roxiSocketErrors[windows.WSAECONNREFUSED] = "refused"
	roxiSocketErrors[windows.WSAECONNRESET] = "reset"
	roxiSocketErrors[windows.WSAEHOSTUNREACH] = "unreachable"
	roxiSocketErrors[windows.WSAENETUNREACH] = "unreachable"
	roxiSocketErrors[windows.WSAETIMEDOUT] = "timeout"
}
