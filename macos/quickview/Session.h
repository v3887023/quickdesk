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
    NSMutableData *acc = [NSMutableData dataWithCapacity:8192];
    char chunk[8192];
    for (;;) {
        ssize_t n = recv(client, chunk, sizeof(chunk), 0);
        if (n <= 0)
            break;
        [acc appendBytes:chunk length:(NSUInteger)n];
        const char *bytes = acc.bytes;
        size_t count = acc.length, complete = count;
        while (complete && bytes[complete - 1] != '\n')
            complete--;
        if (complete) {
            NSData *batch = [NSData dataWithBytes:bytes length:complete];
            dispatch_sync(dispatch_get_main_queue(), ^{
              if (!width)
                  return;
              NSMutableData *mut = [batch mutableCopy];
              char *p = mut.mutableBytes, *end = p + mut.length;
              while (p < end) {
                  char *next = memchr(p, '\n', (size_t)(end - p));
                  if (!next)
                      return;
                  size_t lineLength = (size_t)(next - p);
                  size_t maxLen = (microphoneEnabled && *p == 'M')
                                      ? (microphoneBase64 + 2)
                                      : (*p == 'C' ? 750 * 1024 : (*p == 'F' ? 128 * 1024 : (*p == 't' ? 2048 : 94)));
                  if (lineLength > maxLen)
                      return;
                  *next++ = 0;
                  BOOL redundant = p[0] == 'm' && next < end && *next == 'm' && !buttons[0] && !buttons[1] &&
                                   !buttons[2] && !buttons[3] && !buttons[4];
                  if (microphoneEnabled && p[0] == 'M')
                      microphoneCommand(p, lineLength);
                  else if (!redundant)
                      input(p);
                  p = next;
              }
            });
            [acc replaceBytesInRange:NSMakeRange(0, complete) withBytes:NULL length:0];
        }
        if (acc.length) {
            char first = ((const char *)acc.bytes)[0];
            size_t tailMax = (microphoneEnabled && first == 'M')
                                 ? (microphoneBase64 + 2)
                                 : (first == 'C' ? 750 * 1024 : (first == 'F' ? 128 * 1024 : (first == 't' ? 2048 : 94)));
            if (acc.length > tailMax)
                break;
        }
    }
    quit();
}
