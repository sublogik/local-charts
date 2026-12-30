# The phone link's lab

The PC's real link server with made-up candles, for the app's instrumented tests on an emulator. Nothing reaches
IBKR, Tailscale or any account. Every program here listens on 127.0.0.1 only, which an emulator reaches as
`10.0.2.2`.

| Program | Start | Ports |
| --- | --- | --- |
| The PC | `bash lab.sh DIR` | Link 31877, commands 31900 |
| A slow or broken line | `python slow.py` | 31880, commands 31881 |
| A tailnet with its own control server and relay | `tailnet/build.sh FILE`, then `FILE -dir DIR` | 18080, 18443, 13478 |

`DIR` is a scratch folder outside the repository. The launcher keeps its build, profile and cache there.
The desktop fixture in `src/link/tests/lab.rs` compiles with the link tests and uses the same feed
interfaces as the app. Run `cargo test --locked -p local-charts --features share-desktop --lib phone_lab_serves` for a quick
offline check. The interactive server requires `LC_LAB_RUN=1`, which the launcher sets.

Build the tailnet with `tailnet/build.sh` only. The unchanged Tailscale library opens ports on every network, and
Windows then adds firewall rules for the program.

The library for the emulator is `android/tailnet/build.sh --lab LIB`. Then, from `android`:

```sh
gradle -PtailnetLab=LIB -Pandroid.testInstrumentationRunnerArguments.lab=yes :app:connectedDebugAndroidTest
```

Without that argument, or without the lab, `LinkLabTest` and `TailscaleLabTest` are skipped. Use one emulator at a time:
the lab has one state. To open the app itself against the lab's tailnet,
write `http://10.0.2.2:18080` to `files/tailscale-server` of the debug app. A release build does not read it.
