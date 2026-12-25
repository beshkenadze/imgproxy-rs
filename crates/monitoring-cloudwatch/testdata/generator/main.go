// Records what the Go CloudWatch backend sends. Run it from the imgproxy Go repository:
//
//	source /Volumes/DATA/imgproxy-rs/env.sh && cd /Volumes/DATA/imgproxy &&
//	go run /Volumes/DATA/imgproxy-rs/crates/monitoring-cloudwatch/testdata/generator/main.go \
//	  /Volumes/DATA/imgproxy-rs/crates/monitoring-cloudwatch/testdata
package main

import (
	"bytes"
	"compress/gzip"
	"context"
	"encoding/json"
	"io"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	"github.com/aws/smithy-go/encoding/cbor"

	"github.com/imgproxy/imgproxy/v4/monitoring/cloudwatch"
	"github.com/imgproxy/imgproxy/v4/monitoring/stats"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

type recording struct {
	Name     string            `json:"name"`
	Env      map[string]string `json:"env"`
	Path     string            `json:"path"`
	Headers  map[string]string `json:"headers"`
	Scope    string            `json:"scope"`
	Body     any               `json:"body"`
	Status   int               `json:"status"`
	Response string            `json:"response"`
	Warnings []string          `json:"warnings"`
}

func plain(v cbor.Value) any {
	switch v := v.(type) {
	case cbor.Map:
		m := map[string]any{}
		for k, v := range v {
			m[k] = plain(v)
		}
		return m
	case cbor.List:
		l := []any{}
		for _, v := range v {
			l = append(l, plain(v))
		}
		return l
	case cbor.String:
		return string(v)
	case cbor.Float64:
		return float64(v)
	case cbor.Float32:
		return float64(v)
	case cbor.Uint:
		return uint64(v)
	}
	panic("unexpected CBOR value")
}

func record(name string, env map[string]string, status int, response string) recording {
	os.Clearenv()
	check(os.Setenv("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE"))
	check(os.Setenv("AWS_SECRET_ACCESS_KEY", "fake"))
	check(os.Setenv("AWS_EC2_METADATA_DISABLED", "true"))
	check(os.Setenv("AWS_MAX_ATTEMPTS", "1"))

	r := recording{Name: name, Env: env, Status: status, Response: response, Warnings: []string{}}

	done := make(chan struct{}, 100)
	server := httptest.NewServer(http.HandlerFunc(func(rw http.ResponseWriter, req *http.Request) {
		raw, err := io.ReadAll(req.Body)
		check(err)
		if req.Header.Get("Content-Encoding") == "gzip" {
			zr, err := gzip.NewReader(bytes.NewReader(raw))
			check(err)
			raw, err = io.ReadAll(zr)
			check(err)
		}
		body, err := cbor.Decode(raw)
		check(err)
		r.Body = plain(body)
		r.Path = req.Method + " " + req.URL.Path
		r.Headers = map[string]string{}
		for _, name := range []string{"Content-Type", "Content-Encoding", "Accept", "Smithy-Protocol"} {
			if v := req.Header.Get(name); v != "" {
				r.Headers[strings.ToLower(name)] = v
			}
		}
		// Credential=AKID/<date>/<region>/<service>/aws4_request
		r.Scope = regexp.MustCompile(`Credential=[^/]+/\d+/([^,]+),`).
			FindStringSubmatch(req.Header.Get("Authorization"))[1]

		rw.Header().Set("Smithy-Protocol", "rpc-v2-cbor")
		rw.Header().Set("Content-Type", "application/cbor")
		rw.Header().Set("X-Amzn-Requestid", "id-1")
		rw.WriteHeader(status)
		if response != "" {
			_, _ = rw.Write(cbor.Encode(cbor.Map{
				"__type":  cbor.String("com.amazonaws.cloudwatch#" + response),
				"message": cbor.String("no luck"),
			}))
		} else {
			_, _ = rw.Write(cbor.Encode(cbor.Map{}))
		}
		done <- struct{}{}
	}))
	defer server.Close()

	check(os.Setenv("AWS_ENDPOINT_URL_CLOUDWATCH", server.URL))
	for k, v := range env {
		check(os.Setenv(k, v))
	}

	var logs bytes.Buffer
	slog.SetDefault(slog.New(slog.NewJSONHandler(&logs, nil)))

	config, err := cloudwatch.LoadConfigFromEnv(nil)
	check(err)
	config.MetricsInterval = 300 * time.Millisecond

	s := stats.New(4)
	s.IncRequestsInProgress()
	s.IncRequestsInProgress()
	s.IncImagesInProgress()

	cw, err := cloudwatch.New(context.Background(), config, s)
	check(err)
	<-done
	time.Sleep(100 * time.Millisecond)
	cw.Stop(context.Background())
	time.Sleep(50 * time.Millisecond)

	for line := range strings.Lines(logs.String()) {
		var l struct{ Level, Msg string }
		check(json.Unmarshal([]byte(line), &l))
		r.Warnings = append(r.Warnings, l.Level+" "+l.Msg)
	}
	return r
}

func main() {
	service := map[string]string{"IMGPROXY_CLOUD_WATCH_SERVICE_NAME": "svc"}
	with := func(env map[string]string) map[string]string {
		for k, v := range service {
			env[k] = v
		}
		return env
	}

	recordings := []recording{
		record("defaults", service, 200, ""),
		record("aws region", with(map[string]string{"AWS_REGION": "eu-west-1"}), 200, ""),
		record("all settings", with(map[string]string{
			"AWS_REGION":                     "eu-west-1",
			"IMGPROXY_CLOUD_WATCH_REGION":    "eu-central-1",
			"IMGPROXY_CLOUD_WATCH_NAMESPACE": "ns",
		}), 200, ""),
		record("compressed", with(map[string]string{
			"AWS_REQUEST_MIN_COMPRESSION_SIZE_BYTES": "1",
		}), 200, ""),
		record("denied", service, 403, "AccessDenied"),
		record("throttled", service, 400, "Throttling"),
	}

	b, err := json.MarshalIndent(recordings, "", "  ")
	check(err)
	check(os.WriteFile(filepath.Join(os.Args[1], "requests.json"), append(b, '\n'), 0o644))
}
