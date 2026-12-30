# Built-in Tailscale

`libtailnet.so` puts Tailscale's userspace library (`tsnet`) inside the Android app, for the
[phone link](../../docs/phone-link.md). It makes connections to addresses in the user's own tailnet and nothing
else. It uses no `VpnService`, so another VPN can stay on. Nothing in the tailnet can connect to the phone.

| File | What it does |
| --- | --- |
| `jni.go` | The functions that `link/tailnet/Native.kt` calls |
| `node.go` | The node: start, sign in, state, a network change, sign out |
| `conns.go` | Connections. Only Tailscale addresses are dialled |
| `store.go` | What Tailscale keeps, in one file encrypted with a key from Android Keystore |
| `tags.txt` | The parts of Tailscale that are left out |
| `stub/` | An empty library for phones that are not `arm64-v8a`. They have the link at home only |

Logging to Tailscale's servers is off, and nothing is written to the phone's log. The port mapper is left out, so the
phone never asks a router to open a port.

## Build

You need Go 1.27.5, NDK 28.2.13676358 in `ANDROID_NDK_HOME`, and Bash. On Windows, Git Bash works.

```sh
android/tailnet/build.sh
```

The library goes to `out/`, which is not in the repository. It is built twice and compared, then checked against
`SHA256SUMS`. A release build of the app stops when a library is missing. Every build stops when one is not the one in
`SHA256SUMS`, or when another file lies in `out/`.

## Update Tailscale or Go

1. Change the version in `go.mod` or `build.sh`, then run `go mod tidy` and review `go.sum`.
2. Put the checksums from [go.dev/dl](https://go.dev/dl/) into `build.sh` for a new Go. Run `go vet .` and `go test .`,
   then `GO_ARCHIVE=FILE build.sh --record`, which writes `SHA256SUMS`. `FILE` is the archive your Go was unpacked from.
3. Run `python android/tailnet/licences.py`. It writes the licences that the app shows.
4. Run the [lab](../lab/README.md), which has a tailnet without an account.
