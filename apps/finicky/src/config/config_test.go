package config

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestRejectsInvalidConfigurationBeforeLoading(t *testing.T) {
	cases := []struct{ name, body, want string }{
		{"unknown option", `default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[options]
keep_runinng=true`, "keep_runinng"},
		{"missing default target", `default_browser="missing"`, "default_browser"},
		{"missing app", `default_browser="chrome"
[browsers.chrome]
profile="Work"`, "app is required"},
		{"recursive default", `default_browser="self"
[browsers.self]
app="Finicky"`, "back to Finicky"},
		{"unknown target", `default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="work"
when="true"
browser="missing"`, "unknown browser"},
		{"unknown CEL URL field", `default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="typo"
when='url.hots == "example.com"'
browser="chrome"`, "hots"},
		{"non boolean expression", `default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="wrong-type"
when="url.host"
browser="chrome"`, "must return bool"},
		{"invalid regex", `default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="bad-regex"
when='url.host.matches("[")'
browser="chrome"`, "bad-regex"},
		{"duplicate rule names", `default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="same"
when="true"
browser="chrome"
[[rules]]
name="same"
when="false"
browser="chrome"`, "unique"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			_, err := Parse([]byte(tc.body))
			if err == nil || !strings.Contains(err.Error(), tc.want) {
				t.Fatalf("error=%v, want containing %q", err, tc.want)
			}
		})
	}
}

func TestRoutesParsedURLsInOrderWithoutChangingTheForwardedURL(t *testing.T) {
	cfg, err := Parse([]byte(`default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[browsers.work]
app="Google Chrome"
profile="Work"
open_in_background=false
[browsers.gov]
app="Google Chrome"
profile="Gov"
[[rules]]
name="commercial-exception"
browser="work"
when='url.host == "staging-fed.dog" || url.host.endsWith(".staging-fed.dog")'
[[rules]]
name="gov"
browser="gov"
when='url.host.endsWith(".fed.dog") || (url.host == "accounts.google.com" && "idpid" in url.query && url.query["idpid"] == "C03lf3ewa")'
[[rules]]
name="github"
browser="work"
when='url.host == "github.com" && url.path.matches("(?i)^/(datadog|ddoghq|ddoghq-sandbox)(/|$)")'
[[rules]]
name="opener"
browser="work"
when='opener.bundle_id == "com.example.work" || modifiers.shift'
`))
	if err != nil {
		t.Fatal(err)
	}
	cases := []struct {
		name, raw, profile, rule string
		opener                   Opener
		modifiers                map[string]bool
	}{
		{name: "commercial exception before government", raw: "https://vault.staging-fed.dog/", profile: "Work", rule: "commercial-exception"},
		{name: "government host", raw: "https://vault.us1.fed.dog/", profile: "Gov", rule: "gov"},
		{name: "decoded first query value", raw: "https://accounts.google.com/?idpid=C03lf3ewa&idpid=other", profile: "Gov", rule: "gov"},
		{name: "later query values do not override first", raw: "https://accounts.google.com/?idpid=other&idpid=C03lf3ewa", rule: "default"},
		{name: "semicolon in RelayState does not hide the IdP", raw: "https://accounts.google.com/?idpid=C03lf3ewa&RelayState=a;b", profile: "Gov", rule: "gov"},
		{name: "malformed percent escape in another value is preserved", raw: "https://accounts.google.com/?idpid=C03lf3ewa&RelayState=%broken", profile: "Gov", rule: "gov"},
		{name: "encoded query key is decoded", raw: "https://accounts.google.com/?%69dpid=C03lf3ewa", profile: "Gov", rule: "gov"},
		{name: "absent query is safe", raw: "https://accounts.google.com/", rule: "default"},
		{name: "normalized hostname and case insensitive org", raw: "HTTPS://GITHUB.COM/DDOGHQ/repo?token=TEST_SECRET", profile: "Work", rule: "github"},
		{name: "organization boundary", raw: "https://github.com/ddoghq-other/repo", rule: "default"},
		{name: "encoded path retains JavaScript pathname semantics", raw: "https://github.com/%64doghq/repo", rule: "default"},
		{name: "opener context", raw: "https://example.com/", opener: Opener{BundleID: "com.example.work"}, profile: "Work", rule: "opener"},
		{name: "modifier context", raw: "https://example.com/", modifiers: map[string]bool{"shift": true}, profile: "Work", rule: "opener"},
		{name: "personal fallback has no profile", raw: "https://example.com/", rule: "default"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			got, err := cfg.Route(tc.raw, tc.opener, tc.modifiers)
			if err != nil {
				t.Fatal(err)
			}
			if got.Browser.Profile != tc.profile || got.Rule != tc.rule || got.Browser.URL != tc.raw {
				t.Fatalf("decision=%+v, want profile=%q rule=%q and unchanged URL", got, tc.profile, tc.rule)
			}
		})
	}
}

func TestRuntimeErrorsIdentifyTheRuleAndRespectCostLimits(t *testing.T) {
	cases := []struct{ name, expression, raw, want string }{
		{"missing map key", `url.query["required"] == "yes"`, "https://example.com/", "no such key"},
		{"bounded nested comprehension", `url.query.all(k, url.query.all(j, size(k) + size(j) >= 0))`, "https://example.com/", "cost limit"},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			cfg, err := Parse([]byte(fmt.Sprintf(`default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[[rules]]
name="bounded-rule"
browser="chrome"
when='''%s'''
`, tc.expression)))
			if err != nil {
				t.Fatal(err)
			}
			raw := tc.raw
			if tc.name == "bounded nested comprehension" {
				var query strings.Builder
				for i := 0; i < 1000; i++ {
					fmt.Fprintf(&query, "k%d=1&", i)
				}
				raw = "https://example.com/?" + query.String()
			}
			_, err = cfg.Route(raw, Opener{}, nil)
			if err == nil || !strings.Contains(err.Error(), "bounded-rule") || (tc.want != "" && !strings.Contains(err.Error(), tc.want)) {
				t.Fatalf("error=%v", err)
			}
		})
	}
}

func TestReloadKeepsLastValidConfigAndRecoversAfterAtomicReplacement(t *testing.T) {
	home := t.TempDir()
	source := filepath.Join(home, "source.toml")
	link := filepath.Join(home, ".finicky.toml")
	valid := []byte("default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\n")
	if err := os.WriteFile(source, valid, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(source, link); err != nil {
		t.Fatal(err)
	}
	store := &Store{Home: home}
	if !store.Reload(false) || store.LastError != nil || store.Active == nil {
		t.Fatalf("initial load: %+v", store)
	}
	original := store.Active
	resolvedSource, err := filepath.EvalSymlinks(source)
	if err != nil {
		t.Fatal(err)
	}
	if store.ResolvedPath != resolvedSource {
		t.Fatalf("resolved path=%q", store.ResolvedPath)
	}
	if store.Reload(false) {
		t.Fatal("unchanged file reloaded")
	}
	replacement := filepath.Join(home, "replacement.toml")
	if err := os.WriteFile(replacement, []byte("invalid = ["), 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Rename(replacement, source); err != nil {
		t.Fatal(err)
	}
	if !store.Reload(false) || store.LastError == nil || store.Active != original {
		t.Fatal("invalid edit replaced last good config")
	}
	if store.Reload(false) {
		t.Fatal("unchanged invalid file repeated its error")
	}
	other := filepath.Join(home, "other.toml")
	if err := os.WriteFile(other, valid, 0600); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(link); err != nil {
		t.Fatal(err)
	}
	if err := os.Symlink(other, link); err != nil {
		t.Fatal(err)
	}
	resolvedOther, err := filepath.EvalSymlinks(other)
	if err != nil {
		t.Fatal(err)
	}
	if !store.Reload(false) || store.LastError != nil || store.Active == original || store.ResolvedPath != resolvedOther {
		t.Fatal("symlink target change was not loaded")
	}
	if err := os.Remove(other); err != nil {
		t.Fatal(err)
	}
	if !store.Reload(false) || store.LastError == nil || store.Active == nil {
		t.Fatal("missing file discarded the last good config")
	}
}

func TestMissingConfigExplainsHowToMigrateLegacyConfig(t *testing.T) {
	home := t.TempDir()
	if err := os.WriteFile(filepath.Join(home, ".finicky.ts"), []byte("export default {};"), 0600); err != nil {
		t.Fatal(err)
	}
	store := &Store{Home: home}
	store.Reload(false)
	if store.Active != nil || store.LastError == nil || !strings.Contains(store.LastError.Error(), "TypeScript configs are no longer loaded") {
		t.Fatalf("error=%v", store.LastError)
	}
}

func TestExternalValidationCannotReplaceLastWorkingConfiguration(t *testing.T) {
	path := filepath.Join(t.TempDir(), "config.toml")
	if err := os.WriteFile(path, []byte("default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	store := &Store{CustomPath: path, Validate: func(c *Config) error {
		if c.Browsers["chrome"].Profile == "MissingProfile" {
			return fmt.Errorf("profile MissingProfile does not exist")
		}
		return nil
	}}
	store.Reload(true)
	if store.LastError != nil {
		t.Fatal(store.LastError)
	}
	active := store.Active
	if err := os.WriteFile(path, []byte("default_browser=\"chrome\"\n[browsers.chrome]\napp=\"Google Chrome\"\nprofile=\"MissingProfile\"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	store.Reload(true)
	if store.Active != active || store.LastError == nil || !strings.Contains(store.LastError.Error(), "MissingProfile") {
		t.Fatal("profile validation replaced the working configuration")
	}
}
