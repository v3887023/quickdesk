#pragma once
#include "Viewer.h"

namespace quickview {
extern SOCKET sock;
void connectStream(int port);
void stream();
bool transmit(const char *data, int n);
void command(const char *fmt, int a = 0, int b = 0);
} // namespace quickview
