// Records what the Go OpenTelemetry backend sends. Run it from the imgproxy Go repository:
//
//	source /Volumes/DATA/imgproxy-rs/env.sh && cd /Volumes/DATA/imgproxy &&
//	go run /Volumes/DATA/imgproxy-rs/crates/monitoring-otel/testdata/generator/main.go \
//	  /Volumes/DATA/imgproxy-rs/crates/monitoring-otel/testdata
package main

import (
	"bytes"
	"compress/gzip"
	"context"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"io"
	"log/slog"
	"maps"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"strings"
	"time"

	collogs "go.opentelemetry.io/proto/otlp/collector/logs/v1"
	colmetrics "go.opentelemetry.io/proto/otlp/collector/metrics/v1"
	coltrace "go.opentelemetry.io/proto/otlp/collector/trace/v1"
	"google.golang.org/grpc"
	"google.golang.org/grpc/metadata"

	"github.com/imgproxy/imgproxy/v4/errctx"
	"github.com/imgproxy/imgproxy/v4/logger"
	"github.com/imgproxy/imgproxy/v4/monitoring/otel"
	"github.com/imgproxy/imgproxy/v4/monitoring/stats"
)

func check(err error) {
	if err != nil {
		panic(err)
	}
}

type request struct {
	Path    string            `json:"path"`
	Headers map[string]string `json:"headers"`
	body    []byte
}

var recorded = make(chan request, 100)

func collect(rw http.ResponseWriter, r *http.Request) {
	body, err := io.ReadAll(r.Body)
	check(err)
	if r.Header.Get("Content-Encoding") == "gzip" {
		zr, err := gzip.NewReader(bytes.NewReader(body))
		check(err)
		body, err = io.ReadAll(zr)
		check(err)
	}
	headers := make(map[string]string)
	for k := range r.Header {
		headers[strings.ToLower(k)] = r.Header.Get(k)
	}
	recorded <- request{r.URL.Path, headers, body}
	rw.Header().Set("Content-Type", "application/x-protobuf")
}

func record(ctx context.Context, path string) {
	md, _ := metadata.FromIncomingContext(ctx)
	headers := make(map[string]string)
	for k, v := range md {
		headers[k] = v[0]
	}
	recorded <- request{path, headers, nil}
}

func grpcPath(signal, name string) string {
	return "/opentelemetry.proto.collector." + signal + ".v1." + name + "Service/Export"
}

type traceServer struct{ coltrace.UnimplementedTraceServiceServer }
type metricsServer struct {
	colmetrics.UnimplementedMetricsServiceServer
}
type logsServer struct{ collogs.UnimplementedLogsServiceServer }

func (traceServer) Export(ctx context.Context, _ *coltrace.ExportTraceServiceRequest) (*coltrace.ExportTraceServiceResponse, error) {
	record(ctx, grpcPath("trace", "Trace"))
	return &coltrace.ExportTraceServiceResponse{}, nil
}

func (metricsServer) Export(ctx context.Context, _ *colmetrics.ExportMetricsServiceRequest) (*colmetrics.ExportMetricsServiceResponse, error) {
	record(ctx, grpcPath("metrics", "Metrics"))
	return &colmetrics.ExportMetricsServiceResponse{}, nil
}

func (logsServer) Export(ctx context.Context, _ *collogs.ExportLogsServiceRequest) (*collogs.ExportLogsServiceResponse, error) {
	record(ctx, grpcPath("logs", "Logs"))
	return &collogs.ExportLogsServiceResponse{}, nil
}

// drain returns the recorded requests by path.
func drain() map[string]request {
	res := make(map[string]request)
	for {
		select {
		case r := <-recorded:
			if prev, ok := res[r.Path]; ok {
				// Concatenated messages merge into one.
				r.body = append(prev.body, r.body...)
			}
			res[r.Path] = r
		default:
			return res
		}
	}
}

// binDir has a "ps" that returns made-up values. On macOS, the backend asks it
// for the memory of the process, and sends no metrics if it fails.
var binDir string

func fakePS() {
	var err error
	binDir, err = os.MkdirTemp("", "generator")
	check(err)
	script := "#!/bin/sh\necho RSS VSZ PAGEIN\necho 1 2 0\n"
	check(os.WriteFile(filepath.Join(binDir, "ps"), []byte(script), 0o755))
}

func start(env map[string]string) *otel.Otel {
	os.Clearenv()
	os.Setenv("PATH", binDir)
	os.Setenv("IMGPROXY_OPEN_TELEMETRY_ENABLE", "true")
	os.Setenv("AWS_EC2_METADATA_DISABLED", "true")
	for k, v := range env {
		os.Setenv(k, v)
	}
	config, err := otel.LoadConfigFromEnv(nil)
	check(err)
	st := stats.New(4)
	st.IncRequestsInProgress()
	st.IncImagesInProgress()
	o, err := otel.New(config, st)
	check(err)
	return o
}

func newRequest(headers map[string]string) *http.Request {
	r := httptest.NewRequest(http.MethodGet, "/insecure/plain/a.jpg?q=1", nil)
	r.Host = "example.com:8080"
	r.RemoteAddr = "10.0.0.1:1234"
	for k, v := range headers {
		for line := range strings.SplitSeq(v, "\n") {
			r.Header.Add(k, line)
		}
	}
	return r
}

type stringer struct{}

func (stringer) String() string { return "stringer" }

func scenario(o *otel.Otel) {
	bg := context.Background()

	r := newRequest(map[string]string{
		"User-Agent":      "agent/1.0",
		"X-Forwarded-For": "1.2.3.4, 5.6.7.8",
		"Authorization":   "Basic " + base64.StdEncoding.EncodeToString([]byte("user:secret")),
		"Traceparent":     "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
		"Tracestate":      "a=b",
	})
	ctx, cancel, rw := o.StartRequest(bg, httptest.NewRecorder(), r)

	spanCtx, spanCancel := o.StartSpan(ctx, "Downloading image", map[string]any{
		"imgproxy.source_image_url": "http://example.com/a.jpg?long=0123456789",
	})
	o.SendError(spanCtx, "download", errctx.NewTextError("not found", 0))
	spanCancel()

	rw.WriteHeader(404)
	o.SetMetadata(ctx, "imgproxy.request_id", "first")
	o.SetMetadata(ctx, "imgproxy.request_id", "id")
	o.SetMetadata(ctx, "", "no key")
	o.SetMetadata(ctx, "imgproxy.options", map[string]any{
		"width": 10, "dpr": 1.5, "enlarge": true, "format": stringer{},
	})
	cancel()

	r = newRequest(nil)
	r.Host = ""
	r.RemoteAddr = "[::1]:80"
	ctx, cancel, rw = o.StartRequest(bg, httptest.NewRecorder(), r)
	o.SendError(ctx, "processing", errctx.NewTextError("the message is lost", 0))
	rw.WriteHeader(500)
	cancel()

	_, cancel, rw = o.StartRequest(bg, httptest.NewRecorder(), r)
	rw.WriteHeader(299)
	cancel()

	slog.Debug("below the level")
	slog.Info(
		"message",
		"string", "0123456789", "int", -1, "uint", uint64(1)<<63, "float", 1.5, "bool", true,
		"duration", 1500*time.Millisecond, "time", time.Unix(1, 5),
		slog.Group("group", "a", 1, "error", errctx.NewTextError("in group", 0)),
		slog.Group("", "inline", 1),
		"string", "again",
	)
	slog.Warn("warning", "error", errctx.NewTextError("failure", 0))
	slog.With("a", 1).WithGroup("outer").With("b", 2).WithGroup("inner").Error("grouped", "c", 3)
	slog.With("a", 1).WithGroup("empty").Error("no attributes")
	slog.Log(bg, logger.LevelCritical, "critical")
}

type propagation struct {
	Propagators string            `json:"propagators"`
	// A line of a value is a header line.
	In          map[string]string `json:"in"`
	Out         map[string]string `json:"out"`
}

// propagate returns the headers of an external request with the id of the
// parent span, which is random, replaced.
func propagate(names string, in map[string]string) propagation {
	o := start(map[string]string{
		"OTEL_EXPORTER_OTLP_ENDPOINT":                "http://127.0.0.1:1",
		"OTEL_PROPAGATORS":                           names,
		"IMGPROXY_OPEN_TELEMETRY_PROPAGATE_EXTERNAL": "true",
	})
	ctx, _, _ := o.StartRequest(context.Background(), httptest.NewRecorder(), newRequest(in))
	headers := make(http.Header)
	o.InjectHeaders(ctx, headers)
	out := make(map[string]string)
	for k := range headers {
		out[strings.ToLower(k)] = headers.Get(k)
	}
	return propagation{names, in, out}
}

var hexID = regexp.MustCompile(`[0-9a-f]{16,}`)

func hideIDs(p propagation) propagation {
	known := strings.Join(slicesOf(maps.Values(p.In)), " ")
	for k, v := range p.Out {
		p.Out[k] = hexID.ReplaceAllStringFunc(v, func(id string) string {
			if strings.Contains(known, strings.TrimLeft(id, "0")) {
				return id
			}
			return fmt.Sprintf("<%d>", len(id))
		})
	}
	return p
}

func slicesOf(seq func(func(string) bool)) (res []string) {
	seq(func(s string) bool { res = append(res, s); return true })
	return res
}

func writeJSON(name string, v any) {
	f, err := os.Create(name)
	check(err)
	defer f.Close()
	enc := json.NewEncoder(f)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", "  ")
	check(enc.Encode(v))
}

func main() {
	dir := os.Args[1]
	fakePS()
	defer os.RemoveAll(binDir)
	bg := context.Background()

	collector := httptest.NewServer(http.HandlerFunc(collect))
	l, err := net.Listen("tcp", "127.0.0.1:0")
	check(err)
	gs := grpc.NewServer()
	coltrace.RegisterTraceServiceServer(gs, traceServer{})
	colmetrics.RegisterMetricsServiceServer(gs, metricsServer{})
	collogs.RegisterLogsServiceServer(gs, logsServer{})
	go gs.Serve(l)

	wire := make(map[string]map[string]request)
	for protocol, endpoint := range map[string]string{
		"http/protobuf": collector.URL,
		"grpc":          "http://" + l.Addr().String(),
	} {
		o := start(map[string]string{
			"IMGPROXY_OPEN_TELEMETRY_ENABLE_METRICS":     "true",
			"IMGPROXY_OPEN_TELEMETRY_ENABLE_LOGS":        "true",
			"OTEL_EXPORTER_OTLP_PROTOCOL":                protocol,
			"OTEL_EXPORTER_OTLP_ENDPOINT":                endpoint,
			"OTEL_EXPORTER_OTLP_HEADERS":                 "X-Key=a%20b",
			"OTEL_EXPORTER_OTLP_COMPRESSION":             "gzip",
			"OTEL_RESOURCE_ATTRIBUTES":                   "deployment.environment=te%20st,service.name=ignored",
			"OTEL_SPAN_ATTRIBUTE_VALUE_LENGTH_LIMIT":     "24",
			"OTEL_LOGRECORD_ATTRIBUTE_VALUE_LENGTH_LIMIT": "8",
		})
		scenario(o)
		o.Stop(bg)
		wire[protocol] = drain()
	}
	writeJSON(filepath.Join(dir, "wire.json"), wire)
	for _, name := range []string{"traces", "metrics", "logs"} {
		body := wire["http/protobuf"]["/v1/"+name].body
		check(os.WriteFile(filepath.Join(dir, name+".bin"), body, 0o644))
	}

	// The resource of an ECS task on an EC2 instance.
	aws := httptest.NewServer(http.HandlerFunc(func(rw http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/latest/api/token":
			rw.Header().Set("X-Aws-Ec2-Metadata-Token-Ttl-Seconds", "21600")
			io.WriteString(rw, "token")
		case "/latest/meta-data/hostname":
			io.WriteString(rw, "ip-10-0-0-1.ec2.internal")
		case "/ecs", "/ecs/task", "/latest/dynamic/instance-identity/document":
			name := map[string]string{"/ecs": "ecs-container", "/ecs/task": "ecs-task"}[r.URL.Path]
			if name == "" {
				name = "ec2-document"
			}
			http.ServeFile(rw, r, filepath.Join(dir, name+".json"))
		default:
			http.NotFound(rw, r)
		}
	}))
	o := start(map[string]string{
		"OTEL_EXPORTER_OTLP_PROTOCOL":       "http",
		"OTEL_EXPORTER_OTLP_ENDPOINT":       collector.URL,
		"AWS_EC2_METADATA_DISABLED":         "false",
		"AWS_EC2_METADATA_SERVICE_ENDPOINT": aws.URL,
		"ECS_CONTAINER_METADATA_URI_V4":     aws.URL + "/ecs",
	})
	_, cancel, _ := o.StartRequest(bg, httptest.NewRecorder(), newRequest(nil))
	cancel()
	o.Stop(bg)
	check(os.WriteFile(filepath.Join(dir, "aws.bin"), drain()["/v1/traces"].body, 0o644))

	const trace, span = "0af7651916cd43dd8448eb211c80319c", "b7ad6b7169203331"
	var props []propagation
	for _, p := range []propagation{
		{Propagators: "tracecontext,baggage", In: map[string]string{
			"traceparent": "00-" + trace + "-" + span + "-01", "tracestate": "a=b,c=d", "baggage": "k=v%20w",
		}},
		{Propagators: "tracecontext,baggage", In: map[string]string{
			"traceparent": "00-" + trace + "-" + span + "-00",
		}},
		{Propagators: "tracecontext", In: map[string]string{}},
		{Propagators: "b3", In: map[string]string{"b3": trace + "-" + span + "-1"}},
		{Propagators: "b3", In: map[string]string{"b3": trace + "-" + span + "-d"}},
		{Propagators: "b3", In: map[string]string{
			"x-b3-traceid": trace, "x-b3-spanid": span, "x-b3-sampled": "0",
		}},
		{Propagators: "b3multi", In: map[string]string{
			"x-b3-traceid": trace, "x-b3-spanid": span, "x-b3-sampled": "1",
		}},
		{Propagators: "b3multi", In: map[string]string{"b3": trace + "-" + span + "-0"}},
		{Propagators: "b3multi", In: map[string]string{
			"x-b3-traceid": trace[16:], "x-b3-spanid": span, "x-b3-flags": "1",
		}},
		{Propagators: "b3multi", In: map[string]string{"x-b3-traceid": trace, "x-b3-spanid": span}},
		{Propagators: "b3", In: map[string]string{"b3": trace[16:] + "-" + span}},
		{Propagators: "b3", In: map[string]string{"b3": trace + "-" + span + "-1-" + span}},
		{Propagators: "b3", In: map[string]string{"b3": trace + "-" + span + "-" + span}},
		{Propagators: "b3", In: map[string]string{"b3": "0"}},
		{Propagators: "b3", In: map[string]string{"b3": "d"}},
		{Propagators: "b3", In: map[string]string{
			"b3": "bad", "x-b3-traceid": trace, "x-b3-spanid": span, "x-b3-sampled": "true", "x-b3-parentspanid": "x",
		}},
		{Propagators: "jaeger", In: map[string]string{"uber-trace-id": trace + ":" + span + ":0:1"}},
		{Propagators: "jaeger", In: map[string]string{"uber-trace-id": trace[16:] + ":" + span[8:] + ":0:3"}},
		{Propagators: "jaeger", In: map[string]string{"uber-trace-id": trace + ":" + span + ":0:0"}},
		{Propagators: "jaeger", In: map[string]string{"uber-trace-id": "x"}},
		{Propagators: "xray", In: map[string]string{
			"x-amzn-trace-id": "Root=1-0af76519-16cd43dd8448eb211c80319c;Parent=" + span + ";Sampled=1",
		}},
		{Propagators: "xray", In: map[string]string{
			"x-amzn-trace-id": "Root=1-0af76519-16cd43dd8448eb211c80319c;Parent=" + span + ";Sampled=0",
		}},
		{Propagators: "ottrace", In: map[string]string{
			"ot-tracer-traceid": trace[16:], "ot-tracer-spanid": span, "ot-tracer-sampled": "true", "ot-baggage-k": "v",
		}},
		{Propagators: "ottrace", In: map[string]string{
			"ot-tracer-traceid": trace, "ot-tracer-spanid": span, "ot-tracer-sampled": "0",
		}},
		{Propagators: "tracecontext,b3,jaeger", In: map[string]string{
			"traceparent": "00-" + trace + "-" + span + "-01",
		}},
		{Propagators: "tracecontext,none", In: map[string]string{
			"traceparent": "00-" + trace + "-" + span + "-01",
		}},
		{Propagators: "tracecontext,baggage", In: map[string]string{
			"traceparent": "00-" + trace + "-" + span + "-01", "tracestate": "a=b\nc=d", "baggage": "a=1\nb=2",
		}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "00-" + trace + "-" + span + "-03"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "00-" + trace + "-" + span + "-02"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "00-" + trace + "-" + span + "-04"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "00-1-2-00"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "00-" + trace + "-" + span + "-00-"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "00-" + trace + "-" + span + "-00-x"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "01-" + trace + "-" + span + "-07-x"}},
		{Propagators: "tracecontext", In: map[string]string{"traceparent": "ff-" + trace + "-" + span + "-00"}},
	} {
		props = append(props, hideIDs(propagate(p.Propagators, p.In)))
	}
	writeJSON(filepath.Join(dir, "propagation.json"), props)

	fmt.Println("done")
}
