package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import java.util.Base64
import java.math.BigInteger
import org.junit.Assert.*
import org.junit.Test

class JournalTest {
    private val amd = Instrument(Instrument.YAHOO, "AMD")
    private val eth = Instrument(Instrument.BINANCE, "ETHUSDT")
    private val spy = Instrument("IBKR", "SPY")

    private class Mirror(val files: MutableMap<String, ByteArray> = linkedMapOf()) : Exchange {
        override fun files() = files.mapValues { it.value.size }
        override fun get(id: String, size: Int): ByteArray = files.getValue(id)
        override fun put(id: String, packet: ByteArray) {
            assertEquals(id, WorkspaceKey.digest(packet))
            assertNull(files.put(id, packet))
        }
    }

    @Test fun largeDesktopLayoutSkipsDrawingsAndPreservesExactIdsAndMissingChartTimeframes() {
        val n = "18446744073709551610"
        val document = """
            {"charts":[
                {"symbol":"AMD","source":"Yahoo","session":"Extended","card":null,
                "drawings":[${"1,".repeat(160000)}2]},
                {"card":{"name":"Analysis"},"symbol":"AMD","source":"Yahoo"},
                {"symbol":"SPY","source":"IBKR","timeframe":"Week"}],
            "timeframe":"Hour","id":$n,"name":"Long list"}
        """.trimIndent()
        val result = requireNotNull(LayoutIndex.project("layout.$n/123", document.byteInputStream()))
        assertEquals(listOf(amd, spy), result.slots.map { it.instrument })
        assertEquals("1W", result.slots.last().period)
        assertEquals("1h", result.slots.first().period)
        assertTrue(result.slots.first().series!!.prePost)
        // The phone gets it through the PC.
        assertEquals(Series(spy, Interval.WEEK), result.slots.last().series)
        assertNull(LayoutIndex.project("layout.123", document.byteInputStream()))
    }

    /** The desktop keeps the hours of days apart from those of shorter candles, and writes neither while off. */
    @Test fun extendedDaysOfADesktopLayoutAreShownAndStayAChoiceOfTheirOwn() {
        fun chart(time: String, more: String = "") = """{"id":1,"symbol":"SPY","source":"Ibkr","timeframe":"$time"$more}"""
        val charts = listOf(chart("Day", ""","extended_days":true"""), chart("Week", ""","session":"Extended","extended_days":true"""),
            chart("5m", ""","extended_days":true"""), chart("Day", ""","session":"Extended""""),
            chart("Day", ""","dividend_adjusted":true,"extended_days":true"""), chart("Day", ""","extended_days":false"""))
        val document = """{"charts":[${charts.joinToString(",")}],"id":7,"name":"Desk"}"""
        val layout = requireNotNull(LayoutIndex.project("layout.7", document.byteInputStream()))
        assertEquals(listOf(Hours.EXTENDED_DAYS, Hours.EXTENDED_DAYS, Hours.REGULAR, Hours.REGULAR, Hours.REGULAR, Hours.REGULAR),
            layout.slots.map { it.series!!.shown })
        // Another interval has the desktop's choice for it.
        assertEquals(Hours.REGULAR, layout.slots[0].copy(period = "5m").series!!.shown)
        assertEquals(Hours.EXTENDED, layout.slots[1].copy(period = "5m").series!!.shown)
        assertEquals(Hours.EXTENDED_DAYS, layout.slots[2].copy(period = "1D").series!!.shown)
        val saved = ExactJson.write(mapOf("layouts" to LayoutIndex.store(listOf(layout))))
        assertEquals(listOf(layout), LayoutIndex.restore(ExactJson.read(saved)["layouts"]))
    }

    @Test fun keyAndUnsignedIdentifiersRoundTripWithoutRounding() {
        val key = WorkspaceKey.create()
        val restored = WorkspaceKey.parse(key.code())
        assertEquals(key.vault, restored.vault)
        assertTrue(runCatching { WorkspaceKey.parse(key.code().drop(1)) }.isFailure)
        val value = mapOf("id" to BigInteger("18446744073709551615"), "name" to "Entête")
        val raw = ExactJson.write(value)
        val bytes = key.seal(raw)
        assertEquals(value, ExactJson.read(restored.open(bytes)))
        assertFalse(key.seal(raw).contentEquals(bytes))
        bytes[bytes.lastIndex] = (bytes.last().toInt() xor 1).toByte()
        assertTrue(runCatching { key.open(bytes) }.isFailure)
    }

    @Test fun additionsOnTwoOfflineDevicesSurviveAndSharedRemovalsAreHonored() {
        val key = WorkspaceKey.create()
        val first = Mirror()
        val initial = Journal(key, first).run(Snapshot(), listOf(amd), "first", create = true)
        val other = Mirror(first.files.toMutableMap())
        val left = Journal(key, first).run(initial.snapshot, listOf(eth), "first")
        val tsla = Instrument(Instrument.YAHOO, "TSLA")
        val right = Journal(key, other).run(initial.snapshot, listOf(amd, tsla), "second")
        first.files.putAll(other.files)
        other.files.putAll(first.files)
        val a = Journal(key, first).run(left.snapshot, left.symbols, "first")
        val b = Journal(key, other).run(right.snapshot, right.symbols, "second")
        assertEquals(setOf(eth, tsla), a.symbols.toSet())
        assertEquals(a.symbols, b.symbols)
        assertFalse(a.sent || b.sent)
        assertEquals(3, first.files.size)
        first.files.remove(initial.snapshot.packets.single())
        val fault = runCatching { Journal(key, first).run(a.snapshot, emptyList(), "first") }.exceptionOrNull()
        assertEquals(Problem.INCOMPLETE, (fault as SyncFailure).problem)
        assertEquals(2, first.files.size)
        val newJoiner = runCatching { Journal(key, first).run(Snapshot(), listOf(eth), "new") }.exceptionOrNull()
        assertEquals(Problem.INCOMPLETE, (newJoiner as SyncFailure).problem)
    }

    @Test fun repeatedOfflineEditsHonorRemovalsFromTheLastSharedList() {
        val key = WorkspaceKey.create()
        for (favorites in listOf(false, true)) {
            val mirror = Mirror()
            val name = if (favorites) "watchlist.favorites" else "watchlist.7"
            fun save(parents: List<String>, revision: Long, device: String, vararg symbols: String): String {
                val entries = symbols.map { symbol ->
                    mapOf("Instrument" to mapOf(
                        "id" to symbol.first().code.toLong(), "name" to symbol, "label" to symbol,
                        "instrument" to mapOf("source" to "yahoo", "symbol" to symbol)
                    ))
                }
                val doc = mapOf("id" to (if (favorites) 0L else 7L), "name" to "Research",
                    "is_favorites" to favorites, "entries" to entries)
                return mirror.desktop(key, name, parents, revision, ExactJson.write(doc).toString(Charsets.UTF_8), device)
            }
            fun shown(): List<String> {
                val result = Journal(key, mirror).run(Snapshot(), emptyList(), "phone", preview = true)
                val list = if (favorites) result.symbols else result.snapshot.lists.single().symbols
                return list.map { it.symbol }.sorted()
            }

            val root = listOf(save(emptyList(), 1, "A", "AAA"))
            val first = listOf(save(root, 2, "A", "AAA", "BBB"), save(root, 2, "B", "AAA", "CCC"))
            assertEquals(listOf("AAA", "BBB", "CCC"), shown())
            // Neither packet on its own contains both of the symbols A removes.
            val second = listOf(save(first, 3, "A", "AAA", "DDD"),
                save(first, 3, "B", "AAA", "BBB", "CCC", "EEE"))
            assertEquals(listOf("AAA", "DDD", "EEE"), shown())
            // One mirror made an extra save, so the immediate parent sets now differ.
            val extra = save(second, 4, "A", "AAA", "DDD")
            save(listOf(extra), 5, "A", "AAA", "DDD", "FFF")
            save(second, 4, "B", "AAA", "EEE", "GGG")
            assertEquals(listOf("AAA", "FFF", "GGG"), shown())
        }
    }

    /** A run whose answer was lost, seen from the next one. */
    @Test fun aPacketNotedBeforeItWasSentIsWhatTheNextRunStartsFrom() {
        val key = WorkspaceKey.create()
        val nvda = Instrument(Instrument.YAHOO, "NVDA")
        fun lost(mirror: Mirror, previous: Snapshot, local: List<Instrument>, arrives: Boolean): Snapshot {
            var noted: Snapshot? = null
            val upstream = object : Exchange by mirror {
                override fun put(id: String, packet: ByteArray) {
                    assertEquals("Not noted before it was sent", id, noted?.pending?.packet)
                    if (arrives) mirror.put(id, packet)
                    throw java.io.IOException()
                }
            }
            assertTrue(runCatching { Journal(key, upstream).run(previous, local, "phone") { noted = it } }.isFailure)
            return requireNotNull(noted)
        }
        for (arrives in listOf(true, false)) {
            val mirror = Mirror()
            val initial = Journal(key, mirror).run(Snapshot(), listOf(amd, eth), "phone", create = true)
            Journal(key, mirror).run(initial.snapshot, listOf(amd, eth, nvda), "desktop")
            // The phone swaps one for another, and has not shown what the desktop added.
            val noted = lost(mirror, initial.snapshot, listOf(amd, spy), arrives)
            assertEquals(setOf(amd.key, spy.key), noted.pending?.base?.keys)
            val next = Journal(key, mirror).run(noted, listOf(amd, spy), "phone")
            assertEquals(!arrives, next.sent)
            assertEquals(setOf(amd, spy, nvda), next.symbols.toSet())
            assertEquals(next.symbols.mapTo(hashSetOf()) { it.key }, next.snapshot.previous.keys)
            assertNull(next.snapshot.pending)
            // An edit made on the phone since is still one.
            val later = Journal(key, mirror).run(noted, listOf(amd), "phone")
            assertEquals(if (arrives) setOf(amd, nvda) else setOf(amd, spy, nvda), later.symbols.toSet())
        }
    }

    @Test fun aSecondFailureKeepsWhatIsKnownOfTheFirst() {
        val key = WorkspaceKey.create()
        val mirror = Mirror()
        var saved = Journal(key, mirror).run(Snapshot(), listOf(amd, eth), "phone", create = true).snapshot
        fun fail(local: List<Instrument>, arrives: Boolean) {
            val upstream = object : Exchange by mirror {
                override fun put(id: String, packet: ByteArray) {
                    if (arrives) mirror.put(id, packet)
                    throw java.io.IOException()
                }
            }
            assertTrue(runCatching { Journal(key, upstream).run(saved, local, "phone") { saved = it } }.isFailure)
        }
        fail(listOf(amd, eth, spy), arrives = true)
        val desktop = Journal(key, mirror).run(Snapshot(), emptyList(), "desktop", preview = true)
        Journal(key, mirror).run(desktop.snapshot, listOf(amd, eth), "desktop")
        // The phone removes another one, and this packet never gets there.
        fail(listOf(amd, spy), arrives = false)
        assertEquals(listOf(amd), Journal(key, mirror).run(saved, listOf(amd, spy), "phone").symbols)
    }

    @Test fun aFavoriteThePhoneCannotPriceIsKeptAndReachesOtherDevices() {
        val key = WorkspaceKey.create()
        val mirror = Mirror()
        val perp = Instrument("KU_COIN", "XBTUSDTM")
        val initial = Journal(key, mirror).run(Snapshot(), listOf(amd), "phone", create = true)
        val added = Journal(key, mirror).run(initial.snapshot, listOf(amd, spy, perp), "phone")
        assertTrue(added.sent)
        assertEquals(listOf(amd, spy, perp), added.symbols)
        val sources = favorites(key, mirror).second.map { row ->
            ExactJson.obj(ExactJson.obj(row["Instrument"])["instrument"])["source"]
        }
        assertEquals(listOf("yahoo", "ibkr", "ku_coin"), sources)
        assertEquals(added.symbols, Journal(key, mirror).run(Snapshot(), emptyList(), "other").symbols)
        val removed = Journal(key, mirror).run(added.snapshot, listOf(amd, perp), "phone")
        assertEquals(listOf(amd, perp), removed.symbols)
    }

    /** The newest packet and the Favorites rows in it. */
    private fun favorites(key: WorkspaceKey, mirror: Mirror): Pair<String, List<Fields>> {
        val (id, packet) = mirror.files.entries.last()
        val change = ExactJson.obj((ExactJson.read(key.open(packet))["changes"] as List<*>).single())
        val data = ExactJson.obj(change["value"])["data"] as String
        val doc = ExactJson.read(Base64.getDecoder().decode(data))
        return id to (doc["entries"] as List<*>).map(ExactJson::obj)
    }

    @Test fun namesOfADesktopListAreReadAndAnAddedFavoriteBringsItsOwn() {
        val key = WorkspaceKey.create()
        val mirror = Mirror()
        val first = Journal(key, mirror).run(Snapshot(), listOf(amd), "phone", create = true)
        assertEquals("A ticker is no name", emptyMap<String, String>(), first.snapshot.names)
        fun row(id: Int, source: String, symbol: String, name: String) =
            """{"Instrument":{"id":$id,"instrument":{"source":"$source","symbol":"$symbol"},"name":"$name","label":"$symbol"}}"""
        mirror.desktop(key, "watchlist.7", emptyList(), 1, """{"id":7,"name":"Research","entries":[
            ${row(1, "ibkr", "SPY", "SPDR S&P 500 ETF")},${row(2, "yahoo", "AMD", "amd")}]}""")
        val msft = Instrument("IBKR", "MSFT")
        val result = Journal(key, mirror).run(first.snapshot, listOf(amd, spy, msft, eth), "phone",
            named = { if (it.linked) "Found ${it.symbol}" else null })
        assertEquals(mapOf(spy.key to "SPDR S&P 500 ETF"), result.snapshot.lists.single().names)
        // The other list's name comes first, then what the phone knows, then the ticker.
        assertEquals(mapOf(spy.key to "SPDR S&P 500 ETF", msft.key to "Found MSFT"), result.snapshot.names)
        assertEquals(listOf("AMD", "SPDR S&P 500 ETF", "Found MSFT", "ETHUSDT"),
            favorites(key, mirror).second.map { ExactJson.obj(it["Instrument"])["name"] })
        assertEquals(result.snapshot.names, Journal(key, mirror).run(Snapshot(), emptyList(), "other").snapshot.names)
        // A name is no edit, so the phone can still remove what it added.
        assertEquals(listOf(amd, eth), Journal(key, mirror).run(result.snapshot, listOf(amd, eth), "phone").symbols)
    }

    @Test fun aDesktopSaveOfTheListDoesNotUndoARemovalOnThePhone() {
        val key = WorkspaceKey.create()
        val mirror = Mirror()
        val phone = Journal(key, mirror).run(Snapshot(), listOf(amd), "phone", create = true)
        val (parent, rows) = favorites(key, mirror)
        val id = ExactJson.obj(rows.single()["Instrument"])["id"]
        fun row(id: Any?, source: String, symbol: String) = mapOf("Instrument" to mapOf(
            "card" to null, "display_name" to null, "id" to id, "image_url" to null,
            "instrument" to mapOf("source" to source, "symbol" to symbol), "label" to symbol, "name" to symbol
        ))
        // The desktop writes every field of a row. The phone's row must equal it,
        // or a merge takes the difference for an edit.
        assertEquals(row(id, "yahoo", "AMD"), rows.single())
        fun desktop(vararg entries: Fields): Pair<String, ByteArray> {
            val doc = ExactJson.write(mapOf("id" to 0L, "name" to "Favorites", "is_favorites" to true,
                "entries" to entries.toList(), "created_at_ms" to 1L, "updated_at_ms" to 2L))
            val packet = key.seal(ExactJson.write(mapOf("v" to 1L, "changes" to listOf(mapOf(
                "name" to "watchlist.favorites", "parents" to listOf(parent),
                "value" to mapOf("schema" to 1L, "revision" to 2L, "modified" to 2L, "device" to "desktop",
                    "data" to Base64.getEncoder().encodeToString(doc))
            )))))
            return WorkspaceKey.digest(packet) to packet
        }
        fun afterRemoval(change: Pair<String, ByteArray>) = Journal(key, Mirror(
            mirror.files.toMutableMap().apply { put(change.first, change.second) }
        )).run(phone.snapshot, emptyList(), "phone").symbols

        val added = row(7L, "ibkr", "SPY")
        assertEquals(listOf(spy), afterRemoval(desktop(row(id, "yahoo", "AMD"), added)))
        // Rows of earlier versions lack the empty fields and have another order.
        val old = mapOf("Instrument" to mapOf("id" to id, "name" to "AMD", "label" to "AMD",
            "instrument" to mapOf("symbol" to "AMD", "source" to "yahoo")))
        assertEquals(listOf(spy), afterRemoval(desktop(old, added)))
        // A real change to the row still wins over the removal.
        val renamed = mapOf("Instrument" to ExactJson.obj(old["Instrument"]) + mapOf("name" to "Advanced Micro Devices"))
        assertEquals(listOf(amd, spy), afterRemoval(desktop(renamed, added)))
    }

    @Test fun aPreviewNeverWritesAndAnUnknownKeyDoesNotCreateAnotherVault() {
        val mirror = Mirror()
        val key = WorkspaceKey.create()
        assertTrue(runCatching { Journal(key, mirror).run(Snapshot(), listOf(eth), "phone") }.isFailure)
        Journal(key, mirror).run(Snapshot(), listOf(eth), "phone", create = true, preview = true)
        assertTrue(mirror.files.isEmpty())
        Journal(key, mirror).run(Snapshot(), listOf(eth), "phone", create = true)
        assertTrue(runCatching { Journal(WorkspaceKey.create(), mirror).run(Snapshot(), listOf(amd), "new") }.isFailure)
        assertEquals(1, mirror.files.size)
    }

    @Test fun largeCompressedListWorksAndAnUnchangedCheckDoesNotDownload() {
        val mirror = Mirror()
        val key = WorkspaceKey.create()
        val symbols = (1..5000).map { Instrument(Instrument.YAHOO, "SYM" + it.toString().padStart(38, '0')) }
        val initial = Journal(key, mirror).run(Snapshot(), symbols, "phone", create = true)
        assertTrue(initial.sent)
        val later = Journal(key, mirror).run(Snapshot(), emptyList(), "other")
        assertEquals(symbols, later.symbols)
        val capped = object : Exchange by mirror {
            override fun get(id: String, size: Int): ByteArray = error("Unnecessary download")
        }
        assertEquals(symbols, Journal(key, capped).run(later.snapshot, symbols, "other").symbols)
    }

    /** A packet as the desktop writes it. A null document is a deletion. */
    private fun Mirror.desktop(
        key: WorkspaceKey, name: String, parents: List<String>, revision: Long, document: String?, device: String = "pc"
    ): String {
        val value = document?.toByteArray()?.let { plain ->
            val wire = if (plain.size <= 900_000) plain else java.io.ByteArrayOutputStream().also { out ->
                out.write("DVZ1".toByteArray())
                java.util.zip.DeflaterOutputStream(out).use { it.write(plain) }
            }.toByteArray()
            mapOf("schema" to 1L, "revision" to revision, "modified" to revision, "device" to device,
                "data" to Base64.getEncoder().encodeToString(wire))
        }
        val change = mapOf("name" to name, "parents" to parents.sorted(), "value" to value)
        val packet = key.seal(ExactJson.write(mapOf("v" to 1L, "changes" to listOf(change))))
        return WorkspaceKey.digest(packet).also { files[it] = packet }
    }

    private fun desk(name: String, symbol: String, id: Long = 7) =
        """{"charts":[{"id":1,"source":"Yahoo","symbol":"$symbol","timeframe":"Day"}],"created_at_ms":1,"id":$id,"name":"$name"}"""

    @Test fun concurrentLayoutVersionsAreListedAsOnTheDesktop() {
        val key = WorkspaceKey.create()
        val mirror = Mirror()
        fun layouts() = Journal(key, mirror).run(Snapshot(), emptyList(), "phone", preview = true)
            .snapshot.layouts.map { it.id to it.title }
        val first = mirror.desktop(key, "layout.7", emptyList(), 1, desk("Desk", "AMD"))
        // Two names for the same charts are one layout. The later name wins.
        val renamed = listOf(
            mirror.desktop(key, "layout.7", listOf(first), 2, desk("Left", "AMD"), "a"),
            mirror.desktop(key, "layout.7", listOf(first), 2, desk("Right", "AMD"), "b"))
        assertEquals(listOf("layout.7" to "Right"), layouts())
        val joined = mirror.desktop(key, "layout.7", renamed, 3, desk("Desk", "AMD"))
        // Different charts are two layouts, with the identity the desktop gives the copy.
        val changed = listOf(
            mirror.desktop(key, "layout.7", listOf(joined), 4, desk("Desk", "TSLA"), "a"),
            mirror.desktop(key, "layout.7", listOf(joined), 4, desk("Desk", "SPY"), "b"))
        val copy = "layout.1303558764477629524"
        val both = listOf("layout.7" to "Desk", copy to "Desk · 2172bca2")
        assertEquals(both, layouts())
        // The copy outlives the next save, until somebody removes it.
        mirror.desktop(key, "layout.7", changed, 5, desk("Desk", "SPY"))
        assertEquals(both, layouts())
        mirror.desktop(key, copy, emptyList(), 0, null)
        assertEquals(both.take(1), layouts())
    }

    @Test fun aLayoutLibraryTooLargeToPreviewDoesNotStopFavorites() {
        val key = WorkspaceKey.create()
        val mirror = Mirror()
        val script = " ".repeat(23_000_000)
        for (id in 1L..6L) {
            mirror.desktop(key, "layout.$id", emptyList(), id,
                desk("Desk $id", "AMD", id).dropLast(1) + ""","script":"$script"}""")
        }
        val result = Journal(key, mirror).run(Snapshot(), listOf(amd), "phone")
        assertTrue(result.sent)
        assertEquals(listOf(amd), result.symbols)
        assertTrue(result.snapshot.partial)
        assertEquals((2..6).map { "Desk $it" }, result.snapshot.layouts.map { it.title })
    }

    @Test fun aSecondWorkspaceIsNotStartedBesideAnExistingOne() {
        val occupied = object : Exchange by Mirror() {
            override val shared = true
        }
        val key = WorkspaceKey.create()
        fun check(create: Boolean) = (runCatching {
            Journal(key, occupied).run(Snapshot(), listOf(amd), "phone", create = create, preview = true)
        }.exceptionOrNull() as SyncFailure).problem
        assertEquals(Problem.OCCUPIED, check(create = true))
        assertEquals(Problem.MISSING, check(create = false))
    }
}
