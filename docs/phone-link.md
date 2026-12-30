# Phone link: live prices from the PC

Both sides are built for 2.0 (see [In the code](#in-the-code)). What they say to each other is in
[Phone link protocol](phone-link-protocol.md).

The phone shows IBKR charts by reading them from Local Charts on the user's own PC. It is optional
and off until the user turns it on. Without it the phone still has Yahoo Finance and Binance.

## Rules

1. **Only the PC talks to IBKR.** One Gateway, one login, one IP address. The Android app holds no
   IBKR host, port, login or client code, and has no setting for one.
2. **One owner.** The link serves devices the owner paired on that PC. There is no guest access, no
   sharing link and no public address. Another person who installs Local Charts links their own PC.
3. **Prices only.** The link answers for candles, their history and symbol search. It has no route to
   orders, accounts, positions, credentials, files or settings.
4. **Never pretend.** A price is shown as live only while the PC says its Gateway is connected and
   updates are arriving. Otherwise the phone says what is wrong and how old the last price is.
5. **Nothing personal in the app or installer.** Addresses, keys and device names stay on the devices.

## Route

The PC listens only while the link is on, on the networks the user picked: the home network and, if
installed, Tailscale. The phone reaches it directly on the same network, or through its embedded `tsnet`
node from anywhere else. It tries the route that worked last, then the others. Neither side asks a router to open a port:
the part of Tailscale that does is left out of the phone's library. Where two strict routers face each other, Tailscale
then more often passes the data on through its own servers, which is slower.

- **One listener per address**, never `0.0.0.0`. The PC looks at its addresses again every few seconds
  and after waking, and at once when Windows says that a network changed, and opens or closes listeners to
  match. When Windows does not answer within three seconds, nothing is served until it does.
- **A home network** is a wired or Wi-Fi adapter with a private address, on a network Windows marks
  Private. The choice belongs to that network, not to the adapter, so another Wi-Fi is not served until
  the user picks it. A network marked Public, or one whose mark cannot be read, is never served.
- **Tailscale** is an address in Tailscale's ranges on Tailscale's own adapter. Both must match, because
  some internet providers hand out the same range. Other VPN and virtual adapters are not offered.
- **The other end is checked too**: a connection must come from the same local network or from a
  Tailscale address. What the network says of its own size is never believed beyond its private range.

**The phone needs no Tailscale app.** Android and iOS run one VPN app at a time, and someone who
travels often needs that place for their own VPN. So the Android app joins the user's tailnet itself
with Tailscale's userspace library (`tsnet`), which takes no `VpnService`. Another VPN stays on and
carries this connection like any other. The user signs in to their own Tailscale account on
Tailscale's page; the app never sees the password, and the node key stays on the phone. At home on
the same network none of this is used. The PC runs the ordinary Tailscale app.

The library is Go code built from a pinned version in [our own build](../android/tailnet/README.md), never a
binary from elsewhere. It is for `arm64-v8a`; other phones have the link at home only. It runs while the user signs in,
and after that only while the link to a PC with a Tailscale address is in use. A chart of another source does not start
it, and it stops together with the link. A start that ends the app twice in a row is not tried a third time until the
user asks.

The connection is TLS with a certificate the PC makes for itself. Pairing hands its fingerprint to
the phone, which accepts no other. The certificate names no product, its name and dates are made up on each PC, and it
stays the same when the PC's address changes. TLS 1.2 is allowed beside 1.3, for Android 8 and 9. This needs no Tailscale HTTPS
certificate, so no machine name is published in a public certificate log, and it protects the home
network route equally.

**Windows Firewall** blocks incoming connections until something allows them. The installer runs without
administrator rights and cannot add a rule, and the app never changes the firewall by itself. Turning
the link on usually makes Windows ask, once. Declining there leaves a rule that blocks the phone. The page
says so before the listener opens and shows how to allow just this port from the local network. Tailscale
normally allows its own addresses. A rule that blocks the app wins over that. An older rule can also
allow Local Charts on public networks, which is why the app checks the network itself.

Why not the others:

- **A hosted relay** (T3 Connect's approach) needs accounts, a service to run and someone to run it.
- **Cloudflare Tunnel** gives the PC an internet-facing address, which rule 2 excludes.

## Pairing

1. On the PC, the user turns the link on and chooses to add a phone. The PC shows a QR code and the
   same code as text. It works once and expires after five minutes.
2. The code carries the PC's addresses and port, the certificate fingerprint and a one-time secret.
3. The phone makes a key of its own, kept encrypted under Android's Keystore, and presents it with the
   secret. The PC stores only that key's hash. Making the key on the phone means a lost answer cannot
   use up the code and leave the phone with nothing.
4. The PC asks before it adds the phone: it shows the phone's name and a number, and the phone shows the same
   number, once its request is on its way. The user allows it only if they match. Somebody who photographed the code, or saw it on a shared
   screen, can be first with it, and shows another number. When two phones send one code, neither gets in.
5. The PC lists its paired phones with when each last connected. Removing one closes its connection
   at once and refuses it from then on, even when that cannot be saved: the page then says so and it is
   tried again.

An unpaired device gets the same refusal for every request. Failed attempts are limited. A link that is closing refuses
nobody: a refusal tells a phone to pair again, so a phone that comes then finds the connection closed and tries again.

An unpaired phone is told nothing about the PC, not even which app is answering. It can still see that
some port is open and speaks TLS, and the certificate. That is the same on every network, so somebody who
sees it on two networks knows it is one PC. Only a new identity changes it, and every phone then pairs again.

## Set up one device from the other

**Not part of the link.** As written this breaks rule 3: the link has no route to settings or
credentials, and its protocol has no message for them. It needs a decision and a separate one-time
exchange that ends when the copy is done. Until then device sync carries watchlists and layouts.

Pairing can also copy a setup, in either direction. The PC always shows the QR code and the phone
always scans it, because a PC often has no camera. The user then picks which device to copy from.

- **What it copies**, each with its own switch: watchlists, layouts, chart settings, indicator
  settings, language and theme, and which data sources are used.
- **API keys** for data sources that work on both devices are a separate switch, off by default. The
  screen names each key before it is sent. The IBKR login is never offered: Local Charts never has it.
- **It goes directly** from one device to the other over the paired connection. No Local Charts
  server is involved, so there is nothing for us to keep. The QR code holds a one-time secret, not
  the settings, so a photo of an old code is worthless.
- **Nothing is replaced silently.** The receiving device shows what will be added or changed first.

There is no setup link to send. A link ends up in chat history and browser history, and would need
either the settings inside it or a server to hold them.

## Data sources on the phone

The phone should offer every source the desktop has, wherever the source allows it:

| Kind | Examples | With the PC off |
| --- | --- | --- |
| Direct | Yahoo Finance, Binance, and web APIs such as Alpaca, Massive and Schwab | Works |
| Through a Gateway | IBKR | Needs the PC, or an always-on computer running Gateway |

The app says which kind a source is when it is chosen, before anything fails. For IBKR it explains
that Gateway must be running and signed in, and that a source with a web API suits someone who needs
prices with no computer on.

## Data

One WebSocket carries everything. The phone subscribes to the charts on screen, each named by its
provider listing, interval and session. The PC answers with recent candles, then changes. Only IBKR
listings are served: every other source on the phone is direct.

- The PC reuses the desktop's own market data path, so a chart open on both is fetched once and the
  phone obeys the same Gateway request limits.
- Each chart has a revision that rises with every change. After a drop the phone names the last one it
  has. It gets every candle that changed since, or a fresh set if the PC no longer holds that.
- With the candles the PC says what the market is: its ticker, name, exchange, currency and the decimals of its prices. The
  symbol tells most of it; the rest is asked of the Gateway once, beside the candles and never before them.
- The night the exchanges trade themselves (`23h`) and the one with every venue (`all`) are two sessions, as on the PC.
- What failed for good is read again as soon as somebody asks for it again. What the PC retries by itself keeps its pace.
- A slow phone gets the newest state of a candle, not a growing queue of old ones. The PC keeps no queue:
  it sends what changed since the last revision it sent.
- The desktop comes first. IBKR allows a limited number of open requests, so the PC opens a phone's chart only
  with room to spare, counting those that are still opening, and gives a phone's chart up before one of its
  own. A phone's new chart or page also waits while fewer than four requests for candles could still be sent
  at once, and after IBKR has refused for pace, until nothing else waits for its turn.
- With the candles and each change the PC says when the trading day opened. Only then does the phone show the day's change of a
  future or a currency pair: their day opens the evening before, and a guess would be wrong without a sign of it.
- A list with more than eight IBKR rows on screen shows them by turns, within the same limits (`PcLink.turn`, `NewCharts`).
- Limits: subscribed charts per phone, history per request, message size and connected phones. The numbers
  are in the [protocol](phone-link-protocol.md#limits).

## Reconnecting

- One supervisor owns every retry. Screens never open connections themselves.
- Failures back off with jitter up to a cap. A connection that lasts only a moment does not reset it.
- A network change or a return to the app probes the connection at once instead of waiting.
- Retrying stops in the background and resumes when the app opens. The connection ends 15 seconds after the user goes to
  another app, and at once when the screen is off.
- **Timers stop while a phone sleeps.** What has to notice that time went by, such as whether a price is still live,
  compares a clock that goes on during sleep. It does so before anything is shown or read.
- After 25 seconds of silence only the answer to a new `ping` counts as a sign of the PC. Messages that waited in the
  phone are applied, and do not make a chart live.
- Connection and freshness are separate facts: connected to the PC, PC connected to Gateway, last
  price at. Saved candles stay on screen throughout, marked with their age. The age is when prices last reached the PC,
  not when the PC was last heard: a Gateway that closed at 13:00 leaves prices of 13:00. Prices the account gets a quarter
  of an hour late are that much older. The age comes first in the sentence, because a small chart cuts the end off.
- Older candles that could not be loaded are asked for again when the user moves the chart, not by a timer. The PC turns
  each request into one of the few that IBKR allows.

## When something is off

| State | The phone shows |
| --- | --- |
| PC asleep, off or unreachable | Saved candles, their age, and that the PC cannot be reached |
| Local Charts closed on the PC | The same: the link runs with the app |
| Gateway signed out or restarting | That Gateway needs attention on the PC |
| IBKR data taken by another login | That IBKR is not sending data here and another session may be using it |
| Connected, but nothing arriving | The last price and when it came, never as live |

Closing the last window or the title bar's X ends Local Charts on Windows, and the link with it. The link
does not keep the PC awake.

IBKR sends the same notice (10197) for a competing session and for a long internet outage, so the phone
does not say it is certain. A recorded test on a paper Gateway saw prices resume by themselves when the
other session signed out.

IBKR asks for a fresh Gateway sign-in about once a week, so a PC left alone for longer will stop
sending prices. The same user name signed in elsewhere may interrupt data. Both need confirming on a
real account before the guide states them.

A rented server can take the PC's place later, by running the same link beside its own Gateway. It is
not part of 2.0: it would hold the IBKR login, and only one Gateway may use that login at a time.

## In the code

| Where | What |
| --- | --- |
| `src/link/` | The server: `listen` (which addresses), `door` (who is let in), `pairing` and `roster` (codes and phones), `connection` (one task per phone), `wire/` (the messages), `desk/` (the thread that has the market data). It never opens the store and draws nothing |
| `src/host/link/` | Its settings (`localCharts.phoneLink`), the phones (`localCharts.phoneLink.phones`) and the server's life. The page is drawn with the store locked, so it reads the last snapshot and leaves actions; `tick` does them once a frame |
| `src/ui/settings/link/` | **Settings ▸ Phone**, Windows only |
| `src/service/net/interfaces/` | The computer's networks and whether Windows marks them Private |
| `src/service/tls_identity/` | The certificate, shared with the MCP server. The link's is `link-tls.pem` in the data folder |

- What the link may ask of the services is a list in `layout_tests.rs`
  (`the_phone_link_reaches_only_market_data`). Adding to it decides what a phone can reach.
- Both settings belong to this computer and are never synced.
- The app can be open twice on one profile. Only the copy that holds `phone-link.lock` in the data folder serves
  and changes the phones (`host::link::claim`). The other says so on its page and takes over once the first is
  closed or its link is off.
- A list of phones that cannot be read, or a damaged certificate, stops the link and says so. Neither is
  replaced until the user presses **Make a new identity**, which removes every phone. That it was pressed is
  saved until the new certificate exists, and nothing is served before.
- A port that another program has, or that Windows keeps back, is tried again every five seconds. **Use another port**
  picks a new one, and the phones scan again. Windows says "in use" of some of these and "not permitted" of others.
- The Setup Assistant has a step for it, which draws the page's own form (`ui::settings::link::setup`: the switch, the
  networks, the phones and the sheet with the code) from the same `KeyForms`. Help for a phone that does not connect and the
  identity stay in Settings.
- The networks suggested the first time are Tailscale and the private one that leads to the internet. When a VPN leads there
  instead, every private one is. A network marked Public has a button to the Windows page that changes it.
- The server's tests (`src/link/tests/`) use a real TLS client on 127.0.0.1 and a market held in memory.

On the phone, in `android/`:

| Where | What |
| --- | --- |
| `link/PcLink.kt` | The one supervisor: pairing, routes, retries, charts and searches, on one thread of its own. It has no Android in it, so its unit tests run it with a clock of their own |
| `link/Wire.kt`, `Book.kt`, `Note.kt` | The messages, the candles of one chart, and what may be said about them |
| `link/Dialer.kt`, `Pin.kt`, `LinkSocket.kt` | One connection: TLS with the pinned certificate, then the WebSocket. The app's own, so that one path serves the home network and the Tailscale stream, and nothing is sent before the certificate is compared |
| `link/Vault.kt`, `LinkCache.kt` | The paired PC and its key, encrypted; the last candles of each chart |
| `link/tailnet/`, `tailnet/` | Tailscale: the Kotlin side and the Go library. Signing out first leaves a mark on the storage, so that an app that is closed meanwhile deletes the rest when it next starts |
| `link/PcCharts.kt` | Joins it to the app's life and to the charts |
| `ui/LinkPanel.kt`, `ScanView.kt`, `LinkText.kt` | **Settings ▸ Charts from your PC**, the scanner, and every sentence about the link |
| `lab/` | [The lab](../android/lab/README.md): the PC's real server, a slow line and a tailnet, for the instrumented tests |

## Done when

- An unpaired device, a removed device, a reused code and an expired code are all refused, with the same
  answer.
- Nothing listens while the link is off, on a public address, or on a network marked Public.
- A phone holding the wrong certificate fingerprint does not connect.
- No request to IBKR leaves the phone, checked from its network traffic.
- Order and account requests do not exist on the link.
- It recovers without help from: Wi-Fi to mobile data, airplane mode, the PC sleeping and waking,
  Local Charts restarting, and Gateway restarting. No candle is lost or doubled.
- The desktop's own charts are no slower with a phone connected.
