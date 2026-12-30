# Phone link protocol, version 1

What the Android app and Local Charts on the PC say to each other. The design and its rules are in
[Phone link](phone-link.md). This page is the contract: a change to a message is made here first.

The protocol carries candles, their history, symbol search and the state of the feed. It has no
message for orders, accounts, positions, files, credentials or settings, and none may be added to
version 1.

## Reaching the PC

- One TCP port, the same on every address the PC serves. The PC picks it when the link is first
  turned on and keeps it. It is in the pairing code.
- The phone dials an address from the pairing code, or from the newest `routes` it was sent: the
  route that worked last first, then the others. On the home network it dials directly. Elsewhere it
  dials the PC's Tailscale address through its embedded `tsnet` node. Everything below is the same on
  both routes.
- **TLS 1.3, or 1.2 for Android 8 and 9**, ALPN `http/1.1`. The certificate is self-made. The phone
  accepts it only if SHA-256 of the whole leaf certificate (DER) equals the fingerprint in the pairing
  code. Host name, issuer and dates are not used. A different fingerprint ends the attempt before
  anything is sent. The certificate does not change when the PC's address does.
- No proxy, no redirects, no cookies, no cache.

## Pairing code

The QR code and the text to copy are the same ASCII string:

```text
LCP1.<secret>.<fingerprint>.<port>.<address>[,<address>...]
```

| Part | Form |
| --- | --- |
| `LCP1` | Fixed. Another prefix is a newer code: ask the user to update the app |
| `secret` | 32 random bytes, base64url without padding, 43 characters |
| `fingerprint` | 32 bytes, base64url without padding, 43 characters |
| `port` | Decimal, 1024 to 65535 |
| `address` | One to eight IPv4 or IPv6 addresses, without brackets or scope. The addresses come last because they contain dots: split on the first four dots only |

At most 512 characters; anything else is refused by the phone. The phone also refuses an address that
is not private (`10/8`, `172.16/12`, `192.168/16`, `fc00::/7`) or Tailscale (`100.64/10`,
`fd7a:115c:a1e0::/48`). It is not a link: there is no URL form.

The code works once and for five minutes, or a minute from the first request of a phone that comes at the
end of them. Making another, closing the page or closing the app ends it.

**The number to compare.** A code can be photographed, so having it is not enough: the user allows each new
phone on the PC, which shows its name and a number. The phone shows the same number from the moment it
sends the request, and not before, with the words to compare them. Somebody who has the code and sees the number earlier
could look for a key that gives the same one, and send it first. It is worked out on both sides from

```text
SHA-256( "LCP1" || SHA-256(the phone's key, 32 bytes) || the certificate's fingerprint, 32 bytes )
```

The first four bytes, read as a big-endian number, modulo 1,000,000, written as six digits with a space
in the middle: `012 345`. For a key of 32 bytes whose SHA-256 is 32 times `01`, and a fingerprint of 32 times
`02`, it is `479 496`.

**The phone's key.** Before it connects, the phone makes 32 random bytes with `SecureRandom` and saves
them encrypted under an Android Keystore key. The PC keeps only their SHA-256. Scanning a code from a
PC already paired (same fingerprint) keeps the key and replaces the port and addresses.

## The one request

```text
GET /link HTTP/1.1
Host: <address>:<port>
Upgrade: websocket
Connection: Upgrade
Sec-WebSocket-Version: 13
Sec-WebSocket-Key: <as RFC 6455>
Authorization: Bearer <the phone's key, base64url, 43 characters>
Link-Code: <secret>            only while pairing
Link-Name: <name>              only while pairing
```

`Link-Name` is what the PC lists the phone as: base64url without padding of 1 to 64 bytes of UTF-8. The PC
leaves out characters that are not seen or that turn the direction of the text.

| The PC holds | Result |
| --- | --- |
| This key, for a paired phone | `101`. A valid `Link-Code` sent with it is used up |
| Not this key, but `Link-Code` is the live code and there is room for another phone | Nothing is answered until the user decides. Allowed: the phone is saved, the code is used up, then `101`. Not allowed, or the code ends first: the refusal |
| Not this key, and the live code that another new phone has sent already | The refusal, for both. The code is used up |
| Anything else | The refusal |

The user has until the code ends: from one to five minutes after the phone's first request. The phone
waits 310 seconds for the answer to a pairing request and 10 seconds for any other.

If the answer to a pairing request is lost, send the same request again: the phone is then paired if
the user has allowed it, and goes on waiting if not.

**The refusal** is the same for every path, method, header, wrong key, used code, expired code, removed
phone, phone the user did not allow and full list: status `404`, no body, `Connection: close`. It names no
product. Too many connections or refusals from one address are closed without any answer, and so is the oldest connection
that has sent no request when all places are taken. A request with an `Origin`
header is always refused. Bytes that are not an HTTP request get an ordinary `400` or `431` with no body,
which names no product either. **While the link closes nobody is refused**: a request that comes then, and one that
waits to be allowed, find the connection closed without an answer.

To a phone that has verified the fingerprint, `404` means **this PC does not accept this phone**. It
stops retrying and asks the user to pair again. Every other failure is retried. The one answer has many causes, so
while pairing the phone names them all: not allowed, expired, used, or no room.

## Messages

Text WebSocket messages, each one JSON object with a string `type`. No compression, no binary
messages. Both sides ignore fields they do not know, and the phone ignores a `type` it does not know.

- **Times** are integers, milliseconds since 1970 UTC, by the PC's clock. Every message that carries
  `now` lets the phone work out the difference from its own clock; ages are computed with it.
- **`id` and `sub`** are integers from 1 to 2147483647 chosen by the phone. An `id` is not reused on a
  connection.
- **A `sub` names one chart** (symbol, interval and session) for as long as the connection lasts. `feed` and
  what is still under way say only the number, so it never becomes another chart's: a new chart takes a
  higher `sub` than any before it, and a `sub` that was let go of or refused is not used again. A `sub` in use
  may be subscribed to again for the same chart, to start over. Anything else is `bad_request` and ends what
  that `sub` had.
- **A candle** is `[t, open, high, low, close, volume]`. Prices are finite numbers. `volume` is `null`
  when IBKR sends none. For intervals below a day `t` is when the candle opens. From a day up `t` is
  00:00 UTC of the candle's trading date (the first date of a week or month), whatever the exchange's
  time zone, so the date is read in UTC.
- Lists of candles ascend by `t` with no repeats.

### Phone to PC

| `type` | Fields | Answer |
| --- | --- | --- |
| `hello` | `v`: array of versions the phone speaks, here `[1]`. `app`: the app's version, up to 32 characters | `welcome`, then `status`. Must be the first message, within 5 seconds |
| `subscribe` | `sub`; `feed`: `"IBKR"`; `symbol`: up to 128 characters; `interval`; `session`; optional `have`: `{"epoch", "rev"}` | `feed`, then `snapshot` or `update` |
| `unsubscribe` | `sub` | None. Messages for that `sub` already on their way are ignored |
| `history` | `id`, `sub`, `before`: the `t` of the oldest candle held, from 1900 to 2100 (-2208988800000 to 4102444800000) | `page` or `error` |
| `search` | `id`, `feed`: `"IBKR"`, `query`: 1 to 64 characters | One or two `results`, or `error` (this version of the PC always sends one). A newer search replaces one that is not answered yet, waiting or running, which gets `error` `superseded` at once |
| `ping` | `id` | `pong` at once. For a probe after a network change or a return to the app |

`interval` is one of `1m` `2m` `3m` `5m` `10m` `15m` `30m` `1h` `2h` `3h` `4h` `1d` `1w` `1M`.

`session` is one of:

| Value | Hours |
| --- | --- |
| `regular` | The exchange's regular session |
| `extended` | US shares: 04:00 to 20:00 New York |
| `23h` | US shares: 21:00 to 20:00 New York, what the exchanges themselves trade |
| `all` | US shares: the 24-hour day, every venue's nights included |
| `extended_days` | Candles of a day and longer that hold all of the exchanges' trading |

The PC uses the closest session the market has at that interval and says which in `snapshot`. A phone keeps `23h` and
`all` apart: they are other candles. A PC older than `23h` answers it with `bad_request`.

### PC to phone

| `type` | Fields |
| --- | --- |
| `welcome` | `v`: the version in use. `now`. `limits`: `{"subs", "history", "search", "message"}`, the numbers under [Limits](#limits). `port` and `routes`: as in `routes` |
| `routes` | `port`; `routes`: `[{"address", "kind"}]`, `kind` `lan` or `tailscale`. Sent when the PC's addresses change. It can be empty. Replaces the saved addresses of the kinds it has. The phone keeps the last ones of a kind that is missing for 30 days and tries them last: the PC may only have left that network for now |
| `status` | `gateway`, `since` (when it became so, or `null`), `now`. Sent on a change and every 10 seconds |
| `snapshot` | `sub`, `epoch`, `rev`, `reset`, `symbol`, `interval`, `session`, `zone`, `older`, `last`, `day`, `candles`, and what the market is: `ticker`, `name`, `exchange`, `currency`, `decimals` |
| `update` | `sub`, `epoch`, `from`, `rev`, `last`, `day`, `candles` |
| `feed` | `sub`, `state`, `last`, `open`, `delay_s`, `code`, `retry_ms` |
| `page` | `id`, `sub`, `candles` (all older than `before`), `end`: `true` when there is nothing older |
| `results` | `id`, `done`, `items`. When `done` is `false` a full list follows and replaces this one |
| `pong` | `id`, `now` |
| `error` | `id` or `sub` (whichever the request had, else neither), `code`, `retry_ms` or `null` |

An item of `results` is `{"symbol", "ticker", "name", "kind", "exchange", "currency", "expiry"}`.
`symbol` is what `subscribe` takes and is never shown. `kind` is one of `stock` `fund` `index` `future`
`continuous_future` `option` `forex` `crypto` `commodity` `cfd` `bond` `other`. `exchange`, `currency`
and `expiry` (`YYYY-MM-DD`) may be `null`. `name` is the name alone, with neither exchange nor currency in it.

In `snapshot` each of `ticker`, `name`, `exchange`, `currency` and `decimals` (how many a price of it is written with) is
left out while the PC does not know it. The PC may learn one after the candles have gone out: another `snapshot` with a
new `epoch` and `reset` `false` then says it.

`zone` is the IANA time zone of the exchange, for the labels of intraday candles.

`day`, in `snapshot` and in every `update`, is when the trading day of the newest candle opened: 18:00 in New York the
evening before for a future of Globex, 17:00 for a currency pair, the start of the session that is shown for a US share,
midnight for an exchange with hours within one date. The day's change is counted from the last candle before it. It is
left out from a day up, and where the PC does not know the exchange's day. An older PC
never sends it. Without it the phone counts from midnight in `zone` only for markets whose session lies within one date,
and shows no change for futures, currency pairs, commodities and an exchange that comes with `UTC`.

The PC never sends IBKR's own message text, which can name an account or an address. It sends codes and
the phone supplies the words.

## Candles without gaps or doubles

The PC keeps one state per market, interval and session, shared by its phones. `epoch` names that
state. `rev` rises by at least one whenever a candle in it changes or a new one opens.

- **`update`** holds every candle that changed after `from`, each as it is at `rev`. It is not a list of
  events: a candle that changed forty times is in it once.
- The phone replaces candles with the same `t` and appends newer ones, then holds `rev`. If `rev` is not
  above the one held, it ignores the message. If `epoch` differs or `from` is above the `rev` held, it
  sends `subscribe` again for that `sub` without `have`.
- **After a drop** the phone subscribes with `have` set to the last `epoch` and `rev` it applied. If the
  PC still holds them, the answer is an `update` from there, possibly with no candles. Otherwise it is a
  `snapshot`.
- **`snapshot`** replaces what the phone has. Older candles stay only when `reset` is `false` and the
  phone holds a candle with the `t` of the snapshot's first and the same open, high, low and close; those
  before it are kept. In every other case all are dropped: what lies between is unknown, or the prices
  were rewritten, as a split does. The PC may have forgotten what it sent before (it restarted, or nobody
  showed the chart for ten minutes), so it cannot always say so itself.
- `reset` is `true` when the PC found that IBKR rewrote earlier candles: some are gone or new, or most have
  other prices than before.
- `page` belongs to no `rev`. The phone adds the candles older than its oldest and ignores the page if its oldest
  candle is no longer the `before` it asked with: it has since replaced its candles, and the page may end before they begin. `older` in `snapshot` says whether to ask at all.
- `subscribe` for a `sub` in use starts that chart over: `feed`, then `snapshot` or `update`, by its `have`.
- A `subscribe` for a chart that ended in an `error` without `retry_ms` asks IBKR again. The phone gets `loading` and then the
  new answer, never the old one, also when it had let the chart go in the same moment or another phone still shows it.
- A `history` request gets no answer when its `sub` starts over or is let go of meanwhile. The phone stops waiting then.

## What is live

Three separate facts, shown separately:

1. **Connected to the PC**: the phone has received `welcome`, has a network and heard from the PC
   within the last 25 seconds. If the socket survives a network outage, the phone waits for a
   matching `pong` on the restored network before showing the connection as live. `status` comes every 10. After
   25 seconds nothing is shown as live, and the phone sends a `ping`. Only its `pong` ends the silence, because other
   messages may have waited in a phone that slept. After 40 the phone closes the connection and reconnects. Time that
   the phone slept counts.
2. **PC connected to Gateway**: `status.gateway`.

   | Value | Meaning |
   | --- | --- |
   | `unknown` | Not asked yet: no IBKR chart has been opened since Local Charts started |
   | `connected` | Gateway is running and connected to IBKR |
   | `closed` | Nothing answers on Gateway's port |
   | `signed_out` | Gateway is running but not connected to IBKR: signed out, restarting or its link is down |

3. **This chart**: `feed.state`, and `last`, when IBKR last sent something that its candles hold (`null` if
   not since it was opened): an update of its bars while the market is open, or a price that belongs to
   the newest candle. A price outside the hours that are shown, or for a candle that has not opened yet,
   does not count. `last` is when it reached the PC, not the exchange's time of the trade, and never later
   than `now`. Of a market that the account gets late no live price comes, and seldom an update: there `last` is
   when a read last brought another newest candle, and no later than `delay_s` after the end of that candle.
   The price at `last` was `delay_s` old when it came, so its age counts from `last` less `delay_s`, in every state.

   | `state` | Meaning | Show |
   | --- | --- | --- |
   | `loading` | No candles yet | Saved candles and their age |
   | `live` | Gateway is connected, the market is not known to be closed, `last` is at most 60 seconds ago, and the chart has a successful refresh since opening and since the last reconnect. A cached window returned after a failed refresh stays quiet, even if a new trade arrives | Live |
   | `delayed` | The account gets this market late, by `delay_s` seconds, and its candles go on: what `live` asks for, but `last` is at most 3 minutes ago, and the market was open `delay_s` ago | Delayed, never live |
   | `quiet` | Connected, but one of the others that `live` or `delayed` asks for is missing | Last price and its time. `open` says whether the market should be trading |
   | `taken` | IBKR says a competing session has the data | IBKR is not sending data here. Another session may be using it |
   | `gateway` | Gateway is not connected; see `status` | What `status` says, and the age |
   | `error` | `code` says why; the PC tries again by itself after `retry_ms` unless that is `null` | The reason. Candles stay |

**Only `live`, on a connection that passes the first test, is shown as live.** `open` is `true`, `false`
or `null` when the PC does not know. `delay_s` is `null` where the prices came live. `code` and `retry_ms` are `null` where they do not apply.
IBKR sends the same notice as `taken` during a long internet outage, so the words must not claim more.

`feed` is sent when `state`, `open` or `code` changes, and at most every 5 seconds when only `last` does.

## Codes

| `code` | Meaning | Where |
| --- | --- | --- |
| `unsupported_feed` | Not `IBKR` | subscribe, search |
| `unknown_symbol` | IBKR does not know it, or it is not a symbol | subscribe |
| `unsupported_interval` | Not offered for this market | subscribe |
| `not_subscribed` | The IBKR account has no market data permission for it | subscribe, history |
| `overnight_unavailable` | IBKR refused the night session. Offer `23h` after `all`, and `extended` | subscribe |
| `no_data` | IBKR has nothing for it | subscribe, history |
| `gateway_closed`, `gateway_signed_out`, `data_taken` | As `closed`, `signed_out` and `taken` above | history, search |
| `rate_limited` | IBKR or the PC asks for a pause; wait `retry_ms`. A chart then opens by itself | any |
| `busy` | The PC has no room for another chart: its own charts come first | subscribe |
| `too_many` | Over a limit of this page | subscribe, history |
| `superseded` | A newer search replaced it | search |
| `timeout` | No answer in time; asking again is fine | history, search |
| `bad_request` | A field is missing, out of range or of the wrong type, or `sub` is not subscribed or was another chart's | any |
| `unknown_type` | A message this version does not have | any |
| `failed` | Anything else | any |

For a subscription the code arrives in `feed` with state `error`. With `retry_ms` the `sub` stays in use and the
PC tries again by itself. Without it nothing more comes: send `unsubscribe`, and take a new `sub` to try
again. Everything else gets `error`. An unknown code is treated as `failed`.

## Closing

The PC closes with one of these codes and an empty reason.

| Code | Why | The phone |
| --- | --- | --- |
| 4001 | Local Charts is closing or the link was turned off | Shows that the PC cannot be reached; retries with backoff |
| 4002 | This phone was removed | Forgets nothing it saved, stops, asks to pair again |
| 4003 | The same phone connected again | Nothing: the newer connection is the one in use |
| 4004 | Not this protocol: a binary or oversized message, bad JSON, no `hello` in time, or too many messages | Retries with backoff |
| 4005 | No version in common | Asks to update. Does not retry until the app is opened again or the user asks |
| 4006 | Four phones are already connected | Retries with backoff |
| 4007 | The phone took too long to read | Retries at once, with `have` |
| 4008 | The PC left that network | Tries the other routes |

A lost connection has no code. Backoff: 1 second doubling to 60, each with up to 50% random added. A
connection resets it only after 30 seconds. In the background the phone closes with 1000.

## Limits

| Limit | Value | Beyond it |
| --- | --- | --- |
| Paired phones | 8 | The refusal |
| Connected phones | 4, one connection each | Close 4006 or 4003 |
| Charts subscribed per phone (`subs`) | 8 | `too_many` |
| Different charts for all phones | 16, fewer when the PC's own charts need the room | `busy` |
| Candles in a snapshot | 500, up to 1,000 as new ones open | |
| Candles in a page (`history`) | 1,000 | |
| New charts | 16 at once, then 12 a minute per phone, over all its connections. One that a phone showed in the last 30 seconds is free | `rate_limited` |
| Pages | One waiting per chart; 12 at once, then 12 a minute per phone, over all its connections | `too_many`, `rate_limited` |
| Search results (`search`) | 30 | Cut |
| Searches | One per phone, about one a second | `superseded` |
| Message from the phone (`message`) | 4,096 bytes | Close 4004 |
| Message from the PC | 262,144 bytes | |
| Messages from the phone, with pings and with pongs that answer no ping of the PC's | 30 at once, then 10 a second | Close 4004 |
| Updates | At most 4 a second per chart | Merged |
| TLS handshake, request headers | 5 seconds each; 4 connections that have not signed in per address, 16 per route | Closed |
| `history` and `search` | 60 seconds | `timeout` |

**More rows than `subs`.** A phone whose list shows more IBKR rows than it may subscribe to lets them take turns. All get
a first price as fast as the limits allow; then one row every 15 seconds gives its place to the one that waited longest and
keeps its last price with its time. The phone counts its new charts as the PC does and leaves four of them unused by lists,
for a chart the user opens.

**A slow phone.** The PC sends a WebSocket ping after each batch of updates and stops sending updates
while four are unanswered. Each ping carries another payload, and a pong answers that ping and all before it,
as RFC 6455 has it. What changed meanwhile goes out as one `update`. The phone answers a ping
when it has applied what came before it. The PC also
pings an idle connection every 15 seconds. It closes one from which nothing arrived for 45.

## An exchange

```json
> {"type":"hello","v":[1],"app":"2.0.0"}
< {"type":"welcome","v":1,"now":1798466400000,"limits":{"subs":8,"history":1000,"search":30,"message":4096},"port":31877,"routes":[{"address":"192.168.1.20","kind":"lan"}]}
< {"type":"status","gateway":"connected","since":1798460000000,"now":1798466400001}
> {"type":"subscribe","sub":1,"feed":"IBKR","symbol":"AAPL","interval":"5m","session":"extended"}
< {"type":"feed","sub":1,"state":"loading","last":null,"open":true,"delay_s":null,"code":null,"retry_ms":null}
< {"type":"snapshot","sub":1,"epoch":"5b1f09c2d47e8a30","rev":1,"reset":false,"symbol":"AAPL","interval":"5m","session":"extended","zone":"America/New_York","older":true,"last":1798466400900,"candles":[[1798466100000,270.1,270.4,270.0,270.3,18250],[1798466400000,270.3,270.35,270.28,270.31,900]]}
< {"type":"feed","sub":1,"state":"live","last":1798466400900,"open":true,"delay_s":null,"code":null,"retry_ms":null}
< {"type":"update","sub":1,"epoch":"5b1f09c2d47e8a30","from":1,"rev":4,"last":1798466401400,"candles":[[1798466400000,270.3,270.42,270.28,270.4,1500]]}
> {"type":"history","id":7,"sub":1,"before":1798466100000}
< {"type":"page","id":7,"sub":1,"candles":[[1798465800000,269.9,270.2,269.8,270.1,21400]],"end":false}
```

After a drop, on a new connection:

```json
> {"type":"subscribe","sub":1,"feed":"IBKR","symbol":"AAPL","interval":"5m","session":"extended","have":{"epoch":"5b1f09c2d47e8a30","rev":4}}
< {"type":"update","sub":1,"epoch":"5b1f09c2d47e8a30","from":4,"rev":9,"last":1798466520100,"candles":[[1798466400000,270.3,270.5,270.28,270.44,5100]]}
```

## Versions

A new optional field or code keeps version 1. A changed meaning, a removed field or a new required one
is version 2, offered in `hello`. The PC keeps speaking an old version for at least one release.
