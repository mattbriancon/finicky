package main

/*
#ifndef FINICKY_BRIDGE_H
#define FINICKY_BRIDGE_H

#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

typedef struct {
	bool shift;
	bool option;
	bool command;
	bool control;
	bool capsLock;
	bool fn;
} FinickyModifierKeys;

typedef struct {
	void (*setStatus)(const char *path, const char *message, const char *logPath, bool failed);
	FinickyModifierKeys (*getModifierKeys)(void);
	char *(*getHomeDirectory)(void);
	char *(*getDefaultHandler)(const char *scheme);
	bool (*setDefaultHandler)(const char *bundleID, const char *scheme);
} FinickyHostCallbacks;

typedef struct {
	bool shouldRunApp;
	int32_t exitCode;
	bool openMenu;
	bool showStatusItem;
	bool keepRunning;
} FinickyLaunchOptions;

static inline void finickyCallSetStatus(FinickyHostCallbacks cb, const char *path, const char *message, const char *logPath, bool failed) {
	if (cb.setStatus != NULL) {
		cb.setStatus(path, message, logPath, failed);
	}
}

static inline FinickyModifierKeys finickyCallGetModifierKeys(FinickyHostCallbacks cb) {
	if (cb.getModifierKeys != NULL) {
		return cb.getModifierKeys();
	}
	FinickyModifierKeys empty = {false, false, false, false, false, false};
	return empty;
}

static inline char *finickyCallGetHomeDirectory(FinickyHostCallbacks cb) {
	if (cb.getHomeDirectory != NULL) {
		return cb.getHomeDirectory();
	}
	return NULL;
}

static inline char *finickyCallGetDefaultHandler(FinickyHostCallbacks cb, const char *scheme) {
	if (cb.getDefaultHandler != NULL) {
		return cb.getDefaultHandler(scheme);
	}
	return NULL;
}

static inline bool finickyCallSetDefaultHandler(FinickyHostCallbacks cb, const char *bundleID, const char *scheme) {
	if (cb.setDefaultHandler != NULL) {
		return cb.setDefaultHandler(bundleID, scheme);
	}
	return false;
}

#endif
*/
import "C"

import (
	"finicky/config"
	"finicky/menu"
	"finicky/util"
	"fmt"
	"unsafe"
)

func installHostCallbacks(callbacks C.FinickyHostCallbacks) {
	menu.SetStatusHandler(func(path, message, logPath string, failed bool) {
		cPath := C.CString(path)
		cMessage := C.CString(message)
		cLogPath := C.CString(logPath)
		defer C.free(unsafe.Pointer(cPath))
		defer C.free(unsafe.Pointer(cMessage))
		defer C.free(unsafe.Pointer(cLogPath))
		C.finickyCallSetStatus(callbacks, cPath, cMessage, cLogPath, C.bool(failed))
	})

	util.SetModifierKeysProvider(func() util.ModifierKeys {
		keys := C.finickyCallGetModifierKeys(callbacks)
		return util.ModifierKeys{
			Shift:    bool(keys.shift),
			Option:   bool(keys.option),
			Command:  bool(keys.command),
			Control:  bool(keys.control),
			CapsLock: bool(keys.capsLock),
			Fn:       bool(keys.fn),
		}
	})

	util.SetHomeDirProvider(func() (string, error) {
		raw := C.finickyCallGetHomeDirectory(callbacks)
		if raw == nil {
			return "", fmt.Errorf("failed to get user home directory")
		}
		defer C.free(unsafe.Pointer(raw))
		return C.GoString(raw), nil
	})

	setDefaultHandlerHooks(
		func(scheme string) (string, bool) {
			cScheme := C.CString(scheme)
			defer C.free(unsafe.Pointer(cScheme))
			raw := C.finickyCallGetDefaultHandler(callbacks, cScheme)
			if raw == nil {
				return "", false
			}
			defer C.free(unsafe.Pointer(raw))
			return C.GoString(raw), true
		},
		func(bundleID, scheme string) bool {
			cBundleID := C.CString(bundleID)
			cScheme := C.CString(scheme)
			defer C.free(unsafe.Pointer(cBundleID))
			defer C.free(unsafe.Pointer(cScheme))
			return bool(C.finickyCallSetDefaultHandler(callbacks, cBundleID, cScheme))
		},
	)
}

//export FinickyStart
func FinickyStart(argc C.int, argv **C.char, callbacks C.FinickyHostCallbacks) C.FinickyLaunchOptions {
	installHostCallbacks(callbacks)
	args := make([]string, 0, int(argc))
	if argc > 0 && argv != nil {
		rawArgs := unsafe.Slice(argv, int(argc))
		for _, arg := range rawArgs {
			if arg != nil {
				args = append(args, C.GoString(arg))
			}
		}
	}
	cfg := startFinicky(args)
	return C.FinickyLaunchOptions{
		shouldRunApp:   C.bool(cfg.ShouldRunApp),
		exitCode:       C.int32_t(cfg.ExitCode),
		openMenu:       C.bool(cfg.OpenMenu),
		showStatusItem: C.bool(cfg.ShowStatusItem),
		keepRunning:    C.bool(cfg.KeepRunning),
	}
}

//export FinickyHandleURL
func FinickyHandleURL(raw *C.char, name *C.char, bundleID *C.char, path *C.char, background C.bool) {
	opener := config.Opener{
		Name:     C.GoString(name),
		BundleID: C.GoString(bundleID),
		Path:     C.GoString(path),
	}
	handleURL(C.GoString(raw), opener, bool(background))
}

//export FinickyObserveForeground
func FinickyObserveForeground(bundleID *C.char) {
	observeForeground(C.GoString(bundleID))
}

//export FinickyMenuOpened
func FinickyMenuOpened() {
	notifyMenuOpened()
}

//export FinickyReloadConfig
func FinickyReloadConfig() {
	requestReloadConfig()
}
