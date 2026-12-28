#include "../Lifetime.h"
#include <assert.h>
#include <stdio.h>

int main(void) {
    assert(sessionLive(false, 119, 5, false));
    assert(!sessionLive(false, 120, 5, false));
    for (int second = 0; second <= 86400; second++) {
        assert(sessionLive(true, second, second % 10, false));
        assert(!sessionLive(true, second, 0, true));
    }
    assert(!sessionLive(true, 1801, 45, false));
    assert(!sessionLive(true, 1801, -1, false));
    puts("OK: connected through 24 simulated hours, startup timeout, stop and missing/stale heartbeat");
}
