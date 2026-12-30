import java.security.MessageDigest

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

val published = rootProject.layout.projectDirectory.file("../packaging/windows/VERSION")
val appRelease = providers.gradleProperty("localChartsVersion")
    .orElse(providers.fileContents(published).asText.map { it.trim() }).get()
val releaseParts = requireNotNull(Regex("""(\d+)\.(\d+)\.(\d+)(?:-rc\.(\d+))?""").matchEntire(appRelease)).groupValues
val (major, minor, patch) = releaseParts.drop(1).take(3).map(String::toInt)
val candidate = releaseParts.last().let { if (it.isEmpty()) 99 else it.toInt().also { n -> require(n in 1..98) } }
require(major in 1..2000 && minor in 0..99 && patch in 0..99)

val tailnetSource = rootProject.layout.projectDirectory.dir("tailnet")
val tailnetFolder = tailnetSource.dir("out").asFile

/** The Go library is not in the repository, its checksums are. What the app is built with is copied from here, so
 * a file that was not reviewed cannot get in. A debug build may be without them, and then has no Tailscale. */
abstract class VerifyTailnet : DefaultTask() {
    @get:InputFile abstract val sums: RegularFileProperty
    @get:InputFiles @get:PathSensitive(PathSensitivity.RELATIVE) abstract val libraries: ConfigurableFileCollection
    @get:Internal abstract val folder: DirectoryProperty
    @get:Input abstract val required: Property<Boolean>
    /** A library for the emulator, made by `build.sh --lab`. Only for a debug build. */
    @get:Optional @get:InputDirectory abstract val lab: DirectoryProperty
    @get:OutputDirectory abstract val checked: DirectoryProperty

    @TaskAction fun verify() {
        val from = folder.get().asFile
        val to = checked.get().asFile
        to.deleteRecursively()
        to.mkdirs()
        val known = sums.get().asFile.readLines().filter(String::isNotBlank).associate {
            val (sum, name) = it.split("  ", limit = 2)
            name to sum
        }
        val found = libraries.files.filter { it.isFile }.associateBy { it.relativeTo(from).invariantSeparatorsPath }
        val strange = found.keys - known.keys
        if (strange.isNotEmpty()) throw GradleException("SHA256SUMS does not know $strange in $from.")
        for ((name, sum) in known) {
            val file = found[name]
            if (file == null) {
                if (required.get()) throw GradleException("$name is missing. Run android/tailnet/build.sh.")
                logger.info("No {}: Tailscale is not available in this build.", name)
                continue
            }
            val bytes = file.readBytes()
            if (MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) } != sum) {
                throw GradleException("$name is not the library in SHA256SUMS.")
            }
            to.resolve(name).apply { parentFile.mkdirs() }.writeBytes(bytes)
        }
        lab.orNull?.asFile?.copyRecursively(to, overwrite = true)
    }
}

/** Use the same reviewed font file as the desktop UI, including its licence in every APK. */
abstract class BundleInter : DefaultTask() {
    @get:InputFile abstract val font: RegularFileProperty
    @get:InputFile abstract val license: RegularFileProperty
    @get:OutputDirectory abstract val resources: DirectoryProperty
    @get:OutputDirectory abstract val notices: DirectoryProperty

    @TaskAction fun bundle() {
        font.get().asFile.copyTo(resources.file("font/inter_regular.ttf").get().asFile, overwrite = true)
        license.get().asFile.copyTo(notices.file("licenses/OFL-Inter.txt").get().asFile, overwrite = true)
    }
}

android {
    namespace = "com.sublogik.localcharts"
    compileSdk = 36
    defaultConfig {
        applicationId = "com.sublogik.localcharts"
        minSdk = 26
        targetSdk = 36
        versionCode = major * 1000000 + minor * 10000 + patch * 100 + candidate
        versionName = appRelease
        testInstrumentationRunner = "com.sublogik.localcharts.OfflineRunner"
    }
    buildTypes {
        debug {
            applicationIdSuffix = ".debug"
            versionNameSuffix = "-dev"
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    lint { abortOnError = true }
    packaging.jniLibs {
        // Compressed in the APK and unpacked by Android: the download is a third of the library's size.
        useLegacyPackaging = true
        // Packaged byte for byte as it was reviewed. It has no symbols to strip.
        keepDebugSymbols += "**/libtailnet.so"
    }
    testOptions.unitTests.all {
        it.systemProperty("fixtures", rootProject.file("../src/link/wire/fixtures.json").path)
    }
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

androidComponents.onVariants { variant ->
    val desktopFonts = rootProject.layout.projectDirectory.dir("../assets/fonts")
    val inter = tasks.register<BundleInter>("bundle${variant.name.replaceFirstChar(Char::uppercase)}Inter") {
        font = desktopFonts.file("Inter-Regular.ttf")
        license = desktopFonts.file("OFL-Inter.txt")
    }
    checkNotNull(variant.sources.res).addGeneratedSourceDirectory(inter, BundleInter::resources)
    checkNotNull(variant.sources.assets).addGeneratedSourceDirectory(inter, BundleInter::notices)
    val verify = tasks.register<VerifyTailnet>("verify${variant.name.replaceFirstChar(Char::uppercase)}Tailnet") {
        sums = tailnetSource.file("SHA256SUMS")
        libraries.from(fileTree(tailnetFolder))
        folder = tailnetSource.dir("out")
        required = variant.buildType == "release"
        if (variant.buildType == "debug") providers.gradleProperty("tailnetLab").orNull?.let { lab = file(it) }
    }
    checkNotNull(variant.sources.jniLibs).addGeneratedSourceDirectory(verify, VerifyTailnet::checked)
}

dependencyLocking { lockAllConfigurations() }

dependencies {
    implementation("androidx.activity:activity:1.13.1")
    // 5.5.1 requires compileSdk 37. Keep the 4.x maintenance line on SDK 36.
    implementation("com.squareup.okhttp3:okhttp:4.12.1")
    // Reads the PC's QR code on the phone itself. Only the decoder, without the camera parts.
    implementation("com.google.zxing:core:3.5.3")
    testImplementation("junit:junit:4.13.2")
    // Android's own JSON classes are empty in unit tests.
    testImplementation("org.json:json:20250107")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
}
