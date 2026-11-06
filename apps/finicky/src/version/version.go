package version

import (
	"os"
	"os/exec"
	"path/filepath"
	"strings"
)

var commitHash = "dev"
var buildDate = "unknown"

func GetBuildInfo() (string, string) { return commitHash, buildDate }
func GetCurrentVersion() string {
	path := os.Getenv("BUNDLE_PATH")
	if path == "" {
		executable, err := os.Executable()
		if err != nil {
			return "dev"
		}
		path = filepath.Join(filepath.Dir(executable), "..", "Info.plist")
	}
	output, err := exec.Command("defaults", "read", path, "CFBundleVersion").Output()
	if err != nil {
		return "dev"
	}
	return strings.TrimSpace(string(output))
}
