// Package logger keeps bounded diagnostics that Console.app can open directly.
package logger

import (
	"fmt"
	"io"
	"log/slog"
	"net/url"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"sync"
)

const MaxBytes = 2 * 1024 * 1024
const Backups = 3

var level = new(slog.LevelVar)
var file *rollingWriter
var urlPattern = regexp.MustCompile(`[a-zA-Z][a-zA-Z0-9+.-]*://[^\s<>"']+`)

func Path(home string) string { return filepath.Join(home, "Library/Logs/Finicky/Finicky.log") }

func Setup(home string) error {
	path := Path(home)
	if err := os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return err
	}
	f, err := os.OpenFile(path, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0600)
	if err != nil {
		return err
	}
	file = &rollingWriter{path: path, file: f}
	slog.SetDefault(slog.New(slog.NewJSONHandler(io.MultiWriter(os.Stderr, file), &slog.HandlerOptions{
		Level: level,
		ReplaceAttr: func(_ []string, a slog.Attr) slog.Attr {
			switch a.Key {
			case "url", "original", "command":
				return slog.String(a.Key, "[omitted]")
			}
			if a.Value.Kind() == slog.KindAny {
				if err, ok := a.Value.Any().(error); ok {
					return slog.String(a.Key, redact(err.Error()))
				}
			}
			if a.Value.Kind() == slog.KindString {
				return slog.String(a.Key, redact(a.Value.String()))
			}
			return a
		},
	})))
	return nil
}

func SetVerbose(verbose bool) {
	if verbose {
		level.Set(slog.LevelDebug)
	} else {
		level.Set(slog.LevelInfo)
	}
}

func redact(value string) string {
	return urlPattern.ReplaceAllStringFunc(value, func(raw string) string {
		u, err := url.Parse(raw)
		if err != nil || u.Hostname() == "" {
			return "[URL omitted]"
		}
		return u.Scheme + "://" + u.Hostname() + "/[omitted]"
	})
}

type rollingWriter struct {
	mu   sync.Mutex
	path string
	file *os.File
}

func (w *rollingWriter) Write(p []byte) (int, error) {
	w.mu.Lock()
	defer w.mu.Unlock()
	info, err := w.file.Stat()
	if err != nil {
		return 0, err
	}
	if info.Size()+int64(len(p)) > MaxBytes {
		if err := w.file.Close(); err != nil {
			return 0, err
		}
		os.Remove(fmt.Sprintf("%s.%d", w.path, Backups))
		for i := Backups - 1; i >= 1; i-- {
			os.Rename(fmt.Sprintf("%s.%d", w.path, i), fmt.Sprintf("%s.%d", w.path, i+1))
		}
		os.Rename(w.path, w.path+".1")
		w.file, err = os.OpenFile(w.path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0600)
		if err != nil {
			return 0, err
		}
	}
	// A single pathological diagnostic must not defeat the size bound.
	original := len(p)
	if len(p) > MaxBytes {
		p = append([]byte(strings.TrimSpace(string(p[:MaxBytes-32]))), []byte(" [truncated]\n")...)
	}
	_, err = w.file.Write(p)
	return original, err
}
