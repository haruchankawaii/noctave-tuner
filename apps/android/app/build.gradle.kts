plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.noctave.tuner"
    compileSdk = 36
    ndkVersion = "30.0.16248370"

    defaultConfig {
        applicationId = "com.noctave.tuner"
        minSdk = 28
        targetSdk = 36
        versionCode = (project.findProperty("noctaveVersionCode") as String?)?.toInt() ?: 100
        versionName = (project.findProperty("noctaveVersionName") as String?) ?: "0.1.0"

        ndk {
            // Play Store requires 64-bit arm64-v8a; add armeabi-v7a when shipping 32-bit builds.
            abiFilters += listOf("arm64-v8a")
        }
    }

    val releaseStore = System.getenv("NOCTAVE_RELEASE_KEYSTORE")
    val releaseStorePassword = System.getenv("NOCTAVE_RELEASE_KEYSTORE_PASSWORD")
    val releaseKeyAlias = System.getenv("NOCTAVE_RELEASE_KEY_ALIAS")
    val releaseKeyPassword = System.getenv("NOCTAVE_RELEASE_KEY_PASSWORD")

    signingConfigs {
        if (!releaseStore.isNullOrBlank() &&
            !releaseStorePassword.isNullOrBlank() &&
            !releaseKeyAlias.isNullOrBlank() &&
            !releaseKeyPassword.isNullOrBlank()
        ) {
            create("release") {
                storeFile = file(releaseStore)
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        debug {
            isMinifyEnabled = false
            isDebuggable = true
        }
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            isDebuggable = false
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
            ndk {
                // Include full symbol table in the AAB for Google Play Console ANR/crash symbolication.
                debugSymbolLevel = "FULL"
            }
            signingConfigs.findByName("release")?.let { signingConfig = it }
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }

    packaging {
        jniLibs {
            // Uncompressed aligned .so libraries satisfy Android 15+/16 16 KB page-size rules.
            useLegacyPackaging = false
        }
    }

    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
            res.srcDirs("src/main/res", "../../../noctave-app/android/res")
        }
    }
}
