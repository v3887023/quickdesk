#pragma once

#include <stdbool.h>
#include <sys/stat.h>
#include <time.h>

// 只有有效连接才保留共享。正常会话没有长度上限，空闲桌面也能收到独立的 SSH 心跳。
static inline bool sessionLive(bool connected, double elapsed, double heartbeatAge, bool stopped) {
    if (stopped || heartbeatAge < 0 || heartbeatAge >= 45)
        return false;
    return connected || elapsed < 120;
}

static inline double heartbeatAge(const char *path) {
    struct stat info;
    if (lstat(path, &info) != 0 || !S_ISREG(info.st_mode))
        return -1;
    return difftime(time(NULL), info.st_mtime);
}
