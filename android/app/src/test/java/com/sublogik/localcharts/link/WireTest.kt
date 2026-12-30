package com.sublogik.localcharts.link

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.File

/** Against the messages that the PC's own tests are checked with. */
class WireTest {
    private val fixtures = JSONObject(File(System.getProperty("fixtures")!!).readText())
    private fun rows(name: String) = fixtures.getJSONArray(name).let { all -> List(all.length()) { all.getJSONObject(it) } }

    private fun plain(value: Any?): Any? = when (value) {
        is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
        is JSONArray -> List(value.length()) { plain(value.get(it)) }
        is Number -> value.toDouble()
        else -> value
    }

    @Test fun readsEveryMessageOfThePc() {
        val rows = rows("pc")
        assertTrue(rows.size > 10)
        for (row in rows) {
            val read = FromPc.read(row.toString())
            assertNotNull(row.toString(), read)
            if (!row.isNull("code")) assertTrue(row.toString(), Code.knows(row.getString("code")))
            val candles = when (read) {
                is FromPc.Snapshot -> read.candles.also { assertFalse(read.flawed) }
                is FromPc.Update -> read.candles.also { assertFalse(read.flawed) }
                is FromPc.Page -> read.candles
                else -> continue
            }
            assertEquals(if (row.isNull("day")) null else row.getLong("day") / 1000,
                if (read is FromPc.Snapshot) read.day else (read as? FromPc.Update)?.day)
            if (read is FromPc.Snapshot) {
                fun text(name: String) = if (row.isNull(name)) null else row.getString(name)
                assertEquals(About(text("ticker"), text("name"), text("exchange"), text("currency"),
                    if (row.isNull("decimals")) null else row.getInt("decimals")), read.about)
                assertNotNull(read.session, com.sublogik.localcharts.model.Hours.wire(read.session))
            }
            val sent = row.getJSONArray("candles")
            assertEquals(sent.length(), candles.size)
            for ((i, candle) in candles.withIndex()) {
                val each = sent.getJSONArray(i)
                assertEquals(each.getLong(0), candle.time * 1000)
                assertEquals(each.getDouble(4), candle.close, 0.0)
                assertEquals(each.isNull(5), candle.volume == null)
            }
        }
        val kinds = rows.map { it.getString("type") }.toSet()
        assertTrue(rows.any { it.has("day") })
        assertEquals(setOf("welcome", "routes", "status", "snapshot", "update", "feed", "page", "results", "pong", "error"), kinds)
    }

    @Test fun aHitSaysItsPlaceOnce() {
        val text = """{"type":"results","id":1,"done":true,"items":[{"symbol":"AAPL@MEXI.MXN.1","ticker":"AAPL",""" +
            """"name":"APPLE INC · MEXI · MXN","kind":"stock","exchange":"MEXI","currency":"MXN","expiry":null}]}"""
        assertEquals("APPLE INC", (FromPc.read(text) as FromPc.Results).items.single().name)
    }

    @Test fun writesWhatThePcReads() {
        for (row in rows("phone")) {
            fun text(name: String) = row.getString(name)
            val written = when (text("type")) {
                "hello" -> ToPc.hello(text("app"))
                "subscribe" -> ToPc.subscribe(row.getInt("sub"), text("symbol"), text("interval"), text("session"),
                    row.optJSONObject("have")?.let { Have(it.getString("epoch"), it.getLong("rev")) })
                "unsubscribe" -> ToPc.unsubscribe(row.getInt("sub"))
                "history" -> ToPc.history(row.getInt("id"), row.getInt("sub"), row.getLong("before") / 1000)
                "search" -> ToPc.search(row.getInt("id"), text("query"))
                "ping" -> ToPc.ping(row.getInt("id"))
                else -> throw AssertionError(row.toString())
            }
            assertEquals(plain(row), plain(JSONObject(written)))
        }
    }

    @Test fun leavesOutWhatNoChartCanDraw() {
        val rows = JSONArray("[[1000,1,2,0.5,1.5,null],[2000,1,0.5,2,1.5,3],[3000,1,2,0.5,1.5,-1],[3000,1,2,0.5,1.5,4],[2500,1,2,0.5,1.5,4]]")
        val read = FromPc.read(JSONObject("""{"type":"update","sub":1,"epoch":"e","from":1,"rev":2,"last":null}""")
            .put("candles", rows).toString()) as FromPc.Update
        assertTrue(read.flawed)
        assertEquals(listOf(1L, 3L), read.candles.map { it.time })
    }

    @Test fun toleratesALaterVersion() {
        assertNull(FromPc.read("""{"type":"weather"}"""))
        assertEquals(Code.FAILED, (FromPc.read("""{"type":"error","id":null,"sub":null,"code":"brand_new","retry_ms":null}""") as FromPc.Error).code)
        // A state it does not know may not pass as live.
        val feed = FromPc.read("""{"type":"feed","sub":1,"state":"brisk","last":null,"open":null,"delay_s":null,"code":null,"retry_ms":null}""")
        assertEquals(FromPc.Feed.State.QUIET, (feed as FromPc.Feed).state)
        // It was never allowed to name these.
        val routes = FromPc.read("""{"type":"routes","port":31877,"routes":[{"address":"8.8.8.8","kind":"lan"},{"address":"127.0.0.1","kind":"lan"}]}""")
        assertEquals(emptyList<Address>(), (routes as FromPc.Routes).routes)
    }

    @Test fun aPcCannotFloodOrTurnTheList() {
        fun hit(symbol: String, name: String) = JSONObject().put("symbol", symbol).put("ticker", "A\u202eB").put("name", name)
            .put("kind", "stock").put("exchange", "\u200b").put("currency", "USD").put("expiry", JSONObject.NULL)
        fun read(vararg hits: JSONObject) = (FromPc.read(JSONObject("""{"type":"results","id":1,"done":true}""")
            .put("items", JSONArray(hits.toList())).toString()) as FromPc.Results).items
        assertEquals(30, read(*Array(5_000) { hit("S$it", "") }).size)
        val one = read(hit("AAPL", "\u2067Apple\n" + "x".repeat(100_000))).single()
        assertEquals("AB", one.ticker)
        assertEquals("Apple" + "x".repeat(195), one.name)
        assertNull(one.exchange)
        assertEquals("cut or cleaned it would be another market", emptyList<Found>(), read(hit("A".repeat(129), ""), hit("AA\u200bPL", "")))
    }

    /** What src/link/pairing.rs takes: 1 to 64 bytes, and something to see. */
    @Test fun thePhonesNameIsOneThePcTakes() {
        assertEquals("My phone", Words.phone(" My\u200b phone\n", "Pixel"))
        assertEquals("\u6211".repeat(21), Words.phone("\u6211".repeat(22), "Pixel"))
        assertEquals("a".repeat(63), Words.phone("a".repeat(63) + "\ud83d\ude00", "Pixel"))
        for (nothing in listOf(null, "", " \u00a0", "\u200b\u3164\ufe0f")) assertEquals("Pixel", Words.phone(nothing, "Pixel"))
        assertEquals("Android", Words.phone("\u2060", null))
    }

    @Test fun readsACodeAndNothingElseInAPicture() {
        val text = "LCP1." + "a".repeat(43) + "." + "b".repeat(43) + ".31877.192.168.1.20,100.101.102.103"
        val code = com.google.zxing.qrcode.QRCodeWriter().encode(text, com.google.zxing.BarcodeFormat.QR_CODE, 400, 400)
        // Rows of a camera's picture are longer than it is wide.
        val grey = ByteArray(704 * 480) { i -> (i % 704 - 100).let { x -> (i / 704 - 40).let { y ->
            if (x in 0..399 && y in 0..399 && code[x, y]) 20 else 200 } }.toByte() }
        assertEquals(text, com.sublogik.localcharts.ui.CodeReader().read(grey, 704, 640, 480))
        assertNull(com.sublogik.localcharts.ui.CodeReader().read(ByteArray(10), 640, 640, 480))
        assertNull(com.sublogik.localcharts.ui.CodeReader().read(ByteArray(640 * 480), 640, 640, 480))
    }
}
