// Writes what the Go storage makes of the answers of a fake GCS in this process.
// Run it offline in the imgproxy repository:
//
//	cd /Volumes/DATA/imgproxy && go run <this file> > <testdata>/go.json
package main

import (
	"context"
	"crypto/rand"
	"crypto/rsa"
	"crypto/x509"
	"encoding/base64"
	"encoding/json"
	"encoding/pem"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"strconv"
	"strings"
	"sync"
	"time"

	storage "github.com/imgproxy/imgproxy/v4/storage/gcs"
)

const (
	content  = "0123456789"
	crc      = "crc32c=KAwGng=="
	modified = "Wed, 01 Jan 2025 10:20:30 GMT"
)

type Response struct {
	Status  int               `json:"status"`
	Headers map[string]string `json:"headers"`
	Body    string            `json:"body"`
	// The body is cut after so many bytes.
	Cut int `json:"cut"`
}

type Request struct {
	URL   string `json:"url"`
	Range string `json:"range"`
	Auth  string `json:"auth"`
	Quota string `json:"quota"`
}

type Case struct {
	Name string `json:"name"`
	// The last one is repeated.
	Responses []Response        `json:"responses"`
	Bucket    string            `json:"bucket"`
	Key       string            `json:"key"`
	Query     string            `json:"query"`
	Request   map[string]string `json:"request"`

	Requests  []Request         `json:"requests"`
	Status    int               `json:"status"`
	Headers   map[string]string `json:"headers"`
	Body      string            `json:"body"`
	Error     string            `json:"error"`
	ReadError string            `json:"read_error"`
}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func object(status int, body string, headers ...string) Response {
	res := Response{status, map[string]string{
		"Content-Type":      "text/plain",
		"Last-Modified":     modified,
		"X-Goog-Generation": "77",
	}, body, 0}
	for i := 0; i < len(headers); i += 2 {
		if headers[i+1] == "" {
			delete(res.Headers, headers[i])
		} else {
			res.Headers[headers[i]] = headers[i+1]
		}
	}
	return res
}

func cut(res Response, n int) Response {
	res.Cut = n
	return res
}

func main() {
	check(os.Unsetenv("STORAGE_EMULATOR_HOST"))
	check(os.Setenv("GOOGLE_APPLICATION_CREDENTIALS", "/nonexistent"))

	var mu sync.Mutex
	var current *Case
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()
		res := current.Responses[min(len(current.Requests), len(current.Responses)-1)]
		current.Requests = append(current.Requests, Request{r.RequestURI, r.Header.Get("Range"), r.Header.Get("Authorization"), r.Header.Get("X-Goog-User-Project")})

		for name, value := range res.Headers {
			w.Header().Set(name, value)
		}
		w.Header().Set("Content-Length", strconv.Itoa(len(res.Body)))
		w.WriteHeader(res.Status)
		if res.Cut > 0 {
			io.WriteString(w, res.Body[:res.Cut])
			w.(http.Flusher).Flush()
			panic(http.ErrAbortHandler)
		}
		io.WriteString(w, res.Body)
	}))
	defer server.Close()

	full := object(200, content, "X-Goog-Hash", crc)
	rng := func(value string) map[string]string { return map[string]string{"Range": value} }
	partial := func(from, to string, body string) Response {
		return object(206, body, "Content-Range", "bytes "+from+"-"+to+"/10")
	}

	cases := []Case{
		{Name: "full", Responses: []Response{full}},
		{Name: "no headers", Responses: []Response{object(200, content, "Content-Type", "", "Last-Modified", "", "X-Goog-Generation", "")}},
		{Name: "cache control", Responses: []Response{object(200, content, "Cache-Control", "max-age=5")}},
		{Name: "content encoding", Responses: []Response{object(200, content, "Content-Encoding", "gzip", "X-Goog-Stored-Content-Encoding", "gzip", "X-Goog-Hash", crc)}},
		{Name: "bad crc", Responses: []Response{object(200, "9999999999", "X-Goog-Hash", crc)}},
		{Name: "crc after md5", Responses: []Response{object(200, "9999999999", "X-Goog-Hash", "md5=x,"+crc)}},
		{Name: "invalid crc", Responses: []Response{object(200, content, "X-Goog-Hash", "crc32c=KAw=")}},
		{Name: "uncompressed by server", Responses: []Response{object(200, "9999999999", "X-Goog-Hash", crc, "X-Goog-Stored-Content-Encoding", "gzip")}},
		{Name: "invalid last modified", Responses: []Response{object(200, content, "Last-Modified", "x")}},
		{Name: "invalid generation", Responses: []Response{object(200, content, "X-Goog-Generation", "x")}},
		{Name: "invalid metageneration", Responses: []Response{object(200, content, "X-Goog-Metageneration", "x")}},
		{Name: "empty", Responses: []Response{object(200, "")}},
		{Name: "missing", Responses: []Response{object(404, "no")}},
		{Name: "forbidden", Responses: []Response{object(403, "<Error>no</Error>")}},
		{Name: "json error", Responses: []Response{object(400, `{"error":{"code":400,"message":"m"}}`)}},
		{Name: "not modified", Responses: []Response{object(304, "")}},
		{Name: "redirect", Responses: []Response{object(302, "", "Location", "/other"), full}},
		{Name: "retry 503", Responses: []Response{object(503, "x"), full}},
		{Name: "retry 429", Responses: []Response{object(429, "x"), full}},
		{Name: "retry 408", Responses: []Response{object(408, "x"), full}},
		{Name: "generation", Responses: []Response{full}, Query: "42"},
		{Name: "zero generation", Responses: []Response{full}, Query: "0"},
		{Name: "text query", Responses: []Response{full}, Query: "a=b"},
		{Name: "encoding", Responses: []Response{full}, Bucket: "b c", Key: "a b/c+d/%2e/\u00fc?#&=:@$,;~!*'()[]\"<>\\^`{|}.jpg"},
		{Name: "dot segment", Responses: []Response{full}, Key: "a/./b"},
		{Name: "last dot segment", Responses: []Response{full}, Key: "a/."},
		{Name: "parent segment", Responses: []Response{full}, Key: "a/../b"},
		{Name: "parent segments", Responses: []Response{full}, Key: "../../denied/b"},
		{Name: "last parent segment", Responses: []Response{full}, Key: "a/.."},
		{Name: "leading slash", Responses: []Response{full}, Key: "/a//b/"},
		{Name: "dot", Responses: []Response{full}, Key: "."},
		{Name: "dots", Responses: []Response{full}, Key: ".."},
		{Name: "bucket with a slash", Responses: []Response{full}, Bucket: "a/b"},

		{Name: "resume", Responses: []Response{cut(full, 4), partial("4", "9", "456789")}},
		{Name: "resume twice", Responses: []Response{cut(full, 4), cut(partial("4", "9", "456789"), 2), partial("6", "9", "6789")}},
		{Name: "resume with other data", Responses: []Response{cut(full, 4), partial("4", "9", "xxxxxx")}},
		{Name: "resume with 200", Responses: []Response{cut(full, 4), full}},
		{Name: "resume encoded with 200", Responses: []Response{
			cut(object(200, content, "Content-Encoding", "gzip"), 4),
			object(200, content, "Content-Encoding", "gzip"),
		}},
		{Name: "resume missing", Responses: []Response{cut(full, 4), object(404, "")}},
		{Name: "resume given generation", Query: "42", Responses: []Response{cut(full, 4), partial("4", "9", "456789")}},
		{Name: "resume range", Request: rng("bytes=2-8"), Responses: []Response{cut(partial("2", "8", "2345678"), 3), partial("5", "8", "5678")}},

		{Name: "range", Request: rng("bytes=2-4"), Responses: []Response{partial("2", "4", "234")}},
		{Name: "range from", Request: rng("bytes=2-"), Responses: []Response{partial("2", "9", "23456789")}},
		{Name: "range all", Request: rng("bytes=0-"), Responses: []Response{full}},
		{Name: "range suffix", Request: rng("bytes=-3"), Responses: []Response{partial("7", "9", "789")}},
		{Name: "range first byte", Request: rng("bytes=0-0"), Responses: []Response{full}},
		{Name: "range two", Request: rng("bytes=0-1,3-4"), Responses: []Response{full}},
		{Name: "range invalid", Request: rng("bytes=x"), Responses: []Response{full}},
		{Name: "range long", Request: rng("bytes=2-99"), Responses: []Response{partial("2", "9", "23456789")}},
		{Name: "range from zero with 200", Request: rng("bytes=0-4"), Responses: []Response{full}},
		{Name: "range with 200", Request: rng("bytes=2-4"), Responses: []Response{full}},
		{Name: "range encoded with 200", Request: rng("bytes=2-4"), Responses: []Response{object(200, content, "Content-Encoding", "gzip")}},
		{Name: "range missing", Request: rng("bytes=2-4"), Responses: []Response{object(404, "no")}},
		{Name: "range 416", Request: rng("bytes=20-24"), Responses: []Response{object(416, "no")}},
		{Name: "range no header", Request: rng("bytes=2-4"), Responses: []Response{object(206, "234")}},
		{Name: "range no size", Request: rng("bytes=2-4"), Responses: []Response{object(206, "234", "Content-Range", "bytes 2-4/*")}},
		{Name: "range no start", Request: rng("bytes=2-4"), Responses: []Response{object(206, "234", "Content-Range", "bytes x-4/10")}},

		{Name: "same etag", Request: map[string]string{"If-None-Match": "9e060c2800cc43095b8a1618"}, Responses: []Response{full}},
		{Name: "other etag", Request: map[string]string{"If-None-Match": "x"}, Responses: []Response{full}},
		{Name: "same date", Request: map[string]string{"If-Modified-Since": modified}, Responses: []Response{full}},
		{Name: "older date", Request: map[string]string{"If-Modified-Since": "Tue, 31 Dec 2024 10:20:30 GMT"}, Responses: []Response{full}},
	}

	config := storage.NewDefaultConfig()
	config.Endpoint = server.URL + "/storage/v1/"
	config.TestNoAuth = true
	st, err := storage.New(&config, &http.Transport{DisableCompression: true})
	check(err)

	run := func(st *storage.Storage, c *Case) {
		if c.Bucket == "" {
			c.Bucket = "bucket"
		}
		if c.Key == "" {
			c.Key = "object"
		}
		c.Headers = map[string]string{}
		c.Requests = []Request{}
		mu.Lock()
		current = c
		mu.Unlock()

		header := http.Header{}
		for name, value := range c.Request {
			header.Set(name, value)
		}
		// Go repeats a request until the context is done.
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		obj, err := st.GetObject(ctx, header, c.Bucket, c.Key, c.Query)
		if err != nil {
			c.Error = err.Error()
			return
		}
		c.Status = obj.Status
		for name := range obj.Headers {
			c.Headers[strings.ToLower(name)] = obj.Headers.Get(name)
		}
		if obj.Body != nil {
			data, err := io.ReadAll(obj.Body)
			c.Body = string(data)
			if err != nil {
				c.ReadError = err.Error()
			}
		}
	}
	for i := range cases {
		run(st, &cases[i])
	}

	// The exchange of a service account key.
	key, err := rsa.GenerateKey(rand.Reader, 2048)
	check(err)
	der, err := x509.MarshalPKCS8PrivateKey(key)
	check(err)

	type Token struct {
		Name     string `json:"name"`
		Header   any    `json:"header"`
		Claims   any    `json:"claims"`
		Form     string `json:"form"`
		Type     string `json:"content_type"`
		Requests int    `json:"requests"`
		Auth     string `json:"auth"`
		Quota    string `json:"quota"`
		NewError string `json:"new_error"`
		GetError string `json:"get_error"`
	}
	var token *Token
	tokenStatus, tokenBody := 200, ""
	tokens := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		check(r.ParseForm())
		token.Requests++
		token.Type = r.Header.Get("Content-Type")
		token.Form = r.PostForm.Get("grant_type")
		token.Header, token.Claims = decodeJWT(r.PostForm.Get("assertion"))
		w.Header().Set("Content-Type", "application/json")
		if tokenStatus == http.StatusTemporaryRedirect {
			w.Header().Set("Location", "/other")
		}
		w.WriteHeader(tokenStatus)
		io.WriteString(w, tokenBody)
	}))
	defer tokens.Close()

	account := func(change func(m map[string]any)) string {
		m := map[string]any{
			"type":           "service_account",
			"project_id":     "p",
			"private_key_id": "kid",
			"private_key":    string(pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der})),
			"client_email":   "a@example.com",
			"token_uri":      tokens.URL,
		}
		change(m)
		data, err := json.Marshal(m)
		check(err)
		return string(data)
	}
	same := func(map[string]any) {}
	raw := func(s string) string { return base64.RawURLEncoding.EncodeToString([]byte(s)) }
	idToken := func(jwt string) string {
		return `{"access_token":"T","expires_in":3600,"id_token":"` + jwt + `"}`
	}
	const good = `{"access_token":"T","token_type":"Bearer","expires_in":3600}`

	var exchanges []*Token
	for _, t := range []struct {
		name, key, body string
		status          int
	}{
		{"good", account(same), good, 200},
		{"no token type", account(same), `{"access_token":"T","expires_in":3600}`, 200},
		{"token error", account(same), `{"error":"invalid_grant","error_description":"d"}`, 400},
		{"token 500", account(same), `x`, 500},
		{"not json token", account(same), `x`, 200},
		{"pkcs1", account(func(m map[string]any) {
			m["private_key"] = string(pem.EncodeToMemory(&pem.Block{Type: "RSA PRIVATE KEY", Bytes: x509.MarshalPKCS1PrivateKey(key)}))
		}), good, 200},
		{"bad key", account(func(m map[string]any) { m["private_key"] = "x" }), good, 200},
		{"quota project", account(func(m map[string]any) { m["quota_project_id"] = "q" }), good, 200},
		{"universe", account(func(m map[string]any) { m["universe_domain"] = "example.com" }), good, 200},
		{"user", `{"type":"authorized_user","client_id":"a","client_secret":"b","refresh_token":"c"}`, good, 200},
		{"no type", account(func(m map[string]any) { delete(m, "type") }), good, 200},
		{"not json", "x", good, 200},
		{"redirect", account(same), "", 307},
		{"large answer", account(same), `{"pad":"` + strings.Repeat("x", 1<<20) + `","access_token":"T"}`, 200},
		{"id token of two parts", account(same), idToken("a.b"), 200},
		{"id token not base64", account(same), idToken("a.?.c"), 200},
		{"id token not json", account(same), idToken("a." + raw("x") + ".c"), 200},
		{"id token without claims", account(same), idToken("a..c"), 200},
		{"id token of other types", account(same), idToken("a." + raw(`{"aud":["a"]}`) + ".c"), 200},
		{"id token without expiry", account(same), idToken("a." + raw(`{}`) + ".c"), 200},
		{"id token expired", account(same), idToken("a." + raw(`{"exp":1}`) + ".c"), 200},
	} {
		token = &Token{Name: t.name}
		exchanges = append(exchanges, token)
		tokenStatus, tokenBody = t.status, t.body

		config := storage.NewDefaultConfig()
		config.Endpoint = server.URL
		config.Key = t.key
		st, err := storage.New(&config, &http.Transport{DisableCompression: true})
		if err != nil {
			token.NewError = err.Error()
			continue
		}
		c := Case{Responses: []Response{full}}
		run(st, &c)
		run(st, &c)
		token.GetError = strings.ReplaceAll(c.Error, server.URL, "SERVER")
		if len(c.Requests) > 0 {
			token.Auth = c.Requests[0].Auth
			token.Quota = c.Requests[0].Quota
		}
	}

	text := strings.NewReplacer(server.URL, "SERVER", url.QueryEscape(server.URL), "SERVER")
	for i := range cases {
		cases[i].Error = text.Replace(cases[i].Error)
		cases[i].ReadError = text.Replace(cases[i].ReadError)
	}
	for _, t := range exchanges {
		if m, ok := t.Claims.(map[string]any); ok {
			if m["aud"] == tokens.URL {
				m["aud"] = "TOKENS"
			}
			if iat, ok := m["iat"].(float64); ok {
				m["exp"] = m["exp"].(float64) - iat
				m["iat"] = 0
			}
		}
	}

	enc := json.NewEncoder(os.Stdout)
	enc.SetEscapeHTML(false)
	enc.SetIndent("", " ")
	check(enc.Encode(map[string]any{"cases": cases, "tokens": exchanges}))
}

func decodeJWT(jwt string) (header, claims any) {
	parts := strings.Split(jwt, ".")
	for i, out := range []any{&header, &claims} {
		data, err := base64.RawURLEncoding.DecodeString(parts[i])
		check(err)
		check(json.Unmarshal(data, out))
	}
	return header, claims
}
