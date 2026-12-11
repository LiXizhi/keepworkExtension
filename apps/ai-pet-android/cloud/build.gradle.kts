plugins { id("com.android.application") }

val gallery = layout.buildDirectory.dir("generated/cloud-gallery")
val jni = layout.buildDirectory.dir("generated/cloud-jni")
val prepareGallery by tasks.registering(Exec::class) {
    commandLine("node", rootProject.file("../../scripts/prepare-cloud-pet-gallery.cjs"), gallery.get().asFile, "android")
}
val compileRust by tasks.registering(Exec::class) {
    commandLine(rootProject.file("scripts/build-cloud-rust.sh"), jni.get().asFile)
}
val bridgeAssets = layout.buildDirectory.dir("generated/extension-bridge")
val prepareBridge by tasks.registering(Sync::class) {
    from(rootProject.file("../aichat-rust/src/mobileMcpBridge.js"))
    from(rootProject.file("../aichat-rust/src/chatSurfaceFilter.js"))
    into(bridgeAssets)
}
android {
    namespace = "com.keepwork.mobile"
    compileSdk = 35
    defaultConfig {
        applicationId = "com.keepwork.mobile"
        minSdk = 26
        val requestedAbis = providers.gradleProperty("abiFilters").orNull
            ?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() }
            ?: listOf("arm64-v8a")
        ndk { abiFilters += requestedAbis }
        targetSdk = 35
        versionCode = 15
        versionName = "0.2.208"
    }
    signingConfigs {
        getByName("debug") { storeFile = rootProject.file(".toolchains/dev-debug.keystore") }
    }
    sourceSets.getByName("main").assets.srcDir(gallery)
    sourceSets.getByName("main").assets.srcDir(bridgeAssets)
    sourceSets.getByName("main").jniLibs.srcDir(jni)
}
tasks.named("preBuild") { dependsOn(prepareGallery, prepareBridge, compileRust) }
