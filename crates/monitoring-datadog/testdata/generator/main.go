// Records what the Go Datadog backend sends. Run it from the imgproxy Go repository:
//
//	source /Volumes/DATA/imgproxy-rs/env.sh && cd /Volumes/DATA/imgproxy &&
//	go run /Volumes/DATA/imgproxy-rs/crates/monitoring-datadog/testdata/generator/main.go \
//	  /Volumes/DATA/imgproxy-rs/crates/monitoring-datadog/testdata
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"time"

	"github.com/DataDog/dd-trace-go/v2/ddtrace/tracer"
	"github.com/tinylib/msgp/msgp"

	"github.com/imgproxy/imgproxy/v4/errctx"
	"github.com/imgproxy/imgproxy/v4/monitoring/datadog"
	"github.com/imgproxy/imgproxy/v4/monitoring/stats"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

type object = map[string]any

type recording struct {
	Name string            `json:"name"`
	Env  map[string]string `json:"env"`
	// The headers of the incoming request.
	In map[string]string `json:"in,omitempty"`
	// The headers of the external request.
	Out     map[string]string `json:"out,omitempty"`
	Headers map[string]string `json:"headers,omitempty"`
	Traces  []any             `json:"traces"`
}

// agent records the traces and answers with sampling rates.
type agent struct {
	server  *httptest.Server
	answer  string
	raw     []byte
	headers map[string]string
	traces  []any
}

func newAgent(answer string) *agent {
	a := &agent{answer: answer, traces: []any{}}
	a.server = httptest.NewServer(http.HandlerFunc(func(rw http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/v0.4/traces" {
			http.NotFound(rw, r)
			return
		}
		body, err := io.ReadAll(r.Body)
		check(err)
		a.raw = body
		a.headers = object2headers(r.Header)
		v, _, err := msgp.ReadIntfBytes(body)
		check(err)
		for _, trace := range v.([]any) {
			for _, span := range trace.([]any) {
				if meta := span.(object)["meta"].(object); meta["error.stack"] != nil {
					meta["error.stack"], meta["error.handling_stack"] = "<>", "<>"
				}
			}
		}
		a.traces = append(a.traces, v.([]any)...)
		io.WriteString(rw, a.answer)
	}))
	return a
}

func object2headers(h http.Header) map[string]string {
	res := make(map[string]string)
	for k := range h {
		res[strings.ToLower(k)] = h.Get(k)
	}
	return res
}

func start(a *agent, env map[string]string) *datadog.DataDog {
	os.Clearenv()
	host, port, err := net.SplitHostPort(a.server.Listener.Addr().String())
	check(err)
	os.Setenv("IMGPROXY_DATADOG_ENABLE", "true")
	os.Setenv("IMGPROXY_DATADOG_PROPAGATE_EXTERNAL", "true")
	os.Setenv("DD_AGENT_HOST", host)
	os.Setenv("DD_TRACE_AGENT_PORT", port)
	os.Setenv("DD_INSTRUMENTATION_TELEMETRY_ENABLED", "false")
	os.Setenv("DD_REMOTE_CONFIGURATION_ENABLED", "false")
	for k, v := range env {
		os.Setenv(k, v)
	}
	config, err := datadog.LoadConfigFromEnv(nil)
	check(err)
	config.MetricsInterval = 200 * time.Millisecond
	check(config.Validate())
	st := stats.New(4)
	st.IncRequestsInProgress()
	st.IncImagesInProgress()
	dd, err := datadog.New(config, st)
	check(err)
	return dd
}

func newRequest(headers map[string]string) *http.Request {
	r := httptest.NewRequest(http.MethodGet, "/insecure/plain/a.jpg?q=1", nil)
	for k, v := range headers {
		r.Header.Set(k, v)
	}
	return r
}

type stringer struct{}

func (stringer) String() string { return "stringer" }

func scenario(dd *datadog.DataDog, in map[string]string) http.Header {
	ctx, cancel, rw := dd.StartRequest(context.Background(), httptest.NewRecorder(), newRequest(in))

	spanCtx, spanCancel := dd.StartSpan(ctx, "Downloading image", map[string]any{
		"imgproxy.source_image_url": "http://example.com/a.jpg",
	})
	out := make(http.Header)
	dd.InjectHeaders(spanCtx, out)
	dd.SendError(spanCtx, "download", errctx.NewTextError("not found", 0))
	spanCancel()

	rw.WriteHeader(404)
	dd.SetMetadata(ctx, "imgproxy.request_id", "first")
	dd.SetMetadata(ctx, "imgproxy.request_id", "id")
	dd.SetMetadata(ctx, "", "no key")
	dd.SetMetadata(ctx, "imgproxy.options", map[string]any{
		"width": 10, "dpr": 1.5, "enlarge": true, "strip": false, "format": stringer{},
		"formats": []stringer{{}, {}}, "sigmas": []float64{1, 2.5}, "names": []string{"a b", "c"},
	})
	cancel()
	// Ignored: the span has ended.
	dd.SetMetadata(ctx, "imgproxy.late", "x")
	return out
}

var (
	ids     = regexp.MustCompile(`[0-9a-f]{16,32}|[0-9]{12,20}`)
	randoms = regexp.MustCompile(`rv:[0-9a-f]{14}`)
)

// hideIDs replaces the ids that are not in the incoming headers.
func hideIDs(in map[string]string, out http.Header) map[string]string {
	var known []string
	for _, v := range in {
		known = append(known, ids.FindAllString(v, -1)...)
	}
	res := make(map[string]string)
	for k, v := range object2headers(out) {
		if _, ok := in["traceparent"]; !ok && len(in) == 0 {
			v = randoms.ReplaceAllString(v, "rv:<>")
		}
		res[k] = ids.ReplaceAllStringFunc(v, func(id string) string {
			for _, k := range known {
				if strings.HasSuffix(k, id) || strings.HasSuffix(id, k) {
					return id
				}
			}
			return "<>"
		})
	}
	return res
}

func writeJSON(name string, v any) {
	f, err := os.Create(name)
	check(err)
	defer f.Close()
	enc := json.NewEncoder(f)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", " ")
	check(enc.Encode(v))
}

func main() {
	dir := os.Args[1]

	const (
		trace128 = "0af7651916cd43dd8448eb211c80319c"
		span     = "b7ad6b7169203331"
		// The lower half of trace128 and span as decimal numbers.
		trace10 = "9532127138774266268"
		span10  = "13235353014750950193"
	)
	datadogIn := map[string]string{
		"x-datadog-trace-id": trace10, "x-datadog-parent-id": span10,
		"x-datadog-sampling-priority": "2", "x-datadog-origin": "synthetics",
		"x-datadog-tags": "_dd.p.dm=-4,_dd.p.tid=0af7651916cd43dd,_dd.p.usr.id=a=b",
	}
	w3c := "00-" + trace128 + "-" + span + "-"
	with := func(in map[string]string, more ...string) map[string]string {
		res := make(map[string]string)
		for k, v := range in {
			res[k] = v
		}
		for i := 0; i < len(more); i += 2 {
			res[more[i]] = more[i+1]
		}
		return res
	}
	style := func(name string) map[string]string {
		return map[string]string{"DD_TRACE_PROPAGATION_STYLE": name}
	}

	var recordings []recording
	for _, r := range []recording{
		{Name: "default"},
		{Name: "settings", Env: map[string]string{
			"DD_ENV": "prod", "DD_VERSION": "ignored", "DD_SERVICE": "my-service",
			"DD_TAGS":                  "team:img,git.commit.sha:abc,http.method:over, empty",
			"DD_GIT_REPOSITORY_URL":    "https://user:pass@example.com/repo.git",
			"DD_TRACE_SOURCE_HOSTNAME": "host1", "DD_TRACE_SPAN_ATTRIBUTE_SCHEMA": "v1", "DD_EXTERNAL_ENV": "it-false",
		}},
		{Name: "service from tags", Env: map[string]string{"DD_TAGS": "service:other env:dev version:3"}},
		{Name: "service mapping", Env: map[string]string{"DD_SERVICE_MAPPING": "imgproxy:mapped,a:b"}},
		{Name: "opentelemetry names", Env: map[string]string{
			"OTEL_RESOURCE_ATTRIBUTES": "deployment.environment.name=stage,service.version=2,k=v",
			"OTEL_TRACES_SAMPLER":      "traceidratio", "OTEL_TRACES_SAMPLER_ARG": "0",
			"OTEL_PROPAGATORS": "b3multi,datadog", "OTEL_SERVICE_NAME": "ignored",
		}},
		{Name: "no process tags", Env: map[string]string{
			"DD_EXPERIMENTAL_PROPAGATE_PROCESS_TAGS_ENABLED": "false",
			"DD_TRACE_128_BIT_TRACEID_GENERATION_ENABLED":    "false",
			"DD_TRACE_GIT_METADATA_ENABLED":                  "false", "DD_GIT_COMMIT_SHA": "abc",
		}},
		{Name: "peer service", Env: map[string]string{
			"DD_TAGS": "peer.service:db", "DD_TRACE_PEER_SERVICE_MAPPING": "db:database,x:y",
		}},
		{Name: "peer service not mapped", Env: map[string]string{
			"DD_TAGS": "peer.service:db", "DD_TRACE_PEER_SERVICE_MAPPING": "x:y",
		}},
		{Name: "git", Env: map[string]string{
			"DD_GIT_COMMIT_SHA": "abc", "DD_TAGS": "git.commit.sha:over,git.repository_url:git@example.com:a/b.git,go_path:x",
		}},
		{Name: "sample rate 1", Env: map[string]string{"DD_TRACE_SAMPLE_RATE": "1"}},
		{Name: "sample rate 0", Env: map[string]string{"DD_TRACE_SAMPLE_RATE": "0"}},
		{Name: "bad sample rate", Env: map[string]string{"DD_TRACE_SAMPLE_RATE": "2"}},
		{Name: "rate limit", Env: map[string]string{"DD_TRACE_SAMPLE_RATE": "1", "DD_TRACE_RATE_LIMIT": "0"}},
		{Name: "disabled", Env: map[string]string{"DD_TRACE_ENABLED": "false"}},
		{Name: "tags length", Env: map[string]string{"DD_TRACE_X_DATADOG_TAGS_MAX_LENGTH": "20"}},

		{Name: "datadog", In: datadogIn},
		{Name: "datadog 64 bit", In: map[string]string{
			"x-datadog-trace-id": trace10, "x-datadog-parent-id": span10, "x-datadog-sampling-priority": "-1",
		}},
		{Name: "datadog no priority", In: map[string]string{
			"x-datadog-trace-id": "-1", "x-datadog-parent-id": span10, "x-datadog-tags": "bad",
		}},
		{Name: "datadog bad id", In: map[string]string{
			"x-datadog-trace-id": "x", "x-datadog-parent-id": span10, "traceparent": w3c + "01",
		}},
		{Name: "datadog bad tid", In: with(datadogIn, "x-datadog-tags", "_dd.p.tid=0AF,_dd.p.x=é")},
		{Name: "datadog long tags", In: with(datadogIn, "x-datadog-tags", "_dd.p.x="+strings.Repeat("x", 600))},
		{Name: "datadog header names in tags", In: with(datadogIn,
			"x-datadog-tags", "traceparent=abc,tracestate=a=b,_dd.p.x=y")},
		{Name: "ot baggage", In: with(datadogIn, "ot-baggage-Key", "a%20b", "baggage", "k1=v%2C1, k2 = v2;p=1")},
		{Name: "tracecontext", In: map[string]string{
			"traceparent": w3c + "01",
			"tracestate":  "a=b, dd=s:2;o:rum~x;p:00f067aa0ba902b7;t.dm:-4;t.usr.id:x~y,c=d",
		}},
		{Name: "tracecontext dropped", In: map[string]string{"traceparent": w3c + "00", "tracestate": "dd=s:2;t.dm:-4"}},
		{Name: "tracecontext kept", In: map[string]string{"traceparent": w3c + "01", "tracestate": "dd=s:-1;t.dm:-4"}},
		{Name: "tracecontext otel", In: map[string]string{
			"traceparent": w3c + "01", "tracestate": "ot=rv:0123456789abcd;th:8;x:y,foo=bar",
		}},
		{Name: "tracecontext otel unknown", In: map[string]string{
			"traceparent": w3c + "01", "tracestate": "ot=th:XY;x:y;bad",
		}},
		{Name: "tracecontext long", In: map[string]string{
			"traceparent": w3c + "01",
			"tracestate":  "a=" + strings.Repeat("x", 600) + ",b=1,dd=" + strings.Repeat("y", 300) + ",c=2",
		}},
		{Name: "tracecontext many", In: map[string]string{
			"traceparent": w3c + "01", "tracestate": strings.Repeat("a=b,", 40) + "z=z",
		}},
		{Name: "tracecontext version", In: map[string]string{"traceparent": "01-" + strings.ToUpper(trace128) + "-" + span + "-01-more"}},
		{Name: "tracecontext bad", In: map[string]string{"traceparent": "ff-" + trace128 + "-" + span + "-01"}},
		{Name: "tracecontext zero", In: map[string]string{"traceparent": "00-" + trace128 + "-0000000000000000-01"}},
		{Name: "both same", In: with(datadogIn,
			"traceparent", "00-"+trace128+"-00f067aa0ba902b7-01", "tracestate", "dd=s:2;p:1111111111111111,ot=th:8,a=b")},
		{Name: "both same no reparent", In: with(datadogIn,
			"traceparent", "00-"+trace128+"-00f067aa0ba902b7-01", "tracestate", "a=b")},
		{Name: "both differ", In: with(datadogIn,
			"traceparent", "00-11111111111111112222222222222222-00f067aa0ba902b7-01", "tracestate", "a=b")},
		{Name: "extract first", Env: map[string]string{"DD_TRACE_PROPAGATION_EXTRACT_FIRST": "true"}, In: with(datadogIn,
			"traceparent", "00-"+trace128+"-00f067aa0ba902b7-01", "tracestate", "a=b", "baggage", "k=v")},
		{Name: "restart", Env: map[string]string{"DD_TRACE_PROPAGATION_BEHAVIOR_EXTRACT": "restart"},
			In: with(datadogIn, "baggage", "k=v")},
		{Name: "ignore", Env: map[string]string{"DD_TRACE_PROPAGATION_BEHAVIOR_EXTRACT": "ignore"},
			In: with(datadogIn, "baggage", "k=v")},
		{Name: "baggage only", In: map[string]string{"baggage": "k=v,uni=%C3%A9+x"}},
		{Name: "bad baggage", In: map[string]string{"baggage": "k=v,bad"}},
		{Name: "b3", Env: style("b3 single header"), In: map[string]string{"b3": trace128 + "-" + span + "-d"}},
		{Name: "b3 64 bit", Env: style("b3 single header"), In: map[string]string{"b3": trace128[16:] + "-" + span}},
		{Name: "b3 bad", Env: style("b3 single header"), In: map[string]string{"b3": "0"}},
		{Name: "b3multi", Env: style("b3multi"), In: map[string]string{
			"x-b3-traceid": trace128, "x-b3-spanid": span, "x-b3-sampled": "0",
		}},
		{Name: "b3multi 64 bit", Env: style("b3"), In: map[string]string{
			"x-b3-traceid": trace128[16:], "x-b3-spanid": span,
		}},
		{Name: "none", Env: style("none"), In: datadogIn},
		{Name: "unknown style", Env: style("x,none"), In: datadogIn},
		{Name: "separate styles", Env: map[string]string{
			"DD_TRACE_PROPAGATION_STYLE_EXTRACT": "datadog", "DD_TRACE_PROPAGATION_STYLE_INJECT": "tracecontext,b3",
		}, In: datadogIn},
	} {
		// The tracer reads some variables only when the process starts.
		if len(os.Args) == 2 {
			self, err := os.Executable()
			check(err)
			cmd := exec.Command(self, dir, r.Name)
			cmd.Stderr = os.Stderr
			for k, v := range r.Env {
				cmd.Env = append(cmd.Env, k+"="+v)
			}
			out, err := cmd.Output()
			check(err)
			var child recording
			dec := json.NewDecoder(bytes.NewReader(out))
			dec.UseNumber()
			check(dec.Decode(&child))
			recordings = append(recordings, child)
			continue
		}
		if r.Name != os.Args[2] {
			continue
		}
		a := newAgent("{}")
		dd := start(a, r.Env)
		r.Out = hideIDs(r.In, scenario(dd, r.In))
		dd.Stop(context.Background())
		r.Traces = a.traces
		if r.Name == "default" || r.Name == "settings" {
			r.Headers = a.headers
		}
		if r.Name == "default" {
			check(os.WriteFile(filepath.Join(dir, "traces.msgpack"), a.raw, 0o644))
		}
		check(json.NewEncoder(os.Stdout).Encode(r))
		return
	}
	writeJSON(filepath.Join(dir, "traces.json"), recordings)

	// The sampling rate that the agent returns applies to the next traces.
	var rates []recording
	for _, answer := range []string{
		`{"rate_by_service":{"service:,env:":0.5}}`,
		`{"rate_by_service":{"service:,env:":1,"service:imgproxy,env:prod":0}}`,
		`{"rate_by_service":{"service:,env:":0,"service:x,env:":"bad"}}`,
	} {
	again:
		a := newAgent(answer)
		dd := start(a, map[string]string{"DD_ENV": "prod"})
		request := func() map[string]string {
			ctx, cancel, _ := dd.StartRequest(context.Background(), httptest.NewRecorder(), newRequest(nil))
			out := make(http.Header)
			dd.InjectHeaders(ctx, out)
			cancel()
			tracer.Flush()
			// The flush can miss the trace, then the next one is after 2 seconds.
			time.Sleep(3 * time.Second)
			return object2headers(out)
		}
		request()
		out := request()
		dd.Stop(context.Background())
		if out["x-datadog-sampling-priority"] == "0" && strings.Contains(answer, "0.5") {
			// The test expects the recording of a trace that is kept.
			goto again
		}
		rates = append(rates, recording{Name: answer, Out: out, Traces: a.traces})
	}
	writeJSON(filepath.Join(dir, "rates.json"), rates)

	udp, err := net.ListenPacket("udp", "127.0.0.1:0")
	check(err)
	_, port, err := net.SplitHostPort(udp.LocalAddr().String())
	check(err)
	a := newAgent("{}")
	dd := start(a, map[string]string{
		"IMGPROXY_DATADOG_ENABLE_ADDITIONAL_METRICS": "true", "DD_DOGSTATSD_PORT": port,
		"DD_TRACE_INTERNAL_METRICS_ENABLED": "false", "DD_RUNTIME_METRICS_V2_ENABLED": "false",
		"DD_ENV": "prod", "DD_SERVICE": "my-service", "DD_VERSION": "7", "DD_ENTITY_ID": "pod",
		"DD_EXTERNAL_ENV": "it-|false", "DD_CARDINALITY": "Low",
	})
	time.Sleep(3 * time.Second)
	dd.Stop(context.Background())
	var lines []string
	buf := make([]byte, 65536)
	for {
		check(udp.SetReadDeadline(time.Now().Add(200 * time.Millisecond)))
		n, _, err := udp.ReadFrom(buf)
		if err != nil {
			break
		}
		lines = append(lines, strings.Split(strings.TrimSuffix(string(buf[:n]), "\n"), "\n")...)
	}
	slices.Sort(lines)
	lines = slices.Compact(lines)
	check(os.WriteFile(filepath.Join(dir, "statsd.txt"), []byte(strings.Join(lines, "\n")+"\n"), 0o644))

	fmt.Println("done")
}
