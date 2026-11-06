package menu

/*
#cgo CFLAGS: -x objective-c -fobjc-arc
#cgo LDFLAGS: -framework Cocoa
#include <stdlib.h>
#include "menu.h"
*/
import "C"
import "unsafe"

func SetStatus(path, message, logPath string, failed bool) {
	p, m, l := C.CString(path), C.CString(message), C.CString(logPath)
	defer C.free(unsafe.Pointer(p))
	defer C.free(unsafe.Pointer(m))
	defer C.free(unsafe.Pointer(l))
	C.SetStatus(p, m, l, C.bool(failed))
}
