plugins {
    id("com.android.application")
    kotlin("android")
}
val galleryDir = providers.gradleProperty("workGalleryDir")
    .map { rootProject.file(it) }
    .orElse(layout.buildDirectory.dir("generated/work-gallery").map { it.asFile })
val prepareWorkGallery by tasks.registering(Exec::class) {
    commandLine("node", rootProject.file("../../scripts/prepare-ai-pet-work-gallery.cjs"), galleryDir.get())
}

android {
    sourceSets.getByName("main").assets.srcDir(galleryDir)
    namespace = "com.keepwork.aipet.dev"
    compileSdk = 35
    defaultConfig {
        applicationId = "com.keepwork.aipet.dev"
        minSdk = 26
        targetSdk = 35
        versionCode = 7
        versionName = "0.1.0-dev.7"
    }
    signingConfigs {
        getByName("debug") { storeFile = rootProject.file(".toolchains/dev-debug.keystore") }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}
tasks.named("preBuild") { dependsOn(prepareWorkGallery) }
kotlin { jvmToolchain(17) }
dependencies { implementation(project(":core")) }
