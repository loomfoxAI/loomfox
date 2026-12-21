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
        ndk { abiFilters += "arm64-v8a" }
    }

    // gpui-mobile's Java activities, from the checkout cargo made. build.sh passes the path.
    sourceSets.getByName("main").java.directories.add(
        providers.gradleProperty("gpuiMobile").get() + "/src/android/java"
    )
}

dependencies {
    implementation("androidx.core:core-splashscreen:1.0.1")
}
