package com.sublogik.localcharts.sync

import android.content.ContentResolver
import android.net.Uri
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.util.AtomicFile
import okhttp3.Call
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.File
import java.io.InterruptedIOException
import java.util.concurrent.TimeUnit

private val packetId = Regex("[a-f0-9]{64}")
private val packetName = Regex("lc-([a-f0-9]{32})-([a-f0-9]{64})\\.lcj")
private val tokenFormat = Regex("[a-zA-Z0-9._~-]{24,256}")

/** The workspace and packet a file belongs to, or null for a file that is not a
 * packet. Cloud clients add their own copies, such as "… (1).lcj" or one named
 * after a computer. The original stays under its exact name, and a missing one
 * is still noticed through the packets that refer to it. */
internal fun packetFile(name: String): Pair<String, String>? =
    packetName.matchEntire(name)?.destructured?.let { (vault, id) -> vault to id }

internal fun origin(input: String): String {
    val text = input.trim()
    val url = text.toHttpUrlOrNull()
    if (url == null || text.length > 512 || !text.startsWith("https://", ignoreCase = true) ||
        !url.isHttps || url.username.isNotEmpty() || url.password.isNotEmpty() ||
        text.any { it in "@\\?#" || it.isISOControl() } || '/' in text.drop(8).trimEnd('/') ||
        url.encodedPath != "/") throw SyncFailure(Problem.ADDRESS)
    return url.toString().trimEnd('/')
}

internal class Remote(address: String, token: String, vault: String) : Exchange {
    private val endpoint = origin(address) + "/v1/" + vault
    private val bearer = "Bearer $token"

    init {
        require(Regex("[a-f0-9]{32}").matches(vault))
        if (!tokenFormat.matches(token)) throw SyncFailure(Problem.PERMISSION)
    }

    private var cancelled = false
    private var active: Call? = null

    override fun cancel() = synchronized(this) {
        cancelled = true
        active
    }?.cancel() ?: Unit

    private fun request(id: String?, upload: ByteArray?, max: Int): ByteArray {
        require(id == null || packetId.matches(id))
        val url = if (id == null) endpoint else "$endpoint/$id"
        val builder = Request.Builder().url(url).header("Authorization", bearer)
            .header("Cache-Control", "no-store").header("Accept-Encoding", "identity")
        if (upload != null) builder.put(upload.toRequestBody("application/octet-stream".toMediaType()))
        val call = (if (upload == null) client else uploads).newCall(builder.build())
        synchronized(this) {
            if (cancelled) throw InterruptedIOException()
            active = call.takeIf { upload == null }
        }
        call.execute().use { reply ->
            if (upload != null && reply.code in 200..204) return ByteArray(0)
            return when (reply.code) {
                200 -> requireNotNull(reply.body).byteStream().bounded(max)
                401, 403 -> throw SyncFailure(Problem.PERMISSION)
                404 -> throw SyncFailure(Problem.MISSING)
                409 -> throw SyncFailure(Problem.OCCUPIED)
                413, 507 -> throw SyncFailure(Problem.FULL)
                in 300..399 -> throw SyncFailure(Problem.ADDRESS)
                else -> throw SyncFailure(Problem.NETWORK)
            }
        }
    }

    override fun files(): Map<String, Int> {
        val fields = ExactJson.read(request(null, null, 960_128))
        if (fields["v"] != 1L) throw SyncFailure(Problem.NEWER)
        val result = linkedMapOf<String, Int>()
        for (item in fields["packets"] as List<*>) {
            val pair = item as List<*>
            require(pair.size == 2)
            val id = pair[0] as String
            val size = pair[1] as Long
            require(size in 32..WorkspaceKey.MAX_PACKET && packetId.matches(id))
            require(result.put(id, size.toInt()) == null)
        }
        return result
    }

    override fun get(id: String, size: Int) = request(id, null, size)
    override fun put(id: String, packet: ByteArray) {
        request(id, packet, 0)
    }

    private companion object {
        // Dedicated client. A private workspace must never inherit a market
        // client's interceptors or send its token to a redirect destination.
        val client by lazy {
            OkHttpClient.Builder().followRedirects(false).followSslRedirects(false)
                .connectTimeout(9, TimeUnit.SECONDS).callTimeout(3, TimeUnit.MINUTES)
                .readTimeout(15, TimeUnit.SECONDS).writeTimeout(30, TimeUnit.SECONDS).build()
        }

        // The system may still be sending a full packet over a slow connection
        // after the last write returned. Allow for that before the reply.
        val uploads by lazy { client.newBuilder().readTimeout(3, TimeUnit.MINUTES).build() }
    }
}

/** Read exactly the directory selected in Android's file picker. Only a
 * complete, verified file becomes visible to a second device under its ID. */
internal class MirroredFolder(
    private val resolver: ContentResolver, private val tree: Uri, private val vault: String
) : Exchange {
    private val prefix = "lc-$vault-"
    private val parentId = DocumentsContract.getTreeDocumentId(tree)
    private val folder = DocumentsContract.buildDocumentUriUsingTree(tree, parentId)
    private val objects = hashMapOf<String, Uri>()
    override var shared = false
        private set

    override fun files(): Map<String, Int> {
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parentId)
        val projection = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_SIZE)
        val result = linkedMapOf<String, Int>()
        objects.clear()
        shared = false
        val cursor = resolver.query(children, projection, null, null, null) ?: throw SyncFailure(Problem.STORE)
        cursor.use {
            while (it.moveToNext()) {
                val (owner, id) = packetFile(it.getString(1) ?: continue) ?: continue
                if (owner != vault) {
                    shared = true
                    continue
                }
                if (it.isNull(2)) throw SyncFailure(Problem.INCOMPLETE)
                val size = it.getLong(2)
                if (size !in 32..WorkspaceKey.MAX_PACKET) throw SyncFailure(Problem.INCOMPLETE)
                val uri = DocumentsContract.buildDocumentUriUsingTree(tree, it.getString(0))
                if (objects.put(id, uri) != null) throw SyncFailure(Problem.CONFLICT)
                result[id] = size.toInt()
                if (result.size > 10_000) throw SyncFailure(Problem.FULL)
            }
            if (it.extras.getBoolean(DocumentsContract.EXTRA_LOADING)) throw SyncFailure(Problem.INCOMPLETE)
        }
        return result
    }

    private fun read(uri: Uri, size: Int) = resolver.openInputStream(uri)?.use { it.bounded(size) }
        ?: throw SyncFailure(Problem.INCOMPLETE)

    override fun get(id: String, size: Int) = read(objects.getValue(id), size)

    override fun put(id: String, packet: ByteArray) {
        require(packetId.matches(id) && id == WorkspaceKey.digest(packet))
        if (objects.containsKey(id)) {
            require(get(id, packet.size).contentEquals(packet))
            return
        }
        val temp = DocumentsContract.createDocument(resolver, folder,
            "application/octet-stream", "$prefix$id.partial") ?: throw SyncFailure(Problem.PERMISSION)
        var published = false
        try {
            val stream = resolver.openOutputStream(temp, "w") ?: throw SyncFailure(Problem.PERMISSION)
            stream.use { it.write(packet) }
            if (!read(temp, packet.size).contentEquals(packet)) throw SyncFailure(Problem.INCOMPLETE)
            val finalName = "$prefix$id.lcj"
            val uri = DocumentsContract.renameDocument(resolver, temp, finalName)
                ?: throw SyncFailure(Problem.PERMISSION)
            published = true
            val final = resolver.query(uri, arrayOf(Document.COLUMN_DISPLAY_NAME), null, null, null)
                ?.use { it.moveToFirst() && it.getString(0) == finalName } ?: false
            if (!final) throw SyncFailure(Problem.CONFLICT)
            objects[id] = uri
        } finally {
            if (!published) runCatching { DocumentsContract.deleteDocument(resolver, temp) }
        }
    }
}

/** The connection of one task, which ends when the user leaves the app, after
 * the packet being sent if there is one. Should its answer be lost all the same,
 * the next run finds the packet in storage and knows it from [Snapshot.pending]. */
internal class Transfer(private val open: () -> Exchange) : Exchange {
    private var source: Exchange? = null
    var stopped = false
        @Synchronized get
        private set

    @Synchronized private fun upstream(): Exchange {
        if (stopped) throw InterruptedIOException()
        return source ?: open().also { source = it }
    }

    override fun cancel() = synchronized(this) {
        stopped = true
        source
    }?.cancel() ?: Unit

    override fun files() = upstream().files()
    override fun get(id: String, size: Int) = upstream().get(id, size)
    override fun put(id: String, packet: ByteArray) = upstream().put(id, packet)
    override val shared @Synchronized get() = source?.shared == true
}

/** Do not request each immutable packet again when just one was added.
 * Only ciphertext is cached and every hit is checked against its name. */
internal class SealedCache(private val folder: File, private val upstream: Exchange) : Exchange by upstream {
    override fun get(id: String, size: Int): ByteArray {
        require(packetId.matches(id) && size in 32..WorkspaceKey.MAX_PACKET)
        val path = File(folder, id)
        if (path.length() == size.toLong()) {
            val bytes = runCatching { path.inputStream().use { it.bounded(size) } }.getOrNull()
            if (bytes != null && WorkspaceKey.digest(bytes) == id) return bytes
        }
        val wire = upstream.get(id, size)
        if (wire.size != size || WorkspaceKey.digest(wire) != id) throw SyncFailure(Problem.INVALID)
        runCatching {
            folder.mkdirs()
            val file = AtomicFile(path)
            val out = file.startWrite()
            try {
                out.write(wire)
                file.finishWrite(out)
            } catch (e: Exception) {
                file.failWrite(out)
                throw e
            }
        }
        return wire
    }
}
