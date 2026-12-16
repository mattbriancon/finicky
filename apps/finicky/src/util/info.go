package util

import (
	"log/slog"
	"sync"
)

type ModifierKeys struct {
	Shift    bool
	Option   bool
	Command  bool
	Control  bool
	CapsLock bool
	Fn       bool
}

var (
	modifierKeysMu       sync.RWMutex
	modifierKeysProvider = func() ModifierKeys { return ModifierKeys{} }
)

func SetModifierKeysProvider(provider func() ModifierKeys) {
	modifierKeysMu.Lock()
	defer modifierKeysMu.Unlock()
	if provider == nil {
		modifierKeysProvider = func() ModifierKeys { return ModifierKeys{} }
		return
	}
	modifierKeysProvider = provider
}

// GetModifierKeys returns the current state of modifier keys
func GetModifierKeys() map[string]bool {
	modifierKeysMu.RLock()
	provider := modifierKeysProvider
	modifierKeysMu.RUnlock()

	keys := provider()
	result := map[string]bool{
		"shift":    keys.Shift,
		"option":   keys.Option,
		"command":  keys.Command,
		"control":  keys.Control,
		"capsLock": keys.CapsLock,
		"fn":       keys.Fn,
		"function": keys.Fn,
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
