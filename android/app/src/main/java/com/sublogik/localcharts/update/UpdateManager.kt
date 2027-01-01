package com.sublogik.localcharts.update

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import com.sublogik.localcharts.data.MobileState
import okhttp3.HttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

internal sealed interface UpdateUiState {
    data object Idle : UpdateUiState
    data object Checking : UpdateUiState
    data object UpToDate : UpdateUiState
    data class Available(val release: AndroidRelease) : UpdateUiState
    data class Downloading(val release: AndroidRelease, val downloadedBytes: Long, val totalBytes: Long) : UpdateUiState
    data class ReadyToInstall(val release: AndroidRelease, val apkFile: File, val sha256: String) : UpdateUiState
    data class Error(val problem: UpdateProblem, val releaseUrl: String = UpdatePolicy.RELEASES_PAGE_URL) : UpdateUiState
}

internal enum class InstallLaunchOutcome {
    LAUNCHED,
    PERMISSION_REQUIRED,
    NO_INSTALLER,
    VERIFICATION_FAILED
}

/** Opt-in Android update checker and fail-closed verifier.
 *
 * Security & privacy invariants:
 * - Never makes network requests automatically unless `MobileState.updateChecksEnabled` is true (default false)
 *   or the user explicitly requests a check.
 * - Uses OkHttp `HttpUrl` validation on every request and redirect hop; API metadata endpoint never follows redirects.
 * - Verifies exact SHA-256 checksum (asset digest and/or `SHA256SUMS.txt`, failing closed on any fetch/mismatch error).
 * - Verifies APK package name, strictly newer versionCode, and exact signing certificate digest match
 *   against the currently installed app before allowing installation.
 * - Launches the Android system user-confirmed installer only (never silent install).
 * - Stages files strictly inside `cacheDir/updates/`, never touching pairings, SQLite workspace DB, or prefs. */
internal class UpdateManager(
    private val context: Context,
    private val store: MobileState,
    private val http: OkHttpClient = defaultClient()
) {
    private val main = Handler(Looper.getMainLooper())
    private val worker = Executors.newSingleThreadExecutor { Thread(it, "lc-update").apply { isDaemon = true } }
    private val updatesDir = File(context.cacheDir, "updates")
    private val inspector = AndroidPackageInspector(context)
    private val watchers = linkedSetOf<() -> Unit>()
    private val installInFlight = AtomicBoolean(false)

    @Volatile var state: UpdateUiState = UpdateUiState.Idle
        private set

    fun watch(listener: () -> Unit) { watchers.add(listener) }
    fun unwatch(listener: () -> Unit) { watchers.remove(listener) }

    private fun publish(next: UpdateUiState) {
        state = next
        main.post { watchers.toList().forEach { it() } }
    }

    /** Called on app foreground only. Does nothing unless the user explicitly opted in. */
    fun maybeAutoCheck(networkConnected: Boolean) {
        if (!networkConnected) return
        if (state is UpdateUiState.Checking || state is UpdateUiState.Downloading || state is UpdateUiState.ReadyToInstall) return
        val now = System.currentTimeMillis()
        if (!UpdatePolicy.shouldRunAutoCheck(store.updateChecksEnabled, now, store.lastUpdateCheckAt)) return
        checkNow()
    }

    /** Explicit user-initiated check (or opted-in periodic check). Read-only metadata fetch; never downloads APKs. */
    fun checkNow() {
        if (state is UpdateUiState.Checking || state is UpdateUiState.Downloading) return
        publish(UpdateUiState.Checking)
        runLater {
            val currentVersion = currentVersionName()
            if (currentVersion == null) {
                publish(UpdateUiState.Error(UpdateProblem.INVALID_RELEASE))
                return@runLater
            }
            val (outcome, releaseUrl) = checkForUpdate(http, currentVersion) {
                store.lastUpdateCheckAt = System.currentTimeMillis()
            }
            when (outcome) {
                UpdateCheckOutcome.UpToDate -> {
                    UpdatePolicy.cleanupStaleFiles(updatesDir)
                    publish(UpdateUiState.UpToDate)
                }
                is UpdateCheckOutcome.Failed -> publish(UpdateUiState.Error(outcome.problem, releaseUrl))
                is UpdateCheckOutcome.Available -> {
                    val resolved = outcome.release
                    val expectedSha256 = resolved.expectedSha256
                    if (expectedSha256 == null) {
                        publish(UpdateUiState.Error(UpdateProblem.MISSING_CHECKSUM, resolved.htmlUrl))
                        return@runLater
                    }
                    // Reuse an already-staged APK only if it re-passes full SHA-256 and signing verification.
                    val existing = stagedFile(resolved, expectedSha256)
                    if (existing.isFile) {
                        when (val verified = UpdatePolicy.verifyStagedApk(existing, resolved.apk.size, expectedSha256, inspector)) {
                            is VerificationResult.Verified -> {
                                publish(UpdateUiState.ReadyToInstall(resolved, verified.file, verified.sha256))
                                return@runLater
                            }
                            is VerificationResult.Rejected -> {
                                // Corrupt or mismatched cached file was deleted; offer clean re-download.
                            }
                        }
                    }
                    publish(UpdateUiState.Available(resolved))
                }
            }
        }
    }

    /** Explicitly triggered by the user after reviewing the available version. */
    fun downloadAndVerify(release: AndroidRelease) {
        if (state is UpdateUiState.Downloading) return
        val expectedSha256 = release.expectedSha256
        if (expectedSha256 == null) {
            publish(UpdateUiState.Error(UpdateProblem.MISSING_CHECKSUM, release.htmlUrl))
            return
        }
        publish(UpdateUiState.Downloading(release, 0L, release.apk.size))
        runLater {
            if (!updatesDir.exists() && !updatesDir.mkdirs()) {
                publish(UpdateUiState.Error(UpdateProblem.DISK_ERROR, release.htmlUrl))
                return@runLater
            }
            val finalFile = stagedFile(release, expectedSha256)
            val tempFile = File(updatesDir, "update-${android.os.Process.myPid()}-${System.currentTimeMillis()}.part")
            try {
                downloadToFile(release.apk.url, release.apk.size, tempFile) { received ->
                    publish(UpdateUiState.Downloading(release, received, release.apk.size))
                }
                when (val verified = UpdatePolicy.verifyStagedApk(tempFile, release.apk.size, expectedSha256, inspector)) {
                    is VerificationResult.Rejected -> {
                        publish(UpdateUiState.Error(verified.problem, release.htmlUrl))
                        return@runLater
                    }
                    is VerificationResult.Verified -> {
                        if (finalFile.exists()) finalFile.delete()
                        if (!tempFile.renameTo(finalFile)) {
                            tempFile.delete()
                            publish(UpdateUiState.Error(UpdateProblem.DISK_ERROR, release.htmlUrl))
                            return@runLater
                        }
                        // Re-verify the final file on disk before offering installation.
                        when (val finalCheck = UpdatePolicy.verifyStagedApk(finalFile, release.apk.size, expectedSha256, inspector)) {
                            is VerificationResult.Rejected -> {
                                publish(UpdateUiState.Error(finalCheck.problem, release.htmlUrl))
                            }
                            is VerificationResult.Verified -> {
                                UpdatePolicy.cleanupStaleFiles(updatesDir, keepFileName = finalFile.name)
                                publish(UpdateUiState.ReadyToInstall(release, finalCheck.file, finalCheck.sha256))
                            }
                        }
                    }
                }
            } catch (e: UpdateCheckException) {
                tempFile.delete()
                publish(UpdateUiState.Error(e.problem, release.htmlUrl))
            } catch (_: Exception) {
                tempFile.delete()
                publish(UpdateUiState.Error(UpdateProblem.DISK_ERROR, release.htmlUrl))
            }
        }
    }

    /** Re-verifies the staged APK off the main thread, then launches Android's system package installer
     * for explicit user confirmation. Calls [onResult] on the main thread with the distinct outcome. */
    fun launchUserConfirmedInstall(
        activity: Activity,
        ready: UpdateUiState.ReadyToInstall,
        onResult: (InstallLaunchOutcome) -> Unit
    ) {
        if (!installInFlight.compareAndSet(false, true)) return
        val expectedSha256 = ready.release.expectedSha256
        if (expectedSha256 == null) {
            installInFlight.set(false)
            publish(UpdateUiState.Error(UpdateProblem.MISSING_CHECKSUM, ready.release.htmlUrl))
            onResult(InstallLaunchOutcome.VERIFICATION_FAILED)
            return
        }
        runLater {
            val recheck = try {
                UpdatePolicy.verifyStagedApk(ready.apkFile, ready.release.apk.size, expectedSha256, inspector)
            } finally {
                installInFlight.set(false)
            }
            main.post {
                if (activity.isFinishing || activity.isDestroyed) return@post
                when (recheck) {
                    is VerificationResult.Rejected -> {
                        publish(UpdateUiState.Error(recheck.problem, ready.release.htmlUrl))
                        onResult(InstallLaunchOutcome.VERIFICATION_FAILED)
                    }
                    is VerificationResult.Verified -> {
                        if (!activity.packageManager.canRequestPackageInstalls()) {
                            val grant = Intent(
                                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                                "package:${activity.packageName}".toUri()
                            )
                            val outcome = try {
                                activity.startActivity(grant)
                                InstallLaunchOutcome.PERMISSION_REQUIRED
                            } catch (_: ActivityNotFoundException) {
                                InstallLaunchOutcome.NO_INSTALLER
                            }
                            onResult(outcome)
                            return@post
                        }
                        val authority = "${activity.packageName}.updates"
                        val uri = FileProvider.getUriForFile(activity, authority, recheck.file)
                        val installIntent = Intent(Intent.ACTION_VIEW).apply {
                            setDataAndType(uri, "application/vnd.android.package-archive")
                            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                        }
                        val outcome = try {
                            activity.startActivity(installIntent)
                            InstallLaunchOutcome.LAUNCHED
                        } catch (_: ActivityNotFoundException) {
                            InstallLaunchOutcome.NO_INSTALLER
                        }
                        onResult(outcome)
                    }
                }
            }
        }
    }

    fun close() {
        worker.shutdown()
    }

    private fun stagedFile(release: AndroidRelease, sha256: String): File =
        File(updatesDir, "Local-Charts-${release.version}-${sha256.take(12)}.apk")

    private fun currentVersionName(): String? = try {
        context.packageManager.getPackageInfo(context.packageName, 0).versionName
    } catch (_: Exception) {
        null
    }

    private fun runLater(work: () -> Unit) {
        try {
            worker.execute(work)
        } catch (_: RejectedExecutionException) {}
    }

    private fun downloadToFile(url: String, expectedSize: Long, destination: File, progress: (Long) -> Unit) {
        followCheckedDownloadRedirects(http, url) { response ->
            val body = response.body ?: throw UpdateCheckException(UpdateProblem.OFFLINE)
            val buffer = ByteArray(64 * 1024)
            var total = 0L
            var lastReported = 0L
            body.byteStream().use { input ->
                FileOutputStream(destination).use { output ->
                    while (true) {
                        val read = try { input.read(buffer) } catch (_: IOException) {
                            throw UpdateCheckException(UpdateProblem.OFFLINE)
                        }
                        if (read <= 0) break
                        total += read
                        if (total > expectedSize || total > UpdatePolicy.MAX_APK_BYTES) {
                            throw UpdateCheckException(UpdateProblem.OVERSIZED)
                        }
                        output.write(buffer, 0, read)
                        if (total - lastReported >= 128 * 1024 || total == expectedSize) {
                            lastReported = total
                            progress(total)
                        }
                    }
                    output.fd.sync()
                }
            }
            if (total != expectedSize) throw UpdateCheckException(UpdateProblem.CHECKSUM_MISMATCH)
        }
    }

    internal companion object {
        fun defaultClient(): OkHttpClient = OkHttpClient.Builder()
            .connectTimeout(12, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .callTimeout(180, TimeUnit.SECONDS)
            .followRedirects(false)
            .followSslRedirects(false)
            .build()

        /** Checks GitHub `/releases?per_page=10` in a single API call to discover both unified
         * `vX.Y.Z` releases and Android-only `vX.Y.Z-android` releases, then fetches and
         * cross-checks `SHA256SUMS.txt` when listed. Never follows API redirects. */
        fun checkForUpdate(
            http: OkHttpClient,
            currentVersion: String,
            onMetadataFetched: () -> Unit = {}
        ): Pair<UpdateCheckOutcome, String> {
            val body = try {
                fetchApiText(http, UpdatePolicy.RELEASES_LIST_API, UpdatePolicy.MAX_API_BYTES)
            } catch (e: UpdateCheckException) {
                return UpdateCheckOutcome.Failed(e.problem) to UpdatePolicy.RELEASES_PAGE_URL
            }
            onMetadataFetched()
            return when (val outcome = UpdatePolicy.parseReleasesList(body, currentVersion)) {
                UpdateCheckOutcome.UpToDate -> outcome to UpdatePolicy.RELEASES_PAGE_URL
                is UpdateCheckOutcome.Failed -> outcome to UpdatePolicy.RELEASES_PAGE_URL
                is UpdateCheckOutcome.Available -> {
                    val release = outcome.release
                    // Fail closed if SHA256SUMS.txt is listed by the release and cannot be fetched or verified.
                    val sumsText = if (release.checksumsAsset != null) {
                        try {
                            fetchDownloadText(http, release.checksumsAsset.url, UpdatePolicy.MAX_SUMS_BYTES)
                        } catch (e: UpdateCheckException) {
                            return UpdateCheckOutcome.Failed(e.problem) to release.htmlUrl
                        }
                    } else null
                    val digestResult = UpdatePolicy.resolveExpectedSha256(release, sumsText)
                    val expectedSha256 = digestResult.getOrElse { err ->
                        val problem = (err as? UpdateCheckException)?.problem ?: UpdateProblem.MISSING_CHECKSUM
                        return UpdateCheckOutcome.Failed(problem) to release.htmlUrl
                    }
                    UpdateCheckOutcome.Available(release.copy(expectedSha256 = expectedSha256)) to release.htmlUrl
                }
            }
        }

        /** Fetches release metadata strictly from an allowed GitHub Releases API URL
         * ([UpdatePolicy.RELEASES_LIST_API] or [UpdatePolicy.LATEST_RELEASE_API]) without following redirects. */
        fun fetchApiText(http: OkHttpClient, url: String, maxBytes: Long): String {
            val validated = UpdatePolicy.parseAllowedApiUrl(url)
                ?: throw UpdateCheckException(UpdateProblem.UNEXPECTED_URL)
            val request = Request.Builder()
                .url(validated)
                .header("User-Agent", "Local-Charts-Android")
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .build()
            val response = try {
                http.newCall(request).execute()
            } catch (_: IOException) {
                throw UpdateCheckException(UpdateProblem.OFFLINE)
            }
            return response.use { res ->
                when (res.code) {
                    200 -> {
                        val source = res.body?.source() ?: throw UpdateCheckException(UpdateProblem.OFFLINE)
                        if (source.request(maxBytes + 1L)) throw UpdateCheckException(UpdateProblem.OVERSIZED)
                        source.readUtf8()
                    }
                    301, 302, 303, 307, 308 -> throw UpdateCheckException(UpdateProblem.UNEXPECTED_URL)
                    404 -> throw UpdateCheckException(UpdateProblem.NO_ANDROID_ASSET)
                    else -> throw UpdateCheckException(UpdateProblem.OFFLINE)
                }
            }
        }

        fun fetchDownloadText(http: OkHttpClient, url: String, maxBytes: Long): String {
            return followCheckedDownloadRedirects(http, url) { response ->
                val source = response.body?.source() ?: throw UpdateCheckException(UpdateProblem.OFFLINE)
                if (source.request(maxBytes + 1L)) throw UpdateCheckException(UpdateProblem.OVERSIZED)
                source.readUtf8()
            }
        }

        fun <T> followCheckedDownloadRedirects(
            http: OkHttpClient,
            startUrl: String,
            consume: (okhttp3.Response) -> T
        ): T {
            var current: HttpUrl = UpdatePolicy.parseAllowedDownloadUrl(startUrl)
                ?: throw UpdateCheckException(UpdateProblem.UNEXPECTED_URL)
            for (hop in 0..UpdatePolicy.MAX_REDIRECT_HOPS) {
                val request = Request.Builder()
                    .url(current)
                    .header("User-Agent", "Local-Charts-Android")
                    .build()
                val response = try {
                    http.newCall(request).execute()
                } catch (_: IOException) {
                    throw UpdateCheckException(UpdateProblem.OFFLINE)
                }
                response.use { res ->
                    when (res.code) {
                        200 -> return consume(res)
                        301, 302, 303, 307, 308 -> {
                            val location = res.header("Location")
                                ?: throw UpdateCheckException(UpdateProblem.UNEXPECTED_URL)
                            current = UpdatePolicy.resolveDownloadRedirect(current, location)
                                ?: throw UpdateCheckException(UpdateProblem.UNEXPECTED_URL)
                        }
                        404 -> throw UpdateCheckException(UpdateProblem.NO_ANDROID_ASSET)
                        else -> throw UpdateCheckException(UpdateProblem.OFFLINE)
                    }
                }
            }
            throw UpdateCheckException(UpdateProblem.TOO_MANY_REDIRECTS)
        }
    }
}

/** Reads installed and archive APK signing certificate SHA-256 digests from Android PackageManager. */
internal class AndroidPackageInspector(private val context: Context) : PackageInspector {
    override fun installedIdentity(): PackageIdentity? = try {
        val pm = context.packageManager
        val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            pm.getPackageInfo(context.packageName, PackageManager.GET_SIGNING_CERTIFICATES)
        } else {
            @Suppress("DEPRECATION")
            pm.getPackageInfo(context.packageName, PackageManager.GET_SIGNATURES)
        }
        toIdentity(info)
    } catch (_: Exception) {
        null
    }

    override fun archiveIdentity(apkFile: File): PackageIdentity? = try {
        val pm = context.packageManager
        val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            pm.getPackageArchiveInfo(apkFile.absolutePath, PackageManager.GET_SIGNING_CERTIFICATES)
        } else {
            @Suppress("DEPRECATION")
            pm.getPackageArchiveInfo(apkFile.absolutePath, PackageManager.GET_SIGNATURES)
        }
        info?.let(::toIdentity)
    } catch (_: Exception) {
        null
    }

    private fun toIdentity(info: PackageInfo): PackageIdentity? {
        val pkg = info.packageName ?: return null
        val versionCode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            info.longVersionCode
        } else {
            @Suppress("DEPRECATION")
            info.versionCode.toLong()
        }
        val signers = extractSignerDigests(info)
        return PackageIdentity(pkg, versionCode, signers)
    }

    private fun extractSignerDigests(info: PackageInfo): Set<String> {
        val rawSignatures = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            val signingInfo = info.signingInfo ?: return emptySet()
            if (signingInfo.hasMultipleSigners()) {
                signingInfo.apkContentsSigners?.takeIf { it.isNotEmpty() }
            } else {
                signingInfo.apkContentsSigners?.takeIf { it.size == 1 }
                    ?: signingInfo.signingCertificateHistory?.lastOrNull()?.let { arrayOf(it) }
            }
        } else {
            @Suppress("DEPRECATION")
            info.signatures
        } ?: return emptySet()
        return UpdatePolicy.hashCertificates(rawSignatures.map { it.toByteArray() })
    }
}
