// Records what the Go Sentry SDK makes of a list of DSNs. Run it in the Go
// repository:
//
//	go run -mod=readonly <this file> <testdata>/dsn.json
package main

import (
	"encoding/json"
	"os"

	"github.com/getsentry/sentry-go"
)

type result struct {
	DSN       string `json:"dsn"`
	Error     string `json:"error"`
	URL       string `json:"url"`
	PublicKey string `json:"public_key"`
	SecretKey string `json:"secret_key"`
}

func main() {
	var results []result
	for _, raw := range []string{
		"https://key@example.com/7", "https://key@example.com/7/", "nonsense", "https://key@example.com",
		"https://key@example.com/", "https://key@example.com//", "https://key@example.com//7",
		"https://key:secret@example.com/a/b/7", "http://key@example.com:80/7", "https://key@example.com:80/7",
		"HTTPS://key@Example.com/7", "https://key@example.com:/7", "https://key@example.com:99999/7",
		"https://key@example.com:99999999999999999999/7", "https://key@example.com:a/7",
		"https://key@example.com:1:2/7", "ftp://key@a:1:2/7", "ftp://key@example.com/7", "https://example.com/7",
		"https://@example.com/7", "https://:secret@example.com/7", "https://key@/7", "https://key@:80/7",
		"https:key@example.com/7", "https:/key@example.com/7", "https:///7", "//key@example.com/7", "///7", "/7",
		":foo", "1a:b", "a b:c", "a/b:c", "https://key@example.com/7?a=b#c", "https://key@example.com/7#%zz",
		"https://key@example.com/%zz", "https://key@example.com/a%20b/7%2F8", "https://key@example.com/é",
		"https://k%41@example.com/7", "https://k%4@example.com/7", "https://k y@example.com/7",
		"https://a@b@example.com/7", "https://key@exa mple.com/7", "https://key@exam%41ple.com/7",
		"https://key@[::1]/7", "https://key@[::1]:8080/7", "https://key@[::1/7", "https://key@a[::1]/7",
		"https://key@[::1]x/7", "https://key@[1.2.3.4]/7", "https://key@example.com/7\n", " https://key@example.com/7",
		"https://key@example.com/7 ", "https://key@o1.ingest.sentry.io/7", "%zz", "https%3A//key@a/7",
	} {
		r := result{DSN: raw}
		if dsn, err := sentry.NewDsn(raw); err != nil {
			r.Error = err.Error()
		} else {
			r.URL = dsn.GetAPIURL().String()
			r.PublicKey = dsn.GetPublicKey()
			r.SecretKey = dsn.GetSecretKey()
		}
		results = append(results, r)
	}
	out, err := json.MarshalIndent(results, "", "  ")
	if err != nil {
		panic(err)
	}
	if err := os.WriteFile(os.Args[1], append(out, '\n'), 0o644); err != nil {
		panic(err)
	}
}
