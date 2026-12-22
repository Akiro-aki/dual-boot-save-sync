import java.io.File

plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.android)
    alias(libs.plugins.kotlin.compose)
}

// One version for the whole project: the Rust workspace's.
val workspaceVersion: String = run {
    val cargo = rootProject.file("../Cargo.toml").readText()
    Regex("""(?m)^version\s*=\s*"([^"]+)"""").find(cargo)?.groupValues?.get(1) ?: "0.0.0"
}
val workspaceVersionCode: Int = run {
    val (major, minor, patch) = (workspaceVersion.split('.').map { it.takeWhile(Char::isDigit).toIntOrNull() ?: 0 } + listOf(0, 0, 0))
    major * 10000 + minor * 100 + patch
}

// Release signing comes from the environment (CI secrets). Without it the
// release APK is signed with the debug key, which installs fine but can't
// update an APK signed with the real key.
val keystorePath: String? = System.getenv("SAVESYNC_KEYSTORE")?.takeIf { it.isNotBlank() && File(it).exists() }

android {
    namespace = "io.github.akiro_aki.savesync"
    compileSdk = 35

    defaultConfig {
        applicationId = "io.github.akiro_aki.savesync"
        minSdk = 26
        targetSdk = 35
        versionCode = workspaceVersionCode
        versionName = workspaceVersion
    }

    signingConfigs {
        if (keystorePath != null) {
            create("release") {
                storeFile = File(keystorePath)
                storePassword = System.getenv("SAVESYNC_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("SAVESYNC_KEY_ALIAS")
                keyPassword = System.getenv("SAVESYNC_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        debug {
            // Debug builds can talk to a local fake of the GitHub API for testing:
            // ./gradlew assembleDebug -Psavesync.apiBase=http://127.0.0.1:8765
            val apiBase = (project.findProperty("savesync.apiBase") as String?) ?: "https://api.github.com"
            buildConfigField("String", "GITHUB_API", "\"$apiBase\"")
        }
        release {
            buildConfigField("String", "GITHUB_API", "\"https://api.github.com\"")
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }
    buildFeatures {
        compose = true
        buildConfig = true
    }
    packaging {
        resources.excludes += "/META-INF/{AL2.0,LGPL2.1}"
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.viewmodel.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(platform(libs.androidx.compose.bom))
    implementation(libs.androidx.compose.ui)
    implementation(libs.androidx.compose.material3)
    implementation(libs.androidx.compose.icons)

    testImplementation(libs.junit)
    testImplementation(libs.json)
}
