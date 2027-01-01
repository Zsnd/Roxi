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

//export RoxiPollStats
func RoxiPollStats(out *C.int64_t) C.int {
	stats, ok := pollStats()
	if !ok || out == nil {
		return 0
	}
	*(*[C.ROXI_STAT_COUNT]int64)(unsafe.Pointer(out)) = stats
	return 1
}

//export RoxiDrainClosed
func RoxiDrainClosed(env *C.JNIEnv) C.jbyteArray {
	return jniBytes(env, drainClosed)
}

//export RoxiAdaptiveStep
func RoxiAdaptiveStep(env *C.JNIEnv, input *C.uint8_t, size C.int) C.jbyteArray {
	return jniBytes(env, func() []byte {
		return adaptiveStep(unsafe.Slice((*byte)(unsafe.Pointer(input)), int(size)))
	})
}

func jniBytes(env *C.JNIEnv, read func() []byte) (result C.jbyteArray) {
	defer func() {
		if recover() != nil {
			result = 0
		}
	}()
	data := read()
	if len(data) == 0 || len(data) > 16<<20 {
		return 0
	}
	// Synchronous copy on the calling JNI thread. C retains no Go pointer.
	return C.roxi_bytes(env, unsafe.Pointer(&data[0]), C.int(len(data)))
}

//export RoxiUpdate
func RoxiUpdate(data *C.uint16_t, n, kind C.int) C.int {
	payload := fromJNI(data, n)
	if kind == 1 && updateRules(payload) || kind == 2 && updateDNS(payload) || kind == 3 && probeBackup(payload) {
		return 1
	}
	return 0
}

//export RoxiCancelBackup
func RoxiCancelBackup(id C.int64_t) { cancelBackup(int64(id)) }

//export RoxiValidateRules
func RoxiValidateRules(dir *C.uint16_t, n C.int) C.int {
	if validateRules(fromJNI(dir, n)) {
		return 1
	}
	return 0
}
