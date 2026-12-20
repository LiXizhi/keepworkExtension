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
val apiBaseUrl = (apiSection["defaultBaseUrl"] as? String) ?: "https://api.baifan.app/v1"
val speechEndpoint = (speechSection["endpoint"] as? String) ?: "wss://rtc.baifan.app/speech?asr_format=pcm&asr_rate=16000"
@Suppress("UNCHECKED_CAST")
val realtimeSection = speechSection["realtime"] as? Map<String, Any?> ?: emptyMap()
val realtimeProvider = (realtimeSection["provider"] as? String) ?: "baifan-realtime-v1"
val realtimeProtocol = (realtimeSection["protocol"] as? String) ?: "doubao-s2s3"
val realtimeTicketBaseUrl = (realtimeSection["ticketBaseUrl"] as? String) ?: apiBaseUrl
val realtimeStartPath = (realtimeSection["startPath"] as? String) ?: "/voice/realtime/start"
val realtimeStopPath = (realtimeSection["stopPath"] as? String) ?: "/voice/realtime/stop"
val realtimeWsUrl = (realtimeSection["wsUrl"] as? String) ?: "wss://rtc.baifan.app/voice/v1/realtime"
val realtimeDefaultVoice = (realtimeSection["defaultVoice"] as? String) ?: "zh_female_vv_jupiter_bigtts"
val realtimeIdleSilenceWarnSecs = (realtimeSection["idleSilenceWarnSecs"] as? Number)?.toInt() ?: 120
val realtimeIdleSilencePauseSecs = (realtimeSection["idleSilencePauseSecs"] as? Number)?.toInt() ?: 180
val realtimeMaxSessionMins = (realtimeSection["maxSessionMins"] as? Number)?.toInt() ?: 30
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

// Both installed apps use this module. Only the explicitly selected debug build
// gets the local public certificate, offline audition and paired speaker ID.
val baifanTarget = providers.gradleProperty("baifanTarget").orElse("regular").get()
require(baifanTarget in setOf("regular", "v5qa")) { "Use -PbaifanTarget=regular or v5qa" }
val personal = baifanTarget == "v5qa"
val voiceDir = rootProject.file(".toolchains/personal-voice")
val speaker = if (personal) {
    val id = voiceDir.resolve("speaker.id").readText().trim()
    require(id.matches(Regex("S_[a-zA-Z0-9_-]{4,254}"))) { "Invalid local speaker ID" }
    val allowed = setOf("raw/baifan_voice.crt", "raw/dragon_yuanqi.mp3")
    val res = voiceDir.resolve("res")
    require(res.walk().filter { it.isFile }.map { it.relativeTo(res).invariantSeparatorsPath }.toSet() == allowed)
    id
} else ""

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
        versionCode = 101
        versionName = "0.2.294"
        buildConfigField("boolean", "PERSONAL_VOICE", "false")
        buildConfigField("String", "PERSONAL_SPEAKER", "\"\"")
        buildConfigField("int", "PERSONAL_CERT", "0")
        buildConfigField("int", "PERSONAL_PREVIEW", "0")
        // Normal builds keep all paired conversations private. Device QA can
        // explicitly allow individual throwaway session IDs in a debug build.
        buildConfigField("String", "OVERLAY_EVIDENCE_SESSIONS", "\"\"")
        buildConfigField("String", "BRAND_DISPLAY_NAME", buildConfigStr(brandDisplayName))
        buildConfigField("String", "BRAND_DISPLAY_NAME_EN", buildConfigStr(brandDisplayNameEn))
        buildConfigField("boolean", "HIDE_ORIGIN_IN_UI", hideOriginInUi.toString())
        buildConfigField("String", "CHAT_URL", buildConfigStr(chatEntryUrl))
        buildConfigField("String", "CHAT_ORIGIN", buildConfigStr(chatOrigin))
        buildConfigField("String", "CHAT_AUTHORITY", buildConfigStr(chatAuthority))
        buildConfigField("String", "CHAT_PATH", buildConfigStr(chatPath))
        buildConfigField("String", "API_BASE_URL", buildConfigStr(apiBaseUrl))
        buildConfigField("String", "SPEECH_ENDPOINT", buildConfigStr(speechEndpoint))
        buildConfigField("String", "REALTIME_PROVIDER", buildConfigStr(realtimeProvider))
        buildConfigField("String", "REALTIME_PROTOCOL", buildConfigStr(realtimeProtocol))
        buildConfigField("String", "REALTIME_TICKET_BASE_URL", buildConfigStr(realtimeTicketBaseUrl))
        buildConfigField("String", "REALTIME_START_PATH", buildConfigStr(realtimeStartPath))
        buildConfigField("String", "REALTIME_STOP_PATH", buildConfigStr(realtimeStopPath))
        buildConfigField("String", "REALTIME_WS_URL", buildConfigStr(realtimeWsUrl))
        buildConfigField("String", "REALTIME_DEFAULT_VOICE", buildConfigStr(realtimeDefaultVoice))
        buildConfigField("int", "REALTIME_IDLE_SILENCE_WARN_SECS", realtimeIdleSilenceWarnSecs.toString())
        buildConfigField("int", "REALTIME_IDLE_SILENCE_PAUSE_SECS", realtimeIdleSilencePauseSecs.toString())
        buildConfigField("int", "REALTIME_MAX_SESSION_MINS", realtimeMaxSessionMins.toString())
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
    buildTypes {
        getByName("debug") {
            if (personal) {
                applicationIdSuffix = ".v5qa"
                buildConfigField("boolean", "PERSONAL_VOICE", "true")
                buildConfigField("String", "PERSONAL_SPEAKER", buildConfigStr(speaker))
                buildConfigField("int", "PERSONAL_CERT", "com.keepwork.mobile.R.raw.baifan_voice")
                buildConfigField("int", "PERSONAL_PREVIEW", "com.keepwork.mobile.R.raw.dragon_yuanqi")
            }
            providers.gradleProperty("overlayEvidenceSessions").orNull?.let { ids ->
                require(ids.split(",").all { it.matches(Regex("[a-zA-Z0-9_-]{1,128}")) })
                buildConfigField("String", "OVERLAY_EVIDENCE_SESSIONS", buildConfigStr(ids))
            }
        }
    }
    signingConfigs {
        getByName("debug") { storeFile = rootProject.file(".toolchains/dev-debug.keystore") }
    }
    if (personal) {
        sourceSets.getByName("debug").res.srcDirs("src/v5qa/res", voiceDir.resolve("res"))
    }
    sourceSets.getByName("main").assets.srcDir(gallery)
    sourceSets.getByName("main").assets.srcDir(bridgeAssets)
    sourceSets.getByName("main").jniLibs.srcDir(jni)
}
tasks.named("preBuild") { dependsOn(prepareGallery, prepareBridge, compileRust) }
