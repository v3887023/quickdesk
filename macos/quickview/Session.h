static void listenLocal(void) {
    int server = socket(AF_INET, SOCK_STREAM, 0);
    if (server < 0) {
        quit();
        return;
    }
    struct sockaddr_in addr = {.sin_family = AF_INET, .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
    socklen_t len = sizeof(addr);
    if (bind(server, (struct sockaddr *)&addr, len) || listen(server, 1) ||
        getsockname(server, (struct sockaddr *)&addr, &len)) {
        perror("listen");
        close(server);
        quit();
        return;
    }
    NSString *token = [NSUUID.UUID.UUIDString stringByReplacingOccurrencesOfString:@"-" withString:@""];
    NSString *ready = [NSString stringWithFormat:@"%d %@\n", ntohs(addr.sin_port), token];
    if (![ready writeToFile:[dir stringByAppendingPathComponent:@"ready"]
                 atomically:YES
                   encoding:NSUTF8StringEncoding
                      error:nil]) {
        close(server);
        quit();
        return;
    }
    int client = accept(server, NULL, NULL);
    close(server);
    if (client < 0) {
        quit();
        return;
    }
    int on = 1;
    struct timeval tv = {5, 0};
    setsockopt(client, IPPROTO_TCP, TCP_NODELAY, &on, sizeof(on));
    setsockopt(client, SOL_SOCKET, SO_SNDTIMEO, &tv, sizeof(tv));
    setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    char auth[32];
    if (recv(client, auth, 32, MSG_WAITALL) != 32 || memcmp(auth, token.UTF8String, 32)) {
        close(client);
        quit();
        return;
    }
    memset_s(auth, sizeof(auth), 0, sizeof(auth));
    tv.tv_sec = 0;
    setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
    fd = client;
    dispatch_async(dispatch_get_main_queue(), ^{
      item.button.title = @"● QuickDesk · 共享中";
      canInput = AXIsProcessTrusted();
      if (!canInput || !CGPreflightScreenCaptureAccess()) {
          quit();
          return;
      }
      startVideo();
    });
    // One main-thread handoff per available batch, never wait to fill it.
    // Keep button/key ordering and do not discard drag coordinates.
    char buffer[4096];
    size_t rest = 0;
    for (;;) {
        ssize_t n = recv(client, buffer + rest, sizeof(buffer) - rest, 0);
        if (n <= 0)
            break;
        size_t count = rest + (size_t)n, complete = count;
        while (complete && buffer[complete - 1] != '\n')
            complete--;
        if (complete) {
            char *begin = buffer;
            dispatch_sync(dispatch_get_main_queue(), ^{
              if (!width)
                  return;
              char *p = begin, *end = begin + complete;
              while (p < end) {
                  char *next = memchr(p, '\n', (size_t)(end - p));
                  size_t lineLength = next ? (size_t)(next - p) : 0;
                  size_t maxLen = (microphoneEnabled && *p == 'M') ? (microphoneBase64 + 2) : (*p == 't' ? 2048 : 94);
                  if (!next || lineLength > maxLen)
                      return;
                  *next++ = 0;
                  BOOL redundant =
                      p[0] == 'm' && next < end && *next == 'm' && !buttons[0] && !buttons[1] && !buttons[2];
                  if (microphoneEnabled && p[0] == 'M')
                      microphoneCommand(p, lineLength);
                  else if (!redundant)
                      input(p);
                  p = next;
              }
            });
        }
        rest = count - complete;
        size_t tailMax = (microphoneEnabled && buffer[complete] == 'M')
                             ? (microphoneBase64 + 2)
                             : (buffer[complete] == 't' ? 2048 : 94);
        if (rest > tailMax)
            break;
        if (rest)
            memmove(buffer, buffer + complete, rest);
    }
    quit();
}
