package com.sublogik.localcharts.sync

import android.util.JsonReader
import android.util.JsonToken
import android.util.JsonWriter
import java.io.ByteArrayOutputStream
import java.math.BigInteger

internal typealias Fields = Map<String, Any?>

/**
 * Keep 64-bit row and section identifiers exact, even above Long.MAX_VALUE.
 * The platform JSONObject reader may round unknown integers through a double.
 * All fields, including the ones this phone doesn't display, survive a write.
 */
internal object ExactJson {
    @Suppress("UNCHECKED_CAST")
    fun obj(value: Any?): Fields = value as? Fields ?: error("Invalid record")

    fun read(bytes: ByteArray): Fields = read(bytes.inputStream())

    fun read(source: java.io.InputStream): Fields =
        JsonReader(source.reader(Charsets.UTF_8)).use { input ->
            val fields = obj(input.readValue(0))
            require(input.peek() == JsonToken.END_DOCUMENT)
            fields
        }

    /** One value in a larger stream, without materializing the rest of it. */
    fun element(reader: JsonReader): Any? = reader.readValue(0)

    private fun JsonReader.readValue(depth: Int): Any? {
        require(depth <= 60)
        return when (peek()) {
            JsonToken.BEGIN_OBJECT -> {
                beginObject()
                val map = linkedMapOf<String, Any?>()
                while (hasNext()) {
                    val name = nextName()
                    require(map.size < 8192 && !map.containsKey(name))
                    map[name] = readValue(depth + 1)
                }
                endObject()
                map
            }
            JsonToken.BEGIN_ARRAY -> {
                beginArray()
                val list = ArrayList<Any?>()
                while (hasNext()) {
                    require(list.size < 100_000)
                    list.add(readValue(depth + 1))
                }
                endArray()
                list
            }
            JsonToken.NUMBER -> {
                val raw = nextString()
                require(raw.length <= 128)
                raw.toLongOrNull() ?: if (raw.any { it in ".eE" }) raw.toBigDecimal() else BigInteger(raw)
            }
            JsonToken.NULL -> { nextNull(); null }
            JsonToken.STRING -> nextString()
            JsonToken.BOOLEAN -> nextBoolean()
            else -> error("Invalid JSON value")
        }
    }

    fun write(value: Any?): ByteArray {
        val bytes = ByteArrayOutputStream()
        JsonWriter(bytes.writer(Charsets.UTF_8)).use { it.writeValue(value) }
        return bytes.toByteArray()
    }

    private fun JsonWriter.writeValue(item: Any?) {
        when (item) {
            null -> nullValue()
            is Map<*, *> -> {
                beginObject()
                item.forEach { (key, field) -> name(key as String); writeValue(field) }
                endObject()
            }
            is List<*> -> {
                beginArray()
                item.forEach { writeValue(it) }
                endArray()
            }
            is String -> value(item)
            is Number -> value(item)
            is Boolean -> value(item)
            else -> error("Unsupported JSON value")
        }
    }
}
