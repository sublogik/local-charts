package com.sublogik.localcharts.alert

import com.sublogik.localcharts.ui.isFreshForAlertEvaluation
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class PriceAlertStoreTest {

    @get:Rule
    val tmp = TemporaryFolder()

    @Test
    fun smartDefaultSelectsUpAboveLastCloseAndDownBelow() {
        assertEquals(AlertCondition.CROSSING_UP, AlertCondition.smartDefault(150.0, 140.0))
        assertEquals(AlertCondition.CROSSING_DOWN, AlertCondition.smartDefault(130.0, 140.0))
        assertEquals(AlertCondition.CROSSING, AlertCondition.smartDefault(140.0, 140.0))
        assertEquals(AlertCondition.CROSSING, AlertCondition.smartDefault(140.0, null))
    }

    @Test
    fun atomicPersistenceRoundTripsAddUpdateDragToggleAndDelete() {
        val dir = tmp.newFolder("alerts-persist")
        val store = PriceAlertStore(dir)

        val created = store.add(
            PriceAlert(
                market = "YAHOO:NVDA",
                symbol = "NVDA",
                price = 135.50,
                condition = AlertCondition.CROSSING_UP,
                once = true,
                note = "Breakout\tlevel"
            )
        ).getOrThrow()
        assertEquals("Breakout level", created.note)
        assertEquals(1, store.activeCount("YAHOO:NVDA"))

        // Reload from disk in a fresh store instance
        val reloaded = PriceAlertStore(dir)
        val loaded = reloaded.forMarket("YAHOO:NVDA").single()
        assertEquals(created.id, loaded.id)
        assertEquals(135.50, loaded.price, 1e-9)
        assertEquals(AlertCondition.CROSSING_UP, loaded.condition)
        assertTrue(loaded.active)

        // Drag alert vertically to a new price
        reloaded.movePrice(created.id, 142.25).getOrThrow()
        assertEquals(142.25, PriceAlertStore(dir).forMarket("YAHOO:NVDA").single().price, 1e-9)

        // Toggle active -> paused
        reloaded.toggleActive(created.id).getOrThrow()
        assertEquals(0, reloaded.activeCount("YAHOO:NVDA"))
        assertFalse(PriceAlertStore(dir).forMarket("YAHOO:NVDA").single().active)

        // Edit note & condition
        reloaded.update(loaded.copy(price = 140.0, condition = AlertCondition.CROSSING, once = false, active = true, note = "Updated")).getOrThrow()
        val afterEdit = PriceAlertStore(dir).forMarket("YAHOO:NVDA").single()
        assertEquals(140.0, afterEdit.price, 1e-9)
        assertEquals(AlertCondition.CROSSING, afterEdit.condition)
        assertFalse(afterEdit.once)
        assertEquals("Updated", afterEdit.note)

        // Delete removes file cleanly when empty
        assertTrue(reloaded.delete(created.id).getOrThrow())
        assertTrue(PriceAlertStore(dir).all().isEmpty())
    }

    @Test
    fun crossingDetectionNeverFalseTriggersOnInitialLoadAndRespectsOnceVsEveryTime() {
        val dir = tmp.newFolder("alerts-eval")
        val store = PriceAlertStore(dir)

        val upOnce = store.add(
            PriceAlert(
                market = "YAHOO:NVDA",
                symbol = "NVDA",
                price = 100.0,
                condition = AlertCondition.CROSSING_UP,
                once = true
            )
        ).getOrThrow()
        val downEvery = store.add(
            PriceAlert(
                market = "YAHOO:NVDA",
                symbol = "NVDA",
                price = 95.0,
                condition = AlertCondition.CROSSING_DOWN,
                once = false
            )
        ).getOrThrow()
        val bothEvery = store.add(
            PriceAlert(
                market = "YAHOO:NVDA",
                symbol = "NVDA",
                price = 98.0,
                condition = AlertCondition.CROSSING,
                once = false
            )
        ).getOrThrow()

        // 1. Initial historical load at 97.0 MUST NEVER trigger anything!
        assertTrue(store.evaluate("YAHOO:NVDA", 97.0, nowMs = 1_000L).isEmpty())

        // 2. Identical price tick -> no trigger
        assertTrue(store.evaluate("YAHOO:NVDA", 97.0, nowMs = 2_000L).isEmpty())

        // 3. Cross UP through 98.0 and 100.0 -> fires both `bothEvery` and `upOnce`
        val upFired = store.evaluate("YAHOO:NVDA", 101.0, nowMs = 3_000L)
        assertEquals(setOf(upOnce.id, bothEvery.id), upFired.map { it.id }.toSet())

        // `upOnce` is now disabled & stamped; `bothEvery` stays active!
        val afterUp = store.forMarket("YAHOO:NVDA").associateBy { it.id }
        assertFalse(afterUp[upOnce.id]!!.active)
        assertEquals(3_000L, afterUp[upOnce.id]!!.triggeredAtMs)
        assertTrue(afterUp[bothEvery.id]!!.active)
        assertEquals(3_000L, afterUp[bothEvery.id]!!.triggeredAtMs)

        // 4. Staying above 100.0 does NOT re-trigger `bothEvery`
        assertTrue(store.evaluate("YAHOO:NVDA", 102.0, nowMs = 4_000L).isEmpty())

        // 5. Cross DOWN through 98.0 and 95.0 -> fires `bothEvery` (2nd time!) and `downEvery`, NOT `upOnce`
        val downFired = store.evaluate("YAHOO:NVDA", 94.0, nowMs = 5_000L)
        assertEquals(setOf(bothEvery.id, downEvery.id), downFired.map { it.id }.toSet())

        // 6. Bounce back above 100.0 -> `upOnce` stays inactive, `bothEvery` fires again!
        val bounceFired = store.evaluate("YAHOO:NVDA", 101.0, nowMs = 6_000L)
        assertEquals(listOf(bothEvery.id), bounceFired.map { it.id })

        // 7. Re-cross down through 95.0 -> `downEvery` fires again!
        val secondDown = store.evaluate("YAHOO:NVDA", 94.5, nowMs = 7_000L)
        assertEquals(setOf(bothEvery.id, downEvery.id), secondDown.map { it.id }.toSet())
    }

    @Test
    fun corruptFileFailsClosedAndCapacityIsBounded() {
        val dir = tmp.newFolder("alerts-bounds")
        java.io.File(dir, PriceAlertStore.FILE_NAME).writeText("{not valid json")
        val store = PriceAlertStore(dir)
        assertTrue("Corrupt file must fail closed to empty list", store.all().isEmpty())

        repeat(PriceAlertStore.MAX_ALERTS) { i ->
            assertTrue(
                store.add(
                    PriceAlert(
                        market = "BINANCE:BTCUSDT",
                        symbol = "BTCUSDT",
                        price = 50_000.0 + i,
                        condition = AlertCondition.CROSSING
                    )
                ).isSuccess
            )
        }
        val overflow = store.add(
            PriceAlert(
                market = "BINANCE:BTCUSDT",
                symbol = "BTCUSDT",
                price = 99_999.0,
                condition = AlertCondition.CROSSING
            )
        )
        assertTrue("Adding past MAX_ALERTS must fail", overflow.isFailure)
        assertEquals(PriceAlertStore.MAX_ALERTS, store.all().size)
    }

    @Test
    fun nonPositivePricesAreRejectedOnConstructMoveAndDiskDecode() {
        val dir = tmp.newFolder("alerts-nonpositive")
        assertTrue(runCatching {
            PriceAlert(market = "YAHOO:NVDA", symbol = "NVDA", price = 0.0, condition = AlertCondition.CROSSING)
        }.isFailure)
        assertTrue(runCatching {
            PriceAlert(market = "YAHOO:NVDA", symbol = "NVDA", price = -5.0, condition = AlertCondition.CROSSING)
        }.isFailure)
        assertTrue(runCatching {
            PriceAlert(market = "YAHOO:NVDA", symbol = "NVDA", price = Double.NaN, condition = AlertCondition.CROSSING)
        }.isFailure)

        val store = PriceAlertStore(dir)
        val created = store.add(
            PriceAlert(market = "YAHOO:NVDA", symbol = "NVDA", price = 120.0, condition = AlertCondition.CROSSING_UP)
        ).getOrThrow()
        assertTrue(store.movePrice(created.id, 0.0).isFailure)
        assertTrue(store.movePrice(created.id, -10.0).isFailure)
        assertTrue(store.movePrice(created.id, Double.POSITIVE_INFINITY).isFailure)
        assertEquals(120.0, store.forMarket("YAHOO:NVDA").single().price, 1e-9)

        // Malformed disk record with price <= 0 is dropped fail-closed on decode
        val raw = """{"version":1,"alerts":[
            {"id":"bad0","market":"YAHOO:NVDA","symbol":"NVDA","price":0.0,"condition":"crossing","once":true,"active":true,"note":"","createdAtMs":1},
            {"id":"bad1","market":"YAHOO:NVDA","symbol":"NVDA","price":-4.5,"condition":"crossing","once":true,"active":true,"note":"","createdAtMs":1},
            {"id":"ok1","market":"YAHOO:NVDA","symbol":"NVDA","price":125.0,"condition":"crossing_up","once":true,"active":true,"note":"","createdAtMs":1}
        ]}"""
        val decoded = PriceAlertStore.decodeJson(raw)
        assertEquals(listOf("ok1"), decoded.map { it.id })
    }

    @Test
    fun staleDiskCachedStatusesAreExcludedFromAlertEvaluation() {
        assertFalse(com.sublogik.localcharts.data.QuoteState.Status.SAVED.isFreshForAlertEvaluation())
        assertFalse(com.sublogik.localcharts.data.QuoteState.Status.OFFLINE.isFreshForAlertEvaluation())
        assertFalse(com.sublogik.localcharts.data.QuoteState.Status.LOADING.isFreshForAlertEvaluation())
        assertTrue(com.sublogik.localcharts.data.QuoteState.Status.STREAMING.isFreshForAlertEvaluation())
        assertTrue(com.sublogik.localcharts.data.QuoteState.Status.DELAYED.isFreshForAlertEvaluation())
        assertTrue(com.sublogik.localcharts.data.QuoteState.Status.REFRESHING.isFreshForAlertEvaluation())
    }
}
