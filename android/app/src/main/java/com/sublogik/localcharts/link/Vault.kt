package com.sublogik.localcharts.link

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.File
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.ProviderException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** An address of the PC, and when it last said that it is served there. */
internal data class Route(val address: Address, val seen: Long)

/** A PC this phone has a key for. No automatic toString. */
internal class Pc(val key: ByteArray, val pin: ByteArray, val port: Int, val routes: List<Route>, val last: Address? = null) {
    fun with(port: Int = this.port, routes: List<Route> = this.routes, last: Address? = this.last) =
        Pc(key, pin, port, routes, last)

    /** The PC lists what it serves now. A kind that it leaves out may only be down for a moment, as Tailscale
     * while it updates: its last addresses are kept for a month, or a phone at home would lose the way back in
     * from elsewhere. */
    fun told(port: Int, listed: List<Address>, now: Long): Pc {
        if (listed.isEmpty() || port !in PairingCode.ports) return this
        val kept = routes.filter { route ->
            listed.none { it.tailscale == route.address.tailscale } && now - route.seen < KEPT
        }
        return with(port = port, routes = (listed.distinct().map { Route(it, now) } + kept).take(16))
    }

    companion object {
        const val KEPT = 30L * 86_400_000
    }
}

/** A pairing that has begun: the PC may have said yes already, with the answer lost on the way. */
internal class Begun(val pc: Pc, val secret: String, val until: Long)

internal class Held(val pc: Pc?, val begun: Begun?)

/** Where the keys are. Every call can block and may throw [IOException]. */
internal interface Safe {
    fun load(): Held
    fun save(held: Held)
    /** Throws when something of it is left. */
    fun wipe()
}

/** A file that only this app on this phone can read, even with the storage in hand: sealed with a key that
 * never leaves the Android Keystore. It is kept out of backups by its place. */
internal class SealedFile(private val file: File, private val alias: String) {
    private fun secret(create: Boolean): SecretKey {
        val store = KeyStore.getInstance(SERVICE).apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        if (!create) throw IOException("key")
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, SERVICE).run {
            init(KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256).setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build())
            generateKey()
        }
    }

    private inline fun <T> guarded(work: () -> T): T = try {
        work()
    } catch (e: GeneralSecurityException) {
        throw IOException("keystore", e)
    } catch (e: ProviderException) {
        throw IOException("keystore", e)
    }

    /** Null when there is none. */
    fun read(): ByteArray? = guarded {
        val store = AtomicFile(file)
        val wire = try { store.readFully() } catch (e: java.io.FileNotFoundException) {
            if (file.exists()) throw e
            return null
        }
        if (wire.size < 28) throw IOException("size")
        Cipher.getInstance(CIPHER).run {
            init(Cipher.DECRYPT_MODE, secret(false), GCMParameterSpec(128, wire, 0, 12))
            updateAAD(alias.toByteArray())
            doFinal(wire, 12, wire.size - 12)
        }
    }

    fun write(plain: ByteArray) = guarded {
        val wire = Cipher.getInstance(CIPHER).run {
            init(Cipher.ENCRYPT_MODE, secret(true))
            updateAAD(alias.toByteArray())
            iv + doFinal(plain)
        }
        file.parentFile?.mkdirs()
        val store = AtomicFile(file)
        val stream = store.startWrite()
        try {
            stream.write(wire)
            stream.fd.sync()
            store.finishWrite(stream)
        } catch (e: IOException) {
            store.failWrite(stream)
            throw e
        }
        if (file.length() != wire.size.toLong()) throw IOException("write")
    }

    /** Throws when the file is still there. */
    fun wipe() {
        try {
            // The key first: without it the file is noise, whatever the storage keeps of it.
            guarded { KeyStore.getInstance(SERVICE).apply { load(null); deleteEntry(alias) } }
        } catch (_: IOException) {
            // Without the file the key opens nothing.
        } finally { AtomicFile(file).delete() }
        if (file.exists()) throw IOException("delete")
    }

    private companion object {
        const val SERVICE = "AndroidKeyStore"
        const val CIPHER = "AES/GCM/NoPadding"
    }
}

/** The PC's address, its certificate's fingerprint and this phone's key for it. */
internal class Vault(dir: File, alias: String = "lc.link.v1") : Safe {
    private val file = SealedFile(File(dir, "pc.bin"), alias)

    override fun load(): Held {
        val plain = file.read() ?: return Held(null, null)
        return try { DataInputStream(ByteArrayInputStream(plain)).use(::read) } finally { plain.fill(0) }
    }

    override fun save(held: Held) {
        if (held.pc == null && held.begun == null) return wipe()
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { write(it, held) }
        val plain = bytes.toByteArray()
        try { file.write(plain) } finally { plain.fill(0) }
    }

    override fun wipe() = file.wipe()

    private fun read(input: DataInputStream): Held {
        if (input.readInt() != VERSION) throw IOException("version")
        val pc = if (input.readBoolean()) pc(input) else null
        val begun = if (input.readBoolean()) Begun(pc(input), input.readUTF(), input.readLong()) else null
        return Held(pc, begun)
    }

    private fun pc(input: DataInputStream): Pc {
        val key = ByteArray(32).also(input::readFully)
        val pin = ByteArray(32).also(input::readFully)
        val port = input.readInt()
        val last = Address.read(input.readUTF())
        val routes = List(input.readInt().also { if (it !in 0..16) throw IOException("routes") }) {
            val address = Address.read(input.readUTF())
            val seen = input.readLong()
            address?.let { Route(it, seen) }
        }.filterNotNull()
        return Pc(key, pin, port, routes, last)
    }

    private fun write(output: DataOutputStream, held: Held) {
        output.writeInt(VERSION)
        output.writeBoolean(held.pc != null)
        held.pc?.let { write(output, it) }
        output.writeBoolean(held.begun != null)
        held.begun?.let {
            write(output, it.pc)
            output.writeUTF(it.secret)
            output.writeLong(it.until)
        }
    }

    private fun write(output: DataOutputStream, pc: Pc) {
        output.write(pc.key)
        output.write(pc.pin)
        output.writeInt(pc.port)
        output.writeUTF(pc.last?.text.orEmpty())
        output.writeInt(pc.routes.size)
        for (route in pc.routes) {
            output.writeUTF(route.address.text)
            output.writeLong(route.seen)
        }
    }

    private companion object { const val VERSION = 1 }
}
