plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "app.tonearm"
    // Compose 1.13 builds against 37.1 or later.
    compileSdk {
        version = release(37) { minorApiLevel = 2 }
    }

    defaultConfig {
        applicationId = "app.tonearm"
        // AAudio, which the core's audio plays through, arrived in 8.0.
        minSdk = 26
        targetSdk = 37
        // A release build gets both from the tag (see .github/workflows/android.yml):
        // -PversionName=0.15.0 -PversionCode=1500.
        versionCode = (project.findProperty("versionCode") as String?)?.toInt() ?: 1
        versionName = (project.findProperty("versionName") as String?) ?: "0.15.0"
        // The core is built for these two. Discord's SDK also carries 32-bit
        // libraries, which would otherwise ship without a core beside them.
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
        // Whether the app updates itself from GitHub (Updater.kt).
        buildConfigField("boolean", "SELF_UPDATES", "true")
    }

    // The release key lives in the environment, never in the repository:
    // the release workflow sets these from its secrets.
    val releaseKey = System.getenv("TONEARM_KEYSTORE")?.takeIf { it.isNotBlank() }
    if (releaseKey != null) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseKey)
                storePassword = System.getenv("TONEARM_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("TONEARM_KEY_ALIAS")
                keyPassword = System.getenv("TONEARM_KEY_PASSWORD")
            }
        }
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    // Lint's check before a release build trips on the activity-result
    // permission request in MainActivity, which has no fragments to upgrade.
    lint {
        checkReleaseBuilds = false
    }

    buildTypes {
        // The build handed out: not debuggable, signed with the release key
        // when the environment has one. Not shrunk, for the same reason as
        // `profile`.
        getByName("release") {
            isMinifyEnabled = false
            if (releaseKey != null) signingConfig = signingConfigs.getByName("release")
        }
        // The release for Google Play: `gradlew bundlePlay`. Play updates it
        // and forbids apps updating themselves, so the updater is off and
        // src/play/AndroidManifest.xml drops its permission.
        create("play") {
            initWith(getByName("release"))
            matchingFallbacks += listOf("release")
            buildConfigField("boolean", "SELF_UPDATES", "false")
        }
        // As fast as a release (not debuggable, so ART compiles Compose
        // fully), but signed with the debug key so it installs over the
        // debug build and keeps its data. For judging smoothness on a
        // phone: `gradlew installProfile`. Not shrunk: JNA and UniFFI's
        // bindings are found by reflection.
        create("profile") {
            initWith(getByName("debug"))
            isDebuggable = false
            isJniDebuggable = false
            matchingFallbacks += listOf("release")
        }
    }

    // The core is built by `build-rust.ps1` into src/main/jniLibs, and its
    // Kotlin side written by UniFFI into src/main/java/uniffi.

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Releases carry the core for arm64 only, so Play must not offer the app
// to x86_64 devices because of the other libraries.
androidComponents {
    onVariants(selector().withBuildType("play")) {
        it.packaging.jniLibs.excludes.add("**/x86_64/**")
    }
}

dependencies {
    val compose = platform("androidx.compose:compose-bom:2026.11.01")
    implementation(compose)
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.activity:activity-compose:1.13.0")
    // Hands the baseline profile (src/main/baseline-prof.txt and the
    // libraries) to Android on the first start, so an APK installed outside
    // the Play Store still gets its code compiled ahead of time.
    implementation("androidx.profileinstaller:profileinstaller:1.4.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.11.1")
    implementation("androidx.core:core-ktx:1.19.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.11.0")
    // The media session: notification, lock screen, headphone buttons.
    implementation("androidx.media3:media3-session:1.11.1")
    implementation("androidx.media3:media3-common:1.11.1")
    // Plays the moving album cover, muted and looping, over the still one.
    implementation("androidx.media3:media3-exoplayer:1.11.1")
    implementation("androidx.media3:media3-ui-compose:1.11.1")
    // UniFFI's Kotlin calls into Rust through JNA.
    implementation("net.java.dev.jna:jna:5.19.1@aar")
    implementation("io.coil-kt.coil3:coil-compose:3.6.3")
    implementation("io.coil-kt.coil3:coil-network-okhttp:3.6.3")
    // Scans a pairing QR code in Google's own scanner screen, so Tonearm
    // needs no camera permission.
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
    // Discord's Social SDK, for Rich Presence through the Discord app. Its
    // notices are in libs/DISCORD-SDK-NOTICES.txt.
    implementation(files("libs/discord_partner_sdk.aar"))
}

// Every corner shape lives in Theme.kt (Tonearm.iconShape, panelShape and
// the rest), so buttons can't drift apart: a shape written anywhere else
// stops the build, naming where.
val checkShapes = tasks.register("checkShapes") {
    val sources = fileTree("src/main/java") { include("**/*.kt") }
    inputs.files(sources)
    doLast {
        val found = sources.files.filter { it.name != "Theme.kt" }.flatMap { file ->
            file.readLines().withIndex()
                .filter { (_, line) -> "RoundedCornerShape(" in line || "CutCornerShape(" in line }
                .map { (i, line) -> "${file.name}:${i + 1}: ${line.trim()}" }
        }
        if (found.isNotEmpty()) {
            throw GradleException(
                "Corner shapes belong in Theme.kt; use a Tonearm shape here instead:\n" + found.joinToString("\n"),
            )
        }
    }
}
tasks.named("preBuild") { dependsOn(checkShapes) }

// Settings' first page (RootPage in SettingsScreen.kt) shows each page's
// name alone: its rows are SettingsPageRow, which has no subtitle, and a
// subtitle or any other row there stops the build.
val checkSettingsRows = tasks.register("checkSettingsRows") {
    val source = file("src/main/java/app/tonearm/SettingsScreen.kt")
    inputs.file(source)
    doLast {
        val lines = source.readLines()
        val first = lines.indexOfFirst { it.startsWith("private fun RootPage(") }
        if (first < 0) throw GradleException("SettingsScreen.kt: RootPage not found; has Settings' first page moved?")
        val last = (first + 1 until lines.size).firstOrNull { lines[it] == "}" } ?: lines.size
        val page = (first until last).map { it to lines[it] }
        if (page.none { "SettingsPageRow(" in it.second }) {
            throw GradleException("The settings row check found no rows in RootPage: has Settings' first page moved?")
        }
        val wrong = page.filter { (_, line) -> "subtitle" in line || "SubpageRow(" in line }
            .map { (i, line) -> "SettingsScreen.kt:${i + 1}: ${line.trim()}" }
        if (wrong.isNotEmpty()) {
            throw GradleException(
                "Settings' first page shows each page's name alone: use SettingsPageRow, with no subtitle.\n" + wrong.joinToString("\n"),
            )
        }
    }
}
tasks.named("preBuild") { dependsOn(checkSettingsRows) }
