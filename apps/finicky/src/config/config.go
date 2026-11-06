package config

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"net/url"
	"path/filepath"
	"reflect"
	"strconv"
	"strings"
	"time"

	"cel.dev/cel-go/cel"
	"cel.dev/cel-go/ext"
	"finicky/browser"
	"github.com/pelletier/go-toml/v2"
)

const MaxConfigBytes = 1024 * 1024

// URLInput deliberately exposes parsed URL data, not methods with side effects.
type URLInput struct {
	Scheme string            `cel:"scheme"`
	Host   string            `cel:"host"`
	Port   string            `cel:"port"`
	Path   string            `cel:"path"`
	Full   string            `cel:"full"`
	Query  map[string]string `cel:"query"`
}

type Opener struct {
	Name     string `cel:"name"`
	BundleID string `cel:"bundle_id"`
	Path     string `cel:"path"`
}

type Options struct {
	HideIcon        bool `toml:"hide_icon"`
	KeepRunning     bool `toml:"keep_running"`
	CheckForUpdates bool `toml:"check_for_updates"`
	LogRequests     bool `toml:"log_requests"`
}

type Browser struct {
	App              string   `toml:"app"`
	AppType          string   `toml:"app_type"`
	Profile          string   `toml:"profile"`
	OpenInBackground *bool    `toml:"open_in_background"`
	Args             []string `toml:"args"`
}

type Rule struct {
	Name    string `toml:"name"`
	When    string `toml:"when"`
	Browser string `toml:"browser"`
}

type File struct {
	DefaultBrowser string             `toml:"default_browser"`
	Options        Options            `toml:"options"`
	Browsers       map[string]Browser `toml:"browsers"`
	Rules          []Rule             `toml:"rules"`
}

type Config struct {
	File
	programs []cel.Program
}

type Decision struct {
	Rule    string                `json:"rule"`
	Target  string                `json:"target"`
	Browser browser.BrowserConfig `json:"browser"`
}

func Parse(data []byte) (*Config, error) {
	if len(data) > MaxConfigBytes {
		return nil, fmt.Errorf("config exceeds 1 MiB")
	}
	c := &Config{File: File{Options: Options{KeepRunning: true}}}
	if err := toml.NewDecoder(bytes.NewReader(data)).DisallowUnknownFields().Decode(&c.File); err != nil {
		var strict *toml.StrictMissingError
		if errors.As(err, &strict) {
			return nil, fmt.Errorf("TOML: %w\n%s", err, strict.String())
		}
		var decode *toml.DecodeError
		if errors.As(err, &decode) {
			return nil, fmt.Errorf("TOML: %w\n%s", err, decode.String())
		}
		return nil, fmt.Errorf("TOML: %w", err)
	}
	if _, ok := c.Browsers[c.DefaultBrowser]; !ok || c.DefaultBrowser == "" {
		return nil, fmt.Errorf("default_browser must name a browser in [browsers]")
	}
	if c.Options.CheckForUpdates {
		return nil, fmt.Errorf("check_for_updates must be false: this fork is updated by rebuilding locally")
	}
	for name, b := range c.Browsers {
		if strings.TrimSpace(b.App) == "" {
			return nil, fmt.Errorf("browser %q: app is required", name)
		}
		switch b.AppType {
		case "", "appName", "bundleId", "path":
		default:
			return nil, fmt.Errorf("browser %q: invalid app_type %q", name, b.AppType)
		}
		if strings.EqualFold(b.App, "Finicky") || strings.EqualFold(b.App, "se.johnste.finicky") ||
			strings.EqualFold(filepath.Base(b.App), "Finicky.app") {
			return nil, fmt.Errorf("browser %q would send links back to Finicky", name)
		}
	}
	if len(c.Rules) > 256 {
		return nil, fmt.Errorf("config exceeds 256 rules")
	}
	env, err := cel.NewEnv(
		ext.NativeTypes(reflect.TypeOf(URLInput{}), reflect.TypeOf(Opener{}), ext.ParseStructTags(true)),
		cel.Variable("url", cel.ObjectType("config.URLInput")),
		cel.Variable("opener", cel.ObjectType("config.Opener")),
		cel.Variable("modifiers", cel.MapType(cel.StringType, cel.BoolType)),
		cel.ParserExpressionSizeLimit(16384),
		cel.ASTValidators(cel.ValidateRegexLiterals()),
	)
	if err != nil {
		return nil, fmt.Errorf("CEL environment: %w", err)
	}
	names := make(map[string]bool)
	for i, rule := range c.Rules {
		if rule.Name == "" || names[rule.Name] {
			return nil, fmt.Errorf("rule %d: name must be nonempty and unique", i+1)
		}
		names[rule.Name] = true
		if _, ok := c.Browsers[rule.Browser]; !ok {
			return nil, fmt.Errorf("rule %q: unknown browser %q", rule.Name, rule.Browser)
		}
		ast, issues := env.Compile(rule.When)
		if issues.Err() != nil {
			return nil, fmt.Errorf("rule %q: %s", rule.Name, issues.String())
		}
		if !ast.OutputType().IsExactType(cel.BoolType) {
			return nil, fmt.Errorf("rule %q: when must return bool, got %s", rule.Name, ast.OutputType())
		}
		program, err := env.Program(ast, cel.CostLimit(10000), cel.InterruptCheckFrequency(100))
		if err != nil {
			return nil, fmt.Errorf("rule %q: %w", rule.Name, err)
		}
		c.programs = append(c.programs, program)
	}
	return c, nil
}

func (c *Config) Route(raw string, opener Opener, modifiers map[string]bool) (Decision, error) {
	if len(raw) > 64*1024 {
		return Decision{}, fmt.Errorf("URL exceeds 64 KiB")
	}
	u, err := url.Parse(raw)
	if err != nil || u.Scheme == "" {
		return Decision{}, fmt.Errorf("invalid URL")
	}
	if (u.Scheme == "http" || u.Scheme == "https") && u.Hostname() == "" {
		return Decision{}, fmt.Errorf("web URL has no hostname")
	}
	// Match URLSearchParams: semicolons are data, malformed percent escapes
	// are preserved, and the first decoded value wins for duplicate keys.
	query := make(map[string]string)
	for _, pair := range strings.Split(u.RawQuery, "&") {
		if pair == "" {
			continue
		}
		key, value, _ := strings.Cut(pair, "=")
		key = decodeQueryComponent(key)
		if _, exists := query[key]; !exists {
			query[key] = decodeQueryComponent(value)
		}
	}
	path := u.EscapedPath()
	if path == "" && u.Host != "" {
		path = "/"
	}
	input := URLInput{Scheme: strings.ToLower(u.Scheme), Host: strings.ToLower(u.Hostname()), Port: u.Port(), Path: path, Full: raw, Query: query}
	keys := map[string]bool{"shift": false, "option": false, "command": false, "control": false, "caps_lock": false, "fn": false}
	for key, value := range modifiers {
		keys[key] = value
	}
	activation := map[string]any{"url": input, "opener": opener, "modifiers": keys}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	for i, program := range c.programs {
		value, _, err := program.ContextEval(ctx, activation)
		if err != nil {
			return Decision{}, fmt.Errorf("rule %q: %w", c.Rules[i].Name, err)
		}
		if value.Value() == true {
			return c.decision(c.Rules[i].Browser, c.Rules[i].Name, raw), nil
		}
	}
	return c.decision(c.DefaultBrowser, "default", raw), nil
}

func (c *Config) decision(target, rule, raw string) Decision {
	b := c.Browsers[target]
	appType := b.AppType
	if appType == "" {
		switch {
		case filepath.IsAbs(b.App):
			appType = "path"
		case strings.Count(b.App, ".") >= 2 && !strings.Contains(b.App, " "):
			appType = "bundleId"
		default:
			appType = "appName"
		}
	}
	args := make([]string, len(b.Args))
	for i, arg := range b.Args {
		args[i] = strings.ReplaceAll(arg, "%URL%", raw)
	}
	return Decision{Rule: rule, Target: target, Browser: browser.BrowserConfig{Name: b.App, AppType: appType, Profile: b.Profile, OpenInBackground: b.OpenInBackground, Args: args, URL: raw}}
}

func (c *Config) Default(raw string) Decision { return c.decision(c.DefaultBrowser, "default", raw) }

func decodeQueryComponent(value string) string {
	var decoded strings.Builder
	for i := 0; i < len(value); i++ {
		switch value[i] {
		case '+':
			decoded.WriteByte(' ')
		case '%':
			if i+2 < len(value) {
				if b, err := strconv.ParseUint(value[i+1:i+3], 16, 8); err == nil {
					decoded.WriteByte(byte(b))
					i += 2
					continue
				}
			}
			decoded.WriteByte('%')
		default:
			decoded.WriteByte(value[i])
		}
	}
	return strings.ToValidUTF8(decoded.String(), "\uFFFD")
}
