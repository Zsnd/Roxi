#pragma once
#include <jni.h>

typedef struct RoxiHost RoxiHost;
enum { ROXI_STAT_COUNT = 7 };
jbyteArray roxi_bytes(JNIEnv *env, const void *data, int size);
int roxi_protect(RoxiHost *host, int fd);
char *roxi_package(RoxiHost *host, int protocol, const char *source, int sport, const char *dest, int dport);
void roxi_release(RoxiHost *host);
