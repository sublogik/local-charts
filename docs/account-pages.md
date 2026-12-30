# The IBKR account pages

Positions, Orders, Trades and Balances of the person's own Interactive Brokers account, each a tab.
They **only read**. Nothing in this code can send, change or cancel an order.

## Where things are

| Part | Holds |
| --- | --- |
| `src/trading/ibkr/` | The typed port and its rules, with no `ibapi` type and no I/O: `port` (`AccountReader`), `contract` (`ContractId`, and which chart a contract is), `event`, `book` (merging what comes in), `snapshot` (states and what the pages read), `balances`, `standing` (live or paper), `gap` (what changed unseen), `flex` (reading a report) |
| `src/service/wiring/gateway_trading/` | The connection, client id 4321. `door` is the list of questions as traits, `client` the only file with an `ibapi` client, `session` the order in which things are read and the states |
| `src/service/flex/` | The Flex Web Service: one pinned host, its pace, the token in the secret store |
| `src/store/trade/` | The `trade_execution` and `trade_covered` tables |
| `src/host/account/` | `AccountHost`: what the pages draw, what is written down, Flex each morning |
| `src/ui/account/` | The pages, their bar, bands and settings |

`gateway_trading::tests::source` reads the source of the port and the connection: no order-sending
call may be named, and only `client.rs` may name an `ibapi` client.
`host::broker::tests::nothing_that_scripts_or_agents_reach_can_see_an_account` keeps scripts, alerts,
MCP, Doji and the phone link away from all of it.

## States

`Off`, `Connecting`, `Confirming`, `Ready`, `ReadOnly(reason)`, `Lost(reason)`. After any loss the
client is dropped and a **new** one reads everything again; `ibapi`'s own reconnect is off. Each
connection has a generation, and news of an older generation is ignored. A page never shows an empty
list for "not known": during a loss the last lists stay, dimmed, with the time they were confirmed.

Read in this order: notices, account list, API settings, live order events, open orders, completed
orders, positions, executions, account values. Events heard while a list is being read count over the
list's older answer.

An open order is always described whole, so what its newest description leaves out was taken off it.
Only its numbers and its fills are kept from before. A finished order comes back without some of its
details, and those are filled in.

When the program loses its link to IBKR, the connection stays only for the notice that says it is
back; its streams end one by one meanwhile. In every other loss the socket closes first, because each
stream that ends on an open one sends its cancel at once.

**IBKR account** appears when the account reader is enabled and a program was found
(`host::account::is_offered`). The rail, **All tools** and the toolbar share one page menu. The toolbar
shows it when the rail is hidden or the entry unpinned. The Settings switch stays available after you
turn the reader off or when accounts are already known (`AccountHost::inputs`). With the reader off
there is no thread and no connection.

## Whose account

IBKR does not say whether an account is paper. The person answers once per account, with two equal
buttons and none chosen beforehand (a DU number is only a hint). Until then the account is read only
and its trades are written nowhere. Live and paper accounts never stand on one page together.

After an outage, positions and orders are compared with what was last seen and with the trades since.
What no trade explains is shown twice before it is believed, then as a band until the person accepts
it or a Flex report explains it. Time not watched past the program's midnight leaves a note on Trades
until a report covers it.

## Trades

A trade is keyed by standing, account, the base of its execution id and its revision (`xxx.01`,
`.02` after a correction). The highest revision shows; earlier ones are kept. Gateway and Flex rows
of one execution become one row: the time from the program, cost and result from the report.

**Flex**: an Activity Flex Query (section Trades, Executions, XML, `yyyyMMdd`). The first time it
fetches this year and the four before it in pieces of at most 365 days, then each morning after 6:00
New York time the last seven days, and an hour after a failure again. A downloaded report file can be
opened too. Days count as fetched only when every trade of theirs was taken in: with an account nobody
has called live or paper everything is asked for again, and with unreadable trades the same days are.

## Amounts

- Only the currency IBKR names is written. `reqPnLSingle` names none, and IBKR's documentation does
  not say which it is: `Position::results_in` works it out from quantity, cost, value and exchange
  rate. Where it cannot, the amount has no currency and a hover says why.
- A results stream can start with zeros. Zeros that would replace something else are believed once they
  have stood for 5 seconds (`Book::believe_blanks`); until then the figures before them stay, with
  their time.
- Results carry the quantity they were worked out for. While it is not the one held, the worth and the
  open result are left out (`Position::results_now`).
- The word "Snapshot" stays while any figure in sight is from before the page came into sight.
- A position sold off while connected stays that day, New York time, at 0 with its result. The program
  is not known to list those closed before the connection began, so after a restart they are only on
  Trades.
- A total over accounts is a dash until every account has answered. Margin and buying power are never
  added over accounts.
- `text::Mask` is the privacy eye. Every amount, quantity, account number and submitter passes through
  it, and a test draws all pages with it on. In IBKR's own sentences (`Mask::sentence`) every word with a
  digit is covered, because a refusal names net worth and margin. Prices and percentages stay. Copying is off meanwhile.

## Pace

The program takes 50 messages a second from all its clients. Market data keeps to 35 and the account
connection to 12, 8 of them at most for streams of figures (`wiring::message_rate`). `ibapi` lets a
cancel out at once and makes the next request wait on its thread, so its limiter is not enough: the
session itself opens or closes one stream at a time (`rounds::Pace`), lists and events in between.

Results of positions are followed 40 at a time, only while a Positions page is drawn: rows on screen
always, in every window, and the rest for 20 seconds or more each, whoever has waited longest first.
A page out of sight asks for nothing, and its streams end within a few seconds.

## Not checked against a real program

Everything here was built from recorded `ibapi` values. Check on the stand-in Gateway and then on a
paper account: the order of the lists, 1100/1101/1102, a second connection with id 4321, a bound
order placed by hand in TWS (Master client id empty and set), a week of executions, corrections, the
currency of `reqPnLSingle`, the average cost of options and futures, zeros at the start of a reopened
results stream of a position, more than 80 positions, a refusal whose reason names amounts, and
whether a new connection lists positions closed that day.
