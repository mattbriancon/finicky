package main

import (
	"errors"
	"finicky/config"
	"finicky/timing"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestOfflineEvaluationSkipsShortLinkNetworkRequestsAndRedactsTiming(t *testing.T) {
	cfg, err := config.Parse([]byte(`default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
[browsers.work]
app="Google Chrome"
profile="Work"
[[rules]]
name="short-link"
when='url.host == "bit.ly"'
browser="work"
`))
	if err != nil {
		t.Fatal(err)
	}
	previous := http.DefaultTransport
	http.DefaultTransport = &http.Transport{Proxy: func(*http.Request) (*url.URL, error) {
		t.Error("offline evaluation attempted a network request")
		return nil, errors.New("network disabled in test")
	}}
	defer func() { http.DefaultTransport = previous }()
	dir := t.TempDir()
	recorder := timing.New(dir)
	raw := "https://bit.ly/private?token=TEST_SECRET"
	trace := recorder.Begin(raw, time.Now(), "com.example.opener")
	got, err := evaluateURL(cfg, raw, config.Opener{}, trace, true)
	recorder.Close()
	if err != nil {
		t.Fatal(err)
	}
	if got.Rule != "short-link" || got.Browser.Profile != "Work" || got.Browser.URL != raw {
		t.Fatalf("decision=%+v", got)
	}
	data, err := os.ReadFile(filepath.Join(dir, "events.jsonl"))
	if err != nil {
		t.Fatal(err)
	}
	if strings.Contains(string(data), "TEST_SECRET") || strings.Contains(string(data), "/private") {
		t.Fatal("timing leaked URL path or token")
	}
	if !strings.Contains(string(data), "routing") {
		t.Fatal("routing timing was not recorded")
	}
}

func TestOpenResultClearsOnlyRecoveredErrors(t *testing.T) {
	for _, tc := range []struct {
		name          string
		attention     bool
		noConfig      bool
		configErr     error
		routeErr      error
		launchErr     error
		opened        bool
		wantAttention bool
	}{
		{name: "successful open clears previous launch error", attention: true, opened: true},
		{name: "successful open without previous error stays healthy", opened: true},
		{name: "successful open preserves rejected configuration warning", attention: true, opened: true, configErr: errors.New("invalid configuration"), wantAttention: true},
		{name: "successful Safari fallback preserves missing configuration warning", attention: true, noConfig: true, opened: true, configErr: errors.New("configuration missing"), wantAttention: true},
		{name: "successful default browser fallback preserves routing error", opened: true, routeErr: errors.New("routing failed"), wantAttention: true},
		{name: "failed open raises warning", opened: true, launchErr: errors.New("Chrome handoff outcome unknown"), wantAttention: true},
		{name: "another failed open preserves warning", attention: true, opened: true, launchErr: errors.New("Chrome handoff outcome unknown"), wantAttention: true},
		{name: "dry run or ignored link preserves previous error", attention: true, wantAttention: true},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cfg, err := config.Parse([]byte(`default_browser="chrome"
[browsers.chrome]
app="Google Chrome"
`))
			if err != nil {
				t.Fatal(err)
			}
			if tc.noConfig {
				cfg = nil
			}
			store := &config.Store{Active: cfg, LastError: tc.configErr}
			previous := attentionRequired
			t.Cleanup(func() { attentionRequired = previous })
			attentionRequired = tc.attention

			publishOpenResult(store, t.TempDir(), tc.routeErr, tc.launchErr, tc.opened)

			if attentionRequired != tc.wantAttention {
				t.Fatalf("attentionRequired = %v, want %v", attentionRequired, tc.wantAttention)
			}
			if store.LastError != tc.configErr {
				t.Fatalf("configuration error changed: %v", store.LastError)
			}
		})
	}
}
