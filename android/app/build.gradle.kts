plugins {
    id("com.android.application")
}

val repo = rootDir.parentFile
val kioskVersion = Regex("""(?m)^version = "(\d+)\.(\d+)\.(\d+)"""")
    .find(repo.resolve("Cargo.toml").readText())!!.groupValues.drop(1).map(String::toInt)

android {
    namespace = "io.github.ptrkhh.kiosk"
    compileSdk = 37
    ndkVersion = "29.0.14206865"

    defaultConfig {
        applicationId = "io.github.ptrkhh.kiosk"
        minSdk = 29
        targetSdk = 37
        versionCode = kioskVersion.let { (major, minor, patch) -> major * 10000 + minor * 100 + patch }
        versionName = kioskVersion.joinToString(".")
    }

    // The key is never in the repo. Without these two the APK gets this computer's debug key: good
    // for a test, but a tablet does not take it as an update.
    val keyFile = providers.environmentVariable("KIOSK_KEY_FILE").orNull
    val keyPassword = providers.environmentVariable("KIOSK_KEY_PASSWORD").orNull
    if (!keyFile.isNullOrEmpty() && !keyPassword.isNullOrEmpty()) {
        signingConfigs.create("release") {
            storeFile = file(keyFile)
            storePassword = keyPassword
            keyAlias = "kiosk"
            this.keyPassword = keyPassword
        }
    }
    buildTypes {
        release { signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug") }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("androidx.core:core:1.20.0")
    implementation("androidx.webkit:webkit:1.18.0")
}

abstract class BuildRust @Inject constructor(private val exec: ExecOperations) : DefaultTask() {
    @get:Internal
    abstract val script: RegularFileProperty

    @get:Internal
    abstract val ndk: DirectoryProperty

    @get:OutputDirectory
    abstract val libraries: DirectoryProperty

    // cargo knows itself what is up to date.
    init {
        outputs.upToDateWhen { false }
    }

    @TaskAction
    fun build() {
        exec.exec { commandLine("bash", script.get(), ndk.get(), libraries.get()) }
    }
}

// The videos of the desktop app, for tablets that get none of their own.
abstract class CopyVideos @Inject constructor(private val files: FileSystemOperations) : DefaultTask() {
    @get:InputFiles
    abstract val videos: ConfigurableFileCollection

    @get:OutputDirectory
    abstract val assets: DirectoryProperty

    @TaskAction
    fun copy() {
        files.sync {
            from(videos)
            into(assets)
        }
    }
}

androidComponents {
    val rust = tasks.register<BuildRust>("buildRust") {
        script = rootDir.resolve("build-rust.sh")
        ndk = sdkComponents.ndkDirectory
    }
    val videos = tasks.register<CopyVideos>("copyVideos") {
        videos.from(repo.resolve("dist-template").listFiles { file -> file.extension == "mp4" })
    }
    onVariants { variant ->
        variant.sources.jniLibs!!.addGeneratedSourceDirectory(rust, BuildRust::libraries)
        variant.sources.assets!!.addGeneratedSourceDirectory(videos, CopyVideos::assets)
    }
}
