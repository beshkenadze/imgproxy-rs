// Writes what the Go storage makes of the answers of a fake Azure in this
// process. Run it offline in the imgproxy repository:
//
//	cd /Volumes/DATA/imgproxy && go run <this file> > <testdata>/go.json
package main

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	storage "github.com/imgproxy/imgproxy/v4/storage/abs"
)

const (
	content  = "0123456789"
	modified = "Wed, 01 Jan 2025 10:20:30 GMT"
)

type Response struct {
	Status  int               `json:"status"`
	Headers map[string]string `json:"headers"`
	Body    string            `json:"body"`
}

type Request struct {
	URL     string            `json:"url"`
	Headers map[string]string `json:"headers"`
}

type Case struct {
	Name string `json:"name"`
	// Added to the URL of the server.
	Endpoint string `json:"endpoint"`
	// The last one is repeated.
	Responses []Response        `json:"responses"`
	Container string            `json:"container"`
	Key       string            `json:"key"`
	Request   map[string]string `json:"request"`

	Requests []Request         `json:"requests"`
	Status   int               `json:"status"`
	Headers  map[string]string `json:"headers"`
	Body     string            `json:"body"`
	Error    string            `json:"error"`
}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func object(status int, body string, headers ...string) Response {
	res := Response{status, map[string]string{
		"Content-Type":  "text/plain",
		"Last-Modified": modified,
		"Etag":          `"tag"`,
	}, body}
	for i := 0; i < len(headers); i += 2 {
		if headers[i+1] == "" {
			delete(res.Headers, headers[i])
		} else {
			res.Headers[headers[i]] = headers[i+1]
		}
	}
	return res
}

func main() {
	var mu sync.Mutex
	var current *Case
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()
		res := current.Responses[min(len(current.Requests), len(current.Responses)-1)]
		headers := map[string]string{}
		for name := range r.Header {
			headers[strings.ToLower(name)] = r.Header.Get(name)
		}
		current.Requests = append(current.Requests, Request{r.RequestURI, headers})

		for name, value := range res.Headers {
			w.Header().Set(name, value)
		}
		if res.Status != 304 {
			w.Header().Set("Content-Length", strconv.Itoa(len(res.Body)))
		}
		w.WriteHeader(res.Status)
		io.WriteString(w, res.Body)
	}))
	defer server.Close()

	full := object(200, content)
	rng := func(value string) map[string]string { return map[string]string{"Range": value} }
	partial := object(206, "234", "Content-Range", "bytes 2-4/10")
	soon := func(status int) Response { return object(status, "", "retry-after-ms", "1") }
	xml := `<?xml version="1.0" encoding="utf-8"?><Error><Code>BlobNotFound</Code><Message>no</Message></Error>`

	cases := []Case{
		{Name: "full", Responses: []Response{full}},
		{Name: "no headers", Responses: []Response{object(200, content, "Content-Type", "", "Last-Modified", "", "Etag", "")}},
		{Name: "other headers", Responses: []Response{object(200, content, "Cache-Control", "max-age=5", "Content-Encoding", "x", "Content-Language", "en")}},
		{Name: "empty", Responses: []Response{object(200, "")}},
		{Name: "invalid last modified", Responses: []Response{object(200, content, "Last-Modified", "x")}},
		{Name: "missing", Responses: []Response{object(404, xml, "x-ms-error-code", "FromHeader")}},
		{Name: "missing without header", Responses: []Response{object(404, xml)}},
		{Name: "missing without body", Responses: []Response{object(404, "")}},
		{Name: "error with text", Responses: []Response{object(400, "text")}},
		{Name: "error with json", Responses: []Response{object(400, `{"error":{"code":"Bad","message":"a \"b\" {c}: [d], \u00e9 é","n":1.50E+3,"z":[],"a":{ },"l":[1,  {"x":null}, [true]]}}`+"\n")}},
		{Name: "error with spaced json", Responses: []Response{object(404, " \t{ \"b\" : 1 ,\r\n \"a\" : [ ] , \"b\" : 1e999, \"s\" : \"\\ud800\" } \n ")}},
		{Name: "error with invalid json", Responses: []Response{object(400, `{"code":"Bad",}`)}},
		{Name: "error with a json number", Responses: []Response{object(400, " 12 ")}},
		{Name: "error with json of the largest depth", Responses: []Response{object(400, strings.Repeat("[", 32)+strings.Repeat("]", 32))}},
		{Name: "error with deep json", Responses: []Response{object(400, strings.Repeat("[ ", 33)+strings.Repeat("]", 33))}},
		{Name: "not modified", Responses: []Response{object(304, "")}},
		{Name: "moved", Responses: []Response{object(301, "")}},
		{Name: "no content", Responses: []Response{object(204, "")}},
		{Name: "accepted", Responses: []Response{object(202, "x")}},
		{Name: "redirect", Responses: []Response{object(302, "", "Location", "/other"), full}},
		{Name: "retry", Responses: []Response{soon(408), soon(429), soon(500), full}},
		{Name: "retry other statuses", Responses: []Response{soon(502), soon(503), soon(504), full}},
		{Name: "retry too long", Responses: []Response{soon(503)}},
		{Name: "retry after a date in the past", Responses: []Response{object(503, "", "Retry-After", modified), full}},
		{Name: "retry after too many seconds", Responses: []Response{object(503, "", "Retry-After", "61"), full}},
		{Name: "not repeated", Responses: []Response{object(501, ""), full}},
		{Name: "encoding", Responses: []Response{full}, Key: "a b/c+d/%2e/\u00fc?#&=:@$,;~!*'()[]\"<>\\^`{|}.jpg"},
		{Name: "dot segment", Responses: []Response{full}, Key: "a/./b"},
		{Name: "last dot segment", Responses: []Response{full}, Key: "a/."},
		{Name: "parent segment", Responses: []Response{full}, Key: "a/../b"},
		{Name: "parent segments", Responses: []Response{full}, Key: "../../denied/b"},
		{Name: "last parent segment", Responses: []Response{full}, Key: "a/.."},
		{Name: "dot", Responses: []Response{full}, Key: "."},
		{Name: "dots", Responses: []Response{full}, Key: ".."},
		{Name: "slashes", Responses: []Response{full}, Key: "/a//b/"},
		{Name: "endpoint with a path", Endpoint: "/base/", Responses: []Response{full}},
		{Name: "endpoint with a query", Endpoint: "/base?b=2&a=x%20y&a=1", Responses: []Response{full}},
		{Name: "root container", Responses: []Response{full}, Container: "$root"},
		{Name: "invalid container", Responses: []Response{full}, Container: "a?b"},
		{Name: "container with a space", Responses: []Response{full}, Container: " abc"},

		{Name: "range", Request: rng("bytes=2-4"), Responses: []Response{partial}},
		{Name: "range from", Request: rng("bytes=2-"), Responses: []Response{partial}},
		{Name: "range all", Request: rng("bytes=0-"), Responses: []Response{full}},
		{Name: "range first byte", Request: rng("bytes=0-0"), Responses: []Response{full}},
		{Name: "range suffix", Request: rng("bytes=-3"), Responses: []Response{full}},
		{Name: "range invalid", Request: rng("bytes=x"), Responses: []Response{full}},
		{Name: "range 416", Request: rng("bytes=20-24"), Responses: []Response{object(416, "")}},
		{Name: "range with the same etag", Request: map[string]string{"Range": "bytes=2-4", "If-None-Match": `"tag"`}, Responses: []Response{partial}},

		{Name: "same etag", Request: map[string]string{"If-None-Match": `"tag"`}, Responses: []Response{full}},
		{Name: "other etag", Request: map[string]string{"If-None-Match": "x"}, Responses: []Response{full}},
		{Name: "same date", Request: map[string]string{"If-Modified-Since": modified}, Responses: []Response{full}},
	}

	for i := range cases {
		c := &cases[i]
		if c.Container == "" {
			c.Container = "container"
		}
		if c.Key == "" {
			c.Key = "object"
		}
		c.Headers = map[string]string{}
		c.Requests = []Request{}
		mu.Lock()
		current = c
		mu.Unlock()

		config := storage.NewDefaultConfig()
		config.Endpoint = server.URL + c.Endpoint
		config.Name = "testaccount"
		config.Key = "dGVzdGtleQ=="
		st, err := storage.New(&config, &http.Transport{DisableCompression: true})
		check(err)

		header := http.Header{}
		for name, value := range c.Request {
			header.Set(name, value)
		}
		ctx, cancel := context.WithTimeout(context.Background(), 20*time.Second)
		obj, err := st.GetObject(ctx, header, c.Container, c.Key, "")
		if err != nil {
			c.Error = strings.ReplaceAll(err.Error(), server.URL, "SERVER")
		} else {
			c.Status = obj.Status
			for name := range obj.Headers {
				c.Headers[strings.ToLower(name)] = obj.Headers.Get(name)
			}
			if obj.Body != nil {
				data, err := io.ReadAll(obj.Body)
				check(err)
				c.Body = strings.ReplaceAll(string(data), server.URL, "SERVER")
			}
		}
		cancel()
	}

	errors := map[string]string{}
	for name, change := range map[string]func(c *storage.Config){
		"key":      func(c *storage.Config) { c.Key = "?" },
		"endpoint": func(c *storage.Config) { c.Endpoint = "http://a b/" },
		"selection": func(c *storage.Config) {
			c.Key = ""
			check(os.Setenv("AZURE_TOKEN_CREDENTIALS", "x"))
		},
	} {
		config := storage.NewDefaultConfig()
		config.Name = "testaccount"
		config.Key = "dGVzdGtleQ=="
		change(&config)
		if _, err := storage.New(&config, &http.Transport{}); err != nil {
			errors[name] = err.Error()
		} else {
			errors[name] = ""
		}
	}
	check(os.Setenv("AZURE_TOKEN_CREDENTIALS", "EnvironmentCredential"))
	config := storage.NewDefaultConfig()
	config.Name = "testaccount"
	config.Endpoint = server.URL
	st, err := storage.New(&config, &http.Transport{})
	check(err)
	_, err = st.GetObject(context.Background(), http.Header{}, "container", "object", "")
	errors["plain http"] = fmt.Sprint(err)

	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", " ")
	check(enc.Encode(map[string]any{"host": strings.TrimPrefix(server.URL, "http://"), "cases": cases, "errors": errors}))
}
