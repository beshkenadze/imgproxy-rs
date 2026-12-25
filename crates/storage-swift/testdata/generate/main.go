// Writes what the Go storage makes of the answers of a fake Swift in this
// process. Run it offline in the imgproxy repository:
//
//	cd /Volumes/DATA/imgproxy && go run <this file> > <testdata>/go.json
package main

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"strconv"
	"strings"
	"sync"

	storage "github.com/imgproxy/imgproxy/v4/storage/swift"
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
	Method  string            `json:"method"`
	URL     string            `json:"url"`
	Headers map[string]string `json:"headers"`
	Body    string            `json:"body"`
}

type Case struct {
	Name string `json:"name"`
	// The answers of the authentication and of the storage. The last one is
	// repeated.
	Auth      []Response `json:"auth"`
	Responses []Response `json:"responses"`

	AuthPath string `json:"auth_path"`
	Version  int    `json:"version"`
	Username string `json:"username"`
	APIKey   string `json:"api_key"`
	Domain   string `json:"domain"`
	Tenant   string `json:"tenant"`

	Container string            `json:"container"`
	Key       string            `json:"key"`
	Request   map[string]string `json:"request"`

	AuthRequests []Request         `json:"auth_requests"`
	Requests     []Request         `json:"requests"`
	NewError     string            `json:"new_error"`
	Status       int               `json:"status"`
	Headers      map[string]string `json:"headers"`
	Body         string            `json:"body"`
	Error        string            `json:"error"`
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
	var server *httptest.Server
	server = httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()

		body, err := io.ReadAll(r.Body)
		check(err)
		headers := map[string]string{}
		for name := range r.Header {
			if name != "Accept-Encoding" && name != "Content-Length" {
				headers[strings.ToLower(name)] = r.Header.Get(name)
			}
		}
		req := Request{r.Method, r.RequestURI, headers, string(body)}

		responses, requests := current.Responses, &current.Requests
		if strings.HasPrefix(r.URL.Path, "/auth") {
			responses, requests = current.Auth, &current.AuthRequests
		}
		res := responses[min(len(*requests), len(responses)-1)]
		*requests = append(*requests, req)

		for name, value := range res.Headers {
			w.Header().Set(name, strings.ReplaceAll(value, "SERVER", server.URL))
		}
		if res.Status != 304 {
			w.Header().Set("Content-Length", strconv.Itoa(len(strings.ReplaceAll(res.Body, "SERVER", server.URL))))
		}
		w.WriteHeader(res.Status)
		io.WriteString(w, strings.ReplaceAll(res.Body, "SERVER", server.URL))
	}))
	defer server.Close()

	full := object(200, content)
	v1 := func(path string) Response {
		return Response{200, map[string]string{"X-Storage-Url": "SERVER" + path, "X-Auth-Token": "TOKEN"}, ""}
	}
	v2 := Response{200, map[string]string{"Content-Type": "application/json"}, `{"access":{
		"token":{"id":"TOKEN","expires":"2999-01-01T00:00:00Z"},
		"serviceCatalog":[
			{"type":"compute","endpoints":[{"publicURL":"http://127.0.0.1:1"}]},
			{"type":"object-store","endpoints":[{"publicURL":"SERVER/v1/A","internalURL":"http://127.0.0.1:1"}]}
		]}}`}
	v3 := func(expires string) Response {
		return Response{201, map[string]string{"X-Subject-Token": "TOKEN"}, `{"token":{
			"expires_at":"` + expires + `",
			"catalog":[{"type":"object-store","endpoints":[
				{"interface":"internal","url":"http://127.0.0.1:1"},
				{"interface":"public","url":"SERVER/v1/A"}
			]}]}}`}
	}
	never := "2999-01-01T00:00:00.000000Z"
	status := func(status int, body string) Response {
		return Response{status, map[string]string{"Content-Type": "text/plain"}, body}
	}
	header := func(name, value string) map[string]string { return map[string]string{name: value} }

	cases := []Case{
		{Name: "full", Responses: []Response{full}},
		{Name: "no headers", Responses: []Response{object(200, content, "Last-Modified", "", "Etag", "")}},
		{Name: "all headers are copied", Responses: []Response{object(200, content, "X-Object-Meta-A", "b", "Content-Encoding", "x", "X-Object-Manifest", "a/b")}},
		{Name: "empty", Responses: []Response{object(200, "")}},
		{Name: "encoding", Responses: []Response{full}, Container: "b c", Key: "a b/c+d/%2e/\u00fc?#&=:@$,;~!*'()[]\"<>\\^`{|}.jpg"},
		{Name: "slashes", Responses: []Response{full}, Key: "/a//b/"},
		{Name: "container with a slash", Responses: []Response{full}, Container: "a/b"},
		{Name: "storage url with a slash", Auth: []Response{v1("/v1/A/")}, Responses: []Response{full}},
		{Name: "storage url without a path", Auth: []Response{v1("")}, Responses: []Response{full}},
		{Name: "storage url with a query", Auth: []Response{v1("/v1/A?b=1&a=2")}, Responses: []Response{full}},
		{Name: "range", Request: header("Range", "bytes=2-4"), Responses: []Response{object(206, "234", "Content-Range", "bytes 2-4/10")}},
		{Name: "invalid range", Request: header("Range", "x"), Responses: []Response{full}},
		{Name: "range with the same etag", Request: map[string]string{"Range": "bytes=2-4", "If-None-Match": "tag"}, Responses: []Response{object(206, "234")}},
		{Name: "same etag", Request: header("If-None-Match", "tag"), Responses: []Response{full}},
		{Name: "same quoted etag", Request: header("If-None-Match", `"tag"`), Responses: []Response{full}},
		{Name: "same date", Request: header("If-Modified-Since", modified), Responses: []Response{full}},
		{Name: "not modified", Request: header("If-None-Match", "tag"), Responses: []Response{object(304, "")}},
		{Name: "redirect", Responses: []Response{object(302, "", "Location", "/other"), full}},

		{Name: "missing", Responses: []Response{status(404, "")}},
		{Name: "missing with a body", Responses: []Response{status(404, " no such object\n")}},
		{Name: "missing with a long body", Responses: []Response{status(404, strings.Repeat("0123456789", 200))}},
		{Name: "missing with another type", Responses: []Response{{404, map[string]string{"Content-Type": "image/png"}, "x"}}},
		{Name: "bad request", Responses: []Response{status(400, "x")}},
		{Name: "forbidden", Responses: []Response{status(403, "x")}},
		{Name: "too large", Responses: []Response{status(413, "")}},
		{Name: "corrupted", Responses: []Response{status(422, "")}},
		{Name: "too many", Responses: []Response{status(429, "")}},
		{Name: "rate limit", Responses: []Response{status(498, "")}},
		{Name: "server error", Responses: []Response{status(500, "x")}},
		{Name: "unavailable", Responses: []Response{status(503, "")}},

		{Name: "token expired", Responses: []Response{status(401, ""), full}},
		{Name: "always unauthorized", Responses: []Response{status(401, "")}},
		{Name: "second login fails", Auth: []Response{v1("/v1/A"), status(403, "")}, Responses: []Response{status(401, "")}},

		{Name: "v1", Version: 1, AuthPath: "/auth", Responses: []Response{full}},
		{Name: "v1 without a token", Auth: []Response{status(200, "")}, Responses: []Response{full}},
		{Name: "v1 unauthorized once", Auth: []Response{status(401, ""), v1("/v1/A")}, Responses: []Response{full}},
		{Name: "v1 unauthorized", Auth: []Response{status(401, "no")}, Responses: []Response{full}},
		{Name: "v1 forbidden", Auth: []Response{status(403, "")}, Responses: []Response{full}},
		{Name: "v1 unavailable", Auth: []Response{status(503, "")}, Responses: []Response{full}},
		{Name: "no version", AuthPath: "/auth", Responses: []Response{full}},
		{Name: "unknown version", Version: 4, Responses: []Response{full}},

		{Name: "v2", AuthPath: "/auth/v2.0", Tenant: "t", Auth: []Response{v2}, Responses: []Response{full}},
		{Name: "v2 with a slash", AuthPath: "/auth/v2.0/", Auth: []Response{v2}, Responses: []Response{full}},
		{Name: "v2 long key", AuthPath: "/auth/v2.0", APIKey: strings.Repeat("k", 32), Auth: []Response{v2}, Responses: []Response{full}},
		{Name: "v2 other form", AuthPath: "/auth/v2.0", Auth: []Response{status(400, ""), v2}, Responses: []Response{full}},
		{Name: "v2 login again", AuthPath: "/auth/v2.0", Auth: []Response{status(400, ""), v2}, Responses: []Response{status(401, ""), full}},
		{Name: "v2 not json", AuthPath: "/auth/v2.0", Auth: []Response{status(200, "x")}, Responses: []Response{full}},
		{Name: "v2 no storage", AuthPath: "/auth/v2.0", Auth: []Response{status(200, "{}")}, Responses: []Response{full}},

		{Name: "v3", AuthPath: "/auth/v3", Auth: []Response{v3(never)}, Responses: []Response{full}},
		{Name: "v3 domain", AuthPath: "/auth/v3", Domain: "d", Auth: []Response{v3(never)}, Responses: []Response{full}},
		{Name: "v3 tenant", AuthPath: "/auth/v3", Tenant: "t", Auth: []Response{v3(never)}, Responses: []Response{full}},
		{Name: "v3 tenant and domain", AuthPath: "/auth/v3", Tenant: "t", Domain: "d", Auth: []Response{v3(never)}, Responses: []Response{full}},
		{Name: "v3 no user", AuthPath: "/auth/v3", Username: "-", Auth: []Response{v3(never)}, Responses: []Response{full}},
		{Name: "v3 expired", AuthPath: "/auth/v3", Auth: []Response{v3("2001-01-01T00:00:00Z"), v3(never)}, Responses: []Response{full}},
		{Name: "v3 invalid time", AuthPath: "/auth/v3", Auth: []Response{v3("x")}, Responses: []Response{full}},
	}

	run := func(c *Case) {
		if c.Auth == nil {
			c.Auth = []Response{v1("/v1/A")}
		}
		if c.AuthPath == "" {
			c.AuthPath = "/auth/v1.0"
		}
		if c.APIKey == "" {
			c.APIKey = "key"
		}
		if c.Container == "" {
			c.Container = "container"
		}
		if c.Key == "" {
			c.Key = "object"
		}
		c.Headers = map[string]string{}
		c.Requests = []Request{}
		c.AuthRequests = []Request{}
		mu.Lock()
		current = c
		mu.Unlock()

		config := storage.NewDefaultConfig()
		config.AuthURL = server.URL + c.AuthPath
		config.AuthVersion = c.Version
		config.Username = "user"
		if c.Username == "-" {
			config.Username = ""
		}
		config.APIKey = c.APIKey
		config.Domain = c.Domain
		config.Tenant = c.Tenant
		st, err := storage.New(context.Background(), &config, &http.Transport{DisableCompression: true})
		if err != nil {
			c.NewError = err.Error()
			return
		}

		header := http.Header{}
		for name, value := range c.Request {
			header.Set(name, value)
		}
		obj, err := st.GetObject(context.Background(), header, c.Container, c.Key, "")
		if err != nil {
			c.Error = err.Error()
			return
		}
		c.Status = obj.Status
		for name := range obj.Headers {
			if name != "Date" {
				c.Headers[strings.ToLower(name)] = obj.Headers.Get(name)
			}
		}
		if obj.Body != nil {
			data, err := io.ReadAll(obj.Body)
			check(err)
			c.Body = string(data)
		}
	}
	for i := range cases {
		run(&cases[i])
	}

	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", " ")
	check(enc.Encode(map[string]any{"cases": cases}))
}
