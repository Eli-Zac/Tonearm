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
        // -PversionName=0.15.0 -PversionCode=150000.
        versionCode = (project.findProperty("versionCode") as String?)?.toInt() ?: 1
        versionName = (project.findProperty("versionName") as String?) ?: "0.15.0"
        // A code at or past the next release's would keep a phone from ever
        // updating to it: a test build has the 99 above its release's own.
        if (project.hasProperty("versionCode")) {
            val (major, minor, patch) = versionName!!.split('-', '+')[0].split('.').map { it.toInt() }
            val own = ((major * 10000 + minor * 100 + patch) * 100).let { if ('-' in versionName!!) it..it + 99 else it..it }
            require(versionCode!! in own) { "versionCode $versionCode is not one of $versionName's, ${own.first} to ${own.last}" }
        }
        // The core is built for these two. Discord's SDK also carries 32-bit
        // libraries, which would otherwise ship without a core beside them.
        ndk {
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
        // Whether the app updates itself from GitHub (Updater.kt).
        buildConfigField("boolean", "SELF_UPDATES", "true")
    }

    // The release key is never in the repository: the release workflow sets
    // these from its secrets, and a computer of ours has them in keys.env,
    // which git ignores (as tonearm-core's build.rs reads it).
    val keysFile = rootProject.file("../keys.env")
    val keys = if (keysFile.exists()) {
        keysFile.readLines().filter { "=" in it }.associate { it.substringBefore("=").trim() to it.substringAfter("=").trim() }
    } else {
        emptyMap()
    }
    val secret = { name: String -> (System.getenv(name) ?: keys[name])?.takeIf { it.isNotBlank() } }
    val releaseKey = secret("TONEARM_KEYSTORE")
    if (releaseKey != null) {
        signingConfigs {
            create("release") {
                storeFile = file(releaseKey)
                storePassword = secret("TONEARM_KEYSTORE_PASSWORD")
                keyAlias = secret("TONEARM_KEY_ALIAS")
                keyPassword = secret("TONEARM_KEY_PASSWORD")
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

    // Home's skies, the same files the Windows build shows.
    sourceSets.getByName("main").assets.directories.add("../../assets/sky")

    // The core is built by `build-rust.ps1` into src/main/jniLibs, and its
    // Kotlin side written by UniFFI into src/main/java/uniffi.

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// Releases carry the core for arm64 only, so the other libraries' x86_64
// halves would only make them bigger, and have Play offer the app to devices
// it can't run on.
androidComponents {
    for (type in listOf("release", "play")) {
        onVariants(selector().withBuildType(type)) {
            // -Pemulator: a release build for an emulator, the other way round.
            it.packaging.jniLibs.excludes.add(if (project.hasProperty("emulator")) "**/arm64-v8a/**" else "**/x86_64/**")
        }
    }
    onVariants {
        // ONNX Runtime's Java side, which the core doesn't go through.
        it.packaging.jniLibs.excludes.add("**/libonnxruntime4j_jni.so")
    }
    onVariants {
        it.sources.kotlin?.addGeneratedSourceDirectory(generateIcons, GenerateIcons::outputDir)
    }
}

/**
 * Writes IconTable.kt from assets/icons/icons.json, the icon list both apps
 * share (the Windows build makes ui/icons.slint from it): the glyphs, each
 * role's size on Android, and the marks drawn as paths.
 */
abstract class GenerateIcons : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val source: RegularFileProperty

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @TaskAction
    fun write() {
        @Suppress("UNCHECKED_CAST")
        val json = groovy.json.JsonSlurper().parse(source.get().asFile) as Map<String, Any?>
        fun camel(name: String) =
            name.split('-').mapIndexed { i, w -> if (i == 0) w else w.replaceFirstChar { it.uppercase() } }.joinToString("")
        val out = StringBuilder()
        out.appendLine("// Made from assets/icons/icons.json by the generateIcons task in")
        out.appendLine("// app/build.gradle.kts: change that file, not this one.")
        out.appendLine("package app.tonearm\n")
        out.appendLine("import androidx.compose.ui.graphics.Color")
        out.appendLine("import androidx.compose.ui.text.font.Font")
        out.appendLine("import androidx.compose.ui.text.font.FontFamily")
        out.appendLine("import androidx.compose.ui.unit.Dp")
        out.appendLine("import androidx.compose.ui.unit.dp\n")
        out.appendLine("/** What an icon is for, which sets how big it is drawn: the icon font's")
        out.appendLine(" *  size, which Phosphor inks about 81% of. */")
        out.appendLine("enum class IconRole(val size: Dp) {")
        @Suppress("UNCHECKED_CAST")
        val sizes = (json["sizes"] as Map<String, Any?>).filterKeys { it != "about" } as Map<String, Map<String, Any?>>
        for ((role, size) in sizes) {
            out.appendLine("    /** ${size["use"]} */")
            out.appendLine("    ${role.replaceFirstChar { it.uppercase() }}(${size["android"]}.dp),")
        }
        out.appendLine("}\n")
        @Suppress("UNCHECKED_CAST")
        val palette = (json["palette"] as Map<String, Any?>).filterKeys { it != "about" } as Map<String, String>
        fun argb(hex: String): String {
            val h = hex.removePrefix("#")
            val rgb = h.take(6).uppercase()
            val alpha = if (h.length == 8) h.substring(6).uppercase() else "FF"
            return "Color(0x$alpha$rgb)"
        }
        out.appendLine("/** Both apps' base colours: Tonearm reads these. */")
        out.appendLine("object Palette {")
        for ((name, hex) in palette) out.appendLine("    val $name = ${argb(hex)}")
        out.appendLine("}\n")
        out.appendLine("/** What an icon is showing, which sets its colour. */")
        out.appendLine("enum class IconTone(val color: Color) {")
        @Suppress("UNCHECKED_CAST")
        val tones = (json["tones"] as Map<String, Any?>).filterKeys { it != "about" } as Map<String, Map<String, Any?>>
        for ((tone, spec) in tones) {
            val colour = spec["color"] as String
            if (colour !in palette) throw GradleException("icons.json: $tone's colour $colour is not in the palette")
            out.appendLine("    /** ${spec["use"]} */")
            out.appendLine("    ${tone.replaceFirstChar { it.uppercase() }}(Palette.$colour),")
        }
        out.appendLine("}\n")
        out.appendLine("/** The icon font's glyphs, drawn by `Icon`. */")
        out.appendLine("object Icons {")
        out.appendLine("    val regular = FontFamily(Font(R.font.phosphor))")
        out.appendLine("    val fill = FontFamily(Font(R.font.phosphor_fill))")
        @Suppress("UNCHECKED_CAST")
        for (glyph in json["glyphs"] as List<Map<String, Any?>>) {
            glyph["note"]?.let { out.appendLine("    /** $it */") }
            out.appendLine("    const val ${camel(glyph["name"] as String)} = \"\\u${glyph["code"]}\"")
        }
        out.appendLine("}\n")
        out.appendLine("/** Marks the icon font has none of: SVG paths, filled even-odd, each in a")
        out.appendLine(" *  box `…Box` units across, drawn at a role's size like a glyph. */")
        out.appendLine("object Shapes {")
        @Suppress("UNCHECKED_CAST")
        for ((name, shape) in (json["shapes"] as Map<String, Any?>).filterKeys { it != "about" } as Map<String, Map<String, Any?>>) {
            out.appendLine("    /** ${shape["note"]} */")
            out.appendLine("    const val ${camel(name)} = \"${shape["path"]}\"")
            out.appendLine("    const val ${camel(name)}Box = ${shape["box"]}f")
        }
        out.appendLine("}")
        val file = outputDir.get().asFile.resolve("app/tonearm/IconTable.kt")
        file.parentFile.mkdirs()
        file.writeText(out.toString())
    }
}

val generateIcons = tasks.register<GenerateIcons>("generateIcons") {
    source.set(rootProject.file("../assets/icons/icons.json"))
}

// Every glyph goes through Icon in Theme.kt, the one place the icon font is
// set, at its role's size; the font used anywhere else stops the build.
val checkIcons = tasks.register("checkIcons") {
    val sources = fileTree("src/main/java") { include("**/*.kt") }
    inputs.files(sources)
    doLast {
        val found = sources.files.filter { it.name != "Theme.kt" }.flatMap { file ->
            file.readLines().withIndex()
                .filter { (_, line) -> "Icons.regular" in line || "Icons.fill" in line || "R.font.phosphor" in line }
                .map { (i, line) -> "${file.name}:${i + 1}: ${line.trim()}" }
        }
        if (found.isNotEmpty()) {
            throw GradleException(
                "Icons are drawn with Icon (Theme.kt), at a role's size from assets/icons/icons.json:\n" + found.joinToString("\n"),
            )
        }
    }
}
tasks.named("preBuild") { dependsOn(checkIcons) }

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
    // Runs the Singing slider's model: the core loads its libonnxruntime.so.
    implementation("com.microsoft.onnxruntime:onnxruntime-android:1.31.1")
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

// Every page is the same dark, Tonearm.bg, which the app draws once behind
// them all: anything filling the screen in another of the theme's plain
// colours stops the build, naming where. A sheet or a card, by its shape, is
// no page.
val checkPageColour = tasks.register("checkPageColour") {
    val sources = fileTree("src/main/java") { include("**/*.kt") }
    inputs.files(sources)
    doLast {
        val filled = Regex("""fillMaxSize\(\)[^{\n]*(?:\n\s*\.[^{\n]*)*""")
        val colour = Regex("""\.background\((?:Tonearm\.(?!bg\b)\w+|Palette\.\w+|Color\(0x[Ff]{2}\w+\))""")
        val found = sources.files.flatMap { file ->
            val text = file.readText()
            filled.findAll(text).filter { colour.containsMatchIn(it.value) && "sheetShape" !in it.value && "panelShape" !in it.value }
                .map { "${file.name}:${text.take(it.range.first).count { c -> c == '\n' } + 1}: ${it.value.trim()}" }
        }
        if (found.isNotEmpty()) {
            throw GradleException("A page has no colour of its own; leave its background out:\n" + found.joinToString("\n"))
        }
    }
}
tasks.named("preBuild") { dependsOn(checkPageColour) }

// Every text starts exactly on its edge, which Words.kt's Text sees to:
// Material's own anywhere else stops the build, but for the icons
// (Theme.kt) and lyrics, laid out letter by letter.
val checkWords = tasks.register("checkWords") {
    val sources = fileTree("src/main/java") {
        include("**/*.kt")
        exclude("**/Words.kt", "**/Theme.kt", "**/LyricsView.kt", "**/LyricsFinding.kt")
    }
    inputs.files(sources)
    doLast {
        val plain = Regex("""material3\.(Text\b|\*)""")
        val found = sources.files.filter { file -> plain.containsMatchIn(file.readText()) }.map { it.name }
        if (found.isNotEmpty()) throw GradleException("Use Tonearm's Text (Words.kt), not Material's, in " + found.joinToString())
    }
}
tasks.named("preBuild") { dependsOn(checkWords) }

// A cover has the same corners on both apps: Theme.kt's artShape has the
// steps of the Windows build's Theme.cover-corner, or the build stops.
val checkCoverCorners = tasks.register("checkCoverCorners") {
    val phone = file("src/main/java/app/tonearm/Theme.kt")
    val windows = file("../../ui/look.slint")
    inputs.files(phone, windows)
    doLast {
        fun steps(source: File, from: String, to: String): List<Int> {
            val text = source.readText()
            val start = text.indexOf(from)
            val end = text.indexOf(to, start)
            if (start < 0 || end < 0) throw GradleException("${source.name}: a cover's corners not found; have they moved?")
            return Regex("\\d+").findAll(text.substring(start, end)).map { it.value.toInt() }.toList()
        }
        val here = steps(phone, "fun artShape(", "else ->")
        val there = steps(windows, "function cover-corner(", "self.radius")
        if (here != there) {
            throw GradleException("A cover's corners differ (size, corner, ...): $here in Theme.kt, $there in look.slint")
        }
    }
}
tasks.named("preBuild") { dependsOn(checkCoverCorners) }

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

// An item's line is read and worded by the core (item_line.rs), which gives
// each row its own (`rowLine`, `cardLine`, `topSongLine`): cutting one up
// here stops the build.
val checkItemLines = tasks.register("checkItemLines") {
    val sources = fileTree("src/main/java/app/tonearm") { include("**/*.kt") }
    inputs.files(sources)
    doLast {
        val cut = Regex("subtitle\\.(split|substring|removePrefix|replace)")
        val wrong = sources.flatMap { file ->
            file.readLines().mapIndexedNotNull { i, line -> if (cut in line) "${file.name}:${i + 1}: ${line.trim()}" else null }
        }
        if (wrong.isNotEmpty()) throw GradleException("An item's line cut up by hand; have item_line word it:\n" + wrong.joinToString("\n"))
    }
}
tasks.named("preBuild") { dependsOn(checkItemLines) }
