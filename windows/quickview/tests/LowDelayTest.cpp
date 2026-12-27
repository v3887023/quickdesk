#include <cassert>
#include <cstddef>
#include "LowDelay.h"
using namespace std;
int main() {
    // Short SPS from the 1080p AVE hardware stream. The suffix is the next NAL.
    vector<uint8_t> input{0,0,0,1,0x27,0x64,0,0x2a,0xac,0x56,0x80,0x78,0x02,0x27,0xe5,0x40,0,0,0,1,0x28,0xee};
    vector<uint8_t> expected{0,0,0,1,0x27,0x64,0,0x2a,0xac,0x56,0x80,0x78,0x02,0x27,0xe5,0x80,0x6d,0x04,0x42,0x35,0,0,0,1,0x28,0xee};
    for (size_t n=0;n<20;++n) {
        vector<uint8_t> partial(input.begin(),input.begin()+n);
        auto before=partial;
        assert(!quickview::describeLowDelay(partial) && partial==before);
    }
    auto other=input;
    other[4]=0x65; // IDR, not an SPS
    assert(!quickview::describeLowDelay(other));
    other=input;
    other[5]=66; // baseline
    assert(!quickview::describeLowDelay(other));
    assert(quickview::describeLowDelay(input) && input==expected);
    assert(!quickview::describeLowDelay(input) && input==expected); // preserve existing VUI
}
