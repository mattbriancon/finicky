package menu

import "sync"

var (
	statusMu      sync.RWMutex
	statusHandler = func(path, message, logPath string, failed bool) {}
)

func SetStatusHandler(handler func(path, message, logPath string, failed bool)) {
	statusMu.Lock()
	defer statusMu.Unlock()
	if handler == nil {
		statusHandler = func(string, string, string, bool) {}
		return
	}
	statusHandler = handler
}

func SetStatus(path, message, logPath string, failed bool) {
	statusMu.RLock()
	handler := statusHandler
	statusMu.RUnlock()
	handler(path, message, logPath, failed)
}
