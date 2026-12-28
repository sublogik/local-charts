# Where chart time goes

Each timer below starts at a specific operation. A chart can wait for a provider, restore settings from disk, replay studies and paint the result. Speedups on separate operations cannot be multiplied together.

## Eight charts on one Gateway

A local simulated Gateway sent 300 bars per request through the production IB API client. These are medians of seven runs per version on Windows. The slow connection adds 350 ms to each historical response. All the symbols and accounts are synthetic. The times end when the client has the requested bars, before the GPU presents the frame.

| Workload | Previous scheduler | 1.8 scheduler |
| --- | ---: | ---: |
| First daily chart, no added delay | 19.26 ms | 20.79 ms |
| All eight daily charts, different symbols | 3,170 ms | 89.44 ms |
| All eight, slow responses | 3,520 ms | 433.11 ms |
| Return to a cached chart | 0.094 ms | 0.093 ms |
| First change to a new five-minute series | 440.25 ms | 0.76 ms |
| First change, slow response | 440.27 ms | 351.28 ms |
| Eight panes sharing a single request, slow response | 450.50 ms | 351.62 ms |

The old scheduler made the eighth chart wait behind seven other requests. Independent charts now start together up to a shared limit. Requests for the same instrument, repeated windows and broker refusals have separate limits. The first chart still waits for the actual data. A 350 ms response cannot produce fresh bars in 25 ms.

A separate three-chart test with 19 studies and 36 outputs went from **909 ms to 23.54 ms** for prices and **2.74 s to 511 ms** for the complete batch. The interactive experience depends on the symbols, market hours, study configuration and actual Gateway load.

For an earlier view on the next launch, enable **Settings → Market Data → Interactive Brokers → Keep chart previews on this device**. A preview is labeled and expires. Only confirmed bars feed studies, alerts and trading.

## Eight 24-hour charts, daily to 30 minutes

Measured on December 28, 2026 against a real IB Gateway, with the debug test build, eight US stocks and the desk studies. One run each, so treat the numbers as an indication.

| | Before | After |
| --- | ---: | ---: |
| Slowest chart shows its candles | Six of eight failed after 15 s | **0.80 s** |
| Overnight candles are filled in | Not reached | 34 s |

IBKR answers the day session in under half a second. Its overnight venue answers a few requests at a time, from 3 to 34 seconds later. A 24-hour chart used to wait for both and gave up at 15 seconds. It now draws the day session first and replaces it once the nights arrive. Alerts wait for the complete series.

Studies still took 19 to 25 seconds. Two recently listed stocks held them up: IBKR takes 8 seconds or more to answer daily history that reaches back to their first years, or does not answer.

## 10WH (10x Win Hunt)

These are eight independent comparisons, ranked by the speedup on the named workload. Size rates the measured gain on that workload. Risk reflects the consequence of incorrect results and the scope of the code change. The timings describe local Windows test runs, with a mix of isolated optimized functions and application fixtures. Compare like workloads on the same machine.

| Rank | Timed work | Before | After | Gain | Size | Risk |
| ---: | --- | ---: | ---: | ---: | --- | --- |
| 1 | Validate 10,000 portfolio transactions on an empty ledger | 39.85 s | 14.17 ms | 2,812× | High | Medium |
| 2 | Commit a trim of 60 ticks out of five million in SQLite | 619.88 ms | 0.228 ms | 2,722× | High | Medium |
| 3 | Finish a 500-stock Massive refresh after account rejection | 60.127 s | 25.53 ms | 2,355× | High | Medium |
| 4 | Rebuild three years of daily history for 10,000 transactions | 1,709 ms | 7.59 ms | 225× | High | Medium |
| 5 | Recalculate time labels after a new bar, 5,000 one-second bars | 48.08 ms | 0.297 ms | 162× | High | Low |
| 6 | Restore 40 three-pane tabs with 200 saved layouts | 5.09 s | 40.47 ms | 126× | High | Medium |
| 7 | Read five Pine statistics on each of 80,000 bars with 39,999 closed trades | 7.75 s | 344 ms | 22.5× | Medium | Medium |
| 8 | Replay a 2,000-period Hull average over 5,000 bars | 529.54 ms | 26.83 ms | 19.7× | Medium | Medium |

### What the numbers include

- Import timing covers ledger validation. Parsing a CSV and saving the result take additional time. A backdated transaction still has to be checked against later sales. The history test uses 20 assets and 1,096 daily points.
- SQLite timing includes the commit. A deletion that removes the last known ingestion time can still require a scan. No database migration is needed.
- The rejected account test uses 25 ms simulated HTTP replies and a five-request-per-minute limit. One failed page replaces ten attempts. Successful refreshes and symbol-specific errors still process the remaining pages. No provider credentials are required.
- The time-axis number measures label selection and text measurement. The broader chart-card test in a Windows test build went from 58.96 ms to 3.28 ms on 5,000 one-second bars, and 1,079 ms to 38.81 ms on 99,990 bars. Both exclude display presentation.
- Layout restore ends before market requests and first paint. One tab with one layout took 0.876 ms before and 0.595 ms after. The larger improvement comes from reading the required layouts once.
- The Pine comparisons use matching outputs on a single logical CPU. A short 20-period Hull average improved from 18.08 to 16.55 ms. A strategy reading only net profit took 346 ms before and 330 ms after.

## Repeat the measurements

Use a disposable profile and synthetic data. Run the same fixture on both revisions, adding just the test harness to the older revision where needed. Keep the compiler profile and processor affinity the same. Compare several alternating runs and check result counts, plotted values and request counts before interpreting the timings. The application tests below also exercise the surrounding code, so the absolute numbers can differ from the isolated measurements above.

```sh
cargo test --locked --release -p local-charts --lib --features share-desktop -- offline_eight_ weekly_desk_over_simulated_gateway --ignored --nocapture --test-threads=1
cargo test --locked --release -p local-charts --lib --features share-desktop -- benchmark_portfolio_import measure_portfolio_history measure_saved_layout_restore time_axis_frame_cost --ignored --nocapture --test-threads=1
cargo test --locked -p local-charts --lib measure_refused_massive_watchlist -- --ignored --nocapture --test-threads=1
cargo run --locked --release -p local-charts-data-sqlite --example bench -- retention
cargo test --locked --release -p local-charts-pine --lib tests::bench::bench_workloads -- --ignored --nocapture --test-threads=1
```
