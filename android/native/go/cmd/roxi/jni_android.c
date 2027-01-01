#include <fcntl.h>
#include <jni.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include "bridge.h"
#include "_cgo_export.h"

struct RoxiHost {
    JavaVM *vm;
    jobject instance;
    jmethodID protect;
    jmethodID package_for;
};

// Only detach threads that this callback attached. A Java-owned JNI thread
// can re-enter here when native startup dials synchronously.
static JNIEnv *environment(JavaVM *vm, int *detach) {
    JNIEnv *env = NULL;
    jint rc = (*vm)->GetEnv(vm, (void **)&env, JNI_VERSION_1_6);
    *detach = 0;
    if (rc == JNI_EDETACHED) {
        if ((*vm)->AttachCurrentThread(vm, &env, NULL) != JNI_OK) return NULL;
        *detach = 1;
    } else if (rc != JNI_OK) {
        return NULL;
    }
    return env;
}

static int failed(JNIEnv *env) {
    if (!(*env)->ExceptionCheck(env)) return 0;
    (*env)->ExceptionClear(env);
    return 1;
}

void roxi_release(RoxiHost *host) {
    int detach;
    JavaVM *vm = host->vm;
    JNIEnv *env = environment(vm, &detach);
    if (env) (*env)->DeleteGlobalRef(env, host->instance);
    if (detach) (*vm)->DetachCurrentThread(vm);
    free(host);
}

int roxi_protect(RoxiHost *host, int fd) {
    int detach;
    JNIEnv *env = environment(host->vm, &detach);
    if (!env) return 0;
    jboolean ok = (*env)->CallBooleanMethod(env, host->instance, host->protect, (jint)fd);
    if (failed(env)) ok = JNI_FALSE;
    if (detach) (*host->vm)->DetachCurrentThread(host->vm);
    return ok == JNI_TRUE;
}

char *roxi_package(RoxiHost *host, int protocol, const char *source, int sport,
                   const char *dest, int dport) {
    int detach;
    JNIEnv *env = environment(host->vm, &detach);
    if (!env) return NULL;
    char *result = NULL;
    if ((*env)->PushLocalFrame(env, 4) == JNI_OK) {
        jstring src = (*env)->NewStringUTF(env, source);
        jstring dst = src ? (*env)->NewStringUTF(env, dest) : NULL;
        if (dst) {
            jstring name = (*env)->CallObjectMethod(env, host->instance,
                host->package_for, (jint)protocol, src, (jint)sport, dst, (jint)dport);
            if (!failed(env) && name) {
                const char *value = (*env)->GetStringUTFChars(env, name, NULL);
                if (value) {
                    result = strdup(value);
                    (*env)->ReleaseStringUTFChars(env, name, value);
                }
            }
        }
        failed(env);
        (*env)->PopLocalFrame(env, NULL);
    } else {
        failed(env);
    }
    if (detach) (*host->vm)->DetachCurrentThread(host->vm);
    return result;
}

JNIEXPORT jstring JNICALL Java_dev_roxi_app_Native_start(
    JNIEnv *env, jobject self, jstring config, jstring home, jint fd) {
    static const char *messages[] = {
        "", "服务已在运行", "无法解析核心配置", "控制端口不可用",
        "VPN 接口不可用", "内核启动失败", "规则库加载失败",
        "核心目录不可用", "规则文件校验失败", "节点参数无效",
        "CA 证书无效", "本地控制配置无效", "分流规则无效", "DNS 配置无效"
    };
    int code = 5;
    const jchar *cfg = NULL, *dir = NULL;
    RoxiHost *host = calloc(1, sizeof(*host));
    if (!host || !config || !home || (*env)->GetJavaVM(env, &host->vm) != JNI_OK) goto done;
    jclass cls = (*env)->GetObjectClass(env, self);
    if (!cls) goto done;
    host->protect = (*env)->GetMethodID(env, cls, "protectSocket", "(I)Z");
    if (!host->protect) goto done;
    host->package_for = (*env)->GetMethodID(env, cls, "packageFor",
        "(ILjava/lang/String;ILjava/lang/String;I)Ljava/lang/String;");
    if (!host->package_for) goto done;
    host->instance = (*env)->NewGlobalRef(env, self);
    if (!host->instance) goto done;
    cfg = (*env)->GetStringChars(env, config, NULL);
    if (!cfg) goto done;
    dir = (*env)->GetStringChars(env, home, NULL);
    if (!dir) goto done;
    // File descriptor zero means "open a device" to sing-tun. Normalize it.
    if (fd == 0) {
        fd = fcntl(0, F_DUPFD_CLOEXEC, 3);
        close(0);
        if (fd < 0) { code = 4; goto done; }
    }
    code = RoxiStart(host, (uint16_t *)cfg, (*env)->GetStringLength(env, config),
                     (uint16_t *)dir, (*env)->GetStringLength(env, home), fd);
    host = NULL;  // Go accepted ownership even if parsing or startup failed.
done:
    if (fd >= 0) close(fd);
    failed(env);
    if (cfg) (*env)->ReleaseStringChars(env, config, cfg);
    if (dir) (*env)->ReleaseStringChars(env, home, dir);
    if (host) {
        if (host->instance) (*env)->DeleteGlobalRef(env, host->instance);
        free(host);
    }
    return (*env)->NewStringUTF(env, messages[code]);
}

JNIEXPORT void JNICALL Java_dev_roxi_app_Native_stop(JNIEnv *env, jobject self) {
    RoxiStop();
}

JNIEXPORT void JNICALL Java_dev_roxi_app_Native_pauseForReload(JNIEnv *env, jobject self) {
    RoxiPauseForReload();
}

JNIEXPORT void JNICALL Java_dev_roxi_app_Native_resetNetwork(JNIEnv *env, jobject self) {
    RoxiResetNetwork();
}

JNIEXPORT void JNICALL Java_dev_roxi_app_Native_suspendAdaptive(JNIEnv *env, jobject self) {
    RoxiSuspendAdaptive();
}

JNIEXPORT jlongArray JNICALL Java_dev_roxi_app_Native_pollStats(JNIEnv *env, jobject self) {
    jlong stats[ROXI_STAT_COUNT];
    if (!RoxiPollStats(stats)) return NULL;
    jlongArray result = (*env)->NewLongArray(env, ROXI_STAT_COUNT);
    if (failed(env) || !result) return NULL;
    (*env)->SetLongArrayRegion(env, result, 0, ROXI_STAT_COUNT, stats);
    return failed(env) ? NULL : result;
}

jbyteArray roxi_bytes(JNIEnv *env, const void *data, int size) {
    jbyteArray result = (*env)->NewByteArray(env, size);
    if (failed(env) || !result) return NULL;
    (*env)->SetByteArrayRegion(env, result, 0, size, (const jbyte *)data);
    return failed(env) ? NULL : result;
}

JNIEXPORT jbyteArray JNICALL Java_dev_roxi_app_Native_drainClosed(JNIEnv *env, jobject self) {
    return RoxiDrainClosed(env);
}

JNIEXPORT jbyteArray JNICALL Java_dev_roxi_app_Native_adaptiveStep(JNIEnv *env, jobject self, jbyteArray input) {
    if (!input) return NULL;
    jsize size = (*env)->GetArrayLength(env, input);
    if (size <= 0 || size > (512 << 10)) return NULL;
    jbyte *data = (*env)->GetByteArrayElements(env, input, NULL);
    if (failed(env) || !data) return NULL;
    jbyteArray output = RoxiAdaptiveStep(env, (uint8_t *)data, size);
    (*env)->ReleaseByteArrayElements(env, input, data, JNI_ABORT);
    return output;
}

static jboolean update(JNIEnv *env, jstring payload, int kind) {
    if (!payload) return JNI_FALSE;
    const jchar *data = (*env)->GetStringChars(env, payload, NULL);
    if (!data) return JNI_FALSE;
    int ok = RoxiUpdate((uint16_t *)data, (*env)->GetStringLength(env, payload), kind);
    (*env)->ReleaseStringChars(env, payload, data);
    return ok ? JNI_TRUE : JNI_FALSE;
}

JNIEXPORT jboolean JNICALL Java_dev_roxi_app_Native_updateRules(JNIEnv *env, jobject self, jstring payload) {
    return update(env, payload, 1);
}

JNIEXPORT jboolean JNICALL Java_dev_roxi_app_Native_updateDNS(JNIEnv *env, jobject self, jstring payload) {
    return update(env, payload, 2);
}

JNIEXPORT jboolean JNICALL Java_dev_roxi_app_Native_probeBackup(JNIEnv *env, jobject self, jstring payload) {
    return update(env, payload, 3);
}

JNIEXPORT void JNICALL Java_dev_roxi_app_Native_cancelBackup(JNIEnv *env, jobject self, jlong id) {
    RoxiCancelBackup((int64_t)id);
}

JNIEXPORT jboolean JNICALL Java_dev_roxi_app_Native_validateRules(
    JNIEnv *env, jobject self, jstring path) {
    if (!path) return JNI_FALSE;
    const jchar *dir = (*env)->GetStringChars(env, path, NULL);
    if (!dir) return JNI_FALSE;
    int ok = RoxiValidateRules((uint16_t *)dir, (*env)->GetStringLength(env, path));
    (*env)->ReleaseStringChars(env, path, dir);
    return ok ? JNI_TRUE : JNI_FALSE;
}
