use super::{Action, DataSource, tr};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Hash)]
pub(super) enum Topic {
    #[default]
    Feeds,
    Ibkr,
    Schwab,
    Alpaca,
    Massive,
    Yahoo,
    SecEdgar,
    Privacy,
    DeviceSync,
    Layout,
    Sessions,
    Studies,
    Templates,
    Shortcuts,
    Calendar,
    Capture,
    Paste,
    Scan,
    Missing,
    Diagnostics,
}

pub(super) type Article = (&'static str, &'static str, Action, Option<&'static str>);

impl Topic {
    pub(super) fn provider(feed: DataSource) -> Self {
        match feed {
            DataSource::Ibkr => Self::Ibkr,
            DataSource::Schwab => Self::Schwab,
            DataSource::Alpaca => Self::Alpaca,
            DataSource::Massive => Self::Massive,
            DataSource::Yahoo => Self::Yahoo,
            _ => Self::Feeds,
        }
    }

    pub(super) fn group(self) -> &'static str {
        match self {
            Self::Layout
            | Self::DeviceSync
            | Self::Sessions
            | Self::Studies
            | Self::Templates
            | Self::Shortcuts
            | Self::Calendar
            | Self::Capture
            | Self::Paste
            | Self::Scan => {
                tr!("Charts")
            }
            Self::Missing | Self::Diagnostics | Self::Privacy => tr!("Troubleshooting"),
            _ => tr!("Market Data"),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Feeds => tr!("Multiple feeds"),
            Self::Ibkr => DataSource::Ibkr.display_name(),
            Self::Schwab => DataSource::Schwab.display_name(),
            Self::Alpaca => DataSource::Alpaca.display_name(),
            Self::Massive => DataSource::Massive.display_name(),
            Self::Yahoo => DataSource::Yahoo.display_name(),
            Self::SecEdgar => "SEC EDGAR",
            Self::Privacy => tr!("Privacy"),
            Self::DeviceSync => tr!("Device sync"),
            Self::Layout => tr!("Chart grid"),
            Self::Sessions => tr!("Trading hours"),
            Self::Studies => tr!("Indicators"),
            Self::Templates => tr!("Indicator templates"),
            Self::Shortcuts => tr!("Keyboard shortcuts"),
            Self::Calendar => tr!("Economic calendar"),
            Self::Capture => tr!("Snapshots"),
            Self::Paste => tr!("Paste on a chart"),
            Self::Scan => tr!("Stock screener"),
            Self::Missing => tr!("Missing data"),
            Self::Diagnostics => tr!("Diagnostics"),
        }
    }

    /// Words people type, including old names and abbreviations that are absent
    /// from the visible instructions. Always search the localized guide as well.
    fn aliases(self) -> &'static str {
        match self {
            Self::Feeds => {
                "provider source feed feeds compare backup switch default multiple search hide restore reset symbols ticker korea korean krx hynix 000660 top row number keys numpad keypad interval"
            }
            Self::Calendar => {
                "economic events calendar bell reminder reminders cpi ppi fomc nfp payrolls jobless claims fed usa inflation news impact ctrl+shift+e"
            }
            Self::Capture => {
                "screenshot image sidebar window camera watchlist privacy copy window selected chart share upload link"
            }
            Self::Ibkr => {
                "ib ibkr tws interactive brokers mes es mesh7 mesh2027 futures continuous expiry contract 4001 4002 7496 7497 paper socket connect settings permissions"
            }
            Self::Schwab => {
                "schwabs ameritrade oauth api callback redirect developer 8182 approved approval production trader individual reconnect ready use"
            }
            Self::Alpaca => "iex sip subscription free api volume",
            Self::Massive => "polygon.io polygon api snapshot rate limit",
            Self::Yahoo => "finance delayed free keyless",
            Self::SecEdgar => {
                "sec edgar filings 10-k 10-q 8-k earnings dividends splits financials statements ratios balance sheet cash flow income email contact markers events alpaca"
            }
            Self::DeviceSync => {
                "phone android onedrive google drive laptop pair code sync cloudflare folder workspace server storage offline desktop"
            }
            Self::Privacy => {
                "developer server privacy security local telemetry network data password keys credentials storage verify source code"
            }
            Self::Templates => {
                "template templates studies rsi macd presets color colors colour colours style change indicators save apply custom setup candle candles hollow grey gray"
            }
            Self::Layout => {
                "layout link 8 16 interval grid timeframe sync independent panes windows tabs exit quit reopen restart session restore Ctrl+Q Alt+F4"
            }
            Self::Sessions => "premarket afterhours extended overnight eth rth 23h 24h session",
            Self::Studies => {
                "volume profile vrvp vpvr moving averages ma alert alerts crossing distance ema sma 8 12 21 20 50 100 200"
            }
            Self::Scan => {
                "scanner kk_1m kk_3m kk_6m adr market cap filters presets csv local file conditions interval settings period closest sma"
            }
            Self::Shortcuts => {
                "hotkeys keys shortcuts keyboard snapshots screenshot reassign customize remap ctrl+shift+s alt+h alt+v alt+c alt+j alt+t alt+f alt+shift+r shift+alt+r ctrl+alt+h alt+i alt+p alt+l alt+r ctrl+k ctrl+z ctrl+y horizontal vertical ray line crossline fib retracement rectangle trend reset undo redo"
            }
            Self::Paste => {
                "copy paste excel table spreadsheet cells screenshot image clipboard text note x twitter tweet post preview collapse expand scroll"
            }
            Self::Missing => {
                "support help error blank offline connection missing delayed frozen retry"
            }
            Self::Diagnostics => {
                "ibkr gateway activity cpu ram memory performance resources requests counters active lines subscriptions usage refusals diagnostics"
            }
        }
    }

    pub(super) fn feed_controls(self) -> Option<&'static str> {
        (self == Self::Feeds).then(|| tr!("In symbol search, open Feeds to hide providers. Your choices are saved on this device. Use Show all or Restore defaults to change them back."))
    }

    pub(super) fn related(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Feeds => Some((
                tr!("Search symbol"),
                tr!(
                    "Type on a chart to search. Letters and top-row numbers start a ticker. Use the number pad or comma to change the interval.\nFor SK hynix, search for 000660. Check the exchange and currency before opening a result. Each provider returns its own matches."
                ),
            )),
            Self::Ibkr => Some((
                tr!("Futures"),
                tr!(
                    "Search for MES and press Enter for the continuous chart. Click Continuous on the chart to see expiries, or type MESH7 for a specific contract. Streaming quotes depend on your IBKR permissions."
                ),
            )),
            Self::Sessions => Some((
                tr!("Market session"),
                tr!(
                    "Hover over the session next to the symbol for trading hours. Click to keep the panel open. The session follows the exchange clock even when quotes are delayed. Hide it in Chart Settings → Status line."
                ),
            )),
            Self::Studies => Some((
                tr!("MA distance"),
                tr!(
                    "In the sidebar, open Details → MA distance. Click an average to turn a 0.25% alert on or off. Right-click to change the distance or choose Crossing only. Alerts use today’s averages and existing live quotes from the regular session."
                ),
            )),
            Self::Calendar => Some((
                tr!("Event reminders"),
                tr!(
                    "Click the calendar bell to choose a reminder 5, 15 or 30 minutes before a release. Clear High impact only to include other impact levels. Reminders follow your saved filters while Local Charts is running, even when the panel is closed."
                ),
            )),
            Self::Layout => Some((
                tr!("Reopen the same windows"),
                tr!(
                    "Click the window’s × or press Ctrl+Q to exit Local Charts. Reopening restores each chart window, its tabs and their symbols. To remove just one tab, use its × or Ctrl+W. To remove one window, right-click a tab and choose Close This Window."
                ),
            )),
            Self::Templates => Some((
                tr!("Candle colors"),
                tr!(
                    "Choose Green & red or Hollow gray on the start page. To change one chart, open Chart Settings → Appearance. Your indicators keep their colors. A default chart template takes priority on new charts."
                ),
            )),
            _ => None,
        }
    }

    pub(super) fn find(query: &str) -> Vec<Self> {
        let mut results = vec![
            Self::Feeds,
            Self::Ibkr,
            Self::Schwab,
            Self::Alpaca,
            Self::Massive,
            Self::Yahoo,
            Self::SecEdgar,
            Self::Layout,
            Self::Sessions,
            Self::Studies,
            Self::Templates,
            Self::Calendar,
            Self::Capture,
            Self::Shortcuts,
            Self::Paste,
            Self::Scan,
            Self::DeviceSync,
            Self::Missing,
            Self::Privacy,
            Self::Diagnostics,
        ];
        if !crate::platform::has_device_sync() {
            results.retain(|t| *t != Self::DeviceSync);
        }
        if query.trim().is_empty() {
            return results;
        }
        let search = query.to_lowercase();
        let tokens = search.split_whitespace().collect::<Vec<_>>();
        // Search the active bindings too. A reassigned key must be discoverable in Help.
        let key_match = crate::ui::shortcut::custom::entries().iter().any(|entry| {
            let command = format!("{} {}", entry.title, entry.shortcut.label()).to_lowercase();
            tokens.iter().all(|word| command.contains(word))
        });
        results.retain(|topic| {
            if *topic == Self::Shortcuts && key_match {
                return true;
            }
            let (title, answer, _, _) = topic.article(None);
            let (related, detail) = topic.related().unwrap_or_default();
            let haystack = format!(
                "{} {} {} {title} {answer} {related} {detail} {}",
                topic.name(),
                topic.group(),
                topic.aliases(),
                topic.feed_controls().unwrap_or_default()
            )
            .to_lowercase();
            tokens.iter().all(|word| haystack.contains(word))
        });
        results.sort_by_key(|topic| {
            let name = topic.name().to_lowercase();
            let title = topic.article(None).0.to_lowercase();
            if tokens.iter().all(|q| name.contains(q)) {
                0
            } else if tokens
                .iter()
                .all(|q| topic.aliases().split_whitespace().any(|a| a == *q))
            {
                1
            } else if tokens
                .iter()
                .any(|q| topic.aliases().split_whitespace().any(|a| a == *q))
            {
                2
            } else if tokens.iter().any(|q| title.contains(q)) {
                3
            } else {
                4
            }
        });
        results
    }

    pub(super) fn article(self, current: Option<DataSource>) -> Article {
        let selected = current.unwrap_or(DataSource::Ibkr);
        match self {
            Self::Feeds => (
                tr!("Can I use more than one provider?"),
                tr!(
                    "Connect each provider separately in Market Data. Use the button beside the ticker to switch feeds. Each chart uses one source at a time.\nTo compare feeds, open two charts and turn off Sync symbol in Chart grid. Pick the same ticker and a different feed on the second chart. The screener has its own selector."
                ),
                Action::Settings(selected),
                None,
            ),
            Self::Ibkr => (
                tr!("How do I connect IB Gateway?"),
                tr!(
                    "Sign in to IB Gateway or Trader Workstation (TWS) on this computer. In API settings, enable socket access and select read-only mode.\nIn Local Charts, open Market Data → Interactive Brokers. Use the port shown in your broker’s API settings. These are the usual defaults.\nChoose Test Connection, then search for IBKR:NVDA. If prices are delayed, check your market data permissions."
                ),
                Action::Settings(DataSource::Ibkr),
                Some("https://www.interactivebrokers.com/docs/market-data/faq"),
            ),
            Self::Schwab => (
                tr!("How do I connect Schwab?"),
                tr!(
                    "Enter the app key and secret in Settings. Choose Sign in and authorize access on Schwab’s website.\nA local connection error is expected. Paste the entire browser address into Redirect URL, then choose Connect and Test Connection. Keep the address private. Use Reconnect to renew access."
                ),
                Action::Settings(DataSource::Schwab),
                None,
            ),
            Self::Alpaca => (
                tr!("Is Alpaca free?"),
                tr!(
                    "Alpaca Basic includes live US stock data from IEX only. Volume, VWAP and profiles can differ from a consolidated feed.\nEnter your own keys in Market Data. You can keep IBKR connected and switch to Alpaca when you need it."
                ),
                Action::Settings(DataSource::Alpaca),
                Some("https://docs.alpaca.markets/us/docs/about-market-data-api"),
            ),
            Self::Massive => (
                tr!("Can I use a Polygon key?"),
                tr!(
                    "Open Massive (Polygon) in Market Data, paste your API key, save it and test the connection.\nThis app allows five requests a minute. Start with one ticker. Your plan determines history, delays and watchlist access."
                ),
                Action::Settings(DataSource::Massive),
                Some("https://massive.com/docs/rest/stocks/aggregates/custom-bars"),
            ),
            Self::Yahoo => (
                tr!("How do I try a chart without a key?"),
                tr!(
                    "Select Yahoo Finance beside the ticker or search for YAHOO:NVDA. Quotes can be delayed. For overnight hours, choose a feed with overnight coverage."
                ),
                Action::Symbol(Some(DataSource::Yahoo)),
                None,
            ),
            Self::SecEdgar => (
                tr!("How do I set up SEC EDGAR?"),
                tr!(
                    "Under Market Data → SEC EDGAR, enter a contact email. It goes only to sec.gov with filing requests. SEC EDGAR is free and needs no account or API key.\nConnect Alpaca to verify companies and load dividends and splits. Keep your preferred price feed. Chart Settings → Events shows the status of each marker. Earnings dates come from published filings."
                ),
                Action::SecSettings,
                Some("https://www.sec.gov/os/accessing-edgar-data"),
            ),
            Self::DeviceSync => (
                tr!("How do I sync my laptop or Android phone?"),
                tr!(
                    "On one device, choose Set up here. Use a mirrored folder or your own server. Select what to share and finish the first sync.\nOn your other device, choose Join existing. Use the same storage and pairing code. Check the counts before merging. Keep the code private.\nAndroid syncs Favorites both ways and previews desktop layouts. Each device connects to its own feeds."
                ),
                Action::DeviceSync,
                Some("https://github.com/sublogik/local-charts/blob/main/docs/device-sync.md"),
            ),
            Self::Privacy => (
                tr!("What data do the developers receive?"),
                tr!(
                    "We receive no keys, charts, watchlists, usage reports or crash logs. If you enable Live updates, Cloudflare sees your IP address when the app connects for public version notices.\nDevice sync sends encrypted changes to storage you choose. Your providers receive data needed for the features you use."
                ),
                Action::Settings(selected),
                None,
            ),
            Self::Templates => (
                tr!("How do I save my indicators?"),
                tr!(
                    "Choose Customize on the start page or Templates on a chart. Start with Price only, a preset or your current chart. Add indicators, adjust inputs and colors, then name and save each set.\nUse for new charts sets your default. To replace indicators on open charts, choose the charts and select Apply.\nTo copy just one indicator, open its settings and choose Copy to templates… Select saved templates, review the changes, then choose Copy."
                ),
                Action::Templates,
                None,
            ),
            Self::Layout => (
                tr!("How do I show eight different stocks?"),
                tr!(
                    "Open Chart grid next to the layout name. Pick an eight-chart shape and turn off Sync symbol.\nSelect each pane and search for a ticker. Turn on Sync symbol to follow one stock everywhere. Keep Sync timeframe off to use different intervals."
                ),
                Action::Symbol(None),
                None,
            ),
            Self::Sessions => (
                tr!("Where are the overnight candles?"),
                tr!(
                    "Use an intraday chart. Choose 24h near the time axis to include the previous evening from 20:00 New York time. Extended covers 04:00 to 20:00.\nAvailability depends on the feed and the stock. Daily and longer charts use regular hours."
                ),
                Action::Settings(selected),
                None,
            ),
            Self::Studies => (
                tr!("Why is a moving average missing?"),
                tr!(
                    "The 8, 12 and 21 EMAs follow the chart. The 20, 50, 100 and 200 SMAs stay daily, weekly and monthly. A 200-month line needs 200 monthly bars.\nTurn off Scale price chart only to fit distant lines. The 24-row volume profile follows the visible bars as you zoom."
                ),
                Action::ChartSettings,
                None,
            ),
            Self::Calendar => (
                tr!("How do I follow specific reports?"),
                tr!(
                    "Open Filters in the economic calendar. Choose U.S. highlights for CPI, PPI, Fed decisions and minutes, jobless claims and nonfarm payrolls.\nChoose events, countries or categories and set the impact levels you want. Changes are saved automatically. Reset shows all U.S. events."
                ),
                Action::Calendar,
                None,
            ),
            Self::Capture => (
                tr!("What will appear in my screenshot?"),
                tr!(
                    "Right-click a chart to copy that chart. In the camera menu, choose all charts for a clean grid, the window for the visible workspace, or the sidebar alone.\nCopy window leaves out the right sidebar by default. Include sidebar is remembered, even when you use a shortcut. Check tab names and annotations before sharing.\nCopy image sends the picture to your clipboard. Copy link uploads the chart to the image host you set up."
                ),
                Action::Shortcuts,
                None,
            ),
            Self::Shortcuts => (
                tr!("Keyboard shortcuts"),
                tr!(
                    "Point at a chart and press a line shortcut to draw there. For a trend line, retracement or rectangle, click the two endpoints. Press Esc to cancel."
                ),
                Action::Shortcuts,
                None,
            ),
            Self::Paste => (
                tr!("What can I paste onto a chart?"),
                tr!(
                    "Move the pointer over a loaded chart and press Ctrl+V. Drag the result to move it. Ctrl+Z undoes the paste.\nPaste a screenshot or plain text for an image or an editable note. In Excel, copy cells for an editable table, or choose Copy as Picture to keep the exact appearance. Formulas never run.\nPaste an X post link to mark its time. Preview contacts X for public text. Paste text saves a local copy of up to 25,000 characters. Use the chevron to fold the card. Scroll over an expanded card to read it, or outside it to zoom."
                ),
                Action::AskForPosts,
                None,
            ),
            Self::Scan => (
                tr!("How do I run a stock screen?"),
                tr!(
                    "Pick a preset and select Run. IBKR supplies up to 50 candidates. Click a result to open it in the focused chart.\nFor a custom list, enter tickers separated by spaces. Add market caps in millions (ABC:450) or set the cap filter to zero. Run again after changing a filter.\nThe screener opens beside your charts. Drag its edge to resize it. The arrow moves it to its own tab, and the menu next to it offers a separate window or a view over the charts. In its own tab or window, one click selects a result and a double-click opens it."
                ),
                Action::Screener,
                None,
            ),
            Self::Missing => (
                tr!("Why is my chart blank or delayed?"),
                tr!(
                    "Check the provider beside the symbol. Try a daily chart of a liquid stock and test the connection in Market Data. Confirm your data permissions and trading hours.\nIf you ask for help, include the ticker, interval, feed and error. Keep keys, login links and account details private."
                ),
                Action::Settings(selected),
                None,
            ),
            Self::Diagnostics => (
                tr!("Diagnostics"),
                tr!("Gateway activity"),
                Action::Settings(DataSource::Ibkr),
                None,
            ),
        }
    }
}
