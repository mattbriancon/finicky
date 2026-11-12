package util

/*
#cgo CFLAGS: -x objective-c
#cgo LDFLAGS: -framework Cocoa
#include "info.h"
*/
import "C"
import "log/slog"

// GetModifierKeys returns the current state of modifier keys
func GetModifierKeys() map[string]bool {
	keys := C.getModifierKeys()
	result := map[string]bool{
		"shift":    bool(keys.shift),
		"option":   bool(keys.option),
		"command":  bool(keys.command),
		"control":  bool(keys.control),
		"capsLock": bool(keys.capsLock),
		"fn":       bool(keys.fn),
		"function": bool(keys.fn),
	}
	args := []any{}
	for k, v := range result {
		if k == "function" {
			continue
		}
		args = append(args, k, v)
	}
	slog.Debug("Modifier keys state", args...)
	return result
}
