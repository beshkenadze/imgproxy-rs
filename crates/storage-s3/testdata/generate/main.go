// Writes the objects of the Go S3 encryption client and what the Go storage
// makes of them. S3 and KMS are fakes in this process. Run it offline in the
// imgproxy repository:
//
//	cd /Volumes/DATA/imgproxy && go run <this file> > <testdata>/go.json
package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"maps"
	"net/http"
	"net/http/httptest"
	"os"
	"regexp"
	"slices"
	"strings"

	"github.com/aws/amazon-s3-encryption-client-go/v4/algorithms"
	"github.com/aws/amazon-s3-encryption-client-go/v4/client"
	"github.com/aws/amazon-s3-encryption-client-go/v4/commitment"
	"github.com/aws/amazon-s3-encryption-client-go/v4/materials"
	"github.com/aws/aws-sdk-go-v2/aws"
	awsConfig "github.com/aws/aws-sdk-go-v2/config"
	"github.com/aws/aws-sdk-go-v2/service/kms"
	"github.com/aws/aws-sdk-go-v2/service/s3"

	storage "github.com/imgproxy/imgproxy/v4/storage/s3"
)

const plaintext = "the content of the object"

type Object struct {
	Status  int               `json:"status"`
	Headers map[string]string `json:"headers"`
	Body    []byte            `json:"body"`
}

type Result struct {
	Key       string            `json:"key"`
	Decrypt   bool              `json:"decrypt"`
	Status    int               `json:"status"`
	Headers   map[string]string `json:"headers"`
	Body      string            `json:"body"`
	Error     string            `json:"error"`
	ReadError string            `json:"read_error"`
}

// Go prints the addresses of the names.
var pointers = regexp.MustCompile("bucket=0x[0-9a-f]+; key=0x[0-9a-f]+;")

func fixPointers(text, key string) string {
	return pointers.ReplaceAllLiteralString(text, "bucket=bucket; key="+key+";")
}

var objects = map[string]Object{}

func check(err error) {
	if err != nil {
		panic(err)
	}
}

func serveS3(w http.ResponseWriter, r *http.Request) {
	key := strings.TrimPrefix(r.URL.Path, "/bucket/")

	if r.Method == http.MethodPut {
		body, err := io.ReadAll(r.Body)
		check(err)
		headers := map[string]string{"Content-Type": "text/plain"}
		for name := range r.Header {
			if strings.HasPrefix(name, "X-Amz-Meta-") {
				headers[strings.ToLower(name)] = r.Header.Get(name)
			}
		}
		objects[key] = Object{200, headers, body}
		return
	}

	object, ok := objects[key]
	if !ok {
		object = objects["missing"]
	}
	for name, value := range object.Headers {
		w.Header().Set(name, value)
	}
	w.Header().Set("X-Amz-Request-Id", "REQ")
	w.Header().Set("X-Amz-Id-2", "HOST")
	w.WriteHeader(object.Status)
	w.Write(object.Body)
}

// The wrapped key is the encryption context, so the fake keeps no state.
func serveKMS(w http.ResponseWriter, r *http.Request) {
	var req struct {
		CiphertextBlob    []byte
		EncryptionContext map[string]string
	}
	check(json.NewDecoder(r.Body).Decode(&req))
	wrapped, err := json.Marshal(req.EncryptionContext)
	check(err)

	w.Header().Set("Content-Type", "application/x-amz-json-1.1")
	w.Header().Set("X-Amzn-Requestid", "KMSREQ")

	if strings.HasSuffix(r.Header.Get("X-Amz-Target"), ".Decrypt") && !bytes.Equal(wrapped, req.CiphertextBlob) {
		w.WriteHeader(400)
		io.WriteString(w, `{"__type":"InvalidCiphertextException","message":"wrong context"}`)
		return
	}

	check(json.NewEncoder(w).Encode(map[string]any{
		"CiphertextBlob": wrapped,
		"KeyId":          "key",
		"Plaintext":      bytes.Repeat([]byte{7}, 32),
	}))
}

func errorObject(status int, code, message string) Object {
	return Object{status, map[string]string{"Content-Type": "application/xml"}, []byte(
		"<?xml version=\"1.0\"?><Error><Code>" + code + "</Code><Message>" + message + "</Message></Error>",
	)}
}

// Adds a changed copy of an object.
func change(from, to string, fn func(o *Object)) {
	o := objects[from]
	o.Headers = maps.Clone(o.Headers)
	o.Body = bytes.Clone(o.Body)
	fn(&o)
	objects[to] = o
}

func set(name, value string) func(o *Object) {
	return func(o *Object) { o.Headers["x-amz-meta-"+name] = value }
}

// Copies the object and adds a field to its instruction file.
func addInstruction(from, to, field string) {
	change(from, to, func(*Object) {})
	data := strings.TrimSuffix(string(objects[from+".instruction"].Body), "}")
	objects[to+".instruction"] = Object{200, map[string]string{}, []byte(data + "," + field + "}")}
}

// Moves the metadata to an instruction file, except the names in keep.
func toInstructions(from, to string, keep ...string) {
	values := map[string]string{}
	change(from, to, func(o *Object) {
		for name, value := range o.Headers {
			short, ok := strings.CutPrefix(name, "x-amz-meta-")
			if !ok || strings.Contains(" "+strings.Join(keep, " ")+" ", " "+short+" ") {
				continue
			}
			values[short] = value
			delete(o.Headers, name)
		}
	})
	data, err := json.Marshal(values)
	check(err)
	objects[to+".instruction"] = Object{200, map[string]string{}, data}
}

func main() {
	s3Server := httptest.NewServer(http.HandlerFunc(serveS3))
	defer s3Server.Close()
	kmsServer := httptest.NewServer(http.HandlerFunc(serveKMS))
	defer kmsServer.Close()

	for name, value := range map[string]string{
		"AWS_CONFIG_FILE":             "/nonexistent/config",
		"AWS_SHARED_CREDENTIALS_FILE": "/nonexistent/credentials",
		"AWS_ACCESS_KEY_ID":           "TEST",
		"AWS_SECRET_ACCESS_KEY":       "TEST",
		"AWS_REGION":                  "us-east-1",
		"AWS_ENDPOINT_URL_S3":         s3Server.URL,
		"AWS_ENDPOINT_URL_KMS":        kmsServer.URL,
	} {
		check(os.Setenv(name, value))
	}

	ctx := context.Background()
	conf, err := awsConfig.LoadDefaultConfig(ctx)
	check(err)

	put := func(key string, ec map[string]string, optFns ...func(*client.EncryptionClientOptions)) {
		cmm, err := materials.NewCryptographicMaterialsManager(
			materials.NewKmsKeyring(kms.NewFromConfig(conf), "key"),
		)
		check(err)
		s3Client := s3.NewFromConfig(conf, func(o *s3.Options) {
			o.UsePathStyle = true
			o.RequestChecksumCalculation = aws.RequestChecksumCalculationWhenRequired
		})
		c, err := client.New(s3Client, cmm, optFns...)
		check(err)
		_, err = c.PutObject(context.WithValue(ctx, client.EncryptionContext, ec), &s3.PutObjectInput{
			Bucket: aws.String("bucket"),
			Key:    aws.String(key),
			Body:   strings.NewReader(plaintext),
		})
		check(err)
	}

	put("v3", map[string]string{"a": "b"})
	put("v2", map[string]string{"a": "b"}, func(o *client.EncryptionClientOptions) {
		o.CommitmentPolicy = commitment.FORBID_ENCRYPT_ALLOW_DECRYPT
		o.EncryptionAlgorithmSuite = algorithms.AlgAES256GCMIV12Tag16NoKDF
	})

	flip := func(o *Object) { o.Body[0] ^= 1 }
	change("v3", "v3-tampered", flip)
	change("v2", "v2-tampered", flip)
	change("v3", "v3-commitment", set("x-amz-d", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=="))
	change("v3", "v3-message-id", set("x-amz-i", "AAAA"))
	change("v3", "v3-base64", set("x-amz-i", "?"))
	change("v3", "v3-rsa", set("x-amz-w", "22"))
	change("v3", "v3-wrapping", set("x-amz-w", "99"))
	change("v3", "v3-context", set("x-amz-t", `{"a":"c","aws:x-amz-cek-alg":"115"}`))
	change("v3", "v3-no-algorithm", set("x-amz-t", `{"a":"b"}`))
	change("v3", "v3-other-algorithm", set("x-amz-t", `{"aws:x-amz-cek-alg":"x"}`))
	change("v3", "v3-and-v2", set("x-amz-key-v2", "AAAA"))
	change("v2", "v2-nonce", set("x-amz-iv", "AAAA"))
	change("v2", "v2-kms", set("x-amz-wrap-alg", "kms"))
	change("v2", "v2-no-wrapping", set("x-amz-wrap-alg", ""))
	change("v2", "v2-cbc", set("x-amz-cek-alg", "AES/CBC/PKCS5Padding"))
	change("v2", "v2-ctr", set("x-amz-cek-alg", "AES/CTR/NoPadding"))
	change("v2", "v2-unknown", set("x-amz-cek-alg", "x"))
	change("v2", "v2-empty", set("x-amz-cek-alg", ""))
	change("v2", "v2-partial", func(o *Object) {
		o.Status = 206
		o.Headers["Content-Range"] = "bytes 0-40/41"
	})

	// é in the context: as S3 returns it, a word and the bytes read as Latin-1.
	nonASCII := `{"a":"é","aws:x-amz-cek-alg":"AES/GCM/NoPadding"}`
	latin1 := strings.ReplaceAll(nonASCII, "é", "\u00c3\u00a9")
	wrapped := func(o *Object) {
		// The fake KMS compares the wrapped key with the context.
		set("x-amz-key-v2", "eyJhIjoiw6kiLCJhd3M6eC1hbXotY2VrLWFsZyI6IkFFUy9HQ00vTm9QYWRkaW5nIn0=")(o)
	}
	change("v2", "v2-latin1", func(o *Object) { wrapped(o); set("x-amz-matdesc", latin1)(o) })
	change("v2", "v2-word", func(o *Object) {
		wrapped(o)
		set("x-amz-matdesc", "=?UTF-8?Q?"+strings.ReplaceAll(latin1, "\u00c3\u00a9", "=C3=83=C2=A9")+"?=")(o)
	})

	toInstructions("v3", "v3-instructions", "x-amz-c", "x-amz-d", "x-amz-i")
	toInstructions("v3", "v3-all-in-instructions")
	toInstructions("v2", "v2-instructions")
	for suffix, field := range map[string]string{
		"tag-true": `"x-amz-tag-len":true`, "tag-number": `"x-amz-tag-len":128`,
		"tag-null": `"x-amz-tag-len":null`, "tag-float": `"x-amz-tag-len":1.5`,
		"tag-exponent": `"x-amz-tag-len":1e2`, "tag-text": `"X-Amz-Tag-Len":"any"`,
		"length-list": `"x-amz-unencrypted-content-length":[]`,
		"length-big":  `"x-amz-unencrypted-content-length":9223372036854775808`,
		"iv-number":   `"x-amz-iv":5`, "iv-object": `"x-amz-iv":{}`,
		"unknown-true": `"other":true`,
	} {
		addInstruction("v2-instructions", "v2-"+suffix, field)
	}

	objects["v1"] = Object{200, map[string]string{"x-amz-meta-x-amz-key": "AAAA", "x-amz-meta-x-amz-iv": "AAAA"}, []byte("x")}
	objects["plain"] = Object{200, map[string]string{"Content-Type": "text/plain"}, []byte(plaintext)}

	objects["missing"] = errorObject(404, "NoSuchKey", "no key")
	objects["no-bucket"] = errorObject(404, "NoSuchBucket", "no bucket")
	objects["archived"] = errorObject(403, "InvalidObjectState", "archived")
	objects["not-modified"] = Object{304, map[string]string{}, nil}
	objects["forbidden"] = Object{403, map[string]string{}, nil}
	objects["no-code"] = errorObject(400, "", "text only")
	objects["not-xml"] = Object{400, map[string]string{}, []byte("text")}
	objects["unavailable"] = Object{503, map[string]string{}, nil}
	objects["slow-down"] = errorObject(503, "SlowDown", "slower")
	objects["expired"] = errorObject(400, "ExpiredToken", "expired")
	objects["redirect"] = errorObject(301, "PermanentRedirect", "elsewhere")

	var results []Result
	for _, decrypt := range []bool{false, true} {
		config := storage.NewDefaultConfig()
		config.Endpoint = s3Server.URL
		config.DecryptionClientEnabled = decrypt
		st, err := storage.New(&config, &http.Transport{})
		check(err)

		for _, key := range slices.Sorted(maps.Keys(objects)) {
			isError := objects[key].Status >= 300
			if strings.HasSuffix(key, ".instruction") || (!decrypt && !isError && key != "plain") {
				continue
			}

			res := Result{Key: key, Decrypt: decrypt, Headers: map[string]string{}}
			obj, err := st.GetObject(ctx, http.Header{}, "bucket", key, "")
			if err != nil {
				res.Error = fixPointers(err.Error(), key)
				results = append(results, res)
				continue
			}

			res.Status = obj.Status
			for name := range obj.Headers {
				res.Headers[strings.ToLower(name)] = obj.Headers.Get(name)
			}
			if obj.Body != nil {
				data, err := io.ReadAll(obj.Body)
				res.Body = fixPointers(string(data), key)
				if err != nil {
					res.ReadError = err.Error()
				}
			}
			results = append(results, res)
		}
	}

	enc := json.NewEncoder(os.Stdout)
	enc.SetIndent("", " ")
	check(enc.Encode(map[string]any{"objects": objects, "results": results}))
}
