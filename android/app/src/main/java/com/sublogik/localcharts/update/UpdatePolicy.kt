package com.sublogik.localcharts.update

import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.InputStream
import java.security.MessageDigest
import java.util.Locale

internal data class ReleaseAssetInfo(
    val name: String,
    val url: String,
    val size: Long,
    /** Lowercase 64-char hex SHA-256 from GitHub's asset digest, or null if only in SHA256SUMS.txt. */
    val assetDigest: String?
)

internal data class AndroidRelease(
    val tag: String,
    val version: SemanticVersion,
    val htmlUrl: String,
    val apk: ReleaseAssetInfo,
    val checksumsAsset: ReleaseAssetInfo?,
    /** Verified lowercase 64-char hex SHA-256 once resolved from asset digest and/or SHA256SUMS.txt. */
    val expectedSha256: String?
)

internal enum class UpdateProblem {
    OFFLINE,
    NO_ANDROID_ASSET,
    INVALID_RELEASE,
    MISSING_CHECKSUM,
    CHECKSUM_MISMATCH,
    SIGNATURE_MISMATCH,
    UNSIGNED_APK,
    INSTALLED_SIGNATURE_UNAVAILABLE,
    PACKAGE_MISMATCH,
    DOWNGRADE_REFUSED,
    UNEXPECTED_URL,
    TOO_MANY_REDIRECTS,
    OVERSIZED,
    DISK_ERROR
}

internal sealed interface UpdateCheckOutcome {
    data object UpToDate : UpdateCheckOutcome
    data class Available(val release: AndroidRelease) : UpdateCheckOutcome
    data class Failed(val problem: UpdateProblem) : UpdateCheckOutcome
}

internal data class PackageIdentity(
    val packageName: String,
    val versionCode: Long,
    /** Lowercase 64-char hex SHA-256 digests of the APK's signing certificate(s). */
    val signingCertSha256s: Set<String>
)

internal sealed interface VerificationResult {
    data class Verified(val file: File, val sha256: String, val archive: PackageIdentity) : VerificationResult
    data class Rejected(val problem: UpdateProblem) : VerificationResult
}

internal interface PackageInspector {
    fun installedIdentity(): PackageIdentity?
    fun archiveIdentity(apkFile: File): PackageIdentity?
}

/** Pure, fail-closed Android update verification policy matching `sublogik/local-charts` conventions. */
internal object UpdatePolicy {
    const val PROJECT_URL = "https://github.com/sublogik/local-charts"
    const val RELEASES_PAGE_URL = "$PROJECT_URL/releases"
    const val LATEST_RELEASE_API = "https://api.github.com/repos/sublogik/local-charts/releases/latest"
    const val DOWNLOAD_PREFIX = "$PROJECT_URL/releases/download/"
    const val DOWNLOAD_PATH_PREFIX = "/sublogik/local-charts/releases/download/"
    const val RELEASES_PATH_PREFIX = "/sublogik/local-charts/releases/"
    const val CHECKSUMS_ASSET = "SHA256SUMS.txt"
    const val MAX_APK_BYTES = 128L * 1024 * 1024
    const val MAX_SUMS_BYTES = 256L * 1024
    const val MAX_API_BYTES = 1024L * 1024
    const val MAX_REDIRECT_HOPS = 3
    const val AUTO_CHECK_INTERVAL_MS = 24L * 60 * 60 * 1000

    private val ALLOWED_CDN_HOSTS = setOf(
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
        "github-releases.githubusercontent.com"
    )

    /** Strictly opt-in: automatic checks never run unless the user explicitly enabled them. */
    fun shouldRunAutoCheck(optInEnabled: Boolean, nowMs: Long, lastCheckMs: Long): Boolean {
        if (!optInEnabled) return false
        if (lastCheckMs <= 0L) return true
        if (nowMs < lastCheckMs) return false
        return nowMs - lastCheckMs >= AUTO_CHECK_INTERVAL_MS
    }

    /** Validates the GitHub Releases metadata API URL using OkHttp's own [HttpUrl] parser. */
    fun parseAllowedApiUrl(url: String): HttpUrl? {
        if (url != LATEST_RELEASE_API) return null
        val parsed = url.toHttpUrlOrNull() ?: return null
        if (!parsed.isHttps || parsed.port != 443) return null
        if (parsed.encodedUsername.isNotEmpty() || parsed.encodedPassword.isNotEmpty()) return null
        if (parsed.host.lowercase(Locale.ROOT) != "api.github.com") return null
        return parsed
    }

    /** Validates a release-asset download URL using OkHttp's own [HttpUrl] parser:
     * HTTPS only, port 443, no credentials, and either `github.com/sublogik/local-charts/releases/download/...`
     * or an exact GitHub release-asset CDN host. */
    fun parseAllowedDownloadUrl(url: String): HttpUrl? {
        val parsed = url.toHttpUrlOrNull() ?: return null
        if (!parsed.isHttps || parsed.port != 443) return null
        if (parsed.encodedUsername.isNotEmpty() || parsed.encodedPassword.isNotEmpty()) return null
        val host = parsed.host.lowercase(Locale.ROOT)
        val allowed = when {
            host == "github.com" -> parsed.encodedPath.startsWith(DOWNLOAD_PATH_PREFIX)
            host in ALLOWED_CDN_HOSTS -> true
            else -> false
        }
        return parsed.takeIf { allowed }
    }

    fun isAllowedDownloadUrl(url: String): Boolean = parseAllowedDownloadUrl(url) != null

    /** Validates a release HTML page URL on `github.com/sublogik/local-charts/releases/...`. */
    fun isAllowedReleasePageUrl(url: String): Boolean {
        val parsed = url.toHttpUrlOrNull() ?: return false
        return parsed.isHttps &&
            parsed.port == 443 &&
            parsed.encodedUsername.isEmpty() &&
            parsed.encodedPassword.isEmpty() &&
            parsed.host.lowercase(Locale.ROOT) == "github.com" &&
            parsed.encodedPath.startsWith(RELEASES_PATH_PREFIX)
    }

    /** Resolves a download redirect relative to [base] and validates the target with [parseAllowedDownloadUrl].
     * Never allows plaintext HTTP or protocol-relative redirects. */
    fun resolveDownloadRedirect(base: HttpUrl, location: String): HttpUrl? {
        val candidate = when {
            location.startsWith("https://", ignoreCase = true) -> location.toHttpUrlOrNull()
            location.startsWith("/") && !location.startsWith("//") -> base.resolve(location)
            else -> null
        } ?: return null
        return parseAllowedDownloadUrl(candidate.toString())
    }

    fun normalizeSha256(raw: String?): String? {
        val hex = raw?.trim()?.removePrefix("sha256:")?.lowercase(Locale.ROOT) ?: return null
        return hex.takeIf { it.length == 64 && it.all { c -> c in '0'..'9' || c in 'a'..'f' } }
    }

    fun sha256Hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    /** Computes lowercase SHA-256 digests over raw DER-encoded signing certificates.
     * Fails closed (returns empty set) if the list is empty or any certificate payload is empty. */
    fun hashCertificates(rawCertificates: List<ByteArray>): Set<String> {
        if (rawCertificates.isEmpty() || rawCertificates.any { it.isEmpty() }) return emptySet()
        val digest = MessageDigest.getInstance("SHA-256")
        return rawCertificates.map { cert ->
            digest.digest(cert).joinToString("") { "%02x".format(it) }
        }.toSet()
    }

    fun sha256Stream(input: InputStream): Pair<Long, String> {
        val digest = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(64 * 1024)
        var total = 0L
        while (true) {
            val n = input.read(buffer)
            if (n <= 0) break
            total += n
            digest.update(buffer, 0, n)
        }
        val hex = digest.digest().joinToString("") { "%02x".format(it) }
        return total to hex
    }

    /** Parses standard `sha256sum` lines (`<64-hex>  <filename>` or `<64-hex> *<filename>`). */
    fun parseSha256Sums(body: String): Map<String, String> {
        val map = linkedMapOf<String, String>()
        for (rawLine in body.lineSequence()) {
            val line = rawLine.trim()
            if (line.isEmpty() || line.startsWith("#")) continue
            val spaceIdx = line.indexOfFirst { it == ' ' || it == '\t' }
            if (spaceIdx != 64) continue
            val hash = normalizeSha256(line.substring(0, 64)) ?: continue
            var name = line.substring(spaceIdx).trimStart(' ', '\t')
            if (name.startsWith("*")) name = name.substring(1)
            name = name.removePrefix("./")
            if (name.isEmpty() || '/' in name || '\\' in name) continue
            val existing = map.putIfAbsent(name, hash)
            // Ambiguous conflicting entries for the same file fail closed by poisoning the entry.
            if (existing != null && existing != hash) map[name] = ""
        }
        return map.filterValues { it.length == 64 }
    }

    /** Resolves and cross-checks the expected SHA-256 for [release.apk] against optional [sumsText].
     * Fails closed if neither source provides a valid digest or if both exist and disagree. */
    fun resolveExpectedSha256(release: AndroidRelease, sumsText: String?): Result<String> {
        val fromAsset = release.apk.assetDigest?.let(::normalizeSha256)
        val fromSums = sumsText?.let { parseSha256Sums(it)[release.apk.name] }
        if (fromAsset != null && fromSums != null && fromAsset != fromSums) {
            return Result.failure(UpdateCheckException(UpdateProblem.CHECKSUM_MISMATCH))
        }
        val resolved = fromSums ?: fromAsset
            ?: return Result.failure(UpdateCheckException(UpdateProblem.MISSING_CHECKSUM))
        return Result.success(resolved)
    }

    fun expectedApkNames(tag: String): Set<String> = setOf(
        "Local-Charts.apk",
        "Local-Charts-$tag.apk"
    )

    /** Parses the GitHub `/releases/latest` JSON body and evaluates eligibility against [currentVersion]. */
    fun parseRelease(body: String, currentVersion: String): UpdateCheckOutcome {
        val running = SemanticVersion.parse(currentVersion, allowLocalSuffixes = true)
            ?: return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
        val json = try { JSONObject(body) } catch (_: JSONException) {
            return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
        }
        if (json.optBoolean("draft", true) || json.optBoolean("prerelease", true)) {
            return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
        }
        val tag = json.optString("tag_name", "")
        val remote = SemanticVersion.parseStableTag(tag)
            ?: return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
        if (remote <= running) {
            return UpdateCheckOutcome.UpToDate
        }
        val htmlUrl = json.optString("html_url", "").takeIf(::isAllowedReleasePageUrl) ?: RELEASES_PAGE_URL

        val assetsArray = json.optJSONArray("assets")
            ?: return UpdateCheckOutcome.Failed(UpdateProblem.NO_ANDROID_ASSET)
        val validApkNames = expectedApkNames(tag)
        val apks = mutableListOf<ReleaseAssetInfo>()
        var sums: ReleaseAssetInfo? = null
        for (i in 0 until assetsArray.length()) {
            val item = assetsArray.optJSONObject(i) ?: continue
            val name = item.optString("name", "")
            val state = item.optString("state", "")
            val size = item.optLong("size", -1L)
            val url = item.optString("browser_download_url", "")
            val digest = if (item.isNull("digest")) null else normalizeSha256(item.optString("digest", ""))
            val expectedUrl = "$DOWNLOAD_PREFIX$tag/$name"
            if (name in validApkNames) {
                if (state != "uploaded" || size !in 1..MAX_APK_BYTES || url != expectedUrl || !isAllowedDownloadUrl(url)) {
                    return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
                }
                apks.add(ReleaseAssetInfo(name, url, size, digest))
            } else if (name == CHECKSUMS_ASSET) {
                // Fail closed on duplicate or malformed SHA256SUMS.txt metadata.
                if (sums != null || state != "uploaded" || size !in 1..MAX_SUMS_BYTES ||
                    url != expectedUrl || !isAllowedDownloadUrl(url)
                ) {
                    return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
                }
                sums = ReleaseAssetInfo(name, url, size, digest)
            }
        }
        if (apks.isEmpty()) return UpdateCheckOutcome.Failed(UpdateProblem.NO_ANDROID_ASSET)
        if (apks.size > 1) return UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE)
        val apk = apks.single()
        if (apk.assetDigest == null && sums == null) {
            return UpdateCheckOutcome.Failed(UpdateProblem.MISSING_CHECKSUM)
        }
        return UpdateCheckOutcome.Available(
            AndroidRelease(
                tag = tag,
                version = remote,
                htmlUrl = htmlUrl,
                apk = apk,
                checksumsAsset = sums,
                expectedSha256 = apk.assetDigest
            )
        )
    }

    /** Fail-closed verification of a downloaded APK file before user-confirmed installation.
     * Deletes [apkFile] immediately on any rejection so no unverified APK remains on disk. */
    fun verifyStagedApk(
        apkFile: File,
        expectedSize: Long,
        expectedSha256: String,
        inspector: PackageInspector
    ): VerificationResult {
        fun reject(problem: UpdateProblem): VerificationResult.Rejected {
            apkFile.delete()
            return VerificationResult.Rejected(problem)
        }

        val normalizedExpected = normalizeSha256(expectedSha256) ?: return reject(UpdateProblem.MISSING_CHECKSUM)
        if (!apkFile.isFile) return reject(UpdateProblem.DISK_ERROR)
        val fileLen = apkFile.length()
        if (fileLen <= 0L || fileLen > MAX_APK_BYTES || fileLen != expectedSize) {
            return reject(if (fileLen > MAX_APK_BYTES) UpdateProblem.OVERSIZED else UpdateProblem.CHECKSUM_MISMATCH)
        }
        val (readBytes, actualSha256) = try {
            apkFile.inputStream().use(::sha256Stream)
        } catch (_: Exception) {
            return reject(UpdateProblem.DISK_ERROR)
        }
        if (readBytes != expectedSize || actualSha256 != normalizedExpected) {
            return reject(UpdateProblem.CHECKSUM_MISMATCH)
        }

        val installed = inspector.installedIdentity()
        if (installed == null || installed.signingCertSha256s.isEmpty() ||
            installed.signingCertSha256s.any { normalizeSha256(it) == null }
        ) {
            return reject(UpdateProblem.INSTALLED_SIGNATURE_UNAVAILABLE)
        }

        val archive = inspector.archiveIdentity(apkFile)
            ?: return reject(UpdateProblem.UNSIGNED_APK)
        if (archive.packageName != installed.packageName) {
            return reject(UpdateProblem.PACKAGE_MISMATCH)
        }
        if (archive.versionCode <= installed.versionCode) {
            return reject(UpdateProblem.DOWNGRADE_REFUSED)
        }
        val normalizedArchiveSigners = archive.signingCertSha256s.mapNotNull(::normalizeSha256).toSet()
        val normalizedInstalledSigners = installed.signingCertSha256s.mapNotNull(::normalizeSha256).toSet()
        if (normalizedArchiveSigners.isEmpty() || normalizedArchiveSigners.size != archive.signingCertSha256s.size) {
            return reject(UpdateProblem.UNSIGNED_APK)
        }
        // Fail-closed: the APK signing certificate digest set MUST match the installed app's signing certificate set.
        if (normalizedArchiveSigners != normalizedInstalledSigners) {
            return reject(UpdateProblem.SIGNATURE_MISMATCH)
        }
        return VerificationResult.Verified(apkFile, actualSha256, archive)
    }

    /** Owned filenames inside `cacheDir/updates/`. Never touches files outside this folder. */
    fun isOwnedUpdateFile(name: String): Boolean {
        if (name.startsWith("update-") && name.endsWith(".part")) {
            val stem = name.removePrefix("update-").removeSuffix(".part")
            return stem.isNotEmpty() && stem.all { it in '0'..'9' || it == '-' }
        }
        if (name.startsWith("Local-Charts-") && name.endsWith(".apk")) {
            val stem = name.removePrefix("Local-Charts-").removeSuffix(".apk")
            val sep = stem.lastIndexOf('-')
            if (sep <= 0) return false
            val ver = stem.substring(0, sep)
            val digestPrefix = stem.substring(sep + 1)
            return SemanticVersion.parse(ver, allowLocalSuffixes = false) != null &&
                digestPrefix.length == 12 &&
                digestPrefix.all { it in '0'..'9' || it in 'a'..'f' }
        }
        return false
    }

    /** Cleans stale `.part` and superseded `.apk` files strictly inside [updatesDir]. */
    fun cleanupStaleFiles(updatesDir: File, keepFileName: String? = null) {
        val entries = updatesDir.listFiles() ?: return
        for (entry in entries) {
            if (!entry.isFile) continue
            if (entry.name == keepFileName) continue
            if (isOwnedUpdateFile(entry.name)) {
                entry.delete()
            }
        }
    }
}

internal class UpdateCheckException(val problem: UpdateProblem) : Exception(problem.name)
