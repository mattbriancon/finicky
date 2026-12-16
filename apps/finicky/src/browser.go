package main

import (
	"fmt"
	"sync"
)

var bundleId = "se.johnste.finicky"

var (
	defaultHandlerMu     sync.RWMutex
	defaultHandlerLookup = func(scheme string) (string, bool) { return "", false }
	defaultHandlerSetter = func(bundleID, scheme string) bool { return false }
)

func setDefaultHandlerHooks(
	lookup func(scheme string) (string, bool),
	setter func(bundleID, scheme string) bool,
) {
	defaultHandlerMu.Lock()
	defer defaultHandlerMu.Unlock()
	if lookup == nil {
		defaultHandlerLookup = func(string) (string, bool) { return "", false }
	} else {
		defaultHandlerLookup = lookup
	}
	if setter == nil {
		defaultHandlerSetter = func(string, string) bool { return false }
	} else {
		defaultHandlerSetter = setter
	}
}

func isDefaultBrowser() (bool, error) {
	bundleIdHTTP, _ := getDefaultHandlerForURLScheme("http")
	bundleIdHTTPS, _ := getDefaultHandlerForURLScheme("https")
	bundleIdFinicky, _ := getDefaultHandlerForURLScheme("finicky")

	if bundleIdHTTP == bundleIdHTTPS &&
		bundleIdHTTP == bundleId &&
		bundleIdHTTP == bundleIdFinicky {
		return true, nil
	}
	return false, nil
}

func setDefaultBrowser() (bool, error) {
	isDefault, err := isDefaultBrowser()
	if err != nil {
		return false, err
	}
	if isDefault {
		return true, nil
	}

	setDefaultHandlerForURLScheme(bundleId, "http")
	setDefaultHandlerForURLScheme(bundleId, "https")
	setDefaultHandlerForURLScheme(bundleId, "finicky")
	return true, nil
}

func getDefaultHandlerForURLScheme(scheme string) (string, error) {
	defaultHandlerMu.RLock()
	lookup := defaultHandlerLookup
	defaultHandlerMu.RUnlock()

	if result, ok := lookup(scheme); ok && result != "" {
		return result, nil
	}
	return "", fmt.Errorf("no default handler found for '%s'", scheme)
}

func setDefaultHandlerForURLScheme(bundleId string, scheme string) (bool, error) {
	defaultHandlerMu.RLock()
	setter := defaultHandlerSetter
	defaultHandlerMu.RUnlock()

	return setter(bundleId, scheme), nil
}
