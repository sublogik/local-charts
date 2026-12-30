package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Context
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.LinearLayout
import android.widget.TextView
import com.sublogik.localcharts.link.Found
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.SymbolMatches
import java.text.DateFormat
import java.time.LocalDate
import java.time.format.DateTimeParseException
import java.util.Date
import java.util.TimeZone

internal fun feedLabel(feed: String) = when (feed) {
    Instrument.BINANCE -> "Binance"
    Instrument.YAHOO -> "Yahoo Finance"
    "IBKR" -> "Interactive Brokers"
    else -> feed
}

internal val feeds = listOf(Instrument.YAHOO, Instrument.BINANCE)
internal val exampleSymbols = listOf(
    "YAHOO:NVDA", "YAHOO:AMD", "YAHOO:SPY", "YAHOO:MES=F", "YAHOO:AAPL", "YAHOO:TSLA",
    "BINANCE:BTCUSDT", "BINANCE:ETHUSDT", "BINANCE:SOLUSDT", "BINANCE:XRPUSDT"
).mapNotNull(MobileState::parseKey)

internal fun Context.segmented(titles: List<String>, selected: Int, change: (Int) -> Unit) =
    box().apply {
        pad(12, 6)
        fun update(index: Int) {
            for (i in 0 until childCount) {
                val child = getChildAt(i) as TextView
                val active = i == index
                child.isSelected = active
                child.setTextColor(if (active) palette.text else palette.muted)
                child.typeface = child.context.inter(active)
                child.action(color = if (active) palette.fill else 0) {
                    update(i)
                    change(i)
                }
            }
        }
        for (name in titles) {
            append(label(name, 14).apply {
                gravity = Gravity.CENTER
                pad(6, 4)
            }, 1f)
        }
        update(selected)
    }

private val dates = DateFormat.getDateInstance(DateFormat.MEDIUM).apply { timeZone = TimeZone.getTimeZone("UTC") }

/** Where it trades, in what currency, and until when. */
internal fun Found.place(): String = listOfNotNull(exchange, currency, expiry?.let {
    try { dates.format(Date(LocalDate.parse(it).toEpochDay() * 86_400_000)) } catch (_: DateTimeParseException) { it }
}).joinToString(" · ")

private fun Context.foundRow(item: Found, pick: () -> Unit): LinearLayout = box().apply {
    pad(16, 6)
    minimumHeight = d(61)
    append(mark(item.ticker))
    append(box(true).apply {
        pad(9)
        append(label(item.ticker, 16, strong = true).apply {
            setSingleLine()
            ellipsize = TextUtils.TruncateAt.END
        })
        if (item.name.isNotBlank() && item.name != item.ticker) append(label(item.name, 13, palette.muted).apply {
            setPadding(0, d(3), 0, 0)
            maxLines = 2
            ellipsize = TextUtils.TruncateAt.END
        })
    }, 1f)
    append(label(item.place(), 13, palette.muted).apply {
        gravity = Gravity.END
        maxWidth = d(150)
        setPadding(d(8), 0, 0, 0)
    })
    action(click = pick)
}

internal fun Activity.showSearch(
    store: MobileState, pc: PcCharts, initial: String = "", startFeed: String? = null,
    title: Int = R.string.search, addPc: () -> Unit, picked: (Instrument) -> Unit
) {
    // Keep results reachable even with a landscape keyboard taking most of the screen.
    val panel = BottomSheet(this, getString(title), .92f, scrollHeader = true)
    val action = when (title) {
        R.string.search -> R.string.open_chart
        R.string.add_symbol -> R.string.sync_add
        else -> title
    }
    val preview = SearchPreview(this, panel, store, action)
    var active = startFeed ?: store.preferred
    var confirmed: Instrument? = null
    var closed = false
    var revision = 0
    // Its own state, because the PC answers later.
    var found: List<Found>? = null
    var trouble: Note? = null
    var asked = ""
    var typing: Runnable? = null
    var useOther = store.knownFallback && initial.isEmpty() && startFeed == null
    val recent = store.recent
    val favorites = store.favorites
    val listings = (recent + favorites + exampleSymbols + homeSymbols).toSet()
    val query = field(getString(R.string.symbol_hint)).apply {
        imeOptions = imeOptions or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setText(initial)
        setSelection(length())
        background = null
        typeface = context.inter(strong = true)
        setCompoundDrawablesRelativeWithIntrinsicBounds(R.drawable.lc_search, 0, 0, 0)
        compoundDrawableTintList = android.content.res.ColorStateList.valueOf(palette.text)
        compoundDrawablePadding = d(8)
    }
    val clear = icon(R.drawable.lc_close, getString(R.string.clear_search)) { query.text.clear() }
    panel.header.append(box(true).apply {
        setPadding(d(18), d(10), d(18), d(4))
        append(box().apply {
            background = plate(palette.base, 13, palette.edge)
            minimumHeight = d(50)
            append(query, 1f)
            append(clear)
        })
    })
    var target: (() -> Unit)? = null
    fun pick(instrument: Instrument) {
        picked(instrument)
        panel.close()
    }
    lateinit var redraw: () -> Unit
    fun search(typed: String) {
        val id = ++revision
        asked = typed
        found = null
        trouble = null
        redraw()
        pc.search(typed) { items, why ->
            if (closed || id != revision || asked != typed) return@search
            found = items
            trouble = why
            redraw()
        }
    }
    /** Only what the PC found can be opened, or was opened before: half a name is not a market. */
    fun linked(typed: String) {
        val body = panel.body
        val hits = found.takeIf { asked == typed }
        val why = trouble.takeIf { asked == typed }
        target = null
        body.removeAllViews()
        val shown = mutableSetOf<String>()
        fun open(item: Found) {
            pc.names.keep(item)
            pick(Instrument(Instrument.IBKR, item.symbol))
        }
        fun known(label: Int, items: List<Instrument>) {
            val rows = items.filter { it.linked }.map { it to pc.names[it.symbol] }.filter { (item, name) ->
                (item.ticker.contains(typed, true) || name?.name?.contains(typed, true) == true) && shown.add(item.symbol)
            }.take(15)
            if (rows.isEmpty()) return
            body.append(section(getString(label)))
            for ((item, name) in rows) body.append(foundRow(name ?: Found(item.symbol, item.ticker, "", "",
                item.contract?.exchange, item.currency, null)) { pick(item) })
        }
        if (typed.isNotEmpty()) when {
            hits != null -> {
                val usable = hits.filter { Instrument.valid(Instrument.IBKR, it.symbol) && shown.add(it.symbol) }
                if (usable.isEmpty()) body.append(description(getString(R.string.search_none)))
                val first = usable.firstOrNull()
                if (first != null) {
                    target = { open(first) }
                    val detail = listOf(first.name, first.place()).filter(String::isNotBlank).joinToString(" · ")
                    preview.best(Instrument(Instrument.IBKR, first.symbol), detail) { open(first) }
                }
                if (usable.size > 1) body.append(section(getString(R.string.other_matches)))
                for (item in usable.drop(1)) body.append(foundRow(item) { open(item) })
            }
            why != null -> {
                body.append(description(words(why)).apply { setTextColor(palette.color(why)) })
                body.append(button(getString(if (why.way == Way.ADD) R.string.link_add else R.string.retry)) {
                    if (why.way == Way.ADD) {
                        panel.close()
                        addPc()
                    } else {
                        asked = ""
                        search(typed)
                    }
                })
            }
            else -> body.append(description(getString(R.string.search_wait)))
        } else body.append(description(getString(R.string.search_start)))
        known(R.string.recent, recent)
        known(R.string.watchlist, favorites)
    }
    // The PC, and Tailscale with it, is only asked for by those who look for its markets.
    var held = false
    fun hold(on: Boolean) {
        if (held != on) pc.hold(on)
        held = on
    }
    fun rebuild() {
        if (closed) return
        preview.reset()
        hold(active == Instrument.IBKR && !useOther)
        val body = panel.body
        val typed = query.text.toString().trim()
        clear.visibility = if (typed.isEmpty()) View.GONE else View.VISIBLE
        typing?.let(query::removeCallbacks)
        if (active == Instrument.IBKR && !useOther) {
            linked(typed)
            if (typed != asked || typed.isEmpty()) {
                revision++
                asked = ""
                found = null
                trouble = null
                pc.endSearch()
                if (typed.isNotEmpty()) typing = Runnable { search(typed) }.also { query.postDelayed(it, 350) }
            }
            return
        }
        pc.endSearch()
        revision++
        asked = ""
        found = null
        trouble = null
        val results = SymbolMatches.forQuery(typed, active, useOther, listings, confirmed)
        val exact = results.typed
        val best = results.preview
        target = exact?.let { { pick(it) } }
        body.removeAllViews()
        fun otherMatches() {
            body.append(section(getString(R.string.other_matches)).apply {
                textSize = 16f
                setTextColor(palette.text)
            })
            body.line()
        }
        if (best != null) {
            preview.best(best) { pick(best) }
            if (results.other.isNotEmpty() || exact != null && best != exact) otherMatches()
        }
        if (exact != null && exact != best) {
            // A valid ticker may also be the start of a different known ticker.
            // Keep the exact Enter destination visible and offer a separate preview.
            body.append(box().apply {
                append(row(exact.ticker, feedLabel(exact.feed), R.drawable.lc_forward) { pick(exact) }.apply {
                    isSelected = true
                }, 1f)
                append(icon(R.drawable.lc_chart, getString(R.string.preview_symbol, exact.ticker)) {
                    confirmed = exact
                    rebuild()
                })
            })
            body.line()
        }
        if (best == null && exact == null && typed.isNotEmpty()) body.append(description(getString(R.string.invalid_symbol)))
        for (item in results.other) preview.row(item) { pick(item) }
    }
    redraw = ::rebuild
    val providers = feeds + Instrument.IBKR
    val names = listOf(getString(R.string.auto), "Yahoo", feedLabel(Instrument.BINANCE), "IBKR")
    val bar = box(true).apply { pad(14) }
    fun showTabs() {
        bar.removeAllViews()
        bar.append(tabs(names, if (useOther) 0 else 1 + providers.indexOf(active)) {
            useOther = it == 0
            active = if (useOther) store.preferred else providers[it - 1]
            confirmed = null
            showTabs()
            if (':' in query.text) {
                query.setText(query.text.toString().substringAfter(':'))
                query.setSelection(query.length())
            } else rebuild()
        })
    }
    showTabs()
    panel.header.append(bar)
    panel.header.line()
    query.changes { confirmed = null; rebuild() }
    query.setOnEditorActionListener { _, action, key ->
        if (action == EditorInfo.IME_ACTION_SEARCH || action == EditorInfo.IME_ACTION_DONE ||
            (key?.keyCode == KeyEvent.KEYCODE_ENTER && key.action == KeyEvent.ACTION_DOWN)) {
            target?.invoke() ?: run {
                if (active != Instrument.IBKR || useOther) query.error = getString(R.string.invalid_symbol)
            }
            true
        } else false
    }
    panel.onClose {
        closed = true
        revision++
        preview.close()
        typing?.let(query::removeCallbacks)
        pc.endSearch()
        hold(false)
    }
    rebuild()
    panel.show(query)
}
