package version

var commitHash = "dev"
var buildDate = "unknown"

func GetBuildInfo() (string, string) { return commitHash, buildDate }
