package browser

import (
	"errors"
	"os"
	"path/filepath"
	"strings"
	"syscall"
	"testing"
)

func TestParseProfilesDistinguishesMissingProfilesFromFileErrors(t *testing.T) {
	for _, tc := range []struct {
		name, data, profile, wantPath, wantError string
		missingFile, wantFound                   bool
	}{
		{name: "finds profile by display name", data: `{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}`, profile: "Work", wantPath: "Profile 1", wantFound: true},
		{name: "finds profile by directory name", data: `{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}`, profile: "Profile 1", wantPath: "Profile 1", wantFound: true},
		{name: "readable valid data does not contain requested profile", data: `{"profile":{"info_cache":{"Profile 1":{"name":"Work"}}}}`, profile: "Gov"},
		{name: "empty profile cache does not contain requested profile", data: `{"profile":{"info_cache":{}}}`, profile: "Work"},
		{name: "missing file returns filesystem error", missingFile: true, profile: "Work", wantError: "no such file"},
		{name: "invalid JSON returns parse error", data: `{`, profile: "Work", wantError: "invalid Local State JSON"},
		{name: "missing profile section returns format error", data: `{}`, profile: "Work", wantError: "missing the profile section"},
		{name: "missing profile cache returns format error", data: `{"profile":{}}`, profile: "Work", wantError: "missing profile.info_cache"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "Local State")
			if !tc.missingFile {
				if err := os.WriteFile(path, []byte(tc.data), 0600); err != nil {
					t.Fatal(err)
				}
			}

			gotPath, found, err := parseProfiles(path, tc.profile)

			if gotPath != tc.wantPath || found != tc.wantFound {
				t.Fatalf("profile path = %q, found = %v; want %q, %v", gotPath, found, tc.wantPath, tc.wantFound)
			}
			if tc.wantError == "" {
				if err != nil {
					t.Fatal(err)
				}
			} else if err == nil || !strings.Contains(err.Error(), tc.wantError) {
				t.Fatalf("error = %v, want %q", err, tc.wantError)
			}
			if tc.missingFile && !errors.Is(err, os.ErrNotExist) {
				t.Fatalf("filesystem error was lost: %v", err)
			}
		})
	}
}

func TestProfileLookupErrorsDescribeMacOSDenialsWithoutClaimingProfileIsMissing(t *testing.T) {
	for _, tc := range []struct {
		name string
		err  error
		deny bool
	}{
		{name: "macOS privacy denial", err: syscall.EPERM, deny: true},
		{name: "filesystem access denial", err: syscall.EACCES, deny: true},
		{name: "missing file", err: syscall.ENOENT},
		{name: "malformed profile data", err: errors.New("invalid Local State JSON")},
	} {
		t.Run(tc.name, func(t *testing.T) {
			underlying := &os.PathError{Op: "open", Path: "/test/Google/Chrome/Local State", Err: tc.err}

			err := profileLookupError("Google Chrome", underlying)

			if !errors.Is(err, tc.err) {
				t.Fatalf("underlying error was lost: %v", err)
			}
			message := err.Error()
			if strings.Contains(message, "profile was not found") || strings.Contains(message, "use its Chrome profile name") {
				t.Fatalf("read error was reported as a missing profile: %s", message)
			}
			if tc.deny {
				for _, want := range []string{"macOS blocked access to Google Chrome profile data", "Allow Finicky to access Google Chrome", "System Settings > Privacy & Security > Files & Folders", "reload the config"} {
					if !strings.Contains(message, want) {
						t.Errorf("permission error %q does not contain %q", message, want)
					}
				}
			} else if !strings.HasPrefix(message, "cannot load Google Chrome profile data:") {
				t.Fatalf("non-permission error was misclassified: %s", message)
			}
		})
	}
}

func TestLaunchBrowserReturnsProfileReadErrorsWithoutOpeningAnUnspecifiedProfile(t *testing.T) {
	dir := t.TempDir()
	capture := filepath.Join(dir, "opened")
	if err := os.WriteFile(filepath.Join(dir, "open"), []byte("#!/bin/sh\nprintf launched > \"$FINICKY_CAPTURE\"\n"), 0700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("PATH", dir)
	t.Setenv("FINICKY_CAPTURE", capture)
	underlying := &os.PathError{Op: "open", Path: "/test/Google/Chrome/Local State", Err: syscall.EPERM}
	lookupErr := profileLookupError("Google Chrome", underlying)
	cfg := BrowserConfig{Name: "Google Chrome", Profile: "Work", URL: "https://example.com/"}

	err := launchBrowser(cfg, false, false, nil, func(app, profile string) (string, bool, error) {
		if app != "Google Chrome" || profile != "Work" {
			t.Fatalf("lookup = (%q, %q), want Google Chrome and Work", app, profile)
		}
		return "", false, lookupErr
	})

	if !errors.Is(err, syscall.EPERM) {
		t.Fatalf("launch error did not preserve the macOS denial: %v", err)
	}
	if !strings.Contains(err.Error(), "macOS blocked access to Google Chrome profile data") {
		t.Fatalf("launch error did not explain the blocked access: %v", err)
	}
	if _, err := os.Stat(capture); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("browser was launched despite the profile lookup failure: %v", err)
	}
}
