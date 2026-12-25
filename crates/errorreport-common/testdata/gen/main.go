// Records what the Go error reporters send, for the tests of the Rust port.
// Offline: every report goes to a server inside this process. gobrake also asks
// for its remote config; that fails without a network and changes nothing.
//
//	source /Volumes/DATA/imgproxy-rs/env.sh && cd /Volumes/DATA/imgproxy &&
//	go run /Volumes/DATA/imgproxy-rs/crates/errorreport-common/testdata/gen/main.go \
//	  /Volumes/DATA/imgproxy-rs/crates/errorreport-common/testdata
package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/airbrake/gobrake/v5"
	bugsnaggo "github.com/bugsnag/bugsnag-go/v2"
	"github.com/imgproxy/imgproxy/v4/errctx"
	"github.com/imgproxy/imgproxy/v4/errorreport/airbrake"
	"github.com/imgproxy/imgproxy/v4/errorreport/bugsnag"
	"github.com/imgproxy/imgproxy/v4/errorreport/honeybadger"
	"github.com/imgproxy/imgproxy/v4/errorreport/sentry"
)

type captured struct {
	Method  string            `json:"method"`
	URI     string            `json:"uri"`
	Headers map[string]string `json:"headers"`
	Body    []json.RawMessage `json:"body"`
}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

// clean removes what depends on the machine or names its user.
func clean(v any) any {
	switch v := v.(type) {
	case map[string]any:
		for _, key := range []string{"modules", "lastCheckout", "gopath", "repository", "code"} {
			delete(v, key)
		}
		for key, value := range v {
			switch key {
			case "hostname", "server_name":
				v[key] = "host"
			case "rootDirectory", "project_root":
				v[key] = "/root"
			default:
				v[key] = clean(value)
			}
		}
	case []any:
		for i := range v {
			v[i] = clean(v[i])
		}
	}
	return v
}

func write(dir, name string, value any) {
	data, err := json.Marshal(value)
	check(err)
	var generic any
	check(json.Unmarshal(data, &generic))
	data, err = json.MarshalIndent(clean(generic), "", "  ")
	check(err)
	check(os.WriteFile(filepath.Join(dir, name+".json"), append(data, '\n'), 0o644))
}

const rawRequest = "GET /unsafe/rs:fit/plain/a%20b.jpg?token=secret&b=2&a=1 HTTP/1.1\r\n" +
	"Host: img.example.com\r\n" +
	"User-Agent: test-agent\r\n" +
	"Accept: image/webp\r\n" +
	"Accept: image/avif\r\n" +
	"Authorization: Bearer abc\r\n" +
	"Cookie: a=b\r\n" +
	"Referer: https://example.com/page\r\n" +
	"X-Forwarded-For: 10.0.0.1, 10.0.0.2\r\n" +
	"X-Request-Id: req-1\r\n\r\n"

func request() *http.Request {
	req, err := http.ReadRequest(bufio.NewReader(strings.NewReader(rawRequest)))
	check(err)
	req.RemoteAddr = "192.0.2.1:1234"
	return req
}

func main() {
	dir := os.Args[1]
	requests := make(chan captured, 10)

	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		data, _ := io.ReadAll(r.Body)
		c := captured{Method: r.Method, URI: r.RequestURI, Headers: map[string]string{}}
		for k, v := range r.Header {
			c.Headers[k] = strings.Join(v, ", ")
		}
		dec := json.NewDecoder(strings.NewReader(string(data)))
		for {
			var v json.RawMessage
			if dec.Decode(&v) != nil {
				break
			}
			c.Body = append(c.Body, v)
		}
		requests <- c
		fmt.Fprint(w, "{}")
	}))
	defer srv.Close()

	os.Setenv("HONEYBADGER_ENDPOINT", srv.URL)

	save := func(name string) {
		select {
		case c := <-requests:
			write(dir, name, c)
		case <-time.After(10 * time.Second):
			panic("no request: " + name)
		}
	}

	meta := map[string]any{
		"Request ID": "req-1",
		"Options":    map[string]any{"width": 10, "crop": map[string]any{"gravity": "ce"}, "password": "x"},
	}
	wrapped := errctx.Wrap(fmt.Errorf("outer: %w", errors.New("inner")), errctx.WithPrefix("prefix"))

	s, err := sentry.New(&sentry.Config{
		DSN:         strings.Replace(srv.URL, "http://", "http://public@", 1) + "/7",
		Release:     "imgproxy@4.0.28",
		Environment: "production",
	})
	check(err)
	s.Report(wrapped, request(), meta)
	s.Close()
	save("sentry")
	s.Report(errctx.NewTextError("boom", 0), nil, nil)
	s.Close()
	save("sentry_text")

	b, err := bugsnag.New(&bugsnag.Config{
		Key:       "166f5ad3590596f9aa8d601ea89af845",
		Stage:     "production",
		Endpoints: bugsnaggo.Endpoints{Notify: srv.URL + "/notify"},
	})
	check(err)
	b.Report(wrapped, request(), meta)
	save("bugsnag")
	b.Report(errctx.NewTextError("boom", 0), nil, nil)
	save("bugsnag_text")

	h, err := honeybadger.New(&honeybadger.Config{Key: "hb-key", Env: "production"})
	check(err)
	h.Report(wrapped, request(), meta)
	h.Close()
	save("honeybadger")
	h.Report(errctx.NewTextError("boom", 0), nil, nil)
	h.Close()
	save("honeybadger_text")

	notices := make(chan json.RawMessage, 1)
	a, err := airbrake.New(&airbrake.Config{
		ProjectID: 42, ProjectKey: "ab-key", Env: "production",
		Filter: func(n *gobrake.Notice) *gobrake.Notice {
			data, err := json.Marshal(n)
			check(err)
			notices <- data
			return nil
		},
	})
	check(err)
	a.Report(wrapped, request(), meta)
	write(dir, "airbrake", <-notices)
	a.Report(errctx.NewTextError("boom", 0), nil, nil)
	write(dir, "airbrake_text", <-notices)
}
