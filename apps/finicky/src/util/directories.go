package util

import (
	"fmt"
	"os"
	"sync"
)

var (
	homeDirMu       sync.RWMutex
	homeDirProvider = os.UserHomeDir
)

func SetHomeDirProvider(provider func() (string, error)) {
	homeDirMu.Lock()
	defer homeDirMu.Unlock()
	if provider == nil {
		homeDirProvider = os.UserHomeDir
		return
	}
	homeDirProvider = provider
}

// UserHomeDir returns the user's home directory
func UserHomeDir() (string, error) {
	homeDirMu.RLock()
	provider := homeDirProvider
	homeDirMu.RUnlock()

	dir, err := provider()
	if err != nil {
		return "", err
	}
	if dir == "" {
		return "", fmt.Errorf("failed to get user home directory")
	}
	return dir, nil
}
