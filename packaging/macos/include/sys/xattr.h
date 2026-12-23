/* What squashfs-tools needs of macOS's own <sys/xattr.h>, which zig doesn't bring. */
#pragma once
#include <sys/types.h>
#define XATTR_NOFOLLOW 0x0001
ssize_t getxattr(const char *path, const char *name, void *value, size_t size, u_int32_t position, int options);
ssize_t listxattr(const char *path, char *names, size_t size, int options);
int setxattr(const char *path, const char *name, const void *value, size_t size, u_int32_t position, int options);
