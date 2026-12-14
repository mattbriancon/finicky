package browser

import (
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"os"
	"os/exec"
	"path/filepath"
	"slices"
	"strings"

	"finicky/timing"
	"finicky/util"
	"time"
)

//go:embed browsers.json
var browsersJsonData []byte

type BrowserResult struct {
	Browser BrowserConfig `json:"browser"`
	Error   string        `json:"error"`
}

type BrowserConfig struct {
	Name             string   `json:"name"`
	AppType          string   `json:"appType"`
	OpenInBackground *bool    `json:"openInBackground"`
	Profile          string   `json:"profile"`
	Args             []string `json:"args"`
	URL              string   `json:"url"`
}

type browserInfo struct {
	ConfigDirRelative string `json:"config_dir_relative"`
	ID                string `json:"id"`
	AppName           string `json:"app_name"`
	Type              string `json:"type"`
}

func LaunchBrowser(config BrowserConfig, dryRun bool, openInBackgroundByDefault bool, trace *timing.Trace) error {
	return launchBrowser(config, dryRun, openInBackgroundByDefault, trace, resolveBrowserProfileArgument)
}

func launchBrowser(config BrowserConfig, dryRun bool, openInBackgroundByDefault bool, trace *timing.Trace, resolveProfile func(string, string) (string, bool, error)) error {
	if config.AppType == "none" {
		slog.Info("AppType is 'none', not launching any browser")
		return nil
	}

	slog.Info("Starting browser", "name", config.Name, "url", config.URL)

	var openArgs []string

	if config.AppType == "bundleId" {
		openArgs = []string{"-b", config.Name}
	} else {
		openArgs = []string{"-a", config.Name}
	}

	var openInBackground bool = openInBackgroundByDefault

	if config.OpenInBackground != nil {
		openInBackground = *config.OpenInBackground
	}

	if openInBackground {
		openArgs = append(openArgs, "-g")
	}

	// Handle profile and custom args
	profileStart := time.Now()
	profileArgument, ok, err := resolveProfile(config.Name, config.Profile)
	trace.Stage("profile_lookup", profileStart, err != nil || (config.Profile != "" && !ok))
	if err != nil {
		return err
	}
	hasCustomArgs := len(config.Args) > 0
	if ok && handoffEligible(config, profileArgument, openInBackground, dryRun) {
		result := tryChromeHandoff(profileArgument, config.URL, trace)
		if result.status == "acknowledged" {
			return nil
		}
		if !result.mayFallback() {
			return fmt.Errorf("Chrome handoff outcome is unknown (%s); not retried to avoid duplicate tabs", result.reason)
		}
	}

	// Add -n flag if profile is used (required for profile switching)
	if ok {
		openArgs = append(openArgs, "-n")
	}

	// Add --args if we have profile args or custom args
	if ok || hasCustomArgs {
		if !slices.Contains(config.Args, "--args") {
			openArgs = append(openArgs, "--args")
		}
		// Add profile argument first if present
		if ok {
			openArgs = append(openArgs, profileArgument)
		}

		// Add custom args or URL
		if hasCustomArgs {
			openArgs = append(openArgs, config.Args...)
		} else {
			openArgs = append(openArgs, config.URL)
		}
	} else {
		// No special args, just add the URL
		openArgs = append(openArgs, config.URL)
	}

	cmd := exec.Command("open", openArgs...)

	if dryRun {
		slog.Debug("Would run command (dry run)")
		return nil
	} else {
		slog.Debug("Run command")
	}

	stderr, err := cmd.StderrPipe()
	if err != nil {
		return err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}

	commandStart := time.Now()
	if err := cmd.Start(); err != nil {
		trace.Stage("command_start", commandStart, true)
		return err
	}

	trace.Stage("command_start", commandStart, false)
	waitStart := time.Now()

	stderrBytes, err := io.ReadAll(stderr)
	if err != nil {
		return fmt.Errorf("error reading stderr: %v", err)
	}

	stdoutBytes, err := io.ReadAll(stdout)
	if err != nil {
		return fmt.Errorf("error reading stdout: %v", err)
	}

	cmdErr := cmd.Wait()
	trace.Stage("command_wait", waitStart, cmdErr != nil)

	if len(stderrBytes) > 0 {
		slog.Error("Command returned error", "error", string(stderrBytes))
	}
	if len(stdoutBytes) > 0 {
		slog.Debug("Command returned output", "output", string(stdoutBytes))
	}

	if cmdErr != nil {
		return fmt.Errorf("command failed: %v", cmdErr)
	}

	return nil
}

func resolveBrowserProfileArgument(identifier string, profile string) (string, bool, error) {
	var browsersJson []browserInfo
	if err := json.Unmarshal(browsersJsonData, &browsersJson); err != nil {
		return "", false, fmt.Errorf("cannot load browser metadata: %w", err)
	}

	// Try to find matching browser by bundle ID
	var matchedBrowser *browserInfo
	for _, browser := range browsersJson {
		if browser.ID == identifier || browser.AppName == identifier {
			matchedBrowser = &browser
			break
		}
	}

	if matchedBrowser == nil {
		return "", false, nil
	}

	slog.Debug("Browser found in browsers.json", "identifier", identifier, "type", matchedBrowser.Type)

	if profile != "" {
		switch matchedBrowser.Type {
		case "Chromium":
			homeDir, err := util.UserHomeDir()
			if err != nil {
				return "", false, fmt.Errorf("cannot locate browser profile data: %w", err)
			}

			localStatePath := filepath.Join(homeDir, "Library/Application Support", matchedBrowser.ConfigDirRelative, "Local State")
			profilePath, ok, err := parseProfiles(localStatePath, profile)
			if err != nil {
				return "", false, profileLookupError(matchedBrowser.AppName, err)
			}
			if ok {
				return "--profile-directory=" + profilePath, true, nil
			}
		default:
			slog.Info("Browser is not a Chromium browser, skipping profile detection", "identifier", identifier)
		}
	}

	return "", false, nil
}

func profileLookupError(app string, err error) error {
	if errors.Is(err, os.ErrPermission) {
		return fmt.Errorf("macOS blocked access to %s profile data.\nAllow Finicky to access %s in:\nSystem Settings > Privacy & Security > Files & Folders\nThen reload the config.\nDetails: %w", app, app, err)
	}
	return fmt.Errorf("cannot load %s profile data: %w", app, err)
}

func parseProfiles(localStatePath string, profile string) (string, bool, error) {
	data, err := os.ReadFile(localStatePath)
	if err != nil {
		return "", false, err
	}

	var localState map[string]interface{}
	if err := json.Unmarshal(data, &localState); err != nil {
		return "", false, fmt.Errorf("invalid Local State JSON: %w", err)
	}

	profiles, ok := localState["profile"].(map[string]interface{})
	if !ok {
		return "", false, errors.New("Local State is missing the profile section")
	}

	infoCache, ok := profiles["info_cache"].(map[string]interface{})
	if !ok {
		return "", false, errors.New("Local State is missing profile.info_cache")
	}

	// Look for the specified profile
	for profilePath, info := range infoCache {
		profileInfo, ok := info.(map[string]interface{})
		if !ok {
			continue
		}

		name, ok := profileInfo["name"].(string)
		if !ok {
			continue
		}

		if name == profile {
			slog.Debug("Found profile by name", "name", name, "path", profilePath)
			return profilePath, true, nil
		}
	}

	// If we didn't find the profile, try to find it by profile folder name
	slog.Debug("Could not find profile in browser profiles, trying to find by profile path", "profile", profile)
	for profilePath, info := range infoCache {
		if profilePath == profile {
			// Try to get the profile name of the profile we want the user to use instead
			if profileInfo, ok := info.(map[string]interface{}); ok {
				if name, ok := profileInfo["name"].(string); ok {
					slog.Warn("Found profile using profile path", "path", profilePath, "name", name, "suggestion", "Please use the profile name instead")
				}
			}
			return profilePath, true, nil
		}
	}

	var profileNames []string
	for _, info := range infoCache {
		profileInfo, ok := info.(map[string]interface{})
		if !ok {
			continue
		}

		name, ok := profileInfo["name"].(string)
		if !ok {
			continue
		}

		profileNames = append(profileNames, name)
	}
	slog.Warn("Could not find profile in browser profiles.", "Expected profile", profile, "Available profiles", strings.Join(profileNames, ", "))

	return "", false, nil
}

// HasProfile checks the same profile resolution used by the launcher.
func HasProfile(identifier, profile string) (bool, error) {
	_, ok, err := resolveBrowserProfileArgument(identifier, profile)
	return ok, err
}
