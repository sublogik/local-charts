package com.sublogik.localcharts.update

import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files

class UpdatePolicyTest {
    private val validSignerA = "aa".repeat(32)
    private val validSignerB = "bb".repeat(32)
    private val sampleApkBytes = "fake-apk-payload-2.3.0".toByteArray()
    private val sampleSha256 = UpdatePolicy.sha256Hex(sampleApkBytes)

    private fun releaseJson(
        tag: String = "v2.3.0",
        draft: Boolean = false,
        prerelease: Boolean = false,
        assetName: String = "Local-Charts-v2.3.0.apk",
        assetSize: Long = sampleApkBytes.size.toLong(),
        assetState: String = "uploaded",
        assetDigest: String? = "sha256:$sampleSha256",
        assetUrl: String = "${UpdatePolicy.DOWNLOAD_PREFIX}$tag/$assetName",
        includeSums: Boolean = true
    ): String {
        val digestField = if (assetDigest == null) "null" else "\"$assetDigest\""
        val assets = mutableListOf(
            """{"name":"$assetName","state":"$assetState","size":$assetSize,"browser_download_url":"$assetUrl","digest":$digestField}"""
        )
        if (includeSums) {
            assets.add(
                """{"name":"${UpdatePolicy.CHECKSUMS_ASSET}","state":"uploaded","size":128,"browser_download_url":"${UpdatePolicy.DOWNLOAD_PREFIX}$tag/${UpdatePolicy.CHECKSUMS_ASSET}","digest":null}"""
            )
        }
        return """{"tag_name":"$tag","draft":$draft,"prerelease":$prerelease,"html_url":"${UpdatePolicy.PROJECT_URL}/releases/tag/$tag","assets":[${assets.joinToString(",")}]}"""
    }

    @Test fun automaticUpdateChecksAreStrictlyOptInDefaultOff() {
        val now = 1_800_000_000_000L
        // Default OFF never checks, regardless of elapsed time.
        assertFalse(UpdatePolicy.shouldRunAutoCheck(optInEnabled = false, nowMs = now, lastCheckMs = 0L))
        assertFalse(UpdatePolicy.shouldRunAutoCheck(optInEnabled = false, nowMs = now, lastCheckMs = 1L))

        // Only after explicit opt-in does automatic checking run, throttled to 24h.
        assertTrue(UpdatePolicy.shouldRunAutoCheck(optInEnabled = true, nowMs = now, lastCheckMs = 0L))
        assertFalse(UpdatePolicy.shouldRunAutoCheck(optInEnabled = true, nowMs = now, lastCheckMs = now - 60_000L))
        assertFalse(UpdatePolicy.shouldRunAutoCheck(optInEnabled = true, nowMs = now, lastCheckMs = now + 60_000L))
        assertTrue(
            UpdatePolicy.shouldRunAutoCheck(
                optInEnabled = true,
                nowMs = now,
                lastCheckMs = now - UpdatePolicy.AUTO_CHECK_INTERVAL_MS
            )
        )
    }

    @Test fun versionComparisonHandlesCandidatesDevAndRefusesDowngrades() {
        assertEquals(true, SemanticVersion.isStableNewer("v2.3.0", "2.0.0"))
        assertEquals(true, SemanticVersion.isStableNewer("v2.3.0", "2.3.0-rc.2"))
        assertEquals(true, SemanticVersion.isStableNewer("v2.3.0", "2.3.0-dev"))
        assertEquals(true, SemanticVersion.isStableNewer("v2.3.0", "2.3.0-rc.1-dev"))
        assertEquals(false, SemanticVersion.isStableNewer("v2.3.0", "2.3.0"))
        assertEquals(false, SemanticVersion.isStableNewer("v2.0.0", "2.3.0"))
        assertEquals(false, SemanticVersion.isStableNewer("v2.0.0", "2.3.0-rc.1"))

        for (badRemote in listOf("2.3.0", "v2.3.0-rc.1", "v2.3.0-dev", "v02.3.0", "v2.3", "v2.3.0+meta", "nightly")) {
            assertNull("Expected malformed remote tag: $badRemote", SemanticVersion.isStableNewer(badRemote, "2.0.0"))
        }
        for (badLocal in listOf("01.0.0", "2.0.0-rc.0", "2.0.0-beta.1", "v2.0.0", "2.0.0 ")) {
            assertNull("Expected malformed local version: $badLocal", SemanticVersion.isStableNewer("v2.3.0", badLocal))
        }
    }

    @Test fun releaseParsingEnforcesStableAssetHostAndChecksumIntegrity() {
        val ok = UpdatePolicy.parseRelease(releaseJson(), "2.0.0")
        assertTrue(ok is UpdateCheckOutcome.Available)
        val release = (ok as UpdateCheckOutcome.Available).release
        assertEquals("2.3.0", release.version.toString())
        assertEquals("Local-Charts-v2.3.0.apk", release.apk.name)
        assertEquals(sampleSha256, release.expectedSha256)

        // Same or older version is UpToDate.
        assertEquals(UpdateCheckOutcome.UpToDate, UpdatePolicy.parseRelease(releaseJson(tag = "v2.3.0"), "2.3.0"))
        assertEquals(UpdateCheckOutcome.UpToDate, UpdatePolicy.parseRelease(releaseJson(tag = "v2.0.0"), "2.3.0"))

        // Drafts and prereleases are rejected.
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE),
            UpdatePolicy.parseRelease(releaseJson(draft = true), "2.0.0")
        )
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE),
            UpdatePolicy.parseRelease(releaseJson(prerelease = true), "2.0.0")
        )

        // Missing Android APK reports NO_ANDROID_ASSET cleanly (e.g. Windows-only release).
        val windowsOnly = releaseJson(assetName = "Local-Charts-Setup.exe")
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.NO_ANDROID_ASSET),
            UpdatePolicy.parseRelease(windowsOnly, "2.0.0")
        )

        // Missing both GitHub digest and SHA256SUMS.txt fails closed.
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.MISSING_CHECKSUM),
            UpdatePolicy.parseRelease(releaseJson(assetDigest = null, includeSums = false), "2.0.0")
        )

        // Foreign download URL fails closed.
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE),
            UpdatePolicy.parseRelease(releaseJson(assetUrl = "https://evil.example/Local-Charts-v2.3.0.apk"), "2.0.0")
        )

        // Oversized APK fails closed.
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE),
            UpdatePolicy.parseRelease(releaseJson(assetSize = UpdatePolicy.MAX_APK_BYTES + 1), "2.0.0")
        )

        // Malformed or duplicate SHA256SUMS.txt asset fails closed instead of being silently ignored.
        val badSumsUrl = """{"tag_name":"v2.3.0","draft":false,"prerelease":false,"assets":[
            {"name":"Local-Charts-v2.3.0.apk","state":"uploaded","size":${sampleApkBytes.size},"browser_download_url":"${UpdatePolicy.DOWNLOAD_PREFIX}v2.3.0/Local-Charts-v2.3.0.apk","digest":"sha256:$sampleSha256"},
            {"name":"SHA256SUMS.txt","state":"uploaded","size":64,"browser_download_url":"https://evil.example/SHA256SUMS.txt","digest":null}
        ]}"""
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE),
            UpdatePolicy.parseRelease(badSumsUrl, "2.0.0")
        )
        val duplicateSums = """{"tag_name":"v2.3.0","draft":false,"prerelease":false,"assets":[
            {"name":"Local-Charts-v2.3.0.apk","state":"uploaded","size":${sampleApkBytes.size},"browser_download_url":"${UpdatePolicy.DOWNLOAD_PREFIX}v2.3.0/Local-Charts-v2.3.0.apk","digest":"sha256:$sampleSha256"},
            {"name":"SHA256SUMS.txt","state":"uploaded","size":64,"browser_download_url":"${UpdatePolicy.DOWNLOAD_PREFIX}v2.3.0/SHA256SUMS.txt","digest":null},
            {"name":"SHA256SUMS.txt","state":"uploaded","size":64,"browser_download_url":"${UpdatePolicy.DOWNLOAD_PREFIX}v2.3.0/SHA256SUMS.txt","digest":null}
        ]}"""
        assertEquals(
            UpdateCheckOutcome.Failed(UpdateProblem.INVALID_RELEASE),
            UpdatePolicy.parseRelease(duplicateSums, "2.0.0")
        )
    }

    @Test fun sha256SumsParsingAndCrossCheckFailClosedOnDisagreement() {
        val otherSha = "cc".repeat(32)
        val sumsText = """
            # Checksums for Local Charts v2.3.0
            $sampleSha256  Local-Charts-v2.3.0.apk
            $otherSha *Local-Charts-Setup.exe
            $otherSha  ../traversal.apk
        """.trimIndent()
        val parsed = UpdatePolicy.parseSha256Sums(sumsText)
        assertEquals(sampleSha256, parsed["Local-Charts-v2.3.0.apk"])
        assertEquals(otherSha, parsed["Local-Charts-Setup.exe"])
        assertFalse(parsed.containsKey("../traversal.apk"))

        // Conflicting entries for the same file poison the entry (fail closed).
        val conflicting = """
            $sampleSha256  Local-Charts-v2.3.0.apk
            $otherSha  Local-Charts-v2.3.0.apk
        """.trimIndent()
        assertNull(UpdatePolicy.parseSha256Sums(conflicting)["Local-Charts-v2.3.0.apk"])

        // Asset digest + matching SHA256SUMS.txt succeeds.
        val release = (UpdatePolicy.parseRelease(releaseJson(), "2.0.0") as UpdateCheckOutcome.Available).release
        assertEquals(sampleSha256, UpdatePolicy.resolveExpectedSha256(release, sumsText).getOrThrow())

        // Asset digest + disagreeing SHA256SUMS.txt fails closed.
        val mismatchedSums = "$otherSha  Local-Charts-v2.3.0.apk\n"
        val disagreement = UpdatePolicy.resolveExpectedSha256(release, mismatchedSums)
        assertTrue(disagreement.isFailure)
        assertEquals(UpdateProblem.CHECKSUM_MISMATCH, (disagreement.exceptionOrNull() as UpdateCheckException).problem)

        // Missing asset digest resolved from SHA256SUMS.txt succeeds.
        val sumsOnlyRelease = (UpdatePolicy.parseRelease(releaseJson(assetDigest = null, includeSums = true), "2.0.0")
            as UpdateCheckOutcome.Available).release
        assertEquals(sampleSha256, UpdatePolicy.resolveExpectedSha256(sumsOnlyRelease, sumsText).getOrThrow())
        assertTrue(UpdatePolicy.resolveExpectedSha256(sumsOnlyRelease, null).isFailure)
    }

    @Test fun downloadUrlAllowListEnforcesHttpsRepoPathAndExactReleaseCdnHosts() {
        for (ok in listOf(
            "https://github.com/sublogik/local-charts/releases/download/v2.3.0/Local-Charts.apk",
            "https://github.com:443/sublogik/local-charts/releases/download/v2.3.0/SHA256SUMS.txt",
            "https://release-assets.githubusercontent.com/github-production-release-asset/123",
            "https://objects.githubusercontent.com/a/b",
            "https://github-releases.githubusercontent.com/123/asset"
        )) {
            assertTrue("Expected allowed URL: $ok", UpdatePolicy.isAllowedDownloadUrl(ok))
        }
        for (bad in listOf(
            "http://github.com/sublogik/local-charts/releases/download/v2.3.0/Local-Charts.apk",
            "https://github.com/other/repo/releases/download/v2.3.0/Local-Charts.apk",
            "https://github.com/sublogik/local-charts/releases/download/../../other/repo/Local-Charts.apk",
            "https://raw.githubusercontent.com/attacker/repo/main/Local-Charts.apk",
            "https://gist.githubusercontent.com/attacker/123/raw/Local-Charts.apk",
            "https://attacker.githubusercontent.com/Local-Charts.apk",
            "https://evil.com/github.com",
            "https://github.com.evil.com/a.apk",
            "https://githubusercontent.com/a.apk",
            "https://user@github.com/sublogik/local-charts/releases/download/v2.3.0/Local-Charts.apk",
            "https://github.com:8443/sublogik/local-charts/releases/download/v2.3.0/Local-Charts.apk",
            "https://127.0.0.1/a.apk",
            "//github.com/a.apk"
        )) {
            assertFalse("Expected rejected URL: $bad", UpdatePolicy.isAllowedDownloadUrl(bad))
        }

        // API URL validator accepts only exact LATEST_RELEASE_API.
        assertNotNull(UpdatePolicy.parseAllowedApiUrl(UpdatePolicy.LATEST_RELEASE_API))
        assertNull(UpdatePolicy.parseAllowedApiUrl("https://api.github.com/repos/other/repo/releases/latest"))
        assertNull(UpdatePolicy.parseAllowedApiUrl("https://github.com/sublogik/local-charts/releases/latest"))

        // Redirect resolution rejects untrusted targets and plaintext HTTP.
        val base = requireNotNull(UpdatePolicy.parseAllowedDownloadUrl(
            "https://github.com/sublogik/local-charts/releases/download/v2.3.0/Local-Charts.apk"
        ))
        assertNotNull(UpdatePolicy.resolveDownloadRedirect(base, "https://release-assets.githubusercontent.com/a/b"))
        assertNotNull(UpdatePolicy.resolveDownloadRedirect(base, "/sublogik/local-charts/releases/download/v2.3.0/Local-Charts.apk"))
        assertNull(UpdatePolicy.resolveDownloadRedirect(base, "http://release-assets.githubusercontent.com/a/b"))
        assertNull(UpdatePolicy.resolveDownloadRedirect(base, "https://raw.githubusercontent.com/a/b"))
        assertNull(UpdatePolicy.resolveDownloadRedirect(base, "https://github.com/other/repo/releases/download/v1/a.apk"))
        assertNull(UpdatePolicy.resolveDownloadRedirect(base, "//release-assets.githubusercontent.com/a/b"))
        assertNull(UpdatePolicy.resolveDownloadRedirect(base, "/other/repo/a.apk"))

        // Certificate hashing fails closed on empty input or empty certificate payload.
        assertTrue(UpdatePolicy.hashCertificates(emptyList()).isEmpty())
        assertTrue(UpdatePolicy.hashCertificates(listOf(byteArrayOf())).isEmpty())
        assertTrue(UpdatePolicy.hashCertificates(listOf(byteArrayOf(1, 2), byteArrayOf())).isEmpty())
        assertEquals(setOf(UpdatePolicy.sha256Hex(byteArrayOf(1, 2, 3))), UpdatePolicy.hashCertificates(listOf(byteArrayOf(1, 2, 3))))
    }

    @Test fun apkVerificationRequiresMatchingChecksumPackageNewerVersionAndExactSigner() {
        val dir = Files.createTempDirectory("lc-apk-verify").toFile()
        try {
            fun writeSample(name: String, bytes: ByteArray = sampleApkBytes): File =
                File(dir, name).apply { writeBytes(bytes) }

            val installed = PackageIdentity("com.sublogik.localcharts", 2000099L, setOf(validSignerA))
            fun inspector(archive: PackageIdentity?, current: PackageIdentity? = installed) = object : PackageInspector {
                override fun installedIdentity() = current
                override fun archiveIdentity(apkFile: File) = archive
            }

            // 1. Valid checksum + matching package + newer versionCode + exact matching signer -> VERIFIED.
            val goodApk = writeSample("good.apk")
            val ok = UpdatePolicy.verifyStagedApk(
                goodApk, sampleApkBytes.size.toLong(), sampleSha256,
                inspector(PackageIdentity("com.sublogik.localcharts", 2030099L, setOf(validSignerA)))
            )
            assertTrue(ok is VerificationResult.Verified)
            assertTrue("Verified APK should remain staged", goodApk.exists())

            // 2. Checksum mismatch -> REJECTED and file deleted!
            val tampered = writeSample("tampered.apk", "tampered-apk-payload!!".toByteArray())
            val badHash = UpdatePolicy.verifyStagedApk(
                tampered, sampleApkBytes.size.toLong(), sampleSha256,
                inspector(PackageIdentity("com.sublogik.localcharts", 2030099L, setOf(validSignerA)))
            )
            assertEquals(VerificationResult.Rejected(UpdateProblem.CHECKSUM_MISMATCH), badHash)
            assertFalse("Tampered APK must be deleted", tampered.exists())

            // 3. Different signing certificate -> SIGNATURE_MISMATCH and file deleted!
            val wrongSigned = writeSample("wrong-signer.apk")
            val badSig = UpdatePolicy.verifyStagedApk(
                wrongSigned, sampleApkBytes.size.toLong(), sampleSha256,
                inspector(PackageIdentity("com.sublogik.localcharts", 2030099L, setOf(validSignerB)))
            )
            assertEquals(VerificationResult.Rejected(UpdateProblem.SIGNATURE_MISMATCH), badSig)
            assertFalse("Differently signed APK must be deleted", wrongSigned.exists())

            // 4. Extra untrusted signer added alongside valid signer -> SIGNATURE_MISMATCH and deleted!
            val extraSigner = writeSample("extra-signer.apk")
            val badMulti = UpdatePolicy.verifyStagedApk(
                extraSigner, sampleApkBytes.size.toLong(), sampleSha256,
                inspector(PackageIdentity("com.sublogik.localcharts", 2030099L, setOf(validSignerA, validSignerB)))
            )
            assertEquals(VerificationResult.Rejected(UpdateProblem.SIGNATURE_MISMATCH), badMulti)
            assertFalse(extraSigner.exists())

            // 5. Unsigned APK -> UNSIGNED_APK and deleted!
            val unsigned = writeSample("unsigned.apk")
            assertEquals(
                VerificationResult.Rejected(UpdateProblem.UNSIGNED_APK),
                UpdatePolicy.verifyStagedApk(
                    unsigned, sampleApkBytes.size.toLong(), sampleSha256,
                    inspector(PackageIdentity("com.sublogik.localcharts", 2030099L, emptySet()))
                )
            )
            assertFalse(unsigned.exists())

            // 6. Wrong package ID -> PACKAGE_MISMATCH and deleted!
            val wrongPkg = writeSample("wrong-pkg.apk")
            assertEquals(
                VerificationResult.Rejected(UpdateProblem.PACKAGE_MISMATCH),
                UpdatePolicy.verifyStagedApk(
                    wrongPkg, sampleApkBytes.size.toLong(), sampleSha256,
                    inspector(PackageIdentity("com.sublogik.localcharts.debug", 2030099L, setOf(validSignerA)))
                )
            )
            assertFalse(wrongPkg.exists())

            // 7. Same or lower versionCode -> DOWNGRADE_REFUSED and deleted!
            for (code in listOf(2000099L, 1990099L)) {
                val oldApk = writeSample("old-$code.apk")
                assertEquals(
                    VerificationResult.Rejected(UpdateProblem.DOWNGRADE_REFUSED),
                    UpdatePolicy.verifyStagedApk(
                        oldApk, sampleApkBytes.size.toLong(), sampleSha256,
                        inspector(PackageIdentity("com.sublogik.localcharts", code, setOf(validSignerA)))
                    )
                )
                assertFalse(oldApk.exists())
            }

            // 8. Unreadable installed signer -> fail closed!
            val noInstalled = writeSample("no-installed.apk")
            assertEquals(
                VerificationResult.Rejected(UpdateProblem.INSTALLED_SIGNATURE_UNAVAILABLE),
                UpdatePolicy.verifyStagedApk(
                    noInstalled, sampleApkBytes.size.toLong(), sampleSha256,
                    inspector(PackageIdentity("com.sublogik.localcharts", 2030099L, setOf(validSignerA)), current = null)
                )
            )
            assertFalse(noInstalled.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun updateStagingAndCleanupPreservePairingsWorkspaceDbAndPreferences() {
        val appRoot = Files.createTempDirectory("lc-app-root").toFile()
        try {
            val updatesDir = File(appRoot, "cache/updates").apply { mkdirs() }
            val pairingVault = File(appRoot, "no_backup/link/pc.bin").apply { parentFile?.mkdirs(); writeText("sealed-pc-key") }
            val workspaceDb = File(appRoot, "no_backup/sync/workspace.db").apply { parentFile?.mkdirs(); writeText("sqlite-workspace") }
            val displayPrefs = File(appRoot, "shared_prefs/display.xml").apply { parentFile?.mkdirs(); writeText("<map/>") }

            val stalePart = File(updatesDir, "update-1234-99999.part").apply { writeText("partial") }
            val oldApk = File(updatesDir, "Local-Charts-2.1.0-abcdef012345.apk").apply { writeText("old") }
            val currentApk = File(updatesDir, "Local-Charts-2.3.0-${sampleSha256.take(12)}.apk").apply { writeBytes(sampleApkBytes) }
            val unrelatedFile = File(updatesDir, "user-note.txt").apply { writeText("keep") }

            UpdatePolicy.cleanupStaleFiles(updatesDir, keepFileName = currentApk.name)

            // Stale owned update files are cleaned up; verified APK and unrelated files remain.
            assertFalse(stalePart.exists())
            assertFalse(oldApk.exists())
            assertTrue(currentApk.exists())
            assertTrue(unrelatedFile.exists())

            // Pairings, SQLite workspace data, and local preferences are completely untouched.
            assertEquals("sealed-pc-key", pairingVault.readText())
            assertEquals("sqlite-workspace", workspaceDb.readText())
            assertEquals("<map/>", displayPrefs.readText())
        } finally {
            appRoot.deleteRecursively()
        }
    }
}
