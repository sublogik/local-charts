# Company figures in Pine

Use a supported US stock chart. Keep its existing price feed. Under Settings ▸
Market Data, connect Alpaca so the service can verify the issuer, then enter
a contact email for SEC EDGAR. [Company data setup](fundamentals.md) describes
the identity check and the independent price feed.

```pine
//@version=6
indicator("Reported revenue")
revenue = request.financial(syminfo.tickerid, "TOTAL_REVENUE", "TTM")
plot(revenue)
```

## Available figures

The app reads the company's published SEC figures. Coverage depends on which
concepts the issuer reports and which periods are available. The accounting
period is independent of the chart interval.

| Period | Meaning |
| --- | --- |
| `FQ` | Fiscal quarter |
| `FH` | Fiscal half year |
| `FY` | Fiscal year |
| `TTM` | Trailing twelve months ending with a fiscal quarter |

Use a balance sheet period such as `FQ` for shares, assets, debt and equity.
A sum of four quarterly balance sheets would have no financial meaning.
The adapter accepts the pinned fundamentals library's Pine IDs. Examples include
`TOTAL_SHARES_OUTSTANDING`, `FREE_CASH_FLOW`, `FREE_CASH_FLOW_MARGIN`,
`TOTAL_REVENUE`, `EARNINGS_PER_SHARE_DILUTED`, `BOOK_VALUE_PER_SHARE`,
`TOTAL_DEBT`, `SHRHLDRS_EQUITY` (also `TOTAL_EQUITY`),
`TOTAL_CURRENT_ASSETS`, `TOTAL_CURRENT_LIABILITIES` and `NET_INCOME`.
The margin is expressed in percent. Free cash flow is operating cash flow
less capital expenditures. It cannot stand in for free cash flow to the firm.

`syminfo.shares_outstanding_total` reads the available quarterly reported
share count. Neither the US SEC snapshot nor the corporate actions feed
supplies tradable float. `syminfo.shares_outstanding_float` and
`FLOAT_SHARES_OUTSTANDING` remain `na`.
`syminfo.industry` uses the current SEC industry description. The SEC snapshot
has no dated industry history, so the description appears only from the time
the snapshot became available.

### Price multiples

Local extensions `PE_RATIO` and `PS_RATIO` take `TTM`. `PB_RATIO` takes
`FQ`. They use the standard chart's close and the reported diluted earnings
per share, revenue per share or book value per share. The app requires the
same currency, a positive denominator, ordinary shares, known filings and
split history, with no split in the comparison interval. Sales and shares
must end in the same fiscal period. It withholds multiples before that share
basis is verified. An issuer with depositary receipts or an unavailable
split history can still have statement data.

## Availability and timing

- The script reads only its own verified company. Other symbols, unsupported
  nested contexts, unknown fields, incompatible currency and missing inputs
  yield `na`. The runtime does no currency conversion or company lookup for
  symbols supplied as script arguments.
- Historical bars use the information public at the bar's opening time. A
  release during a closed session first appears on the next applicable bar.
  A forming bar on a standard chart can see information published up to its
  market clock, accounting for a feed delay, capped at the bar boundary.
- The filing publication timestamp governs availability. In particular,
  earnings announcement markers can precede a filed financial statement.
  The earliest and latest version available from the provider keep their
  own publication times. The provider does not supply every intermediate
  restatement. A revision to an old period cannot displace an already
  published newer fiscal period.
- `barmerge.gaps_off` carries a published value forward. With
  `barmerge.gaps_on` the value appears on a new publication. Calculations
  that need several filings inherit the latest required publication time.
- An absent, loading or unsupported snapshot leaves the script with `na`.
  Report missing values explicitly in scripts instead of replacing them
  with zero. Configuration and cached snapshots stay with this computer.

## Implementation

`SecurityDataProvider::financials` returns a reference to a read-only,
per-instrument `Financials` snapshot. The host is responsible for verifying
the symbol, supplying the snapshot to a new execution and refreshing it
when the data changes. `host/pine/financial.rs` lazily builds a sorted
publication index once per metric and fiscal period. Each bar performs a
binary search over the in-memory index. Script execution issues no network
requests and reads no files to resolve company figures.
