package com.sublogik.localcharts.drawing

import java.io.File
import java.io.IOException
import java.security.MessageDigest

/**
 * Atomic, 100% offline per-market drawing storage & content-addressed image asset store.
 *
 * - Drawings are keyed by feed + contract (`Instrument.key`), hashed cleanly so symbols containing
 *   `:`, `|`, `/`, `^`, or `=` never collide or break filesystem paths.
 * - Writes use temp-file + atomic rename so a failed save never corrupts previously stored drawings.
 * - Temporary [DrawingTool.RULER] entries are explicitly stripped on save.
 * - Image assets are stored by SHA-256 hash matching desktop `store::asset_store` & `WorkspacePicture`.
 */
class DrawingStore(private val rootDir: File) {
    private val drawingsDir get() = File(rootDir, "drawings")
    private val assetsDir get() = File(rootDir, "drawing_assets")

    fun marketFile(market: String): File = File(drawingsDir, "${sha256Hex(market.toByteArray(Charsets.UTF_8))}.json")

    fun load(market: String): Result<List<ChartDrawing>> = runCatching {
        val file = marketFile(market)
        if (!file.exists()) return@runCatching emptyList()
        DrawingCodec.decodeListFromJson(file.readText(Charsets.UTF_8))
    }

    /** Atomically writes drawings for [market], returning Failure on any I/O error without harming prior data. */
    fun save(market: String, drawings: List<ChartDrawing>): Result<Unit> = runCatching {
        val persisted = drawings.filter { !it.tool.isTemporary }
        val file = marketFile(market)
        if (persisted.isEmpty()) {
            if (file.exists() && !file.delete()) throw IOException("Could not delete empty drawing file")
            return@runCatching
        }
        if (!drawingsDir.exists() && !drawingsDir.mkdirs()) {
            throw IOException("Could not create drawings directory: ${drawingsDir.path}")
        }
        val payload = DrawingCodec.encodeListToJson(persisted).toByteArray(Charsets.UTF_8)
        val tmp = File(drawingsDir, "${file.name}.tmp.${System.nanoTime()}")
        try {
            tmp.outputStream().use { out ->
                out.write(payload)
                out.fd.sync()
            }
            if (!tmp.renameTo(file)) {
                // On Windows/some filesystems renameTo fails when destination exists; replace safely.
                tmp.copyTo(file, overwrite = true)
                tmp.delete()
            }
        } catch (t: Throwable) {
            tmp.delete()
            throw t
        }
    }

    /** Stores PNG or JPEG image bytes under their SHA-256 content hash (max 600 KB). */
    fun saveImageAsset(bytes: ByteArray): Result<String> = runCatching {
        require(bytes.size in 1..MAX_IMAGE_BYTES) { "Image size out of range (1..$MAX_IMAGE_BYTES bytes)" }
        require(isPng(bytes) || isJpeg(bytes)) { "Only PNG and JPEG images are supported" }
        val hash = sha256Hex(bytes)
        if (!assetsDir.exists() && !assetsDir.mkdirs()) {
            throw IOException("Could not create image assets directory")
        }
        val file = File(assetsDir, hash)
        if (!file.exists()) {
            val tmp = File(assetsDir, "$hash.tmp.${System.nanoTime()}")
            try {
                tmp.outputStream().use { out ->
                    out.write(bytes)
                    out.fd.sync()
                }
                if (!tmp.renameTo(file)) {
                    tmp.copyTo(file, overwrite = true)
                    tmp.delete()
                }
            } catch (t: Throwable) {
                tmp.delete()
                throw t
            }
        }
        hash
    }

    fun loadImageAsset(hash: String): ByteArray? {
        if (!HASH_REGEX.matches(hash)) return null
        val file = File(assetsDir, hash)
        return if (file.isFile) runCatching { file.readBytes() }.getOrNull() else null
    }

    companion object {
        const val MAX_IMAGE_BYTES = 600_000
        private val HASH_REGEX = Regex("[0-9a-f]{64}")
        private const val HEX = "0123456789abcdef"

        fun sha256Hex(bytes: ByteArray): String = buildString(64) {
            for (b in MessageDigest.getInstance("SHA-256").digest(bytes)) {
                append(HEX[(b.toInt() and 0xFF) ushr 4])
                append(HEX[b.toInt() and 0x0F])
            }
        }

        private fun isPng(b: ByteArray): Boolean = b.size >= 8 &&
            b[0] == 0x89.toByte() && b[1] == 0x50.toByte() && b[2] == 0x4E.toByte() && b[3] == 0x47.toByte()

        private fun isJpeg(b: ByteArray): Boolean = b.size >= 3 &&
            b[0] == 0xFF.toByte() && b[1] == 0xD8.toByte() && b[2] == 0xFF.toByte()
    }
}
