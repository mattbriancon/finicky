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
