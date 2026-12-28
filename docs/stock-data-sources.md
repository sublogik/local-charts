# Choose your stock data

Local Charts is a desktop app. Each copy talks to its own market-data provider. Sharing the source gives someone the same layouts, indicators and scanner rules. It gives them no access to your Gateway, subscriptions, watchlists or saved tokens.

## Switch the current chart

On a US stock chart, click the provider beside the ticker, for example **IBKR**, then choose a feed. **Market Data** opens the settings for that feed. Credentials are entered on the machine that will use them. The provider menu keeps the ticker, studies and preferred trading hours. **Sync symbol** applies the change to all linked panes. Switch it off first to compare two providers side by side. Use Undo to restore the previous chart market.

In symbol search, use the venue selector or an explicit prefix such as `IBKR:NVDA`, `SCHWAB:AMD`, `MASSIVE:MSFT`, `ALPACA:SPY` or `YAHOO:AAPL`. Schwab and Massive support direct US ticker entry. For a class share use `BRK.B` with Schwab or Massive and `BRK-B` with Yahoo.

| Feed | Local setup | Intraday sessions in the app | Updates |
| --- | --- | --- | --- |
| Interactive Brokers | Signed-in IB Gateway or TWS, API access enabled | Regular, extended, 23h, 24h | Gateway history and live updates where supported |
| Charles Schwab | Approved developer app, OAuth sign-in | Regular, extended | Periodic REST requests, 10-second bar cache |
| Massive (Polygon.io) | API key | Regular, extended, 23h, 24h if covered | Periodic REST requests, 60-second bar cache |
| Alpaca | API key ID and secret | Regular, extended, 23h, 24h if covered | Existing Alpaca adapter |
| Yahoo Finance | No key | Regular and extended on Yahoo | Existing Yahoo adapter |

The cache durations are minimum reuse periods. They do not guarantee update intervals. Entitlement, exchange coverage, free plan restrictions, throttling and market hours determine what arrives. A session selection only filters available trades. No trades are invented to fill gaps. Daily and longer periods use regular sessions. An unsupported intraday setting falls back to the available hours and the preferred setting is retained. On Yahoo the extra session choices can offer a switch to Alpaca.

## Find a listing

Type directly on a chart or press **Ctrl+K**. Use the top row for numeric tickers and the numeric keypad or comma for intervals. Turn **Preview** on for a closer look at a result. Check the venue and trading currency before choosing a share.

- **Interactive Brokers** can return multiple listings for a company. Try **000660** for SK hynix and select the South Korean listing in KRW. If the company name only brings up a US listing, select Interactive Brokers and try the local ticker. [IBKR limits the matches per request](https://www.interactivebrokers.com/docs/tws-api/doc/contracts/stock-symbol-search). A contract can be found even when your subscription does not provide its prices. International listings use regular-session history.
- **Yahoo Finance** uses provider-specific suffixes for [international exchanges](https://help.yahoo.com/kb/finance-for-web/SLN2310.html). Examples include **000660.KS**, **7203.T**, **0700.HK**, **2330.TW**, **RELIANCE.NS**, **BMW.DE** and **VOD.L**. Some London listings use pence. The app checks the quote unit before mixing bars from different requests.
- **Schwab and Massive** search US companies and ETFs locally using [Nasdaq Trader listing directories](https://www.nasdaqtrader.com/Trader.aspx?id=SymbolDirDefs). Direct symbol entry remains available if a directory is unavailable or a stock is absent. A search suggestion does not establish that the broker offers the instrument. **Alpaca** supplies its own asset list and uses the same public directories for ETF classification.

![Example search for SK hynix by local ticker with exchange and currency beside each result](images/windows-symbol-search.png)

The example uses simulated search results. Coverage, ticker formats and permissions vary. The US sessions and scanner universe described here apply to US stocks.

## Interactive Brokers

The personal desk starts with [IB Gateway](interactive-brokers.md) on localhost. The paper port defaults to 4002. Match the port under **Settings → Market Data → Interactive Brokers**. Only the local IBKR integration supplies the US exchange scanner universe. It uses one candidate snapshot per request and evaluates up to 50 returned contracts. Entitlements for the [TWS API](https://www.interactivebrokers.com/docs/market-data/faq) can differ from those in another app.

### Find an IBKR future

Choose **Interactive Brokers** in symbol search. Check the exchange and currency on the result.

| What you want | What to do |
| --- | --- |
| A continuous chart | Type a root such as `MES` or `ES` and press **Enter** when the **Continuous** row appears. |
| The available delivery months | Expand the family with the arrow. Choose a dated contract by its expiry. Opening the list uses no quote lines. |
| A specific contract | Type its code. For example, `MESH7`, `MESH27` and `MESH2027` can select March 2027 when listed. Use four year digits to avoid ambiguity. |
| A live chart or watchlist quote | Select a dated contract. IBKR must also provide market data for it. |

[IBKR supplies continuous futures as history only](https://www.interactivebrokers.com/docs/tws-api/contracts/futures). Each request ends at the present. Local Charts can show an earlier period within that window by trimming newer bars. Deep history or replay outside the available window can be empty. For a missing continuous series, expand the family and select a listed month. Local Charts never silently switches a dated search to a different delivery.

### Check whether a price is current

The session label tells you when the market trades. A quote can still be delayed, frozen, unverified or from the previous close. Check the quote status before relying on it for a live price alert. **Help → Diagnostics** shows this app's Gateway activity. Other apps may share your account's data limits.

### Paper positions after an update

For supported IBKR and Schwab futures, new paper trades use the contract's tick size and point value. If an earlier build saved a position with a different size, close it and cancel any working orders in that contract before opening another. Reductions use the original terms. If the contract size is unknown, you can still chart available history, but new simulated orders are unavailable.

## Charles Schwab

You need an eligible Schwab brokerage account and your own approved developer app. A brokerage login alone does not give Local Charts an app key. If your app already has Market Data Production and the callback below, go straight to **Connect in Local Charts**. Other data sources work independently.

### Get an app key and secret

1. Go to the [Schwab Developer Portal](https://developer.schwab.com/). Register as an **Individual Developer** or sign in to your developer account.
2. Open [Trader API – Individual](https://developer.schwab.com/products/trader-api--individual). Request access and complete Schwab’s agreements. Wait for API access approval.
3. In **Dashboard → Apps → Create App**, give your app a name, such as *Local Charts Desktop*. Follow [Schwab’s app creation guide](https://developer.schwab.com/user-guides/apis-and-apps/create-an-app).
4. Select **Market Data Production**. This connector only uses market data. You can leave **Accounts and Trading Production** off.
5. Enter exactly `https://127.0.0.1:8182` as the **Callback URL**. Use the **Copy** button in Local Charts to avoid a typo. Submit the app and wait for **Ready For Use**. This is a separate approval from developer access.
6. In the app’s details, locate **App Key** (Client ID) and **Secret** (Client Secret). Keep both private. You only need to enter these in Local Charts on the computer you will use.

### Connect in Local Charts

1. Open **Settings → Market Data → Charles Schwab**. Enter **App key** and **Secret key**, then select **Sign in**. Enter your brokerage login only on Schwab’s own site. Review the requested permissions and authorize access.
2. When the browser reaches the local callback, a connection error is expected. Local Charts does not run a web server. Check that the address starts with `https://127.0.0.1:8182` and includes the returned parameters. Copy the **entire address** from the browser bar, paste it under **Redirect URL** and choose **Connect** promptly. The address contains a temporary authorization code. Keep it private, including in support requests. Clear any clipboard history entry you no longer need.
3. Select **Test Connection** to request a small daily SPY history. Then open `SCHWAB:SPY`. You can press **F1** and search for “Schwab” to reopen this guide.

### If something goes wrong

- **Create App is unavailable.** Check approval for Trader API – Individual. If the app is pending, wait for **Ready For Use**. You can use another feed in the meantime.
- **Schwab rejects the redirect.** Check the registered URL, including HTTPS, port and any trailing slash. A Schwab error page before the redirect is different from a local connection error after approval.
- **The return address expired or did not match.** Start a new sign-in and use the address returned by that attempt. Do not reuse a previous authorization link.
- **Schwab requests another sign-in.** Choose **Reconnect** to use your saved app credentials. Use **Use a different app** when the app key or secret has changed.
- **Remove access.** Choose **Forget** and confirm to delete the local login. Revoke the authorization with Schwab separately if needed.

Local Charts checks the callback address and sign-in state. It saves the app credentials and refresh token in the operating system’s credential store. Short-lived access tokens stay in memory. The app renews them directly with Schwab while authorized. See [how sign-in redirects work](https://schwab-py.readthedocs.io/en/latest/auth.html) and [how to verify local storage and connections](privacy.md).
## Massive (formerly Polygon.io)

In **Settings → Market Data → Massive (Polygon)** enter your own API key and select **Save**, then **Test Connection**. This uses the [stock bar endpoint](https://massive.com/docs/rest/stocks/aggregates/custom-bars) with split adjustment. A plan can allow history and exclude [watchlist snapshots](https://massive.com/docs/rest/stocks/snapshots/full-market-snapshot), older bars or extended sessions. The app limits this adapter to five HTTP requests per minute. On a limited plan start with one chart and a short ticker list. A 200-month average requires more than sixteen years of data.

## Alpaca and Yahoo

Open the [Alpaca dashboard](https://app.alpaca.markets/) and generate an API key ID and secret. Use a paper account for charting when available. Enter both values under **Settings → Market Data → Alpaca**. Choose **Test Connection**. Local Charts connects directly using [Alpaca’s market data authentication](https://docs.alpaca.markets/us/docs/getting-started-with-alpaca-market-data). Check your [Alpaca feed and plan](https://docs.alpaca.markets/us/docs/about-market-data-api) for coverage. Yahoo is available without a key. The venues can report different volumes, delays and adjustments. Compare the same session and date before comparing prices.

## Screen with another provider

Open **Screener**, choose the provider, and paste up to 50 tickers. Each provider has a separate list. A market cap filter requires a value in millions after each ticker, for example `ABC:450`. Set that filter to zero to use tickers alone. Run again after editing the list. See [all eleven presets and calculations](stock-screener.md).

## How broker watchlist quotes work

Schwab and Massive prices keep their reported delays. A mark, midpoint or daily price without its own trade time cannot trigger a live trade alert. A Massive plan may allow stock snapshots and exclude an index or currency pair. Local Charts keeps the quotes that succeeded if another group is denied. A rate limit or sign-in failure can stop the rest of that batch.

## What has been verified without a Schwab account?

Automated tests use a local HTTP server with invented authorization responses, an in-memory credential store and fixed market-data samples. They exercise the sign-in callback, code exchange, token refresh and rotation, removing a login, daily and intraday candles, quotes, class shares, session filtering and handling rejected requests. Run them from the repository root with no account or keys.

```powershell
cargo test --locked -j 2 -p local-charts-market --lib equity_rest -- --test-threads=2
cargo test --locked -j 2 -p local-charts --lib -- equity_access net::schwab --test-threads=2
```

To verify live access after approval, run **Test Connection** and compare `SCHWAB:SPY` at 5 minutes and 1 day against the same session in your Schwab account. Reopen the desktop app and load a fresh ticker to exercise the saved authorization. If it fails, report just the step, provider error category and interval. Do not share the callback address or tokens.

## Share safely

The Windows installer includes the corresponding source code and license. Each user connects their own accounts and follows their provider’s terms. Do not include configuration directories, market data, entitlement details, screenshots of account screens, API keys, login links or logs. This project does not need a cloud server or port forwarding for local use.
