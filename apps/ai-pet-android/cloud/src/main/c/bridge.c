#include <jni.h>
extern int kw_scene_verify(const char *path, const char *sha256hex);

JNIEXPORT jboolean JNICALL Java_com_keepwork_mobile_SceneCache_verify
(JNIEnv *env, jclass cls, jstring path, jstring digest) {
    (void)cls;
    const char *file = (*env)->GetStringUTFChars(env, path, NULL);
    if (!file) return JNI_FALSE;
    const char *hash = (*env)->GetStringUTFChars(env, digest, NULL);
    int ok = hash && kw_scene_verify(file, hash);
    if (hash) (*env)->ReleaseStringUTFChars(env, digest, hash);
    (*env)->ReleaseStringUTFChars(env, path, file);
    return ok ? JNI_TRUE : JNI_FALSE;
}

extern int kw_chat_navigation_allowed(const char *url);
JNIEXPORT jboolean JNICALL Java_com_keepwork_mobile_SceneCache_chatAllowed
(JNIEnv *env, jclass cls, jstring value) {
    (void)cls;
    const char *url = (*env)->GetStringUTFChars(env, value, NULL);
    if (!url) return JNI_FALSE;
    int ok = kw_chat_navigation_allowed(url);
    (*env)->ReleaseStringUTFChars(env, value, url);
    return ok ? JNI_TRUE : JNI_FALSE;
}

#include <stdlib.h>
#include <string.h>
extern char *kw_extension_rpc(const char *root, const char *request);
extern void kw_extension_free(char *response);

/* JSON travels as real UTF-8 so emoji and supplementary characters round-trip. */
JNIEXPORT jbyteArray JNICALL Java_com_keepwork_mobile_WorkspacePane_rpc
(JNIEnv *env, jclass cls, jstring root, jbyteArray request) {
    (void)cls;
    jsize n = (*env)->GetArrayLength(env, request);
    char *json = calloc((size_t)n + 1, 1);
    if (!json) return NULL;
    (*env)->GetByteArrayRegion(env, request, 0, n, (jbyte *)json);
    if ((*env)->ExceptionCheck(env)) { free(json); return NULL; }
    const char *path = (*env)->GetStringUTFChars(env, root, NULL);
    char *response = path ? kw_extension_rpc(path, json) : NULL;
    if (path) (*env)->ReleaseStringUTFChars(env, root, path);
    free(json);
    if (!response) return NULL;
    size_t length = strlen(response);
    jbyteArray bytes = (*env)->NewByteArray(env, (jsize)length);
    if (bytes) (*env)->SetByteArrayRegion(env, bytes, 0, (jsize)length, (jbyte *)response);
    kw_extension_free(response);
    return bytes;
}

extern char *kw_pet_scene(const char *request);
JNIEXPORT jbyteArray JNICALL Java_com_keepwork_mobile_WorkingPet_scene
(JNIEnv *env, jclass cls, jbyteArray request) {
    (void)cls;
    jsize length = (*env)->GetArrayLength(env, request);
    if (length <= 0 || length > 32768) return NULL;
    char *input = calloc((size_t)length + 1, 1);
    if (!input) return NULL;
    (*env)->GetByteArrayRegion(env, request, 0, length, (jbyte *)input);
    char *result = (*env)->ExceptionCheck(env) ? NULL : kw_pet_scene(input);
    free(input);
    if (!result) return NULL;
    jsize size = (jsize)strlen(result);
    jbyteArray bytes = (*env)->NewByteArray(env, size);
    if (bytes) (*env)->SetByteArrayRegion(env, bytes, 0, size, (jbyte *)result);
    kw_extension_free(result);
    return bytes;
}

#include <stdint.h>
extern uint64_t kw_realtime_create(const char *config_json);
extern char *kw_realtime_feed_server_json(uint64_t handle, const char *server_json);
extern char *kw_realtime_feed_local_event(uint64_t handle, const char *event_json);
extern int kw_realtime_should_send_uplink(uint64_t handle);
extern void kw_realtime_destroy(uint64_t handle);
extern char *kw_tunnel_derive_keys(const char *pairing_token, const char *device_id);

static char *read_voice_json(JNIEnv *env, jbyteArray data) {
    if (!data) return NULL;
    jsize n = (*env)->GetArrayLength(env, data);
    if (n <= 0 || n > 8 * 1024 * 1024) return NULL;
    char *raw = calloc((size_t)n + 1, 1);
    if (!raw) return NULL;
    (*env)->GetByteArrayRegion(env, data, 0, n, (jbyte *)raw);
    if ((*env)->ExceptionCheck(env) || memchr(raw, 0, (size_t)n)) { free(raw); return NULL; }
    return raw;
}

JNIEXPORT jlong JNICALL Java_com_keepwork_mobile_RealtimeCoreBridge_createBytes
(JNIEnv *env, jclass cls, jbyteArray configJson) {
    (void)cls;
    char *raw = read_voice_json(env, configJson);
    if (!raw) return 0;
    uint64_t handle = kw_realtime_create(raw);
    free(raw);
    return (jlong)handle;
}

JNIEXPORT jbyteArray JNICALL Java_com_keepwork_mobile_RealtimeCoreBridge_feedBytes
(JNIEnv *env, jclass cls, jlong handle, jbyteArray json, jboolean local) {
    (void)cls;
    char *raw = read_voice_json(env, json);
    if (!raw) return NULL;
    char *out = local ? kw_realtime_feed_local_event((uint64_t)handle, raw)
                      : kw_realtime_feed_server_json((uint64_t)handle, raw);
    free(raw);
    if (!out) return NULL;
    jsize size = (jsize)strlen(out);
    jbyteArray result = (*env)->NewByteArray(env, size);
    if (result) (*env)->SetByteArrayRegion(env, result, 0, size, (jbyte *)out);
    kw_extension_free(out);
    return result;
}

JNIEXPORT jboolean JNICALL Java_com_keepwork_mobile_RealtimeCoreBridge_shouldSendUplink
(JNIEnv *env, jclass cls, jlong handle) {
    (void)env; (void)cls;
    return kw_realtime_should_send_uplink((uint64_t)handle) ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT void JNICALL Java_com_keepwork_mobile_RealtimeCoreBridge_destroy
(JNIEnv *env, jclass cls, jlong handle) {
    (void)env; (void)cls;
    kw_realtime_destroy((uint64_t)handle);
}

JNIEXPORT jstring JNICALL Java_com_keepwork_mobile_RealtimeCoreBridge_deriveTunnelKeys
(JNIEnv *env, jclass cls, jstring pairingToken, jstring deviceId) {
    (void)cls;
    if (!pairingToken || !deviceId) return NULL;
    const char *tok = (*env)->GetStringUTFChars(env, pairingToken, NULL);
    const char *dev = (*env)->GetStringUTFChars(env, deviceId, NULL);
    char *out = (tok && dev) ? kw_tunnel_derive_keys(tok, dev) : NULL;
    if (tok) (*env)->ReleaseStringUTFChars(env, pairingToken, tok);
    if (dev) (*env)->ReleaseStringUTFChars(env, deviceId, dev);
    if (!out) return NULL;
    jstring result = (*env)->NewStringUTF(env, out);
    kw_extension_free(out);
    return result;
}
