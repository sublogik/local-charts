package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Instrument
import java.util.UUID

/** A foreground exchange on one paired link. The database survives the socket
 * and the process, including the exact request whose reply was interrupted. */
internal class DirectWorkspace(
    private val db: WorkspaceDb,
    private val channel: WorkspaceChannel
) {
    data class Review(
        val workspace: String, val cursor: Fields, val sharing: List<*>,
        val local: List<Instrument>, val remote: Int, val merged: Int,
        val lists: Int, val layouts: Int, val others: Int, val drawings: Int,
        val templates: Int, val settings: Int
    )

    data class Result(
        val stars: List<Instrument>?,
        val lists: List<NamedList>,
        val layouts: List<ChartLayout>,
        val delivery: String?,
        val intervals: SyncedIntervals? = null,
        val layoutVersions: Map<String, LayoutVersion> = emptyMap(),
        val artworkVersion: Long = 0L,
        val templates: List<WorkspaceTemplate> = emptyList(),
        val preferences: SyncedPreferences? = null,
        val favoriteTools: SyncedFavoriteTools? = null,
        val favoriteIndicators: SyncedFavoriteIndicators? = null
    )

    // Retain at most the last display model. A drawing update or an
    // unchanged check doesn't reopen every watchlist and layout on the phone.
    private var savedLists = -1L
    private var savedFavorites = -1L
    private var savedLayouts = -1L
    private var savedTimeframes = -1L
    private var savedArtwork = -1L
    private var savedTemplates = -1L
    private var savedPreferences = -1L
    private val current get() = savedLists == db.listRevision && savedFavorites == db.favoriteRevision &&
        savedLayouts == db.layoutRevision && savedTimeframes == db.timeframeRevision &&
        savedArtwork == db.artworkRevision && savedTemplates == db.templateRevision &&
        savedPreferences == db.preferenceRevision
    private var cachedSharing: List<*>? = null
    private var cachedSnapshot: Result? = null

    val namedLists = WorkspaceLists(db)
    val artwork = WorkspaceArtwork(db)
    val templates = WorkspaceTemplates(db)
    val settings = WorkspaceSettings(db)
    val layouts = WorkspaceLayouts(db)
    val timeframes = WorkspaceTimeframes(db)
    val favorites = WorkspaceFavorites(db)

    fun discardConflicts(): Int = WorkspaceBatch.discardStale(db) + namedLists.discardStale()

    private fun stars() = db.record(WorkspaceList.FAVORITES)?.bytes?.let(WorkspaceList::read) ?: WorkspaceList.EMPTY

    private fun fetch(): Fields {
        val before = db.get("page")
        val compatible = before?.takeIf { it["format"] == "workspace" }
        val installed = db.get("installed")
        val query = mutableMapOf("format" to "workspace", "pack" to true, "since" to compatible?.get("cursor"),
            "sharing" to compatible?.get("sharing"))
        if (installed != null) query["installed"] = installed
        val request = mapOf("fetch" to query)
        return channel.request(ExactJson.write(request)).use { source ->
            db.receive(source, before, installed != null) {
                // Save the old membership only when replacing the favorites.
                // A change to a drawing must not rewrite a large watchlist.
                if (db.get("base") == null) db.set("base", stars().baseline())
            }
        }
    }

    private fun summary(page: Fields, local: List<Instrument>): Review {
        val sharing = page["sharing"] as List<*>
        val remote = if ("watchlists" in sharing) stars() else WorkspaceList.EMPTY
        val merged = if ("watchlists" in sharing) {
            remote.mergedCount(db.get("base") ?: remote.baseline(), local)
        } else local.size
        val lists = if ("watchlists" in sharing) db.count("watchlists", "watchlist") else 0
        val layouts = if ("layouts" in sharing) db.count("layouts", "layout") else 0
        val others = if ("watchlists" in sharing && db.liveTag(WorkspaceList.FAVORITES) != null) lists - 1 else lists
        val drawings = if ("layouts" in sharing)
            db.count("layouts", "layoutdrawing") + db.count("layouts", "syncdrawing") else 0
        val templates = if ("templates" in sharing)
            WorkspaceTemplate.kinds.sumOf { db.count("templates", it) } else 0
        val settings = if ("preferences" in sharing) db.count("preferences", "setting") else 0
        return Review(page["workspace"] as String, ExactJson.obj(page["cursor"]), sharing,
            local, remote.items.size, merged, lists, layouts, others, drawings, templates, settings)
    }

    /** Read for review only. No acknowledgement or change to the phone's lists. */
    fun preview(local: List<Instrument>): Review {
        if (db.get("pending") != null) throw WorkspaceFailure("pending")
        return summary(fetch(), local)
    }

    private fun acknowledge(page: Fields) {
        val cursor = ExactJson.obj(page["cursor"])
        if (db.get("accepted") == cursor && page["review"] == false) return
        val request = ExactJson.write(mapOf("ack" to mapOf("cursor" to cursor)))
        val accepted = channel.request(request).use { WorkspaceWire.response(it, "acknowledged") }
        require(accepted["cursor"] == cursor)
        db.write {
            db.set("accepted", cursor)
            // The PC just acknowledged this exact page. An offline restart
            // must not require one more online fetch to show the approved data.
            if (page["review"] == true) db.set("page", page + ("review" to false))
        }
    }

    private fun send(pending: Fields) {
        val request = ExactJson.write(pending["request"])
        val answer = try {
            channel.request(request).use { WorkspaceWire.response(it, "answer") }
        } catch (failure: WorkspaceFailure) {
            // A saved answer is always checked first on the PC. Any protocol
            // Fault rolls back on the PC, so `pending` never committed.
            when (failure.reason) {
                "out_of_order", "review" -> {
                    db.set("pending", null)
                    return
                }
                "forbidden", "invalid", "newer" -> {
                    db.set("pending", null)
                    if ("favorites" in pending) {
                        if (failure.reason == "forbidden") {
                            val latest = fetch()
                            val sharing = (latest["sharing"] as? List<*>).orEmpty()
                            if ("preferences" !in sharing) return
                        }
                        favorites.discard(pending)
                        throw WorkspaceFailure("conflict")
                    }
                    if ("batch" !in pending) throw failure
                    if (failure.reason == "forbidden") {
                        // Distinguish revoked phone or disabled category from a
                        // policy-refused edit (e.g. deleting a desktop layout with
                        // hidden fields or offline drawings).
                        val latest = fetch()
                        val sharing = (latest["sharing"] as? List<*>).orEmpty()
                        if (!WorkspaceBatch.scopes(db, pending).all { it in sharing }) return
                    }
                    WorkspaceBatch.discard(db, pending)
                    throw WorkspaceFailure("conflict")
                }
                else -> throw failure
            }
        }
        if (answer["outcome"] == "full") {
            // The retained receipt will always say full. Keep the draft, and
            // obtain a new turn on the next attempt after space is available.
            db.set("pending", null)
            throw WorkspaceFailure("full")
        }
        val outcome = ExactJson.obj(answer["outcome"])
        require(outcome.size == 1)
        db.write {
            when {
                "committed" in outcome -> {
                    val tag = WorkspaceWire.tag(outcome["committed"])
                    if ("batch" in pending) {
                        WorkspaceBatch.committed(db, pending, tag)
                    } else if ("timeframes" in pending) {
                        timeframes.committed(pending, tag)
                    } else if ("favorites" in pending) {
                        favorites.committed(pending, tag)
                    } else if ("list" in pending) {
                        db.set("sentList", pending.minus("request") + ("tag" to tag))
                    } else {
                        db.set("base", ExactJson.obj(pending["target"]))
                        db.set("committed", tag)
                    }
                }
                "conflict" in outcome -> require((outcome["conflict"] as List<*>).isNotEmpty())
                else -> throw WorkspaceFailure("newer")
            }
            db.set("pending", null)
        }
    }

    /** [applied] was saved in the same preferences edit as the displayed stars.
     * A crash on either side of that write leaves an unambiguous base. */
    fun sync(local: List<Instrument>, applied: String?, approval: Review? = null): Result {
        if (approval == null && db.get("accepted") == null) throw WorkspaceFailure("review")
        val delivery = db.get("delivery")
        if (delivery != null) db.write {
            if (delivery["id"] == applied) db.set("base", null)
            db.set("delivery", null)
        }
        db.get("pending")?.let { send(it) }
        // Each queued change gets a bounded, recoverable request.
        val queued = db.changes()
        repeat(queued + 5) { attempt ->
            val page = fetch()
            if (attempt == 0 && approval != null) {
                if (approval != summary(page, local)) throw WorkspaceFailure("review")
            } else if (page["review"] == true || db.get("accepted") == null) {
                throw WorkspaceFailure("review")
            }
            acknowledge(page)
            val sharing = page["sharing"] as List<*>
            // Always contact the PC and validate permissions first. If the
            // catalog didn't change and there is no outstanding work, reuse
            // the displayed lists without unpacking thousands of rows.
            if (attempt == 0 && queued == 0 && current &&
                cachedSharing == sharing && cachedSnapshot?.stars == local &&
                db.get("base") == null && db.get("committed") == null) {
                return snapshot(applied)
            }
            val batch = if (queued == 0) null else WorkspaceBatch.next(db, page)
            if (batch != null) {
                db.set("pending", batch)
                send(batch)
                return@repeat
            }
            val tf = if (queued == 0) null else timeframes.next(page)
            if (tf != null) {
                db.set("pending", tf)
                send(tf)
                return@repeat
            }
            val favs = if (queued == 0) null else favorites.next(page)
            if (favs != null) {
                db.set("pending", favs)
                send(favs)
                return@repeat
            }
            if ("watchlists" !in sharing) return snapshot(applied)
            val stored = db.record(WorkspaceList.FAVORITES)
            val visible = stored?.bytes?.let(WorkspaceList::read) ?: WorkspaceList.EMPTY
            val ids = visible.baseline()
            var base = db.get("base") ?: ids
            val justSent = db.get("committed")
            if (justSent != null) {
                // Only the commit we sent can identify the new rows. An
                // intervening recreation by the desktop has a different tag.
                if (stored?.tag == justSent) {
                    base = base.mapValues { (key, value) ->
                        if ((value as List<*>).isEmpty()) ids[key] ?: value else value
                    }
                }
                db.write {
                    db.set("base", base)
                    db.set("committed", null)
                }
            }
            val edit = visible.patch(base, local, stored == null)
            if (edit == null) {
                val named = namedLists.next(page)
                if (named != null) {
                    db.set("pending", named)
                    send(named)
                    return@repeat
                }
                val token = if (local == visible.items) {
                    if (db.get("base") != null) db.set("base", null)
                    applied
                } else {
                    val id = UUID.randomUUID().toString()
                    db.set("delivery", mapOf("id" to id))
                    id
                }
                return snapshot(token)
            }
            val change = mapOf(
                "name" to WorkspaceList.FAVORITES, "expected" to stored?.tag,
                "value" to WorkspaceWire.envelope(edit, System.currentTimeMillis())
            )
            val push = mapOf("turn" to page["turn"], "id" to WorkspaceWire.newId(), "changes" to listOf(change))
            val target = local.associate { it.key to (base[it.key] ?: ids[it.key] ?: emptyList<Number>()) }
            val pending = mapOf("request" to mapOf("push" to push), "target" to target)
            db.set("pending", pending)
            send(pending)
        }
        throw WorkspaceFailure("conflict")
    }

    fun snapshot(delivery: String?): Result {
        val sharing = db.get("page")?.get("sharing") as? List<*> ?: emptyList<Any>()
        val prior = cachedSnapshot?.takeIf { cachedSharing == sharing }
        if (current && prior != null) {
            return if (prior.delivery == delivery) prior else prior.copy(delivery = delivery)
        }
        val lists = when {
            "watchlists" !in sharing -> emptyList()
            prior != null && savedLists == db.listRevision -> prior.lists
            else -> namedLists.snapshot()
        }
        val favorites = when {
            "watchlists" !in sharing -> null
            prior != null && savedFavorites == db.favoriteRevision -> prior.stars
            else -> stars().items
        }
        val (layouts, layoutVersions) = when {
            "layouts" !in sharing -> emptyList<ChartLayout>() to emptyMap<String, LayoutVersion>()
            prior != null && savedLayouts == db.layoutRevision -> prior.layouts to prior.layoutVersions
            else -> this.layouts.snapshotWithVersions()
        }
        val intervals = when {
            "preferences" !in sharing -> null
            prior != null && savedTimeframes == db.timeframeRevision -> prior.intervals
            else -> timeframes.snapshot()
        }
        val artworkVersion = if ("layouts" in sharing) db.artworkRevision else -1L
        val templatesList = when {
            "templates" !in sharing -> emptyList()
            prior != null && savedTemplates == db.templateRevision -> prior.templates
            else -> templates.snapshot()
        }
        val prefs = when {
            prior != null && savedPreferences == db.preferenceRevision -> prior.preferences
            else -> settings.snapshotPreferences(sharing)
        }
        val favTools = when {
            "preferences" !in sharing -> null
            prior != null && savedPreferences == db.preferenceRevision -> prior.favoriteTools
            else -> this.favorites.snapshotTools()
        }
        val favIndicators = when {
            "preferences" !in sharing -> null
            prior != null && savedPreferences == db.preferenceRevision -> prior.favoriteIndicators
            else -> this.favorites.snapshotIndicators()
        }
        savedLists = db.listRevision
        savedFavorites = db.favoriteRevision
        savedLayouts = db.layoutRevision
        savedTimeframes = db.timeframeRevision
        savedArtwork = db.artworkRevision
        savedTemplates = db.templateRevision
        savedPreferences = db.preferenceRevision
        cachedSharing = sharing
        return Result(
            favorites, lists, layouts, delivery, intervals, layoutVersions, artworkVersion,
            templatesList, prefs, favTools, favIndicators
        ).also { cachedSnapshot = it }
    }
}
