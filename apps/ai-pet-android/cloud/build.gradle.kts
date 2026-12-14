import groovy.json.JsonSlurper
import java.net.URI

plugins { id("com.android.application") }

@Suppress("UNCHECKED_CAST")
val brandConfig = JsonSlurper().parse(rootProject.file("../../brand.config.json")) as Map<String, Any?>
@Suppress("UNCHECKED_CAST")
val brandSection = brandConfig["brand"] as Map<String, Any?>
@Suppress("UNCHECKED_CAST")
val webSection = brandConfig["web"] as Map<String, Any?>
@Suppress("UNCHECKED_CAST")
val apiSection = brandConfig["api"] as? Map<String, Any?> ?: emptyMap()
@Suppress("UNCHECKED_CAST")
val speechSection = brandConfig["speech"] as? Map<String, Any?> ?: emptyMap()
@Suppress("UNCHECKED_CAST")
val cdnSection = brandConfig["cdn"] as Map<String, Any?>
@Suppress("UNCHECKED_CAST")
val localSection = brandConfig["local"] as Map<String, Any?>

fun buildConfigStr(value: String): String =
    "\"" + value.replace("\\", "\\\\").replace("\"", "\\\"") + "\""

val chatEntryUrl = webSection["chatEntryUrl"] as String
val chatUri = URI(chatEntryUrl)
val chatOrigin = "${chatUri.scheme}://${chatUri.rawAuthority}"
val chatAuthority = chatUri.rawAuthority ?: ""
val chatPath = if (chatUri.rawPath.isNullOrEmpty()) "/" else chatUri.rawPath
val apiBaseUrl = (apiSection["defaultBaseUrl"] as? String) ?: "https://api.keepwork.com/core/v0"
val speechEndpoint = (speechSection["endpoint"] as? String) ?: "wss://speechrtc.keepwork.com/speech?asr_format=pcm&asr_rate=16000"
val cdnOrigin = cdnSection["origin"] as String
val cdnHost = URI(cdnOrigin).host ?: ""
val appIconConfigUrl = cdnSection["appIconConfigUrl"] as String
val petManifestUrl = cdnSection["petAssetsManifestUrl"] as String
val petManifestPubkeySpki = (cdnSection["petAssetsPublicKeySpki"] as? String) ?: ""
val mdnsServiceType = localSection["mdnsServiceType"] as String
val mcpPort = (localSection["mcpPort"] as Number).toInt()
val mcpServiceName = localSection["mcpServiceName"] as String
val mcpRuntimeProduct = localSection["mcpRuntimeProduct"] as String
val androidAppId = brandSection["androidApplicationId"] as String
val brandDisplayName = brandSection["displayName"] as String
val brandDisplayNameEn = (brandSection["displayNameEn"] as? String) ?: "Baifan"
val hideOriginInUi = (brandSection["hideOriginInUi"] as? Boolean) ?: true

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
    buildFeatures {
        buildConfig = true
    }
    defaultConfig {
        applicationId = androidAppId
        minSdk = 26
        val requestedAbis = providers.gradleProperty("abiFilters").orNull
            ?.split(',')?.map { it.trim() }?.filter { it.isNotEmpty() }
            ?: listOf("arm64-v8a")
        ndk { abiFilters += requestedAbis }
        targetSdk = 35
        versionCode = 21
        versionName = "0.2.214"
        buildConfigField("String", "BRAND_DISPLAY_NAME", buildConfigStr(brandDisplayName))
        buildConfigField("String", "BRAND_DISPLAY_NAME_EN", buildConfigStr(brandDisplayNameEn))
        buildConfigField("boolean", "HIDE_ORIGIN_IN_UI", hideOriginInUi.toString())
        buildConfigField("String", "CHAT_URL", buildConfigStr(chatEntryUrl))
        buildConfigField("String", "CHAT_ORIGIN", buildConfigStr(chatOrigin))
        buildConfigField("String", "CHAT_AUTHORITY", buildConfigStr(chatAuthority))
        buildConfigField("String", "CHAT_PATH", buildConfigStr(chatPath))
        buildConfigField("String", "API_BASE_URL", buildConfigStr(apiBaseUrl))
        buildConfigField("String", "SPEECH_ENDPOINT", buildConfigStr(speechEndpoint))
        buildConfigField("String", "CDN_ORIGIN", buildConfigStr(cdnOrigin))
        buildConfigField("String", "CDN_HOST", buildConfigStr(cdnHost))
        buildConfigField("String", "APP_ICON_CONFIG_URL", buildConfigStr(appIconConfigUrl))
        buildConfigField("String", "PET_MANIFEST_URL", buildConfigStr(petManifestUrl))
        buildConfigField("String", "PET_MANIFEST_PUBKEY_SPKI", buildConfigStr(petManifestPubkeySpki))
        buildConfigField("String", "MDNS_SERVICE_TYPE", buildConfigStr(mdnsServiceType))
        buildConfigField("int", "MCP_PORT", mcpPort.toString())
        buildConfigField("String", "MCP_SERVICE_NAME", buildConfigStr(mcpServiceName))
        buildConfigField("String", "MCP_RUNTIME_PRODUCT", buildConfigStr(mcpRuntimeProduct))
    }
    signingConfigs {
        getByName("debug") { storeFile = rootProject.file(".toolchains/dev-debug.keystore") }
    }
    sourceSets.getByName("main").assets.srcDir(gallery)
    sourceSets.getByName("main").assets.srcDir(bridgeAssets)
    sourceSets.getByName("main").jniLibs.srcDir(jni)
}
tasks.named("preBuild") { dependsOn(prepareGallery, prepareBridge, compileRust) }
