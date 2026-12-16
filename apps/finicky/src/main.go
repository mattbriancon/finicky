package main

import (
	"encoding/base64"
	"encoding/json"
	"finicky/browser"
	"finicky/config"
	"finicky/logger"
	"finicky/menu"
	"finicky/shorturl"
	"finicky/timing"
	"finicky/util"
	"finicky/version"
	"flag"
	"fmt"
	"log/slog"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

type URLInfo struct {
	Trace            *timing.Trace
	URL              string
	Opener           config.Opener
	OpenInBackground bool
}

type LaunchConfig struct {
	ShouldRunApp   bool
	ExitCode       int
	OpenMenu       bool
	ShowStatusItem bool
	KeepRunning    bool
}

var metrics *timing.Recorder
var urlListener = make(chan URLInfo, 64)
var menuOpened = make(chan struct{}, 1)
var reloadRequested = make(chan struct{}, 1)
var attentionRequired bool

// main is required by -buildmode=c-archive; the Swift executable owns process startup.
func main() {}

func startFinicky(args []string) LaunchConfig {
	programName := "finicky"
	var flagArgs []string
	if len(args) > 0 {
		programName = args[0]
		flagArgs = args[1:]
	}
	fs := flag.NewFlagSet(programName, flag.ExitOnError)
	custom := fs.String("config", "", "Path to a TOML config")
	openMenu := fs.Bool("menu", false, "Open the menu-bar menu at launch")
	dryRun := fs.Bool("dry-run", false, "Do not launch browsers")
	check := fs.Bool("check-config", false, "Validate the config and exit without starting the app")
	explain := fs.String("explain", "", "Explain routing for a URL without opening it or resolving short links")
	_ = fs.Parse(flagArgs)

	home, err := util.UserHomeDir()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		return LaunchConfig{ExitCode: 1}
	}
	store := &config.Store{Home: home, CustomPath: *custom, Validate: validateProfiles}
	store.Reload(true)
	if *check || *explain != "" {
		if store.LastError != nil {
			fmt.Fprintln(os.Stderr, store.LastError)
			return LaunchConfig{ExitCode: 1}
		}
		if *explain != "" {
			decision, err := store.Active.Route(*explain, config.Opener{}, nil)
			if err != nil {
				fmt.Fprintln(os.Stderr, err)
				return LaunchConfig{ExitCode: 1}
			}
			// Explanations identify the decision without echoing authentication URLs.
			decision.Browser.URL = "[omitted]"
			for i := range decision.Browser.Args {
				decision.Browser.Args[i] = "[omitted]"
			}
			data, _ := json.MarshalIndent(decision, "", "  ")
			fmt.Println(string(data))
		} else {
			fmt.Printf("Valid: %s (%d rules)\n", store.ResolvedPath, len(store.Active.Rules))
		}
		return LaunchConfig{ExitCode: 0}
	}
	if err := logger.Setup(home); err != nil {
		slog.Error("Could not create diagnostic log", "error", err)
	}
	metrics = timing.New(filepath.Join(home, "Library/Logs/Finicky/timing"))
	metrics.Record(timing.Event{Kind: "session_started"})
	revision, built := version.GetBuildInfo()
	slog.Info("Starting Finicky", "revision", revision, "built", built)
	publishConfig(store, home)
	go func() {
		if _, err := setDefaultBrowser(); err != nil {
			slog.Warn("Could not set default browser", "error", err)
		}
	}()
	interactive := false
	keepRunning := func() bool {
		return interactive || attentionRequired || store.Active == nil || store.Active.Options.KeepRunning
	}
	hideIcon := store.Active != nil && store.Active.Options.HideIcon
	initialKeepRunning := keepRunning()
	dryRunEnabled := *dryRun
	go func() {
		ticker := time.NewTicker(time.Second)
		defer ticker.Stop()
		var idle <-chan time.Time
		scheduleIdle := func() {
			if keepRunning() {
				idle = nil
			} else {
				idle = time.After(2 * time.Second)
			}
		}
		scheduleIdle()
		for {
			select {
			case info := <-urlListener:
				info.Trace.Stage("queue_wait", info.Trace.Received, false)
				decision, err := evaluateURL(store.Active, info.URL, info.Opener, info.Trace, dryRunEnabled)
				if err != nil {
					slog.Error("Routing failed; using default browser", "error", err)
					if store.Active != nil {
						decision.Browser = defaultBrowser(store.Active, info.URL)
					} else {
						decision.Browser = defaultBrowser(nil, info.URL)
					}
				}
				if decision.Browser.Name == "" {
					decision.Browser = defaultBrowser(store.Active, info.URL)
				}
				background := info.OpenInBackground
				if decision.Browser.OpenInBackground != nil {
					background = *decision.Browser.OpenInBackground
				}
				info.Trace.Record(timing.Event{Kind: "dispatch_started", Host: timing.Host(decision.Browser.URL), App: decision.Browser.Name, Profile: decision.Browser.Profile, Background: background, DryRun: dryRunEnabled})
				start := time.Now()
				launchErr := browser.LaunchBrowser(decision.Browser, dryRunEnabled, info.OpenInBackground, info.Trace)
				info.Trace.Stage("dispatch_completed", start, launchErr != nil)
				opened := !dryRunEnabled && decision.Browser.AppType != "none"
				publishOpenResult(store, home, err, launchErr, opened)
				scheduleIdle()
			case <-ticker.C:
				if store.Reload(false) {
					publishConfig(store, home)
					scheduleIdle()
				}
			case <-reloadRequested:
				store.Reload(true)
				publishConfig(store, home)
				scheduleIdle()
			case <-menuOpened:
				interactive = true
				idle = nil
			case <-idle:
				if keepRunning() {
					idle = nil
				} else {
					os.Exit(0)
				}
			}
		}
	}()
	// Reading mutable config state is confined to the event loop after startFinicky returns.
	return LaunchConfig{
		ShouldRunApp:   true,
		ExitCode:       0,
		OpenMenu:       *openMenu,
		ShowStatusItem: !hideIcon,
		KeepRunning:    initialKeepRunning,
	}
}

// A successful fallback or dry run must not hide an unresolved error.
func publishOpenResult(store *config.Store, home string, routeErr, launchErr error, opened bool) {
	if launchErr != nil {
		slog.Error("Could not open link", "error", launchErr)
		statusError(store, home, launchErr)
	} else if routeErr != nil {
		statusError(store, home, routeErr)
	} else if opened && attentionRequired {
		if store.LastError != nil {
			statusError(store, home, store.LastError)
		} else if store.Active != nil {
			publishConfig(store, home)
		}
	}
}

func publishConfig(store *config.Store, home string) {
	if store.LastError != nil {
		slog.Error("Configuration reload rejected", "path", store.ResolvedPath, "error", store.LastError)
		statusError(store, home, store.LastError)
		return
	}
	attentionRequired = false
	logger.SetVerbose(store.Active.Options.LogRequests)
	message := fmt.Sprintf("Loaded configuration\n%d rules · loaded %s", len(store.Active.Rules), store.LoadedAt.Format("15:04:05"))
	targets := make([]string, 0, len(store.Active.Browsers))
	for name := range store.Active.Browsers {
		targets = append(targets, name)
	}
	sort.Strings(targets)
	for _, name := range targets {
		b := store.Active.Browsers[name]
		message += "\n" + name + " → " + b.App
		if b.Profile != "" {
			message += " (" + b.Profile + ")"
		}
	}
	revision, _ := version.GetBuildInfo()
	message += "\n\nBuild: " + revision
	slog.Info("Loaded configuration", "path", store.ResolvedPath, "rules", len(store.Active.Rules))
	menu.SetStatus(store.ResolvedPath, message, logger.Path(home), false)
}

func statusError(store *config.Store, home string, err error) {
	message := "Finicky needs attention\n" + err.Error()
	if store.Active != nil {
		message += "\n\nStill using the last valid configuration loaded at " + store.LoadedAt.Format("15:04:05") + " from " + store.LoadedPath
	} else {
		message += "\n\nNo valid configuration is loaded. Links use Safari until this is fixed."
	}
	attentionRequired = true
	menu.SetStatus(store.ResolvedPath, message, logger.Path(home), true)
}

func defaultBrowser(c *config.Config, raw string) browser.BrowserConfig {
	if c != nil {
		return c.Default(raw).Browser
	}
	return browser.BrowserConfig{Name: "com.apple.Safari", AppType: "bundleId", URL: raw}
}

func evaluateURL(c *config.Config, raw string, opener config.Opener, trace *timing.Trace, dryRun bool) (config.Decision, error) {
	if c == nil {
		return config.Decision{Rule: "fallback", Browser: defaultBrowser(nil, raw)}, nil
	}
	start := time.Now()
	resolved := raw
	if !dryRun {
		var err error
		resolved, err = shorturl.ResolveURL(raw)
		trace.Stage("resolution", start, err != nil)
		if err != nil {
			resolved = raw
			slog.Debug("Short link resolution failed; keeping original URL")
		}
	}
	trace.Record(timing.Event{Kind: "resolved", Host: timing.Host(resolved)})
	start = time.Now()
	keys := make(map[string]bool)
	for key, value := range util.GetModifierKeys() {
		if key == "capsLock" {
			key = "caps_lock"
		}
		keys[key] = value
	}
	decision, err := c.Route(resolved, opener, keys)
	trace.Stage("routing", start, err != nil)
	return decision, err
}

func handleURL(value string, opener config.Opener, background bool) {
	received := time.Now()
	if strings.HasPrefix(value, "finicky://open/") {
		decoded, err := base64.StdEncoding.DecodeString(strings.TrimPrefix(value, "finicky://open/"))
		if err != nil {
			slog.Warn("Invalid finicky link encoding")
			return
		}
		value = string(decoded)
	}
	var trace *timing.Trace
	if metrics != nil {
		trace = metrics.Begin(value, received, opener.BundleID)
	}
	urlListener <- URLInfo{URL: value, Opener: opener, OpenInBackground: background, Trace: trace}
}

func observeForeground(bundleID string) {
	if metrics != nil {
		metrics.Foreground(bundleID)
	}
}

func notifyMenuOpened() {
	select {
	case menuOpened <- struct{}{}:
	default:
	}
}

func requestReloadConfig() {
	select {
	case reloadRequested <- struct{}{}:
	default:
	}
}

func validateProfiles(c *config.Config) error {
	for name, target := range c.Browsers {
		if target.Profile == "" {
			continue
		}
		found, err := browser.HasProfile(target.App, target.Profile)
		if err != nil {
			return fmt.Errorf("browser %q:\n%w", name, err)
		}
		if !found {
			return fmt.Errorf("browser %q: profile %q was not found in %s; use its Chrome profile name", name, target.Profile, target.App)
		}
	}
	return nil
}
