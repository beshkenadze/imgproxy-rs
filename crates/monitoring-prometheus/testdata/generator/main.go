// Records what the Go Prometheus backend serves. Run it from the imgproxy Go repository:
//
//	source /Volumes/DATA/imgproxy-rs/env.sh && cd /Volumes/DATA/imgproxy &&
//	go run /Volumes/DATA/imgproxy-rs/crates/monitoring-prometheus/testdata/generator/main.go \
//	  /Volumes/DATA/imgproxy-rs/crates/monitoring-prometheus/testdata
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/imgproxy/imgproxy/v4/errctx"
	"github.com/imgproxy/imgproxy/v4/monitoring/prometheus"
	"github.com/imgproxy/imgproxy/v4/monitoring/stats"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

type response struct {
	Accept          string `json:"accept"`
	AcceptEncoding  string `json:"accept_encoding"`
	ContentType     string `json:"content_type"`
	ContentEncoding string `json:"content_encoding"`
	Vary            []string `json:"vary"`
}

func get(addr, query, accept, encoding string) (response, string) {
	req, err := http.NewRequest(http.MethodGet, "http://"+addr+"/metrics"+query, nil)
	check(err)
	if accept != "" {
		req.Header.Set("Accept", accept)
	}
	// Setting it turns off the transparent decompression.
	req.Header.Set("Accept-Encoding", encoding)
	res, err := http.DefaultClient.Do(req)
	check(err)
	defer res.Body.Close()
	body, err := io.ReadAll(res.Body)
	check(err)
	return response{
		accept, encoding,
		res.Header.Get("Content-Type"), res.Header.Get("Content-Encoding"), res.Header.Values("Vary"),
	}, string(body)
}

var (
	sums   = regexp.MustCompile(`(?m)^(.*_seconds_sum\S*) \S+$`)
	memory = regexp.MustCompile(`(?m)^(\S*vips_\S+) \S+$`)
)

// normalize drops the runtime metrics and replaces the values that change.
func normalize(body string) string {
	var out strings.Builder
	for _, line := range strings.SplitAfter(body, "\n") {
		name := strings.TrimPrefix(strings.TrimPrefix(line, "# HELP "), "# TYPE ")
		if !strings.HasPrefix(name, "go_") && !strings.HasPrefix(name, "process_") {
			out.WriteString(line)
		}
	}
	return memory.ReplaceAllString(sums.ReplaceAllString(out.String(), "$1 X"), "$1 X")
}

func main() {
	dir := os.Args[1]

	l, err := net.Listen("tcp", "127.0.0.1:0")
	check(err)
	addr := l.Addr().String()
	l.Close()

	st := stats.New(4)
	p, err := prometheus.New(&prometheus.Config{Bind: addr, Namespace: "img-proxy"}, st)
	check(err)

	for _, status := range []int{200, 200, 404, 304} {
		_, cancel, rw := p.StartRequest(context.Background(), httptest.NewRecorder(), httptest.NewRequest("GET", "/x", nil))
		rw.WriteHeader(status)
		cancel()
	}
	// A body without WriteHeader is not counted.
	_, cancel, rw := p.StartRequest(context.Background(), httptest.NewRecorder(), httptest.NewRequest("GET", "/x", nil))
	rw.Write([]byte("body"))
	cancel()

	for _, name := range []string{"Queue", "Downloading image", "Queue"} {
		_, cancel := p.StartSpan(context.Background(), name, nil)
		cancel()
	}
	p.SendError(context.Background(), "timeout", errctx.Wrap(errors.New("x")))
	p.SendError(context.Background(), "a \"b\"\\\n", errctx.Wrap(errors.New("x")))
	st.IncRequestsInProgress()
	st.IncImagesInProgress()

	check(p.StartServer(func() {}))
	time.Sleep(100 * time.Millisecond)

	var responses []response
	for _, scheme := range []string{"underscores", "allow-utf-8", "dots", "values"} {
		accept := "text/plain;version=0.0.4;escaping=" + scheme
		if scheme == "underscores" {
			accept = ""
		}
		r, body := get(addr, "", accept, "identity")
		check(os.WriteFile(filepath.Join(dir, "metrics-"+scheme+".txt"), []byte(normalize(body)), 0o644))
		responses = append(responses, r)
	}
	_, body := get(addr, "?name[]=img-proxy_workers&name[]=img-proxy_errors_total", "", "identity")
	check(os.WriteFile(filepath.Join(dir, "metrics-filtered.txt"), []byte(body), 0o644))

	for _, c := range [][2]string{
		{"", "gzip"},
		{"", "gzip, deflate"},
		{"", "gzip;q=0"},
		{"", "*"},
		{"", "identity;q=0.5, gzip;q=0.8"},
		{"", "zstd"},
		{"*/*", "identity"},
		{"text/plain;version=1.0.0;escaping=dots", "identity"},
		{"application/openmetrics-text;version=1.0.0;escaping=allow-utf-8;q=0.6,text/plain;version=0.0.4;q=0.5,*/*;q=0.1", "gzip"},
		{"text/plain;q=0.5;escaping=values,text/html;escaping=dots;q=0.9", "identity"},
		{"text/plain;escaping=unknown", "identity"},
		{"text/*;version=0.0.4;escaping=dots, text/plain;escaping=values", "identity"},
		{"text/*;version=0.0.4;escaping=dots, text/plain;escaping=values;q=0.5", "identity"},
	} {
		r, _ := get(addr, "", c[0], c[1])
		responses = append(responses, r)
	}

	floats := map[string]string{}
	for _, f := range []float64{
		2, 0.1, 0.005, 123456, 999999, 1000000, 1234567, 2097152, 1e20, 1e21, 1.5e22, 0.0001, 0.00001, 0.000012345,
		1.0 / 3.0, 18446744073709551615, 1735115234.56, -2.5, 25, math.MaxFloat64, math.SmallestNonzeroFloat64,
	} {
		floats[strconv.FormatUint(math.Float64bits(f), 10)] = strconv.FormatFloat(f, 'g', -1, 64)
	}

	data, err := json.MarshalIndent(map[string]any{"responses": responses, "floats": floats}, "", "  ")
	check(err)
	check(os.WriteFile(filepath.Join(dir, "http.json"), append(data, '\n'), 0o644))
	fmt.Println("done")
}
