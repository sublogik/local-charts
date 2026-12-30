package com.sublogik.localcharts.ui

import android.content.res.Configuration
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Say
import org.junit.Assert.*
import org.junit.Test
import java.util.Locale

class LinkTextTest {
    /** The last price stays on a chart whatever stops it, so whatever is said beside it says how old it is. */
    @Test fun candlesThatAreNotKeptCurrentShowTheirAge() {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val at = System.currentTimeMillis() - 3 * 86_400_000L
        val age = moment(at)
        for (language in listOf("en", "de", "es", "fr", "hi", "pl", "ru", "zh", "zh-Hant")) {
            val context = app.createConfigurationContext(Configuration(app.resources.configuration).apply {
                setLocale(Locale.forLanguageTag(language))
            })
            for (say in Say.entries) {
                // These two say themselves how old the price is.
                if (say == Say.LIVE || say == Say.DELAYED) continue
                val words = context.words(Note(say, at))
                assertTrue("$language $say: $words", age in words)
                // A small chart cuts the end of a long sentence off.
                assertTrue("$language $say: $words", words.indexOf(age) < 45)
                assertFalse("$language $say", age in context.words(Note(say)))
            }
        }
    }
}
