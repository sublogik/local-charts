package com.sublogik.localcharts.update

/** Canonical Local Charts version parser and comparator, matching `build.gradle.kts` and
 * desktop `src/service/update/windows_version.rs`. */
internal data class SemanticVersion(
    val major: Int,
    val minor: Int,
    val patch: Int,
    val rc: Int? = null,
    val dev: Boolean = false
) : Comparable<SemanticVersion> {

    val isStable: Boolean get() = rc == null && !dev

    override fun compareTo(other: SemanticVersion): Int {
        if (major != other.major) return major.compareTo(other.major)
        if (minor != other.minor) return minor.compareTo(other.minor)
        if (patch != other.patch) return patch.compareTo(other.patch)
        // A final release (rc == null) is strictly newer than any -rc.N of the same core version.
        val rcCmp = when {
            rc == null && other.rc == null -> 0
            rc == null -> 1
            other.rc == null -> -1
            else -> rc.compareTo(other.rc)
        }
        if (rcCmp != 0) return rcCmp
        // A non-dev build is newer than a local -dev suffix of the same version.
        return when {
            !dev && other.dev -> 1
            dev && !other.dev -> -1
            else -> 0
        }
    }

    override fun toString(): String = buildString {
        append("$major.$minor.$patch")
        if (rc != null) append("-rc.$rc")
        if (dev) append("-dev")
    }

    companion object {
        private fun parseComponent(part: String, max: Int): Int? {
            if (part.isEmpty() || (part.length > 1 && part.startsWith('0'))) return null
            if (!part.all { it in '0'..'9' }) return null
            val n = part.toIntOrNull() ?: return null
            return n.takeIf { it in 0..max }
        }

        /** Parses a canonical version string. Set [allowLocalSuffixes] to true for the running
         * build (which may carry `-rc.N` and/or `-dev`), and false for published stable releases. */
        fun parse(raw: String, allowLocalSuffixes: Boolean = true): SemanticVersion? {
            if (raw != raw.trim() || raw.isEmpty()) return null
            var text = raw
            var dev = false
            if (text.endsWith("-dev")) {
                if (!allowLocalSuffixes) return null
                dev = true
                text = text.removeSuffix("-dev")
            }
            var rc: Int? = null
            val rcIdx = text.indexOf("-rc.")
            if (rcIdx >= 0) {
                if (!allowLocalSuffixes) return null
                val rcPart = text.substring(rcIdx + 4)
                val parsedRc = parseComponent(rcPart, 98)?.takeIf { it >= 1 } ?: return null
                rc = parsedRc
                text = text.substring(0, rcIdx)
            } else if ('-' in text || '+' in text) {
                return null
            }
            val parts = text.split('.')
            if (parts.size != 3) return null
            val major = parseComponent(parts[0], 2000) ?: return null
            val minor = parseComponent(parts[1], 99) ?: return null
            val patch = parseComponent(parts[2], 99) ?: return null
            return SemanticVersion(major, minor, patch, rc, dev)
        }

        private const val ANDROID_TAG_SUFFIX = "-android"

        /** Parses a GitHub release tag such as `v2.3.0` or an Android-only release tag such as
         * `v2.4.2-android` as a canonical stable version. */
        fun parseStableTag(tag: String): SemanticVersion? {
            if (!tag.startsWith('v')) return null
            val withoutPrefix = tag.substring(1)
            val core = if (withoutPrefix.endsWith(ANDROID_TAG_SUFFIX)) {
                withoutPrefix.removeSuffix(ANDROID_TAG_SUFFIX)
            } else {
                withoutPrefix
            }
            return parse(core, allowLocalSuffixes = false)
        }

        /** Returns true iff [remoteStableTag] is a valid canonical stable tag strictly newer than
         * [currentVersion]. Returns null if either version is malformed. */
        fun isStableNewer(remoteStableTag: String, currentVersion: String): Boolean? {
            val remote = parseStableTag(remoteStableTag) ?: return null
            val current = parse(currentVersion, allowLocalSuffixes = true) ?: return null
            return remote > current
        }
    }
}
