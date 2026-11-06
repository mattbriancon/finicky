package logger

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestDiagnosticsOmitURLCredentialsPathsAndQueries(t *testing.T) {
	cases := []struct{ input, want string }{
		{"failed https://user:password@example.com/private?token=TEST_SECRET#fragment", "failed https://example.com/[omitted]"},
		{"open slack://channel?token=TEST_SECRET", "open slack://channel/[omitted]"},
		{"rule gov: missing field", "rule gov: missing field"},
	}
	for _, tc := range cases {
		t.Run(tc.input, func(t *testing.T) {
			if got := redact(tc.input); got != tc.want {
				t.Fatalf("got %q, want %q", got, tc.want)
			}
		})
	}
}

func TestDiagnosticLogRotationIsBounded(t *testing.T) {
	path := filepath.Join(t.TempDir(), "Finicky.log")
	f, err := os.OpenFile(path, os.O_CREATE|os.O_APPEND|os.O_WRONLY, 0600)
	if err != nil {
		t.Fatal(err)
	}
	w := &rollingWriter{path: path, file: f}
	defer func() { w.file.Close() }()
	record := bytes.Repeat([]byte("x"), MaxBytes/2)
	for i := 0; i < 20; i++ {
		if _, err := w.Write(record); err != nil {
			t.Fatal(err)
		}
	}
	files, err := os.ReadDir(filepath.Dir(path))
	if err != nil {
		t.Fatal(err)
	}
	if len(files) != Backups+1 {
		t.Fatalf("got %d files, want %d", len(files), Backups+1)
	}
	for _, entry := range files {
		info, err := entry.Info()
		if err != nil {
			t.Fatal(err)
		}
		if info.Size() > MaxBytes {
			t.Fatalf("%s exceeds size limit", entry.Name())
		}
	}
	if _, err := w.Write([]byte(strings.Repeat("x", MaxBytes+100))); err != nil {
		t.Fatal(err)
	}
	info, err := os.Stat(path)
	if err != nil {
		t.Fatal(err)
	}
	if info.Size() > MaxBytes {
		t.Fatal("oversized record defeated bound")
	}
}
