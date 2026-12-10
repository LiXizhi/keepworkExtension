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
