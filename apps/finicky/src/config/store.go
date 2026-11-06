package config

import (
	"crypto/sha256"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"time"
)

// Store swaps configurations only after the replacement parses and type-checks.
// Reload is called by the app's event loop, never concurrently.
type Store struct {
	Home         string
	Validate     func(*Config) error
	CustomPath   string
	Path         string
	ResolvedPath string
	Active       *Config
	LastError    error
	LoadedAt     time.Time
	LoadedPath   string
	fingerprint  string
}

func Paths(home, custom string) []string {
	if custom != "" {
		if strings.HasPrefix(custom, "~/") {
			custom = filepath.Join(home, custom[2:])
		}
		return []string{custom}
	}
	return []string{filepath.Join(home, ".finicky.toml"), filepath.Join(home, ".config/finicky.toml"), filepath.Join(home, ".config/finicky/finicky.toml")}
}

func (s *Store) Reload(force bool) bool {
	paths := Paths(s.Home, s.CustomPath)
	path := paths[len(paths)-1]
	var data []byte
	var readErr error
	found := false
	for _, candidate := range paths {
		f, err := os.Open(candidate)
		if os.IsNotExist(err) {
			continue
		}
		path, found = candidate, true
		if err != nil {
			readErr = err
			break
		}
		data, readErr = io.ReadAll(io.LimitReader(f, MaxConfigBytes+1))
		f.Close()
		break
	}
	if !found {
		readErr = fmt.Errorf("no TOML config found; create %s (JavaScript and TypeScript configs are no longer loaded)", path)
	}
	resolved := path
	if target, err := filepath.EvalSymlinks(path); err == nil {
		resolved = target
	}
	fingerprint := fmt.Sprintf("%s:%s:%x:%v", path, resolved, sha256.Sum256(data), readErr)
	if !force && fingerprint == s.fingerprint {
		return false
	}
	s.fingerprint, s.Path, s.ResolvedPath = fingerprint, path, resolved
	if readErr != nil {
		s.LastError = readErr
		return true
	}
	next, err := Parse(data)
	if err == nil && s.Validate != nil {
		err = s.Validate(next)
	}
	if err != nil {
		s.LastError = fmt.Errorf("%s: %w", resolved, err)
		return true
	}
	s.Active, s.LastError, s.LoadedAt, s.LoadedPath = next, nil, time.Now(), resolved
	return true
}
