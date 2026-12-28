package main

/*
#include <stdint.h>
#include <stdlib.h>
#include "bridge.h"
*/
import "C"

import (
	"net/netip"
	"unicode/utf16"
	"unsafe"
)

type javaApp struct{ handle *C.RoxiHost }

func (a javaApp) protect(fd int) bool { return C.roxi_protect(a.handle, C.int(fd)) != 0 }

func (a javaApp) packageFor(proto int, src, dst netip.AddrPort) string {
	s, d := C.CString(src.Addr().String()), C.CString(dst.Addr().String())
	defer C.free(unsafe.Pointer(s))
	defer C.free(unsafe.Pointer(d))
	name := C.roxi_package(a.handle, C.int(proto), s, C.int(src.Port()), d, C.int(dst.Port()))
	if name == nil {
		return ""
	}
	defer C.free(unsafe.Pointer(name))
	return C.GoString(name)
}

func (a javaApp) release() { C.roxi_release(a.handle) }

// JNI modified UTF-8 cannot represent supplementary characters in a valid
// UTF-8 profile. Decode a private copy of the original UTF-16 instead.
func fromJNI(data *C.uint16_t, n C.int) string {
	return string(utf16.Decode(unsafe.Slice((*uint16)(unsafe.Pointer(data)), int(n))))
}

//export RoxiStart
func RoxiStart(app *C.RoxiHost, config *C.uint16_t, n C.int, home *C.uint16_t, m C.int, fd C.int) C.int {
	return C.int(start(fromJNI(config, n), fromJNI(home, m), int(fd), javaApp{app}))
}

//export RoxiStop
func RoxiStop() { stop() }

//export RoxiPauseForReload
func RoxiPauseForReload() { pauseForReload() }

//export RoxiResetNetwork
func RoxiResetNetwork() { resetNetwork() }

//export RoxiSuspendAdaptive
func RoxiSuspendAdaptive() { suspendAdaptive() }

//export RoxiUpdate
func RoxiUpdate(data *C.uint16_t, n, kind C.int) C.int {
	payload := fromJNI(data, n)
	if kind == 1 && updateRules(payload) || kind == 2 && updateDNS(payload) {
		return 1
	}
	return 0
}

//export RoxiValidateRules
func RoxiValidateRules(dir *C.uint16_t, n C.int) C.int {
	if validateRules(fromJNI(dir, n)) {
		return 1
	}
	return 0
}
