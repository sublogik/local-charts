package com.sublogik.localcharts.sync

import android.content.Context
import androidx.core.net.toUri
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import com.sublogik.localcharts.data.MobileState
import java.io.File
import java.security.KeyStore
import java.util.zip.GZIPInputStream
import java.util.zip.GZIPOutputStream
import java.io.ByteArrayOutputStream
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

internal enum class Place { SERVER, FOLDER }

/** No automatic toString. Never put these fields in log messages or saved UI state. */
internal class Pairing(
    val place: Place, val address: String, val token: String, val key: WorkspaceKey,
    val create: Boolean, val device: String = WorkspaceKey.digest(WorkspaceKey.random(32)).take(32),
    val snapshot: Snapshot = Snapshot(), val syncedAt: Long = 0L
) {
    fun sending(latest: Snapshot) = Pairing(place, address, token, key, create, device, latest, syncedAt)
    fun synced(latest: Snapshot, now: Long) = Pairing(place, address, token, key, false, device, latest, now)

    fun exchange(app: Context): Exchange {
        val source = when (place) {
            Place.SERVER -> Remote(address, token, key.vault)
            Place.FOLDER -> MirroredFolder(app.contentResolver, address.toUri(), key.vault)
        }
        return SealedCache(File(app.cacheDir, "workspace-" + key.vault), source)
    }
}

/** Store each checkpoint before pointing the UI preferences at it. The alias
 * never leaves Android Keystore. A failed write leaves the old file usable. */
internal class ProtectedStore(private val app: Context, private val alias: String = "lc.sync.v1") {
    private val root = File(app.noBackupFilesDir, alias)
    private val service = "AndroidKeyStore"
    private val id = Regex("[a-f0-9]{64}")

    private fun secret(create: Boolean): SecretKey {
        val store = KeyStore.getInstance(service).apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        if (!create) throw SyncFailure(Problem.STORE)
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, service)
        generator.init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setRandomizedEncryptionRequired(true).build())
        return generator.generateKey()
    }

    private fun document(pair: Pairing) = mapOf(
        "version" to 1L, "place" to pair.place.name, "address" to pair.address,
        "key" to pair.key.code(), "token" to pair.token, "new" to pair.create, "device" to pair.device,
        "packets" to pair.snapshot.packets.toList(), "previous" to pair.snapshot.previous,
        "lists" to pair.snapshot.lists.map { list ->
            mapOf("id" to list.id, "title" to list.title, "symbols" to list.symbols.map { it.key }, "names" to list.names)
        }, "layouts" to LayoutIndex.store(pair.snapshot.layouts),
        "names" to pair.snapshot.names, "partial" to pair.snapshot.partial, "time" to pair.syncedAt,
        "pending" to pair.snapshot.pending?.let { mapOf("packet" to it.packet, "base" to it.base) }
    )

    private fun names(value: Any?): Map<String, String> =
        value?.let { ExactJson.obj(it).mapValues { name -> name.value as String } }.orEmpty()

    private fun restore(doc: Fields): Pairing {
        if (doc["version"] != 1L) throw SyncFailure(Problem.NEWER)
        val lists = (doc["lists"] as List<*>).map {
            val row = ExactJson.obj(it)
            NamedList(row["id"] as String, row["title"] as String, (row["symbols"] as List<*>).map { symbol ->
                requireNotNull(MobileState.parseKey(symbol as String))
            }, names(row["names"]))
        }
        val snapshot = Snapshot((doc["packets"] as List<*>).map { it as String }.toSet(),
            ExactJson.obj(doc["previous"]).mapValues { it.value as String }, lists,
            LayoutIndex.restore(doc["layouts"]), doc["partial"] == true, doc["pending"]?.let {
                val pending = ExactJson.obj(it)
                Pending(pending["packet"] as String, ExactJson.obj(pending["base"]).mapValues { it.value as String })
            }, names(doc["names"]))
        return Pairing(Place.valueOf(doc["place"] as String), doc["address"] as String, doc["token"] as String,
            WorkspaceKey.parse(doc["key"] as String), doc["new"] as Boolean, doc["device"] as String,
            snapshot, doc["time"] as Long)
    }

    fun save(pairing: Pairing): String = safely {
        val content = ExactJson.write(document(pairing))
        require(content.size <= LIMIT)
        val packed = ByteArrayOutputStream()
        try { GZIPOutputStream(packed).use { it.write(content) } } finally { content.fill(0) }
        val cipher = Cipher.getInstance(WorkspaceKey.TRANSFORM)
        cipher.init(Cipher.ENCRYPT_MODE, secret(true))
        cipher.updateAAD(alias.toByteArray())
        require(cipher.iv.size == 12)
        val wire = cipher.iv + cipher.doFinal(packed.toByteArray())
        val name = WorkspaceKey.digest(wire)
        root.mkdirs()
        val file = AtomicFile(File(root, name))
        val stream = file.startWrite()
        try {
            stream.write(wire)
            stream.fd.sync()
            file.finishWrite(stream)
        } catch (e: Exception) {
            file.failWrite(stream)
            throw e
        }
        // AtomicFile.finishWrite logs rename errors on some Android versions.
        // Do not point preferences at an unreadable checkpoint.
        check(file.baseFile.isFile && file.baseFile.length() == wire.size.toLong())
        name
    }

    fun load(name: String): Pairing = safely {
        require(id.matches(name))
        val wire = AtomicFile(File(root, name)).openRead().use { it.bounded(LIMIT + 65536) }
        require(WorkspaceKey.digest(wire) == name)
        val cipher = Cipher.getInstance(WorkspaceKey.TRANSFORM)
        cipher.init(Cipher.DECRYPT_MODE, secret(false), GCMParameterSpec(128, wire, 0, 12))
        cipher.updateAAD(alias.toByteArray())
        val packed = cipher.doFinal(wire, 12, wire.size - 12)
        val bytes = GZIPInputStream(packed.inputStream()).use { it.bounded(LIMIT) }
        try { restore(ExactJson.read(bytes)) } finally { bytes.fill(0) }
    }

    /** Only clean up files from this installation after the new reference
     * and merged symbols have reached persistent storage together. */
    fun trim(keep: String?) {
        root.listFiles()?.forEach {
            if (it.name != keep && id.matches(it.name) && it.isFile) it.delete()
        }
    }

    fun forget() = safely {
        KeyStore.getInstance(service).apply { load(null); deleteEntry(alias) }
        trim(null)
    }

    private inline fun <T> safely(work: () -> T): T = try {
        work()
    } catch (e: SyncFailure) {
        throw e
    } catch (_: Exception) {
        throw SyncFailure(Problem.STORE)
    }

    private companion object {
        const val LIMIT = 24_000_000
    }
}
