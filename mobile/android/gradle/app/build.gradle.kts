plugins { id("com.android.application") }

android {
    namespace = "si.loomfox.mobile"
    compileSdk = 36

    defaultConfig {
        applicationId = "si.loomfox.mobile"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        // build.sh passes the ABI it built the library for.
        ndk { abiFilters += providers.gradleProperty("abi").getOrElse("arm64-v8a") }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    // gpui-mobile's Java activities, from the checkout cargo made. build.sh passes the path.
    sourceSets.getByName("main").java.directories.add(
        providers.gradleProperty("gpuiMobile").get() + "/src/android/java"
    )
}

dependencies {
    implementation("androidx.core:core-splashscreen:1.0.1")
    // The pairing screen's camera (Scanner.java): CameraX for frames, ML Kit's bundled QR reader,
    // which works without Google Play services.
    implementation("androidx.camera:camera-camera2:1.4.2")
    implementation("androidx.camera:camera-lifecycle:1.4.2")
    implementation("com.google.mlkit:barcode-scanning:17.3.0")
}
