import org.gradle.api.file.DirectoryProperty
import org.gradle.api.file.ConfigurableFileCollection
import org.gradle.api.file.RegularFileProperty
import org.gradle.api.tasks.InputFile
import org.gradle.api.tasks.Input
import org.gradle.api.tasks.InputFiles
import org.gradle.api.tasks.Internal
import org.gradle.api.tasks.OutputDirectory
import org.gradle.api.tasks.PathSensitive
import org.gradle.api.tasks.PathSensitivity
import org.gradle.api.tasks.TaskAction
import org.gradle.process.ExecOperations
import groovy.json.JsonSlurper
import java.io.File
import javax.inject.Inject

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
    alias(libs.plugins.license)
}

abstract class GenerateBindingsTask : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val library: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val config: RegularFileProperty

    @get:Internal
    abstract val workspaceDir: DirectoryProperty

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @get:Inject
    abstract val execOperations: ExecOperations

    @TaskAction
    fun generate() {
        execOperations.exec {
            workingDir(workspaceDir.get().asFile)
            commandLine(
                "cargo", "run", "-p", "mobile-ffi", "--features", "bindgen",
                "--bin", "uniffi-bindgen", "--", "generate", "--library",
                library.get().asFile.absolutePath, "--language", "kotlin",
                "--out-dir", outputDir.get().asFile.absolutePath, "--no-format",
            )
        }
    }
}

abstract class GenerateNoticesTask : DefaultTask() {
    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val androidReport: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val cargoManifest: RegularFileProperty

    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val workspaceManifests: ConfigurableFileCollection

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val cargoLock: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val cargoConfig: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val template: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val notice: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val mitLicense: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val apacheLicense: RegularFileProperty

    @get:InputFile
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val ndkNotice: RegularFileProperty

    @get:Input
    abstract val demo: Property<Boolean>

    @get:Internal
    abstract val workspaceDir: DirectoryProperty

    @get:OutputDirectory
    abstract val outputDir: DirectoryProperty

    @get:Inject
    abstract val execOperations: ExecOperations

    @TaskAction
    fun generate() {
        val output = outputDir.get().asFile
        output.mkdirs()
        val args = mutableListOf(
            "cargo", "about", "generate", "--fail", "--locked",
            "-m", cargoManifest.get().asFile.absolutePath,
            "-c", cargoConfig.get().asFile.absolutePath,
            "--target", "aarch64-linux-android", "--target", "x86_64-linux-android",
        )
        if (demo.get()) {
            args += listOf("--features", "demo")
        }
        args += listOf(template.get().asFile.absolutePath, "-o", output.resolve("rust-licenses.html").absolutePath)
        execOperations.exec {
            workingDir(workspaceDir.get().asFile)
            commandLine(args)
        }
        androidReport.get().asFile.copyTo(output.resolve("android-licenses.html"), overwrite = true)
        notice.get().asFile.copyTo(output.resolve("NOTICE.md"), overwrite = true)
        mitLicense.get().asFile.copyTo(output.resolve("LICENSE-MIT"), overwrite = true)
        apacheLicense.get().asFile.copyTo(output.resolve("LICENSE-APACHE"), overwrite = true)
        ndkNotice.get().asFile.copyTo(output.resolve("ndk-licenses.txt"), overwrite = true)
    }
}

val rustWorkspace = rootProject.layout.projectDirectory.dir("../..")
val backendFlavors = listOf("real", "demo")
val ndkNoticeFile = providers.exec {
    workingDir(rustWorkspace)
    commandLine("cargo", "ndk-env", "-t", "arm64-v8a", "--json")
}.standardOutput.asText.map { output ->
    val ndkEnvironment = JsonSlurper().parseText(output) as Map<*, *>
    val clang = File(ndkEnvironment["CLANG_PATH"] as String)
    generateSequence(clang.parentFile) { it.parentFile }
        .map { it.resolve("NOTICE.toolchain") }
        .firstOrNull { it.isFile }
        ?: error("Cannot find NOTICE.toolchain for the NDK selected by cargo-ndk")
}
val workspaceVersion = providers.exec {
    workingDir(rustWorkspace)
    commandLine("cargo", "metadata", "--no-deps", "--format-version", "1")
}.standardOutput.asText.map { output ->
    val metadata = JsonSlurper().parseText(output) as Map<*, *>
    val packages = metadata["packages"] as List<*>
    val mobile = packages.filterIsInstance<Map<*, *>>().single { it["name"] == "mobile-ffi" }
    mobile["version"] as String
}.get()
val versionParts = Regex("""(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)""")
    .matchEntire(workspaceVersion)?.destructured
    ?: error("Android builds require a stable major.minor.patch workspace version: $workspaceVersion")
val (major, minor, patch) = versionParts.toList().map {
    it.toLongOrNull() ?: error("Android version component is too large: $workspaceVersion")
}
require(major <= 2100 && minor <= 999 && patch <= 999) {
    "Android version components are out of range: $workspaceVersion"
}
val androidVersionCode = major * 1_000_000 + minor * 1_000 + patch
require(androidVersionCode in 1..2_100_000_000) {
    "Android versionCode is out of range: $workspaceVersion"
}

licenseReport {
    generateCsvReport = false
    generateJsonReport = false
    generateTextReport = false
    copyHtmlReportToAssets = false
    showVersions = true
}

android {
    namespace = "io.github.sonicated.swanndvrviewer"
    compileSdk {
        version = release(37) {
            minorApiLevel = 1
        }
    }

    defaultConfig {
        applicationId = "io.github.sonicated.swanndvrviewer"
        minSdk = 26
        targetSdk = 37
        versionCode = androidVersionCode.toInt()
        versionName = workspaceVersion
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    flavorDimensions += "backend"
    productFlavors {
        // Talks to a recorder on the local network.
        create("real") {
            dimension = "backend"
        }
        // Synthetic cameras and recordings; never attached to releases.
        create("demo") {
            dimension = "backend"
            applicationIdSuffix = ".demo"
            versionNameSuffix = "-demo"
        }
    }

    sourceSets {
        backendFlavors.forEach { flavor ->
            getByName(flavor) {
                jniLibs.directories.add(layout.buildDirectory.dir("generated/rust/$flavor/jniLibs").get().asFile.absolutePath)
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }
}

val rustTasks = backendFlavors.associateWith { flavor ->
    val flavorName = flavor.replaceFirstChar { it.uppercase() }
    val nativeDir = layout.buildDirectory.dir("generated/rust/$flavor/jniLibs")

    tasks.register<Exec>("build${flavorName}Rust") {
        workingDir(rustWorkspace)
        val args = mutableListOf(
            "cargo", "ndk", "--link-libcxx-shared", "-P", "26",
            "-t", "arm64-v8a", "-t", "x86_64",
            "-o", nativeDir.get().asFile.absolutePath,
            "build", "--release", "--lib", "-p", "mobile-ffi",
        )
        if (flavor == "demo") {
            args += listOf("--features", "demo")
        }
        commandLine(args)
    }
}

// Both flavors use Cargo's shared target directory before copying their libraries.
rustTasks.getValue("demo").configure {
    mustRunAfter(rustTasks.getValue("real"))
}

androidComponents.onVariants { variant ->
    val flavor = variant.productFlavors.single { it.first == "backend" }.second
    val variantName = variant.name.replaceFirstChar { it.uppercase() }
    val buildRust = rustTasks.getValue(flavor)
    val generateBindings = tasks.register<GenerateBindingsTask>("generate${variantName}Bindings") {
        dependsOn(buildRust)
        workspaceDir.set(rustWorkspace)
        library.set(layout.buildDirectory.file("generated/rust/$flavor/jniLibs/arm64-v8a/libmobile_ffi.so"))
        config.set(rustWorkspace.file("crates/mobile-ffi/uniffi.toml"))
    }
    variant.sources.kotlin!!.addGeneratedSourceDirectory(generateBindings, GenerateBindingsTask::outputDir)

    val generateNotices = tasks.register<GenerateNoticesTask>("generate${variantName}Notices") {
        dependsOn("license${variantName}Report")
        workspaceDir.set(rustWorkspace)
        demo.set(flavor == "demo")
        androidReport.set(layout.buildDirectory.file("reports/licenses/license${variantName}Report.html"))
        cargoManifest.set(rustWorkspace.file("crates/mobile-ffi/Cargo.toml"))
        workspaceManifests.from(
            rustWorkspace.file("Cargo.toml"),
            fileTree(rustWorkspace.dir("crates")) { include("**/Cargo.toml"); exclude("**/fuzz/**") },
            fileTree(rustWorkspace.dir("apps/viewer")) { include("Cargo.toml") },
            fileTree(rustWorkspace.dir("tools")) { include("**/Cargo.toml") },
        )
        cargoLock.set(rustWorkspace.file("Cargo.lock"))
        cargoConfig.set(rustWorkspace.file("about.toml"))
        template.set(rustWorkspace.file("about.hbs"))
        notice.set(rustWorkspace.file("docs/packaging/NOTICE.md"))
        mitLicense.set(rustWorkspace.file("LICENSE-MIT"))
        apacheLicense.set(rustWorkspace.file("LICENSE-APACHE"))
        ndkNotice.fileProvider(ndkNoticeFile)
    }
    variant.sources.assets!!.addGeneratedSourceDirectory(generateNotices, GenerateNoticesTask::outputDir)

    tasks.matching {
        it.name == "pre${variantName}Build"
    }.configureEach {
        dependsOn(buildRust)
    }
}

dependencies {
    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    implementation(libs.compose.material3.window.size)
    implementation(libs.compose.ui.tooling.preview)
    implementation(libs.activity.compose)
    implementation(libs.lifecycle.process)
    implementation(libs.lifecycle.viewmodel.compose)
    implementation(libs.core.ktx)
    implementation(libs.coroutines.android)
    implementation(libs.jna) {
        artifact {
            type = "aar"
            extension = "aar"
        }
    }
    debugImplementation(libs.compose.ui.tooling)

    testImplementation(libs.junit)
    androidTestImplementation(platform(libs.compose.bom))
    androidTestImplementation(libs.androidx.test.runner)
    androidTestImplementation(libs.androidx.test.ext.junit)
    androidTestImplementation(libs.compose.ui.test.junit4)
    debugImplementation(libs.compose.ui.test.manifest)
}
