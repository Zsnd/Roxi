#pragma once

typedef struct RoxiHost RoxiHost;
int roxi_protect(RoxiHost *host, int fd);
char *roxi_package(RoxiHost *host, int protocol, const char *source, int sport, const char *dest, int dport);
void roxi_release(RoxiHost *host);
