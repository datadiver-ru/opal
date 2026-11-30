import java.util.Properties

plugins {
    id("com.android.application")
    // The Flutter Gradle Plugin must be applied after the Android and Kotlin Gradle plugins.
    id("dev.flutter.flutter-gradle-plugin")
}

android {
    namespace = "io.github.datadiverru.opal"
    compileSdk = flutter.compileSdkVersion
    // Уже установленные NDK и build-tools — чтобы Gradle не скачивал другие.
    ndkVersion = "29.0.14206865"
    buildToolsVersion = "36.1.0"

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    defaultConfig {
        // TODO: Specify your own unique Application ID (https://developer.android.com/studio/build/application-id.html).
        applicationId = "io.github.datadiverru.opal"
        // You can update the following values to match your application needs.
        // For more information, see: https://flutter.dev/to/review-gradle-config.
        // Android 9+: под этот API собрана libopal_ffi.so и есть StrongBox.
        minSdk = 28
        targetSdk = flutter.targetSdkVersion
        // Uses the version code from pubspec.yaml. When using split APKs, 1000 * ABI_VERSION
        // is added automatically by Flutter. (https://developer.android.com/studio/build/configure-apk-splits#configure-APK-versions)
        // You can force using the value of versionCode by specifying the `-P force-version-code-ignoring-abi=true`
        // flag during build.
        versionCode = flutter.versionCode
        versionName = flutter.versionName
    }

    // Ключ выпусков лежит вне репозитория (C:\dev\keys\opal, копия — в резерве).
    // Путь можно задать переменной OPAL_SIGNING. Нет ключа — сборка подписывается
    // ключом отладки: такой APK годится для проверки, но не для выпуска.
    val signing = file(System.getenv("OPAL_SIGNING") ?: "C:/dev/keys/opal/release.properties")
    val releaseKey = signing.isFile
    if (releaseKey) {
        val p = Properties().apply { signing.inputStream().use { load(it) } }
        signingConfigs {
            create("release") {
                storeFile = file(p.getProperty("storeFile"))
                storePassword = p.getProperty("storePassword")
                keyAlias = p.getProperty("keyAlias")
                keyPassword = p.getProperty("keyPassword")
            }
        }
    } else {
        logger.warn("Опал: нет ключа выпусков ($signing) — APK подписан ключом отладки")
    }

    buildTypes {
        release {
            signingConfig = signingConfigs.getByName(if (releaseKey) "release" else "debug")
        }
    }
}

android {
    // Звуки играет SoundPool прямо из APK — их нельзя сжимать.
    androidResources {
        noCompress += "wav"
    }
    // Нативные библиотеки распаковываются на диск: lyrebird (liblyrebird.so) запускается
    // как программа, а запускать можно только из каталога библиотек приложения.
    packaging {
        jniLibs {
            useLegacyPackaging = true
        }
    }
}

dependencies {
    // Распознавание QR (Apache-2.0, чистая Java, без сети и сервисов Google).
    implementation("com.google.zxing:core:3.5.3")
    // Сжатие видео перед отправкой (Media.kt): аппаратный кодек телефона, Apache-2.0.
    implementation("androidx.media3:media3-transformer:1.6.1")
    implementation("androidx.media3:media3-effect:1.6.1")
    implementation("androidx.media3:media3-common:1.6.1")
}

kotlin {
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
    }
}

flutter {
    source = "../.."
}
