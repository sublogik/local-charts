package com.sublogik.localcharts.data

import android.content.Context
import androidx.core.content.edit
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.sync.ExactJson
import com.sublogik.localcharts.sync.LayoutIndex
import java.util.UUID

/** Only a user-saved local copy enters preferences. Desktop previews stay
 * in the encrypted workspace index and never overwrite the original. */
internal class LayoutLibrary(context: Context, name: String = "phoneLayouts") {
    private val prefs by lazy { context.getSharedPreferences(name, Context.MODE_PRIVATE) }
    private val initial by lazy {
        runCatching {
            val text = prefs.getString("saved", null) ?: return@runCatching emptyList()
            LayoutIndex.restore(ExactJson.read(text.toByteArray())["items"])
        }
    }
    private var saved: List<ChartLayout>? = null
    val local get() = saved ?: initial.getOrDefault(emptyList())
    val unreadable get() = initial.isFailure
    var current: ChartLayout? = null
        private set
    var page = 0
        private set
    var dirty = false
        private set
    val selected = linkedSetOf<Int>()
    var selecting = false
        private set
    val onPhone get() = current?.id?.startsWith("phone.") == true
    val synced get() = current?.id?.startsWith("layout.") == true

    fun open(next: ChartLayout?) {
        current = next
        page = 0
        dirty = false
        selectMode(false)
    }

    fun syncUpdate(next: ChartLayout) {
        current = next
        dirty = false
        showPage(page)
        selectMode(false)
    }

    fun showPage(next: Int) {
        val last = (current?.slots?.lastIndex ?: 0) / ChartLayout.PAGE
        page = next.coerceIn(0, last)
    }

    fun indices(): IntRange {
        val slots = current?.slots ?: return IntRange.EMPTY
        val first = page * ChartLayout.PAGE
        return first until minOf(first + ChartLayout.PAGE, slots.size)
    }

    fun selectMode(value: Boolean) {
        selected.clear()
        selecting = value
    }

    fun choose(index: Int) {
        if (index !in (current?.slots?.indices ?: IntRange.EMPTY)) return
        selecting = true
        if (!selected.add(index)) selected.remove(index)
    }

    fun selectAll() {
        val slots = current?.slots ?: return
        selecting = true
        if (selected.size == slots.size) selected.clear() else selected.addAll(slots.indices)
    }

    private fun commit(items: List<ChartLayout>) {
        check(!unreadable && items.size <= ChartLayout.MAX_LOCAL)
        val bytes = ExactJson.write(mapOf("items" to LayoutIndex.store(items)))
        prefs.edit { putString("saved", bytes.toString(Charsets.UTF_8)) }
        saved = items
    }

    fun saveCopy(title: String): Boolean {
        val layout = current ?: return false
        if (title.isBlank() || unreadable || local.size >= ChartLayout.MAX_LOCAL) return false
        val copy = layout.copy(id = "phone." + UUID.randomUUID(), title = title.trim().take(96))
        commit(listOf(copy) + local)
        current = copy
        dirty = false
        selectMode(false)
        return true
    }

    fun change(value: ChartLayout?) {
        val old = current ?: return
        require(value == null || value.id == old.id)
        if (old != value) {
            if (onPhone) {
                check(local.any { it.id == old.id })
                commit(local.mapNotNull { if (it.id == old.id) value else it })
            } else {
                dirty = value != null
            }
            current = value
            showPage(page)
        }
        selectMode(false)
    }
}
