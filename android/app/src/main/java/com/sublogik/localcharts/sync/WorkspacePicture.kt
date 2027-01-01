package com.sublogik.localcharts.sync

import android.graphics.BitmapFactory
import java.security.MessageDigest
import java.util.Base64

/** A drawing refers to a picture by content hash. Verify the header and hash
 * before accepting it. SQLite keeps one binary blob, without base64 copies. */
internal object WorkspacePicture {
    private const val MAX_BYTES = 600_000
    private const val MAX_SIDE = 2000
    private const val HEX = "0123456789abcdef"

    fun hash(bytes: ByteArray): String = buildString(64) {
        for (byte in MessageDigest.getInstance("SHA-256").digest(bytes)) {
            append(HEX[(byte.toInt() and 255) ushr 4])
            append(HEX[byte.toInt() and 15])
        }
    }

    private fun header(bytes: ByteArray): BitmapFactory.Options {
        require(bytes.size in 1..MAX_BYTES)
        val image = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, image)
        require(image.outWidth in 1..MAX_SIDE && image.outHeight in 1..MAX_SIDE)
        require(image.outMimeType == "image/png" || image.outMimeType == "image/jpeg")
        return image
    }

    fun read(name: String, raw: ByteArray): ByteArray {
        val doc = ExactJson.read(raw)
        val encoded = doc["data"] as String
        require(encoded.length <= MAX_BYTES / 3 * 4)
        val bytes = Base64.getDecoder().decode(encoded)
        val image = header(bytes)
        require(doc["mime"] == image.outMimeType && doc["width"] == image.outWidth.toLong()
            && doc["height"] == image.outHeight.toLong())
        val id = hash(bytes)
        require(doc["id"] == id && name == "drawingasset.$id")
        return bytes
    }

    fun document(bytes: ByteArray): Fields {
        val image = header(bytes)
        return mapOf("id" to hash(bytes), "mime" to image.outMimeType,
            "width" to image.outWidth, "height" to image.outHeight, "data" to Base64.getEncoder().encodeToString(bytes))
    }
}
