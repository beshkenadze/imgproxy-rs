# imgproxy-rs

imgproxy-rs is an unofficial Rust port of [imgproxy](https://github.com/imgproxy/imgproxy) 4.0.28.
It uses the same libvips as imgproxy.
The imgproxy authors do not support this project.

The Go sources of imgproxy 4.0.28 (commit `5fea4fb`) are the specification of the port.
The port aims to give the same result as imgproxy for the same configuration and the same request.
The section [Known differences](#known-differences) lists the exceptions.
The command `imgproxy version` shows `4.0.28`, which is the version of the ported sources.

## Run

```sh
docker run -p 8080:8080 ghcr.io/beshkenadze/imgproxy-rs:latest
```

The image is available for `linux/amd64` and `linux/arm64`.

| Tag | Contents |
|---|---|
| `latest` | The newest release |
| `v0.1.0` | One release |
| `v0.1` | The newest release of one minor version |
| `edge` | The newest commit on `main` |

The image has the layout of the imgproxy image:

- The binary is `/opt/imgproxy/bin/imgproxy`.
- The server listens on port 8080.
- The process runs as user 999.

## Configuration

Configure the server with the environment variables of imgproxy.
The [imgproxy documentation](https://docs.imgproxy.net) describes these variables and the URL format.

## Comparison with imgproxy

These checks compared the port with the Go code:

- The Rust tests include translations of the Go tests. CI runs more than 1000 Rust tests on `linux/amd64`.
- CI runs the Go `processing` tests at commit `5fea4fb` and keeps their 601 output images.
  The Rust tests compare their output with these images.
- A differential test sent 825 HTTP requests to the Go binary and to the Rust binary on macOS arm64.
  It compared the status, the headers and the body.
  It ignored four headers that change with each request: `Date`, `Expires`, `Server-Timing` and `X-Request-ID`.
  824 responses were the same, byte for byte.
  One response had IPTC records in a different sequence (see [Known differences](#known-differences)).
- A second test compared the exit code and the output of 134 command lines. It found no difference.

These items have no test against the real service:

- The cloud storages, the secret sources, the monitoring backends and the error reporters.
  Their tests use local servers that simulate the service.
- The `linux/amd64` image. No test started a container from it.

## Known differences

### Features that are not ported

The server does not start when a variable selects one of these features.
The error message gives the name of the variable.

- New Relic (`IMGPROXY_NEW_RELIC_KEY`).
- pprof (`IMGPROXY_PPROF_BIND`).
- Datadog, when `IMGPROXY_DATADOG_ENABLE` is on: runtime metrics, sampling rules, client statistics, partial flush, debug mode, OTLP export and AWS Lambda.
  The file `crates/monitoring-datadog/src/settings.rs` has the full list of variables.
- OpenTelemetry, when `IMGPROXY_OPEN_TELEMETRY_ENABLE` is on: `OTEL_METRIC_EXPORT_MAX_BATCH_SIZE` and the `OTEL_GO_X_*` variables.
- Google Cloud Storage: credentials of the types `external_account_authorized_user` and `gdch_service_account`.
- Azure Blob Storage: login with a client certificate, with a user name and password, or with Azure PowerShell.

### Behavior that is different

- **Sentry.** When `IMGPROXY_SENTRY_DSN` is malformed, the error message shows `xxxxx` instead of the keys.
  imgproxy shows the keys.
- **Error reporters.** The errors have the names of Rust types.
  Thus Sentry, Bugsnag, Honeybadger and Airbrake can put them in new groups.
- **Datadog.** The client does not send telemetry and does not use remote configuration.
- **Prometheus and OpenTelemetry.** The metrics of the Go runtime (`go_*`) are not available.
  Prometheus does not supply the protobuf format.
- **Azure Blob Storage.** The managed identity does not work in Cloud Shell, Azure Machine Learning and Service Fabric.
- **Memory.** On Linux, imgproxy calls `malloc_trim` at each `IMGPROXY_FREE_MEMORY_INTERVAL`. The port does not.
- **IPTC.** The port writes IPTC records in a fixed sequence. imgproxy writes them in a random sequence.
- **amd64.** A number near the limit of a 64-bit integer can give a different result on `linux/amd64`.
  An example is `rot:9223372036854775800`.
- **Incorrect configuration.** The port can refuse a value that imgproxy accepts.
  An example is a value of `OTEL_EXPORTER_OTLP_HEADERS` that is not ASCII.
  imgproxy starts with this value, but it cannot export data.

Malformed input can show more differences.
Examples are a duration that is too large for its type and an HTTP date with a time zone that is not GMT.

## Build

```sh
docker build -f docker/Dockerfile -t imgproxy-rs .
```

The release build used 4.2 GB of memory in one measurement.
A builder with 2 GB of memory made no progress for 20 minutes.

## Test

The tests run in the `toolchain` stage of `docker/Dockerfile`.
This stage has the libvips of imgproxy, Go and Rust.

1. Get the imgproxy sources at commit `5fea4fbeaaeb4674fd25f9539d4ee059e1d43ce2` with their submodules.
2. Set `IMGPROXY_GO_SRC` to the absolute path of these sources.
3. Build the toolchain image:

   ```sh
   docker build --target toolchain -t imgproxy-rs-toolchain -f docker/Dockerfile .
   ```

4. Make the reference images with the Go code:

   ```sh
   docker/toolchain-run.sh crates/processing/testdata/gen-go-reference.sh
   ```

5. Run the tests:

   ```sh
   docker/toolchain-run.sh cargo test --workspace --locked
   ```

CI does the same steps. See `.github/workflows/ci.yml`.

## Repository

| Path | Contents |
|---|---|
| `crates/` | One crate for each Go package. The crate `imgproxy-app` builds the binary. |
| `docker/` | The Dockerfile and the scripts of the image |
| `bench/` | The scripts and the request lists of the comparison with the Go binary |
| `CLAUDE.md` | The rules of the porting work |

The scripts in `bench/` and the file `env.sh` use the paths of the development machine.

## Releases

[release-please](https://github.com/googleapis/release-please) keeps a release pull request open.
When a maintainer merges this pull request, the workflow makes the tag, the GitHub release and the image tags.

## License

The license is Apache License 2.0, the same as imgproxy. See [LICENSE](LICENSE).
